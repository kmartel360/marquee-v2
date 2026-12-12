use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, Utc};
use marquee_db::entities::{
    download_blocklist, episodes, indexer_tags, indexers, media_aliases, media_external_ids,
    media_file_episodes, media_files, media_items, version_target_episodes, version_target_tags,
    version_targets,
};
use marquee_domain::parser::{ParsedRelease, parse_release_name};
use marquee_domain::quality::release_profiles::evaluate_release_profiles;
use marquee_domain::quality::{
    MatchedFormat, QualityProfile, ReleaseEvaluation, ScoreContext, is_upgrade,
    score_release_with_context,
};
use marquee_domain::{
    DownloadProtocol, EpisodeId, FreeleechMode, IndexerId, MediaType, QualityProfileId, TagId,
    VersionTargetId,
};
use marquee_integrations::http::{redact_url_secrets, redact_urls_in_text};
use marquee_integrations::indexers::{IndexerClient, RawRelease, SearchQueryParams};
use sea_orm::sea_query::NullOrdering;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, EntityTrait, Order, QueryFilter, QueryOrder,
    QuerySelect, Set,
};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;

use super::grab::{GrabOutcome, GrabReleaseRequest};
use super::{AcquisitionService, classify_indexer_error};

/// Arr-style indexer tag routing: untagged indexers apply to all targets; tagged indexers
/// only apply to targets that share at least one tag.
pub(crate) fn indexer_matches_target_tags(indexer_tags: &[TagId], target_tags: &[TagId]) -> bool {
    if indexer_tags.is_empty() {
        return true;
    }
    indexer_tags.iter().any(|t| target_tags.contains(t))
}

#[derive(Debug, Clone, Serialize)]
pub struct EvaluatedReleaseView {
    pub indexer_id: IndexerId,
    pub indexer_name: String,
    pub guid: String,
    pub title: String,
    #[serde(skip_serializing)]
    pub download_url: String,
    pub download_url_redacted: String,
    pub info_url: Option<String>,
    pub protocol: DownloadProtocol,
    pub size_bytes: Option<u64>,
    pub seeders: Option<i32>,
    pub leechers: Option<i32>,
    pub peers: Option<i32>,
    pub grabs: Option<i32>,
    pub info_hash: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub age_hours: Option<f64>,
    pub is_freeleech: bool,
    pub flags: Vec<String>,
    pub quality: String,
    pub quality_rank: Option<usize>,
    pub matched_formats: Vec<MatchedFormat>,
    pub custom_format_score: i32,
    pub accepted: bool,
    pub rejection_reasons: Vec<String>,
    pub is_blocklisted: bool,
    pub is_upgrade: bool,
    pub matched_episode_ids: Vec<EpisodeId>,
    pub is_season_pack: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TargetSearchResult {
    pub version_target_id: VersionTargetId,
    pub query_used: String,
    pub has_quality_profile: bool,
    pub indexers_queried: usize,
    pub indexer_errors: Vec<String>,
    pub releases: Vec<EvaluatedReleaseView>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RssSyncSummary {
    pub indexers_polled: usize,
    pub releases_fetched: usize,
    pub grabs_triggered: usize,
    pub delayed_grabs: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutoSearchOutcome {
    pub search: TargetSearchResult,
    pub grabbed: usize,
    pub delayed: usize,
    pub grab_errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SweepSummary {
    pub targets_checked: usize,
    pub searches_run: usize,
    pub grabs_triggered: usize,
    pub delayed_grabs: usize,
    pub errors: Vec<String>,
}

impl AcquisitionService {
    pub async fn search_target(
        &self,
        target_id: VersionTargetId,
        season: Option<i32>,
        episode: Option<i32>,
        interactive: bool,
    ) -> Result<TargetSearchResult, CoreError> {
        let now = Utc::now();
        let (
            target,
            item,
            ext_ids,
            tag_ids,
            existing_files,
            file_ep_map,
            item_episodes,
            target_ep_mon,
            blocklist_rows,
            eligible_indexers,
        ) = {
            let conn = self.db.read().conn();
            let target = version_targets::Entity::find_by_id(target_id.as_i64())
                .one(conn)
                .await?
                .ok_or_else(|| {
                    CoreError::NotFound(format!("Version target {} not found", target_id.as_i64()))
                })?;
            let item = media_items::Entity::find_by_id(target.media_item_id)
                .one(conn)
                .await?
                .ok_or_else(|| {
                    CoreError::NotFound(format!("Media item {} not found", target.media_item_id))
                })?;
            let ext_ids = media_external_ids::Entity::find()
                .filter(media_external_ids::Column::MediaItemId.eq(item.id))
                .all(conn)
                .await?;
            let tag_ids = version_target_tags::Entity::find()
                .filter(version_target_tags::Column::VersionTargetId.eq(target.id))
                .all(conn)
                .await?
                .into_iter()
                .map(|r| TagId::new(r.tag_id))
                .collect::<Vec<_>>();
            let existing_files = media_files::Entity::find()
                .filter(media_files::Column::VersionTargetId.eq(target.id))
                .all(conn)
                .await?;
            let mut file_ep_map: HashMap<i64, Vec<i64>> = HashMap::new();
            if !existing_files.is_empty() {
                let fids: Vec<i64> = existing_files.iter().map(|f| f.id).collect();
                for j in media_file_episodes::Entity::find()
                    .filter(media_file_episodes::Column::MediaFileId.is_in(fids))
                    .all(conn)
                    .await?
                {
                    file_ep_map
                        .entry(j.media_file_id)
                        .or_default()
                        .push(j.episode_id);
                }
            }
            let item_episodes = if item.media_type != "movie" {
                episodes::Entity::find()
                    .filter(episodes::Column::MediaItemId.eq(item.id))
                    .order_by_asc(episodes::Column::SeasonNumber)
                    .order_by_asc(episodes::Column::EpisodeNumber)
                    .all(conn)
                    .await?
            } else {
                Vec::new()
            };
            let target_ep_mon: HashMap<i64, bool> = version_target_episodes::Entity::find()
                .filter(version_target_episodes::Column::VersionTargetId.eq(target.id))
                .all(conn)
                .await?
                .into_iter()
                .map(|v| (v.episode_id, v.monitored))
                .collect();
            let blocklist_rows = download_blocklist::Entity::find()
                .filter(
                    Condition::any()
                        .add(download_blocklist::Column::MediaItemId.eq(item.id))
                        .add(download_blocklist::Column::MediaItemId.is_null()),
                )
                .all(conn)
                .await?;
            let mut idx_q = indexers::Entity::find()
                .filter(indexers::Column::Enabled.eq(true))
                .order_by_asc(indexers::Column::Priority)
                .order_by_asc(indexers::Column::Id);
            if interactive {
                idx_q = idx_q.filter(indexers::Column::EnableInteractiveSearch.eq(true));
            } else {
                idx_q = idx_q.filter(indexers::Column::EnableAutomaticSearch.eq(true));
            }
            let all_enabled = idx_q.all(conn).await?;
            let mut idx_tags_map: HashMap<i64, Vec<TagId>> = HashMap::new();
            if !all_enabled.is_empty() {
                let idx_ids: Vec<i64> = all_enabled.iter().map(|i| i.id).collect();
                for jt in indexer_tags::Entity::find()
                    .filter(indexer_tags::Column::IndexerId.is_in(idx_ids))
                    .all(conn)
                    .await?
                {
                    idx_tags_map
                        .entry(jt.indexer_id)
                        .or_default()
                        .push(TagId::new(jt.tag_id));
                }
            }
            let eligible_indexers: Vec<indexers::Model> = all_enabled
                .into_iter()
                .filter(|idx| {
                    idx.backoff_until
                        .is_none_or(|dt| dt.with_timezone(&Utc) <= now)
                })
                .filter(|idx| {
                    let itags = idx_tags_map
                        .get(&idx.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    indexer_matches_target_tags(itags, &tag_ids)
                })
                .collect();

            (
                target,
                item,
                ext_ids,
                tag_ids,
                existing_files,
                file_ep_map,
                item_episodes,
                target_ep_mon,
                blocklist_rows,
                eligible_indexers,
            )
        };

        let profile = match target.quality_profile_id {
            Some(profile_id) => Some(
                self.quality
                    .get_domain_profile(QualityProfileId::new(profile_id))
                    .await?,
            ),
            None if interactive => None,
            None => {
                return Err(CoreError::validation(
                    "Target has no quality_profile_id assigned",
                    Some("quality_profile_id"),
                ));
            }
        };
        let ruleset = self.quality.compiled_ruleset().await?;

        let mut query_params = SearchQueryParams {
            query: Some(item.title.clone()),
            media_type: item.media_type.parse::<MediaType>().ok(),
            year: item.year,
            season,
            episode,
            ..Default::default()
        };
        for ext in &ext_ids {
            match ext.provider.as_str() {
                "tmdb_movie" | "tmdb_tv" => {
                    if let Ok(v) = ext.external_id.parse::<i32>() {
                        query_params.tmdb_id = Some(v);
                    }
                }
                "tvdb" => {
                    if let Ok(v) = ext.external_id.parse::<i32>() {
                        query_params.tvdb_id = Some(v);
                    }
                }
                "imdb" => {
                    query_params.imdb_id = Some(ext.external_id.clone());
                }
                _ => {}
            }
        }

        let item_ext_ids = ItemExternalIds::from_rows(&ext_ids);
        let block_titles: HashSet<String> = blocklist_rows
            .iter()
            .map(|b| b.release_title.trim().to_ascii_lowercase())
            .collect();
        let block_hashes: HashSet<String> = blocklist_rows
            .iter()
            .filter_map(|b| b.download_id.as_deref())
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();

        let ep_by_id: HashMap<i64, &episodes::Model> =
            item_episodes.iter().map(|e| (e.id, e)).collect();

        let mut raw_hits: Vec<(&indexers::Model, RawRelease)> = Vec::new();
        let mut indexer_errors = Vec::new();

        for idx_row in &eligible_indexers {
            let client = match self.build_indexer_adapter(idx_row) {
                Ok(c) => c,
                Err(err) => {
                    let msg = redact_urls_in_text(&err.to_string());
                    self.record_indexer_outcome(
                        idx_row.id,
                        false,
                        0,
                        Some(msg.clone()),
                        None,
                        true,
                    )
                    .await;
                    indexer_errors.push(format!("{}: {}", idx_row.name, msg));
                    continue;
                }
            };
            let started = Instant::now();
            match client.search(&query_params).await {
                Ok(releases) => {
                    let latency = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
                    self.record_indexer_outcome(idx_row.id, true, latency, None, None, false)
                        .await;
                    for rel in releases {
                        raw_hits.push((idx_row, rel));
                    }
                }
                Err(err) => {
                    let latency = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
                    let (retry_after, is_local) = classify_indexer_error(&err);
                    let msg = redact_urls_in_text(&err.to_string());
                    self.record_indexer_outcome(
                        idx_row.id,
                        false,
                        latency,
                        Some(msg.clone()),
                        retry_after,
                        is_local,
                    )
                    .await;
                    indexer_errors.push(format!("{}: {}", idx_row.name, msg));
                }
            }
        }

        let prefer_freeleech_map: HashMap<i64, FreeleechMode> = eligible_indexers
            .iter()
            .map(|i| {
                (
                    i.id,
                    i.freeleech_mode
                        .parse::<FreeleechMode>()
                        .unwrap_or(FreeleechMode::None),
                )
            })
            .collect();

        let bad_groups = self.quality.active_bad_groups().await;
        let mut evaluated = Vec::with_capacity(raw_hits.len());
        for (idx_row, rel) in raw_hits {
            let is_blocklisted = block_titles.contains(&rel.title.trim().to_ascii_lowercase())
                || rel
                    .info_hash
                    .as_deref()
                    .is_some_and(|h| block_hashes.contains(&h.trim().to_ascii_lowercase()));

            let (eval, mut reasons) = if let Some(ref prof) = profile {
                let ctx = ScoreContext {
                    size_bytes: rel.size_bytes,
                    runtime_mins: item.runtime_mins,
                    indexer_flags: &rel.flags,
                    original_language: item.original_language.as_deref(),
                    community_bad_groups: &bad_groups,
                    seadex_match: None,
                };
                let mut e = score_release_with_context(&rel.title, prof, &ruleset, &ctx);
                let r = std::mem::take(&mut e.rejection_reasons);
                (e, r)
            } else {
                let parsed = parse_release_name(&rel.title);
                let quality = marquee_domain::quality::resolve_quality_name(&parsed);
                (
                    ReleaseEvaluation {
                        raw_title: rel.title.clone(),
                        parsed,
                        quality,
                        quality_rank: None,
                        quality_allowed: true,
                        matched_formats: Vec::new(),
                        custom_format_score: 0,
                        accepted: true,
                        rejection_reasons: Vec::new(),
                    },
                    Vec::new(),
                )
            };

            if is_blocklisted {
                reasons.push("Release is on the download blocklist".to_string());
            }
            if rel.protocol == DownloadProtocol::Torrent
                && idx_row.minimum_seeders > 0
                && rel.seeders.unwrap_or(0) < idx_row.minimum_seeders
            {
                reasons.push(format!(
                    "Insufficient seeders ({} < minimum {})",
                    rel.seeders.unwrap_or(0),
                    idx_row.minimum_seeders
                ));
            }
            let fl_mode = prefer_freeleech_map
                .get(&idx_row.id)
                .copied()
                .unwrap_or(FreeleechMode::None);
            if fl_mode == FreeleechMode::Only && !rel.is_freeleech {
                reasons.push("Indexer requires freeleech releases only".to_string());
            }

            let rp_rejections = evaluate_release_profiles(
                &rel.title,
                Some(IndexerId::new(idx_row.id)),
                &tag_ids,
                &ruleset,
            );
            reasons.extend(rp_rejections);

            if release_external_id_matches(&item_ext_ids, &rel) == Some(false) {
                reasons.push("Release external ID does not match media item".to_string());
            }

            let (matched_eps, is_season_pack) = if item.media_type == "movie" {
                if looks_like_tv_release(&eval.parsed, &rel.categories) {
                    reasons.push("TV/episodic release rejected for movie target".to_string());
                }
                (Vec::new(), false)
            } else {
                let (eps, sp) =
                    match_release_to_item_episodes(&item.media_type, &eval.parsed, &item_episodes);
                if eps.is_empty() {
                    reasons.push("Could not match release to any known episode".to_string());
                } else {
                    // Enforce requested season/episode scope when searching a specific season or episode
                    if let Some(req_s) = season {
                        let in_scope = eps.iter().any(|eid| {
                            ep_by_id.get(&eid.as_i64()).is_some_and(|e| {
                                e.season_number == req_s
                                    && episode.is_none_or(|req_e| e.episode_number == req_e)
                            })
                        });
                        if !in_scope {
                            reasons.push(match episode {
                                Some(req_e) => format!(
                                    "Release does not match requested S{req_s:02}E{req_e:02}"
                                ),
                                None => format!("Release does not match requested Season {req_s}"),
                            });
                        }
                    }
                    if !interactive
                        && !eps
                            .iter()
                            .any(|eid| target_ep_mon.get(&eid.as_i64()).copied().unwrap_or(true))
                    {
                        reasons.push("Matched episode(s) are unmonitored".to_string());
                    }
                }
                (eps, sp)
            };

            let (upgrade_ok, is_upgrade_candidate, upgrade_reason) =
                if let Some(ref prof) = profile {
                    if item.media_type != "movie" && matched_eps.is_empty() {
                        (true, false, None)
                    } else {
                        evaluate_upgrade_over_target(
                            &eval,
                            &UpgradeTargetContext {
                                matched_ep_ids: &matched_eps,
                                existing_files: &existing_files,
                                file_ep_map: &file_ep_map,
                                target_ep_mon: &target_ep_mon,
                                runtime_mins: item.runtime_mins,
                                original_language: item.original_language.as_deref(),
                                profile: prof,
                                ruleset: &ruleset,
                            },
                        )
                    }
                } else {
                    (true, false, None)
                };
            if !upgrade_ok && let Some(reason) = upgrade_reason {
                reasons.push(reason);
            }

            let accepted = reasons.is_empty();
            let download_url_redacted = redact_url_secrets(&rel.download_url);
            if download_url_redacted != rel.download_url {
                self.remember_grab_url(idx_row.id, &download_url_redacted, &rel.download_url)
                    .await;
            }
            evaluated.push(EvaluatedReleaseView {
                indexer_id: IndexerId::new(idx_row.id),
                indexer_name: idx_row.name.clone(),
                guid: rel.guid,
                title: rel.title,
                download_url: rel.download_url,
                download_url_redacted,
                info_url: rel.info_url,
                protocol: rel.protocol,
                size_bytes: rel.size_bytes,
                seeders: rel.seeders,
                leechers: rel.leechers,
                peers: rel.peers,
                grabs: rel.grabs,
                info_hash: rel.info_hash,
                published_at: rel.published_at,
                age_hours: rel.age_hours,
                is_freeleech: rel.is_freeleech,
                flags: rel.flags,
                quality: eval.quality,
                quality_rank: eval.quality_rank,
                matched_formats: eval.matched_formats,
                custom_format_score: eval.custom_format_score,
                accepted,
                rejection_reasons: reasons,
                is_blocklisted,
                is_upgrade: is_upgrade_candidate,
                matched_episode_ids: matched_eps,
                is_season_pack,
            });
        }

        evaluated.sort_by(|a, b| {
            let pack_cmp = if season.is_some() && episode.is_none() {
                b.is_season_pack.cmp(&a.is_season_pack)
            } else {
                std::cmp::Ordering::Equal
            };
            b.accepted
                .cmp(&a.accepted)
                .then(pack_cmp)
                .then_with(|| {
                    a.quality_rank
                        .unwrap_or(usize::MAX)
                        .cmp(&b.quality_rank.unwrap_or(usize::MAX))
                })
                .then_with(|| b.custom_format_score.cmp(&a.custom_format_score))
                .then_with(|| {
                    let a_fl = prefer_freeleech_map
                        .get(&a.indexer_id.as_i64())
                        .copied()
                        .unwrap_or(FreeleechMode::None)
                        == FreeleechMode::Prefer
                        && a.is_freeleech;
                    let b_fl = prefer_freeleech_map
                        .get(&b.indexer_id.as_i64())
                        .copied()
                        .unwrap_or(FreeleechMode::None)
                        == FreeleechMode::Prefer
                        && b.is_freeleech;
                    b_fl.cmp(&a_fl)
                })
                .then_with(|| b.seeders.unwrap_or(0).cmp(&a.seeders.unwrap_or(0)))
        });

        Ok(TargetSearchResult {
            version_target_id: target_id,
            query_used: item.title,
            has_quality_profile: profile.is_some(),
            indexers_queried: eligible_indexers.len(),
            indexer_errors,
            releases: evaluated,
        })
    }

    pub async fn rss_sync(&self, cancel: CancellationToken) -> Result<RssSyncSummary, CoreError> {
        let now = Utc::now();
        let (
            rss_indexers,
            tags_by_indexer,
            targets,
            items_by_id,
            alias_map,
            ext_ids_by_item,
            ext_lookup,
            tags_by_target,
            block_titles,
            block_hashes,
        ) = {
            let conn = self.db.read().conn();
            let all_idx = indexers::Entity::find()
                .filter(indexers::Column::Enabled.eq(true))
                .filter(indexers::Column::EnableRss.eq(true))
                .order_by_asc(indexers::Column::Priority)
                .all(conn)
                .await?;
            let rss_indexers: Vec<indexers::Model> = all_idx
                .into_iter()
                .filter(|idx| {
                    idx.backoff_until
                        .is_none_or(|dt| dt.with_timezone(&Utc) <= now)
                })
                .collect();
            if rss_indexers.is_empty() {
                return Ok(RssSyncSummary::default());
            }

            let targets = version_targets::Entity::find()
                .filter(version_targets::Column::Monitored.eq(true))
                .filter(
                    Condition::any()
                        .add(version_targets::Column::MissingMonitoredCount.gt(0))
                        .add(version_targets::Column::CutoffMet.eq(false)),
                )
                .all(conn)
                .await?;
            if targets.is_empty() {
                return Ok(RssSyncSummary::default());
            }

            let item_ids: Vec<i64> = targets
                .iter()
                .map(|t| t.media_item_id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let target_ids: Vec<i64> = targets.iter().map(|t| t.id).collect();

            let items = media_items::Entity::find()
                .filter(media_items::Column::Id.is_in(item_ids.clone()))
                .all(conn)
                .await?;
            let items_by_id: HashMap<i64, media_items::Model> =
                items.into_iter().map(|i| (i.id, i)).collect();

            let mut alias_map: HashMap<String, Vec<i64>> = HashMap::new();
            for item in items_by_id.values() {
                let norm = normalize_match_title(&item.title);
                if !norm.is_empty() {
                    alias_map.entry(norm).or_default().push(item.id);
                }
            }
            for alias in media_aliases::Entity::find()
                .filter(media_aliases::Column::MediaItemId.is_in(item_ids.clone()))
                .all(conn)
                .await?
            {
                let norm = normalize_match_title(&alias.alias);
                if !norm.is_empty() {
                    alias_map.entry(norm).or_default().push(alias.media_item_id);
                }
            }

            let ext_rows = media_external_ids::Entity::find()
                .filter(media_external_ids::Column::MediaItemId.is_in(item_ids.clone()))
                .all(conn)
                .await?;
            let mut ext_by_item_rows: HashMap<i64, Vec<media_external_ids::Model>> = HashMap::new();
            for row in ext_rows {
                ext_by_item_rows
                    .entry(row.media_item_id)
                    .or_default()
                    .push(row);
            }
            let mut ext_ids_by_item: HashMap<i64, ItemExternalIds> = HashMap::new();
            let mut ext_lookup: ExternalIdLookup = ExternalIdLookup::default();
            for (iid, rows) in ext_by_item_rows {
                let parsed_ext = ItemExternalIds::from_rows(&rows);
                for v in &parsed_ext.tmdb_ids {
                    ext_lookup.tmdb.entry(*v).or_default().push(iid);
                }
                for v in &parsed_ext.tvdb_ids {
                    ext_lookup.tvdb.entry(*v).or_default().push(iid);
                }
                for v in &parsed_ext.imdb_ids {
                    ext_lookup.imdb.entry(v.clone()).or_default().push(iid);
                }
                ext_ids_by_item.insert(iid, parsed_ext);
            }

            let mut tags_by_indexer: HashMap<i64, Vec<TagId>> = HashMap::new();
            let rss_idx_ids: Vec<i64> = rss_indexers.iter().map(|i| i.id).collect();
            for jt in indexer_tags::Entity::find()
                .filter(indexer_tags::Column::IndexerId.is_in(rss_idx_ids))
                .all(conn)
                .await?
            {
                tags_by_indexer
                    .entry(jt.indexer_id)
                    .or_default()
                    .push(TagId::new(jt.tag_id));
            }

            let mut tags_by_target: HashMap<i64, Vec<TagId>> = HashMap::new();
            for jt in version_target_tags::Entity::find()
                .filter(version_target_tags::Column::VersionTargetId.is_in(target_ids))
                .all(conn)
                .await?
            {
                tags_by_target
                    .entry(jt.version_target_id)
                    .or_default()
                    .push(TagId::new(jt.tag_id));
            }

            let blocklist_rows = download_blocklist::Entity::find()
                .filter(
                    Condition::any()
                        .add(download_blocklist::Column::MediaItemId.is_in(item_ids))
                        .add(download_blocklist::Column::MediaItemId.is_null()),
                )
                .all(conn)
                .await?;
            let mut block_titles: HashMap<Option<i64>, HashSet<String>> = HashMap::new();
            let mut block_hashes: HashMap<Option<i64>, HashSet<String>> = HashMap::new();
            for b in blocklist_rows {
                block_titles
                    .entry(b.media_item_id)
                    .or_default()
                    .insert(b.release_title.trim().to_ascii_lowercase());
                if let Some(h) = b.download_id.as_deref() {
                    let h_norm = h.trim().to_ascii_lowercase();
                    if !h_norm.is_empty() {
                        block_hashes
                            .entry(b.media_item_id)
                            .or_default()
                            .insert(h_norm);
                    }
                }
            }

            (
                rss_indexers,
                tags_by_indexer,
                targets,
                items_by_id,
                alias_map,
                ext_ids_by_item,
                ext_lookup,
                tags_by_target,
                block_titles,
                block_hashes,
            )
        };

        let mut targets_by_item: HashMap<i64, Vec<&version_targets::Model>> = HashMap::new();
        for t in &targets {
            targets_by_item.entry(t.media_item_id).or_default().push(t);
        }

        let mut episodes_by_item: HashMap<i64, Vec<episodes::Model>> = HashMap::new();
        let mut existing_by_target: HashMap<i64, Vec<media_files::Model>> = HashMap::new();
        let mut file_ep_by_target: HashMap<i64, HashMap<i64, Vec<i64>>> = HashMap::new();
        let mut ep_mon_by_target: HashMap<i64, HashMap<i64, bool>> = HashMap::new();

        let ruleset = self.quality.compiled_ruleset().await?;
        let mut profiles_cache: HashMap<i64, QualityProfile> = HashMap::new();
        for prof in self.quality.list_profiles().await? {
            if let Ok(domain_p) = self.quality.get_domain_profile(prof.id).await {
                profiles_cache.insert(prof.id.as_i64(), domain_p);
            }
        }

        let mut summary = RssSyncSummary::default();

        for idx_row in rss_indexers {
            if cancel.is_cancelled() {
                return Err(CoreError::BadRequest("RSS sync cancelled".into()));
            }
            let client = match self.build_indexer_adapter(&idx_row) {
                Ok(c) => c,
                Err(err) => {
                    let msg = redact_urls_in_text(&err.to_string());
                    self.record_indexer_outcome(
                        idx_row.id,
                        false,
                        0,
                        Some(msg.clone()),
                        None,
                        true,
                    )
                    .await;
                    summary.errors.push(format!("{}: {}", idx_row.name, msg));
                    continue;
                }
            };
            let cats: Vec<i32> = serde_json::from_str(&idx_row.categories_json).unwrap_or_default();
            let started = Instant::now();
            let fetched = match client.rss(&cats).await {
                Ok(items) => {
                    let latency = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
                    self.record_indexer_outcome(idx_row.id, true, latency, None, None, false)
                        .await;
                    summary.indexers_polled += 1;
                    items
                }
                Err(err) => {
                    let latency = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
                    let (retry_after, is_local) = classify_indexer_error(&err);
                    let msg = redact_urls_in_text(&err.to_string());
                    self.record_indexer_outcome(
                        idx_row.id,
                        false,
                        latency,
                        Some(msg.clone()),
                        retry_after,
                        is_local,
                    )
                    .await;
                    summary.errors.push(format!("{}: {}", idx_row.name, msg));
                    continue;
                }
            };

            let mut new_releases = Vec::new();
            for rel in fetched {
                if idx_row.last_rss_guid.as_deref() == Some(rel.guid.as_str()) {
                    break;
                }
                if idx_row.last_rss_guid.is_some()
                    && let Some(last_pub) = idx_row.last_rss_pub_date
                    && let Some(rel_pub) = rel.published_at
                    && rel_pub.fixed_offset() < last_pub
                {
                    continue;
                }
                new_releases.push(rel);
            }
            summary.releases_fetched += new_releases.len();

            let top_watermark = new_releases
                .iter()
                .filter(|r| r.published_at.is_some())
                .max_by_key(|r| r.published_at)
                .or_else(|| new_releases.first())
                .map(|r| (r.guid.clone(), r.published_at.map(|dt| dt.fixed_offset())));

            let fl_mode = idx_row
                .freeleech_mode
                .parse::<FreeleechMode>()
                .unwrap_or(FreeleechMode::None);

            for rel in new_releases {
                if cancel.is_cancelled() {
                    return Err(CoreError::BadRequest("RSS sync cancelled".into()));
                }
                if rel.protocol == DownloadProtocol::Torrent
                    && idx_row.minimum_seeders > 0
                    && rel.seeders.unwrap_or(0) < idx_row.minimum_seeders
                {
                    continue;
                }
                if fl_mode == FreeleechMode::Only && !rel.is_freeleech {
                    continue;
                }
                let parsed = parse_release_name(&rel.title);
                let norm_title = normalize_match_title(&parsed.title);
                let mut candidate_item_ids: BTreeSet<i64> = alias_map
                    .get(&norm_title)
                    .into_iter()
                    .flatten()
                    .copied()
                    .collect();
                let ext_matched_ids = ext_lookup.find_matches(&rel);
                candidate_item_ids.extend(ext_matched_ids.iter().copied());
                if candidate_item_ids.is_empty() {
                    continue;
                }

                for item_id in candidate_item_ids {
                    let Some(item_targets) = targets_by_item.get(&item_id) else {
                        continue;
                    };
                    let Some(item) = items_by_id.get(&item_id) else {
                        continue;
                    };
                    if item.media_type == "movie" && looks_like_tv_release(&parsed, &rel.categories)
                    {
                        continue;
                    }
                    if let Some(ext) = ext_ids_by_item.get(&item_id)
                        && release_external_id_matches(ext, &rel) == Some(false)
                    {
                        continue;
                    }
                    let ext_confirmed = ext_matched_ids.contains(&item_id);
                    if !ext_confirmed
                        && let (Some(ry), Some(iy)) = (parsed.year, item.year)
                        && (ry - iy).abs() > 1
                    {
                        continue;
                    }

                    let title_lower = rel.title.trim().to_ascii_lowercase();
                    let hash_lower = rel.info_hash.as_deref().map(|h| h.trim().to_ascii_lowercase());
                    let is_blocklisted = [None, Some(item.id)].into_iter().any(|scope| {
                        block_titles
                            .get(&scope)
                            .is_some_and(|set| set.contains(&title_lower))
                            || hash_lower.as_deref().is_some_and(|h| {
                                block_hashes.get(&scope).is_some_and(|set| set.contains(h))
                            })
                    });
                    if is_blocklisted {
                        continue;
                    }

                    for target in item_targets {
                        let Some(pid) = target.quality_profile_id else {
                            continue;
                        };
                        let Some(profile) = profiles_cache.get(&pid) else {
                            continue;
                        };

                        let tag_ids = tags_by_target
                            .get(&target.id)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let idx_tags = tags_by_indexer
                            .get(&idx_row.id)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        if !indexer_matches_target_tags(idx_tags, tag_ids) {
                            continue;
                        }
                        if !evaluate_release_profiles(
                            &rel.title,
                            Some(IndexerId::new(idx_row.id)),
                            tag_ids,
                            &ruleset,
                        )
                        .is_empty()
                        {
                            continue;
                        }

                        let bad_groups = self.quality.active_bad_groups().await;
                        let ctx = ScoreContext {
                            size_bytes: rel.size_bytes,
                            runtime_mins: item.runtime_mins,
                            indexer_flags: &rel.flags,
                            original_language: item.original_language.as_deref(),
                            community_bad_groups: &bad_groups,
                            seadex_match: None,
                        };
                        let eval = score_release_with_context(&rel.title, profile, &ruleset, &ctx);
                        if !eval.accepted {
                            continue;
                        }

                        if item.media_type != "movie" && !episodes_by_item.contains_key(&item.id) {
                            let eps = episodes::Entity::find()
                                .filter(episodes::Column::MediaItemId.eq(item.id))
                                .order_by_asc(episodes::Column::SeasonNumber)
                                .order_by_asc(episodes::Column::EpisodeNumber)
                                .all(self.db.read().conn())
                                .await?;
                            episodes_by_item.insert(item.id, eps);
                        }
                        if let std::collections::hash_map::Entry::Vacant(e) =
                            existing_by_target.entry(target.id)
                        {
                            let conn = self.db.read().conn();
                            let files = media_files::Entity::find()
                                .filter(media_files::Column::VersionTargetId.eq(target.id))
                                .all(conn)
                                .await?;
                            let mut f_ep_map: HashMap<i64, Vec<i64>> = HashMap::new();
                            if !files.is_empty() {
                                let fids: Vec<i64> = files.iter().map(|f| f.id).collect();
                                for j in media_file_episodes::Entity::find()
                                    .filter(media_file_episodes::Column::MediaFileId.is_in(fids))
                                    .all(conn)
                                    .await?
                                {
                                    f_ep_map
                                        .entry(j.media_file_id)
                                        .or_default()
                                        .push(j.episode_id);
                                }
                            }
                            let ep_mon: HashMap<i64, bool> = version_target_episodes::Entity::find()
                                .filter(version_target_episodes::Column::VersionTargetId.eq(target.id))
                                .all(conn)
                                .await?
                                .into_iter()
                                .map(|v| (v.episode_id, v.monitored))
                                .collect();
                            e.insert(files);
                            file_ep_by_target.insert(target.id, f_ep_map);
                            ep_mon_by_target.insert(target.id, ep_mon);
                        }

                        let target_ep_mon = ep_mon_by_target.get(&target.id);
                        let (ep_ids, is_season_pack) = if item.media_type == "movie" {
                            (Vec::new(), false)
                        } else {
                            let item_eps = episodes_by_item
                                .get(&item.id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let (eps, sp) =
                                match_release_to_item_episodes(&item.media_type, &parsed, item_eps);
                            if eps.is_empty() {
                                continue;
                            }
                            if !eps.iter().any(|eid| {
                                target_ep_mon
                                    .and_then(|m| m.get(&eid.as_i64()).copied())
                                    .unwrap_or(true)
                            }) {
                                continue;
                            }
                            (eps, sp)
                        };

                        let target_files = existing_by_target
                            .get(&target.id)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let empty_fmap = HashMap::new();
                        let empty_mon = HashMap::new();
                        let f_ep_map = file_ep_by_target.get(&target.id).unwrap_or(&empty_fmap);
                        let ep_mon = target_ep_mon.unwrap_or(&empty_mon);
                        let (upgrade_ok, _, _) = evaluate_upgrade_over_target(
                            &eval,
                            &UpgradeTargetContext {
                                matched_ep_ids: &ep_ids,
                                existing_files: target_files,
                                file_ep_map: f_ep_map,
                                target_ep_mon: ep_mon,
                                runtime_mins: item.runtime_mins,
                                original_language: item.original_language.as_deref(),
                                profile,
                                ruleset: &ruleset,
                            },
                        );
                        if !upgrade_ok {
                            continue;
                        }

                        let grab_req = GrabReleaseRequest {
                            version_target_id: VersionTargetId::new(target.id),
                            episode_ids: ep_ids,
                            release_title: rel.title.clone(),
                            download_url: rel.download_url.clone(),
                            protocol: rel.protocol,
                            indexer_id: Some(IndexerId::new(idx_row.id)),
                            indexer_name: Some(idx_row.name.clone()),
                            download_client_id: None,
                            quality: Some(eval.quality),
                            custom_format_score: Some(eval.custom_format_score),
                            size_bytes: rel.size_bytes.and_then(|s| i64::try_from(s).ok()),
                            published_at: rel.published_at,
                            info_hash: rel.info_hash.clone(),
                            is_season_pack,
                            bypass_delay: false,
                        };

                        match self.hold_or_grab_release(grab_req).await {
                            Ok(GrabOutcome::Grabbed(_)) => summary.grabs_triggered += 1,
                            Ok(GrabOutcome::Delayed(_)) => summary.delayed_grabs += 1,
                            Err(CoreError::Conflict(_)) => {}
                            Err(e) => summary.errors.push(redact_urls_in_text(&e.to_string())),
                        }
                    }
                }
            }

            if let Some((top_guid, top_pub)) = top_watermark {
                let idx_id = idx_row.id;
                let _ = self
                    .db
                    .write_tx(|tx| {
                        let top_guid = top_guid.clone();
                        Box::pin(async move {
                            if let Some(row) = indexers::Entity::find_by_id(idx_id).one(tx).await? {
                                let mut active: indexers::ActiveModel = row.into();
                                active.last_rss_guid = Set(Some(top_guid));
                                active.last_rss_pub_date = Set(top_pub);
                                active.update(tx).await?;
                            }
                            Ok::<_, CoreError>(())
                        })
                    })
                    .await;
            }
        }

        Ok(summary)
    }

    /// Runs an automatic search for a target (optionally scoped to a season or episode)
    /// and grabs the best accepted release(s):
    /// - Movies: grabs the top accepted release.
    /// - Full Season / Series: prefers season packs first, then falls back to individual
    ///   episodes for any remaining uncovered episodes without double-grabbing.
    pub async fn auto_search_and_grab(
        &self,
        target_id: VersionTargetId,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Result<TargetSearchResult, CoreError> {
        Ok(self
            .auto_search_and_grab_detailed(target_id, season, episode)
            .await?
            .search)
    }

    pub async fn auto_search_and_grab_detailed(
        &self,
        target_id: VersionTargetId,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Result<AutoSearchOutcome, CoreError> {
        let search_res = self.search_target(target_id, season, episode, false).await?;
        let mut covered_episodes: HashSet<EpisodeId> = HashSet::new();
        let mut grabbed = 0usize;
        let mut delayed = 0usize;
        let mut grab_errors = Vec::new();

        for best in search_res.releases.iter().filter(|r| r.accepted) {
            // Skip single/multi-episode releases whose episodes were already covered by a season pack or earlier grab
            if !best.matched_episode_ids.is_empty()
                && best
                    .matched_episode_ids
                    .iter()
                    .all(|eid| covered_episodes.contains(eid))
            {
                continue;
            }

            let grab_req = GrabReleaseRequest {
                version_target_id: target_id,
                episode_ids: best.matched_episode_ids.clone(),
                release_title: best.title.clone(),
                download_url: best.download_url.clone(),
                protocol: best.protocol,
                indexer_id: Some(best.indexer_id),
                indexer_name: Some(best.indexer_name.clone()),
                download_client_id: None,
                quality: Some(best.quality.clone()),
                custom_format_score: Some(best.custom_format_score),
                size_bytes: best.size_bytes.and_then(|v| i64::try_from(v).ok()),
                info_hash: best.info_hash.clone(),
                published_at: best.published_at,
                is_season_pack: best.is_season_pack,
                bypass_delay: false,
            };

            match self.hold_or_grab_release(grab_req).await {
                Ok(GrabOutcome::Grabbed(_)) => {
                    grabbed += 1;
                    if best.matched_episode_ids.is_empty() {
                        break;
                    }
                    covered_episodes.extend(best.matched_episode_ids.iter().copied());
                }
                Ok(GrabOutcome::Delayed(_)) => {
                    delayed += 1;
                    if best.matched_episode_ids.is_empty() {
                        break;
                    }
                    covered_episodes.extend(best.matched_episode_ids.iter().copied());
                }
                Err(err) => {
                    tracing::warn!(
                        version_target_id = %target_id,
                        release = %best.title,
                        error = %err,
                        "auto_search_and_grab failed to grab release"
                    );
                    grab_errors.push(format!("{}: {err}", best.title));
                }
            }
        }

        Ok(AutoSearchOutcome {
            search: search_res,
            grabbed,
            delayed,
            grab_errors,
        })
    }

    pub async fn missing_upgrade_sweep(
        &self,
        max_targets: usize,
        cancel: CancellationToken,
    ) -> Result<SweepSummary, CoreError> {
        let limit = u64::try_from(max_targets.max(1)).unwrap_or(50);
        let candidates = version_targets::Entity::find()
            .filter(version_targets::Column::Monitored.eq(true))
            .filter(
                Condition::any()
                    .add(version_targets::Column::MissingMonitoredCount.gt(0))
                    .add(version_targets::Column::CutoffMet.eq(false)),
            )
            .order_by_with_nulls(
                version_targets::Column::LastSearchedAt,
                Order::Asc,
                NullOrdering::First,
            )
            .order_by_asc(version_targets::Column::UpdatedAt)
            .limit(limit)
            .all(self.db.read().conn())
            .await?;

        let mut summary = SweepSummary {
            targets_checked: candidates.len(),
            ..Default::default()
        };

        for target in candidates {
            if cancel.is_cancelled() {
                return Err(CoreError::BadRequest("Sweep cancelled".into()));
            }
            summary.searches_run += 1;
            let tid = VersionTargetId::new(target.id);
            let search_res = match self.search_target(tid, None, None, false).await {
                Ok(r) => r,
                Err(e) => {
                    summary.errors.push(format!(
                        "Target {}: {}",
                        target.id,
                        redact_urls_in_text(&e.to_string())
                    ));
                    continue;
                }
            };
            let searched_at = Utc::now().fixed_offset();
            let tid_raw = target.id;
            let _ = self
                .db
                .write_tx(|tx| {
                    Box::pin(async move {
                        version_targets::Entity::update_many()
                            .col_expr(
                                version_targets::Column::LastSearchedAt,
                                sea_orm::sea_query::Expr::value(Some(searched_at)),
                            )
                            .filter(version_targets::Column::Id.eq(tid_raw))
                            .exec(tx)
                            .await?;
                        Ok::<_, CoreError>(())
                    })
                })
                .await;
            summary.errors.extend(search_res.indexer_errors);

            for best in search_res.releases.into_iter().filter(|r| r.accepted) {
                let grab_req = GrabReleaseRequest {
                    version_target_id: tid,
                    episode_ids: best.matched_episode_ids,
                    release_title: best.title,
                    download_url: best.download_url,
                    protocol: best.protocol,
                    indexer_id: Some(best.indexer_id),
                    indexer_name: Some(best.indexer_name),
                    download_client_id: None,
                    quality: Some(best.quality),
                    custom_format_score: Some(best.custom_format_score),
                    size_bytes: best.size_bytes.and_then(|s| i64::try_from(s).ok()),
                    published_at: best.published_at,
                    info_hash: best.info_hash,
                    is_season_pack: best.is_season_pack,
                    bypass_delay: false,
                };
                match self.hold_or_grab_release(grab_req).await {
                    Ok(GrabOutcome::Grabbed(_)) => {
                        summary.grabs_triggered += 1;
                        break;
                    }
                    Ok(GrabOutcome::Delayed(_)) => {
                        summary.delayed_grabs += 1;
                        break;
                    }
                    Err(CoreError::Conflict(_)) => continue,
                    Err(e) => {
                        summary.errors.push(format!(
                            "Target {}: {}",
                            target.id,
                            redact_urls_in_text(&e.to_string())
                        ));
                    }
                }
            }
        }

        Ok(summary)
    }
}

pub(crate) fn match_release_to_item_episodes(
    media_type: &str,
    parsed: &ParsedRelease,
    item_episodes: &[episodes::Model],
) -> (Vec<EpisodeId>, bool) {
    if item_episodes.is_empty() {
        return (Vec::new(), false);
    }

    let mut matched = BTreeSet::new();
    let mut is_season_pack = false;

    if let Some(s) = parsed.season {
        let ep_nums: Vec<i32> = if !parsed.episodes.is_empty() {
            parsed.episodes.clone()
        } else if let Some(ep) = parsed.episode {
            vec![ep]
        } else {
            Vec::new()
        };

        if !ep_nums.is_empty() {
            for ep_num in ep_nums {
                for ep in item_episodes {
                    if (ep.season_number == s && ep.episode_number == ep_num)
                        || (ep.scene_season_number == Some(s)
                            && ep.scene_episode_number == Some(ep_num))
                    {
                        matched.insert(ep.id);
                    }
                }
            }
        } else if parsed.is_batch {
            // Season pack matching all episodes in season `s`
            for ep in item_episodes {
                if ep.season_number == s || ep.scene_season_number == Some(s) {
                    matched.insert(ep.id);
                }
            }
            if !matched.is_empty() {
                is_season_pack = true;
            }
        }
    }

    if matched.is_empty()
        && let Some(ref air_date) = parsed.air_date
    {
        for ep in item_episodes {
            if ep.air_date.as_deref() == Some(air_date.as_str()) {
                matched.insert(ep.id);
            }
        }
    }

    if matched.is_empty()
        && (media_type == "anime" || parsed.season.is_none())
        && let Some(abs_start) = parsed.absolute_episode
    {
        let abs_end = parsed
            .absolute_episode_end
            .filter(|&end| end >= abs_start && end - abs_start <= 50)
            .unwrap_or(abs_start);
        if abs_end > abs_start || parsed.is_batch {
            is_season_pack = true;
        }
        for abs_num in abs_start..=abs_end {
            for ep in item_episodes {
                if ep.absolute_number == Some(abs_num) || ep.scene_absolute_number == Some(abs_num)
                {
                    matched.insert(ep.id);
                }
            }
        }
    }

    (matched.into_iter().map(EpisodeId::new).collect(), is_season_pack)
}

fn score_media_file(
    f: &media_files::Model,
    runtime_mins: Option<i32>,
    original_language: Option<&str>,
    profile: &QualityProfile,
    ruleset: &marquee_domain::quality::CompiledRuleset,
) -> ReleaseEvaluation {
    let name = f
        .original_filename
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&f.relative_path);
    let ctx = ScoreContext {
        size_bytes: u64::try_from(f.size_bytes).ok().filter(|&s| s > 0),
        runtime_mins,
        indexer_flags: &[],
        original_language,
        community_bad_groups: &[],
        seadex_match: None,
    };
    score_release_with_context(name, profile, ruleset, &ctx)
}

fn pick_best_eval<'a>(evals: impl Iterator<Item = &'a ReleaseEvaluation>) -> Option<&'a ReleaseEvaluation> {
    let mut best: Option<&ReleaseEvaluation> = None;
    for eval in evals {
        let better = match best {
            None => true,
            Some(prev) => {
                let r_new = eval.quality_rank.unwrap_or(usize::MAX);
                let r_old = prev.quality_rank.unwrap_or(usize::MAX);
                r_new < r_old || (r_new == r_old && eval.custom_format_score > prev.custom_format_score)
            }
        };
        if better {
            best = Some(eval);
        }
    }
    best
}

pub(crate) struct UpgradeTargetContext<'a> {
    pub matched_ep_ids: &'a [EpisodeId],
    pub existing_files: &'a [media_files::Model],
    pub file_ep_map: &'a HashMap<i64, Vec<i64>>,
    pub target_ep_mon: &'a HashMap<i64, bool>,
    pub runtime_mins: Option<i32>,
    pub original_language: Option<&'a str>,
    pub profile: &'a QualityProfile,
    pub ruleset: &'a marquee_domain::quality::CompiledRuleset,
}

pub(crate) fn evaluate_upgrade_over_target(
    cand_eval: &ReleaseEvaluation,
    target_ctx: &UpgradeTargetContext<'_>,
) -> (bool, bool, Option<String>) {
    let matched_ep_ids = target_ctx.matched_ep_ids;
    let existing_files = target_ctx.existing_files;
    let file_ep_map = target_ctx.file_ep_map;
    let target_ep_mon = target_ctx.target_ep_mon;
    let runtime_mins = target_ctx.runtime_mins;
    let original_language = target_ctx.original_language;
    let profile = target_ctx.profile;
    let ruleset = target_ctx.ruleset;
    if matched_ep_ids.is_empty() {
        if existing_files.is_empty() {
            return (true, false, None);
        }
        let evals: Vec<ReleaseEvaluation> = existing_files
            .iter()
            .map(|f| score_media_file(f, runtime_mins, original_language, profile, ruleset))
            .collect();
        if let Some(best_cur) = pick_best_eval(evals.iter()) {
            let decision = is_upgrade(best_cur, cand_eval, profile);
            if decision.should_upgrade {
                return (true, true, None);
            }
            return (false, false, Some(decision.reason));
        }
        return (true, false, None);
    }

    let monitored_matched: Vec<i64> = matched_ep_ids
        .iter()
        .map(|e| e.as_i64())
        .filter(|eid| target_ep_mon.get(eid).copied().unwrap_or(true))
        .collect();
    let check_eps: Vec<i64> = if monitored_matched.is_empty() {
        matched_ep_ids.iter().map(|e| e.as_i64()).collect()
    } else {
        monitored_matched
    };

    let matched_set: HashSet<i64> = check_eps.iter().copied().collect();
    let mut file_evals: HashMap<i64, ReleaseEvaluation> = HashMap::new();
    let mut ep_files: HashMap<i64, Vec<i64>> = HashMap::new();
    for f in existing_files {
        if let Some(f_eps) = file_ep_map.get(&f.id) {
            let overlaps = f_eps.iter().any(|eid| matched_set.contains(eid));
            if overlaps {
                file_evals.insert(
                    f.id,
                    score_media_file(f, runtime_mins, original_language, profile, ruleset),
                );
                for &eid in f_eps {
                    if matched_set.contains(&eid) {
                        ep_files.entry(eid).or_default().push(f.id);
                    }
                }
            }
        }
    }

    let cand_rank = cand_eval.quality_rank.unwrap_or(usize::MAX);
    let mut any_missing = false;
    let mut any_upgraded = false;
    let mut last_reason: Option<String> = None;

    for eid in check_eps {
        let Some(fids) = ep_files.get(&eid) else {
            any_missing = true;
            continue;
        };
        let Some(best_cur) = pick_best_eval(fids.iter().filter_map(|fid| file_evals.get(fid))) else {
            any_missing = true;
            continue;
        };
        let decision = is_upgrade(best_cur, cand_eval, profile);
        if decision.should_upgrade {
            any_upgraded = true;
            continue;
        }
        let cur_rank = best_cur.quality_rank.unwrap_or(usize::MAX);
        let is_downgrade = cand_rank > cur_rank
            || (cand_rank == cur_rank
                && cand_eval.custom_format_score < best_cur.custom_format_score);
        if is_downgrade {
            return (
                false,
                false,
                Some(format!("Would downgrade existing episode: {}", decision.reason)),
            );
        }
        last_reason = Some(decision.reason);
    }

    if any_missing || any_upgraded {
        (true, any_upgraded, None)
    } else {
        (
            false,
            false,
            last_reason.or_else(|| Some("Existing episode files already meet target".to_string())),
        )
    }
}

pub(crate) fn is_candidate_upgrade_over_target(
    cand_eval: &ReleaseEvaluation,
    target_ctx: &UpgradeTargetContext<'_>,
) -> bool {
    evaluate_upgrade_over_target(cand_eval, target_ctx).0
}

fn looks_like_tv_release(parsed: &ParsedRelease, categories: &[i32]) -> bool {
    if parsed.season.is_some()
        || parsed.episode.is_some()
        || !parsed.episodes.is_empty()
        || parsed.air_date.is_some()
        || parsed.is_batch
    {
        return true;
    }
    if !categories.is_empty() {
        let has_tv = categories.iter().any(|c| (5000..6000).contains(c));
        let has_movie = categories.iter().any(|c| (2000..3000).contains(c));
        if has_tv && !has_movie {
            return true;
        }
    }
    false
}

#[derive(Debug, Default)]
struct ItemExternalIds {
    tmdb_ids: Vec<i32>,
    tvdb_ids: Vec<i32>,
    imdb_ids: Vec<String>,
}

impl ItemExternalIds {
    fn from_rows(rows: &[media_external_ids::Model]) -> Self {
        let mut out = Self::default();
        for ext in rows {
            match ext.provider.as_str() {
                "tmdb_movie" | "tmdb_tv" => {
                    if let Ok(v) = ext.external_id.trim().parse::<i32>() {
                        out.tmdb_ids.push(v);
                    }
                }
                "tvdb" => {
                    if let Ok(v) = ext.external_id.trim().parse::<i32>() {
                        out.tvdb_ids.push(v);
                    }
                }
                "imdb" => {
                    if let Some(norm) = normalize_imdb_id(&ext.external_id) {
                        out.imdb_ids.push(norm);
                    }
                }
                _ => {}
            }
        }
        out
    }
}

#[derive(Debug, Default)]
struct ExternalIdLookup {
    tmdb: HashMap<i32, Vec<i64>>,
    tvdb: HashMap<i32, Vec<i64>>,
    imdb: HashMap<String, Vec<i64>>,
}

impl ExternalIdLookup {
    fn find_matches(&self, rel: &RawRelease) -> HashSet<i64> {
        let mut out = HashSet::new();
        if let Some(v) = rel.tmdb_id
            && let Some(ids) = self.tmdb.get(&v)
        {
            out.extend(ids.iter().copied());
        }
        if let Some(v) = rel.tvdb_id
            && let Some(ids) = self.tvdb.get(&v)
        {
            out.extend(ids.iter().copied());
        }
        if let Some(ref raw_imdb) = rel.imdb_id
            && let Some(norm) = normalize_imdb_id(raw_imdb)
            && let Some(ids) = self.imdb.get(&norm)
        {
            out.extend(ids.iter().copied());
        }
        out
    }
}

fn normalize_imdb_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let digits = trimmed.strip_prefix("tt").unwrap_or(&trimmed).trim_start_matches('0');
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(digits.to_string())
}

fn release_external_id_matches(item: &ItemExternalIds, rel: &RawRelease) -> Option<bool> {
    let mut compared = false;
    let mut any_match = false;
    if let Some(ref raw_imdb) = rel.imdb_id
        && let Some(norm) = normalize_imdb_id(raw_imdb)
        && !item.imdb_ids.is_empty()
    {
        compared = true;
        if item.imdb_ids.iter().any(|x| x == &norm) {
            any_match = true;
        }
    }
    if let Some(v) = rel.tmdb_id
        && !item.tmdb_ids.is_empty()
    {
        compared = true;
        if item.tmdb_ids.contains(&v) {
            any_match = true;
        }
    }
    if let Some(v) = rel.tvdb_id
        && !item.tvdb_ids.is_empty()
    {
        compared = true;
        if item.tvdb_ids.contains(&v) {
            any_match = true;
        }
    }
    if !compared {
        None
    } else {
        Some(any_match)
    }
}

fn normalize_match_title(raw: &str) -> String {
    raw.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}
