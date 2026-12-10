use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, Utc};
use marquee_db::entities::{
    download_blocklist, episodes, indexers, media_aliases, media_external_ids, media_file_episodes,
    media_files, media_items, version_target_episodes, version_target_tags, version_targets,
};
use marquee_domain::parser::{ParsedRelease, parse_release_name};
use marquee_domain::quality::release_profiles::evaluate_release_profiles;
use marquee_domain::quality::{
    MatchedFormat, QualityProfile, ScoreContext, is_upgrade, score_release_with_context,
};
use marquee_domain::{
    DownloadProtocol, EpisodeId, FreeleechMode, IndexerId, MediaType, QualityProfileId, TagId,
    VersionTargetId,
};
use marquee_integrations::http::redact_url_secrets;
use marquee_integrations::indexers::{IndexerClient, RawRelease, SearchQueryParams};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    Set,
};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;

use super::AcquisitionService;
use super::grab::{GrabOutcome, GrabReleaseRequest};

#[derive(Debug, Clone, Serialize)]
pub struct EvaluatedReleaseView {
    pub indexer_id: IndexerId,
    pub indexer_name: String,
    pub guid: String,
    pub title: String,
    pub download_url: String,
    pub info_url: Option<String>,
    pub protocol: DownloadProtocol,
    pub size_bytes: Option<u64>,
    pub seeders: Option<i32>,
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
            let eligible_indexers: Vec<indexers::Model> = all_enabled
                .into_iter()
                .filter(|idx| {
                    idx.backoff_until
                        .is_none_or(|dt| dt.with_timezone(&Utc) <= now)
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

        let profile_id = target.quality_profile_id.ok_or_else(|| {
            CoreError::validation(
                "Target has no quality_profile_id assigned",
                Some("quality_profile_id"),
            )
        })?;
        let profile = self
            .quality
            .get_domain_profile(QualityProfileId::new(profile_id))
            .await?;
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
            let client = self.build_indexer_adapter(idx_row)?;
            let started = Instant::now();
            match client.search(&query_params).await {
                Ok(releases) => {
                    let latency = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
                    self.record_indexer_outcome(idx_row.id, true, latency, None)
                        .await;
                    for rel in releases {
                        raw_hits.push((idx_row, rel));
                    }
                }
                Err(err) => {
                    let latency = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
                    let msg = redact_url_secrets(&err.to_string());
                    self.record_indexer_outcome(idx_row.id, false, latency, Some(msg.clone()))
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

        let mut evaluated = Vec::with_capacity(raw_hits.len());
        for (idx_row, rel) in raw_hits {
            let is_blocklisted = block_titles.contains(&rel.title.trim().to_ascii_lowercase())
                || rel
                    .info_hash
                    .as_deref()
                    .is_some_and(|h| block_hashes.contains(&h.trim().to_ascii_lowercase()));

            let ctx = ScoreContext {
                size_bytes: rel.size_bytes,
                runtime_mins: item.runtime_mins,
                indexer_flags: &rel.flags,
                original_language: item.original_language.as_deref(),
                community_bad_groups: &[],
                seadex_match: None,
            };
            let mut eval = score_release_with_context(&rel.title, &profile, &ruleset, &ctx);
            let mut reasons = std::mem::take(&mut eval.rejection_reasons);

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

            let (matched_eps, is_season_pack) = if item.media_type == "movie" {
                (Vec::new(), false)
            } else {
                let (eps, sp) =
                    match_release_to_item_episodes(&item.media_type, &eval.parsed, &item_episodes);
                if eps.is_empty() {
                    reasons.push("Could not match release to any known episode".to_string());
                } else if !interactive
                    && !eps
                        .iter()
                        .any(|eid| target_ep_mon.get(&eid.as_i64()).copied().unwrap_or(true))
                {
                    reasons.push("Matched episode(s) are unmonitored".to_string());
                }
                (eps, sp)
            };

            let mut is_upgrade_candidate = false;
            if item.media_type == "movie" {
                if let Some(best_cur) = pick_best_existing_file(
                    &existing_files,
                    item.runtime_mins,
                    item.original_language.as_deref(),
                    &profile,
                    &ruleset,
                ) {
                    let decision = is_upgrade(&best_cur, &eval, &profile);
                    if !decision.should_upgrade {
                        reasons.push(decision.reason);
                    } else {
                        is_upgrade_candidate = true;
                    }
                }
            } else if !matched_eps.is_empty() {
                // Check existing files covering the matched episodes.
                let matched_set: HashSet<i64> = matched_eps.iter().map(|e| e.as_i64()).collect();
                let covering_files: Vec<&media_files::Model> = existing_files
                    .iter()
                    .filter(|f| {
                        file_ep_map
                            .get(&f.id)
                            .is_some_and(|eps| eps.iter().any(|id| matched_set.contains(id)))
                    })
                    .collect();
                if !covering_files.is_empty() {
                    if let Some(best_cur) = pick_best_existing_file_refs(
                        &covering_files,
                        item.runtime_mins,
                        item.original_language.as_deref(),
                        &profile,
                        &ruleset,
                    ) {
                        let decision = is_upgrade(&best_cur, &eval, &profile);
                        if !decision.should_upgrade {
                            reasons.push(decision.reason);
                        } else {
                            is_upgrade_candidate = true;
                        }
                    }
                } else if !interactive && is_season_pack {
                    // Season pack must cover all missing episodes or have at least 1 missing episode
                    let missing_count = matched_set
                        .iter()
                        .filter(|eid| ep_by_id.contains_key(eid))
                        .count();
                    if missing_count == 0 {
                        reasons.push("Season pack contains no valid episodes".to_string());
                    }
                }
            }

            let accepted = reasons.is_empty();
            evaluated.push(EvaluatedReleaseView {
                indexer_id: IndexerId::new(idx_row.id),
                indexer_name: idx_row.name.clone(),
                guid: rel.guid,
                title: rel.title,
                download_url: rel.download_url,
                info_url: rel.info_url,
                protocol: rel.protocol,
                size_bytes: rel.size_bytes,
                seeders: rel.seeders,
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
            b.accepted
                .cmp(&a.accepted)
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
            indexers_queried: eligible_indexers.len(),
            indexer_errors,
            releases: evaluated,
        })
    }

    pub async fn rss_sync(&self, cancel: CancellationToken) -> Result<RssSyncSummary, CoreError> {
        let now = Utc::now();
        let (rss_indexers, targets, items_by_id, alias_map, episodes_by_item, existing_by_target, file_ep_map, tags_by_target, ep_mon_by_target, blocklist_rows) = {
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
            let targets = version_targets::Entity::find()
                .filter(version_targets::Column::Monitored.eq(true))
                .filter(
                    Condition::any()
                        .add(version_targets::Column::MissingMonitoredCount.gt(0))
                        .add(version_targets::Column::CutoffMet.eq(false)),
                )
                .all(conn)
                .await?;
            let items = media_items::Entity::find().all(conn).await?;
            let items_by_id: HashMap<i64, media_items::Model> =
                items.into_iter().map(|i| (i.id, i)).collect();

            let mut alias_map: HashMap<String, Vec<i64>> = HashMap::new();
            for item in items_by_id.values() {
                let norm = normalize_match_title(&item.title);
                if !norm.is_empty() {
                    alias_map.entry(norm).or_default().push(item.id);
                }
            }
            for alias in media_aliases::Entity::find().all(conn).await? {
                let norm = normalize_match_title(&alias.alias);
                if !norm.is_empty() {
                    alias_map.entry(norm).or_default().push(alias.media_item_id);
                }
            }

            let mut episodes_by_item: HashMap<i64, Vec<episodes::Model>> = HashMap::new();
            for ep in episodes::Entity::find().all(conn).await? {
                episodes_by_item.entry(ep.media_item_id).or_default().push(ep);
            }

            let mut existing_by_target: HashMap<i64, Vec<media_files::Model>> = HashMap::new();
            for f in media_files::Entity::find().all(conn).await? {
                existing_by_target
                    .entry(f.version_target_id)
                    .or_default()
                    .push(f);
            }
            let mut file_ep_map: HashMap<i64, Vec<i64>> = HashMap::new();
            for j in media_file_episodes::Entity::find().all(conn).await? {
                file_ep_map
                    .entry(j.media_file_id)
                    .or_default()
                    .push(j.episode_id);
            }
            let mut tags_by_target: HashMap<i64, Vec<TagId>> = HashMap::new();
            for jt in version_target_tags::Entity::find().all(conn).await? {
                tags_by_target
                    .entry(jt.version_target_id)
                    .or_default()
                    .push(TagId::new(jt.tag_id));
            }
            let mut ep_mon_by_target: HashMap<(i64, i64), bool> = HashMap::new();
            for vte in version_target_episodes::Entity::find().all(conn).await? {
                ep_mon_by_target.insert((vte.version_target_id, vte.episode_id), vte.monitored);
            }
            let blocklist_rows = download_blocklist::Entity::find().all(conn).await?;

            (
                rss_indexers,
                targets,
                items_by_id,
                alias_map,
                episodes_by_item,
                existing_by_target,
                file_ep_map,
                tags_by_target,
                ep_mon_by_target,
                blocklist_rows,
            )
        };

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
            let client = self.build_indexer_adapter(&idx_row)?;
            let cats: Vec<i32> = serde_json::from_str(&idx_row.categories_json).unwrap_or_default();
            let started = Instant::now();
            let fetched = match client.rss(&cats).await {
                Ok(items) => {
                    let latency = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
                    self.record_indexer_outcome(idx_row.id, true, latency, None)
                        .await;
                    summary.indexers_polled += 1;
                    items
                }
                Err(err) => {
                    let latency = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
                    let msg = redact_url_secrets(&err.to_string());
                    self.record_indexer_outcome(idx_row.id, false, latency, Some(msg.clone()))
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
                new_releases.push(rel);
            }
            summary.releases_fetched += new_releases.len();

            if let Some(first) = new_releases.first() {
                let top_guid = first.guid.clone();
                let top_pub = first.published_at.map(|dt| dt.fixed_offset());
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

            let fl_mode = idx_row
                .freeleech_mode
                .parse::<FreeleechMode>()
                .unwrap_or(FreeleechMode::None);

            for rel in new_releases {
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
                let Some(candidate_item_ids) = alias_map.get(&norm_title) else {
                    continue;
                };

                for target in &targets {
                    if !candidate_item_ids.contains(&target.media_item_id) {
                        continue;
                    }
                    let Some(item) = items_by_id.get(&target.media_item_id) else {
                        continue;
                    };
                    if let (Some(ry), Some(iy)) = (parsed.year, item.year)
                        && (ry - iy).abs() > 1
                    {
                        continue;
                    }
                    let Some(pid) = target.quality_profile_id else {
                        continue;
                    };
                    let Some(profile) = profiles_cache.get(&pid) else {
                        continue;
                    };

                    let blocklisted = blocklist_rows.iter().any(|b| {
                        (b.media_item_id.is_none() || b.media_item_id == Some(item.id))
                            && (b.release_title.trim().eq_ignore_ascii_case(rel.title.trim())
                                || rel.info_hash.as_deref().is_some_and(|h| {
                                    b.download_id
                                        .as_deref()
                                        .is_some_and(|dh| dh.eq_ignore_ascii_case(h))
                                }))
                    });
                    if blocklisted {
                        continue;
                    }

                    let tag_ids = tags_by_target
                        .get(&target.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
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

                    let ctx = ScoreContext {
                        size_bytes: rel.size_bytes,
                        runtime_mins: item.runtime_mins,
                        indexer_flags: &rel.flags,
                        original_language: item.original_language.as_deref(),
                        community_bad_groups: &[],
                        seadex_match: None,
                    };
                    let eval = score_release_with_context(&rel.title, profile, &ruleset, &ctx);
                    if !eval.accepted {
                        continue;
                    }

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
                            ep_mon_by_target
                                .get(&(target.id, eid.as_i64()))
                                .copied()
                                .unwrap_or(true)
                        }) {
                            continue;
                        }
                        (eps, sp)
                    };

                    // Check existing files for upgrade eligibility
                    let target_files = existing_by_target
                        .get(&target.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    if item.media_type == "movie" {
                        if let Some(best_cur) = pick_best_existing_file(
                            target_files,
                            item.runtime_mins,
                            item.original_language.as_deref(),
                            profile,
                            &ruleset,
                        ) && !is_upgrade(&best_cur, &eval, profile).should_upgrade
                        {
                            continue;
                        }
                    } else {
                        let ep_set: HashSet<i64> = ep_ids.iter().map(|e| e.as_i64()).collect();
                        let covering: Vec<&media_files::Model> = target_files
                            .iter()
                            .filter(|f| {
                                file_ep_map
                                    .get(&f.id)
                                    .is_some_and(|fe| fe.iter().any(|id| ep_set.contains(id)))
                            })
                            .collect();
                        if !covering.is_empty()
                            && let Some(best_cur) = pick_best_existing_file_refs(
                                &covering,
                                item.runtime_mins,
                                item.original_language.as_deref(),
                                profile,
                                &ruleset,
                            )
                            && !is_upgrade(&best_cur, &eval, profile).should_upgrade
                        {
                            continue;
                        }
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
                        Err(e) => summary.errors.push(e.to_string()),
                    }
                }
            }
        }

        Ok(summary)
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
                    summary.errors.push(format!("Target {}: {}", target.id, e));
                    continue;
                }
            };
            summary.errors.extend(search_res.indexer_errors);

            if let Some(best) = search_res.releases.into_iter().find(|r| r.accepted) {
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
                    Ok(GrabOutcome::Grabbed(_)) => summary.grabs_triggered += 1,
                    Ok(GrabOutcome::Delayed(_)) => summary.delayed_grabs += 1,
                    Err(CoreError::Conflict(_)) => {}
                    Err(e) => summary.errors.push(format!("Target {}: {}", target.id, e)),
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

fn pick_best_existing_file(
    files: &[media_files::Model],
    runtime_mins: Option<i32>,
    original_language: Option<&str>,
    profile: &QualityProfile,
    ruleset: &marquee_domain::quality::CompiledRuleset,
) -> Option<marquee_domain::quality::ReleaseEvaluation> {
    let refs: Vec<&media_files::Model> = files.iter().collect();
    pick_best_existing_file_refs(&refs, runtime_mins, original_language, profile, ruleset)
}

fn pick_best_existing_file_refs(
    files: &[&media_files::Model],
    runtime_mins: Option<i32>,
    original_language: Option<&str>,
    profile: &QualityProfile,
    ruleset: &marquee_domain::quality::CompiledRuleset,
) -> Option<marquee_domain::quality::ReleaseEvaluation> {
    let mut best: Option<marquee_domain::quality::ReleaseEvaluation> = None;
    for f in files {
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
        let eval = score_release_with_context(name, profile, ruleset, &ctx);
        let better = match &best {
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

fn normalize_match_title(raw: &str) -> String {
    raw.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}
