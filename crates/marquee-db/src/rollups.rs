use std::collections::{BTreeMap, HashMap};

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseTransaction, DbErr, EntityTrait, QueryFilter, QueryOrder,
    Set, sea_query::Expr,
};

use marquee_domain::{CustomFormatId, QualityProfileId, VersionTargetId};
use marquee_domain::parser::parse_release_name;
use marquee_domain::quality::{
    CompiledRuleset, QualityProfile, QualityTierConfig, ScoreContext, SimpleProfileConfig,
    effective_quality_rank, resolve_quality_name, score_release_with_context,
};

use crate::entities::{
    episodes, media_file_episodes, media_files, media_items, quality_profile_format_scores,
    quality_profile_items, quality_profiles, version_target_episodes, version_targets,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetRollupSnapshot {
    pub file_count: i32,
    pub total_size_bytes: i64,
    pub monitored_episode_count: i32,
    pub available_episode_count: i32,
    pub missing_monitored_count: i32,
    pub best_resolution: Option<String>,
    pub best_hdr: Option<String>,
    pub cutoff_met: bool,
}

fn episode_has_aired(
    air_date: Option<&str>,
    air_timestamp: Option<chrono::DateTime<chrono::FixedOffset>>,
    now: chrono::DateTime<Utc>,
) -> bool {
    if let Some(ts) = air_timestamp {
        return ts.with_timezone(&Utc) <= now;
    }
    if let Some(date_str) = air_date.map(str::trim).filter(|s| !s.is_empty()) {
        return chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d")
            .is_ok_and(|d| d <= now.date_naive());
    }
    false
}

fn resolution_rank(raw: &str) -> u8 {
    match raw.trim().to_ascii_lowercase().as_str() {
        "2160p" | "4k" | "uhd" => 6,
        "1080p" | "1080i" => 5,
        "720p" | "720i" => 4,
        "576p" | "576i" => 3,
        "480p" | "480i" => 2,
        "sd" => 1,
        _ => 0,
    }
}

fn hdr_rank(raw: &str) -> u8 {
    let lower = raw.trim().to_ascii_lowercase();
    let has_dv = lower == "dv"
        || lower.starts_with("dv ")
        || lower.starts_with("dv/")
        || lower.starts_with("dv+")
        || lower.ends_with(" dv")
        || lower.contains(" dv ")
        || lower.contains(" dv/")
        || lower.contains(" dv+")
        || lower.contains("dolby vision")
        || lower.contains("dovi");
    if has_dv {
        5
    } else if lower.contains("hdr10+") || lower.contains("hdr10plus") {
        4
    } else if lower.contains("hdr10") {
        3
    } else if lower.contains("hlg") {
        2
    } else if lower == "hdr" || lower.contains("hdr") {
        1
    } else {
        0
    }
}

fn compute_file_cf_score(
    file: &media_files::Model,
    runtime_mins: Option<i32>,
    original_language: Option<&str>,
    profile: &QualityProfile,
    ruleset: &CompiledRuleset,
) -> i32 {
    let source_name = file
        .original_filename
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&file.relative_path);
    let ctx = ScoreContext {
        size_bytes: u64::try_from(file.size_bytes).ok().filter(|&s| s > 0),
        runtime_mins,
        original_language,
        ..Default::default()
    };
    score_release_with_context(source_name, profile, ruleset, &ctx).custom_format_score
}

fn file_meets_cutoff(
    file: &media_files::Model,
    runtime_mins: Option<i32>,
    original_language: Option<&str>,
    profile: Option<&QualityProfile>,
    ruleset: Option<&CompiledRuleset>,
) -> bool {
    let Some(profile) = profile else {
        return true;
    };

    let tier = file
        .quality_tier
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let source_name = file
                .original_filename
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&file.relative_path);
            resolve_quality_name(&parse_release_name(source_name))
        });

    let is_allowed = profile
        .qualities
        .iter()
        .find(|q| q.name.eq_ignore_ascii_case(&tier))
        .is_some_and(|q| q.allowed);
    if !is_allowed {
        return false;
    }

    let Some(file_rank) = effective_quality_rank(&profile.qualities, &tier) else {
        return false;
    };

    if !profile.upgrade_allowed {
        return true;
    }

    let Some(cutoff_rank) = effective_quality_rank(&profile.qualities, &profile.cutoff_quality) else {
        return false;
    };

    // Lower rank index = higher quality. Any file below cutoff quality does not meet cutoff.
    if file_rank > cutoff_rank {
        return false;
    }

    let file_score = match file.custom_format_score {
        Some(score) => score,
        None => ruleset
            .map(|rs| compute_file_cf_score(file, runtime_mins, original_language, profile, rs))
            .unwrap_or(0),
    };

    file_score >= profile.effective_cutoff_format_score()
}

/// Load a complete domain [`QualityProfile`] inside an active database transaction.
///
/// Only profiles with `mode == "simple"` receive `simple_config` so switching a profile
/// from `simple` to `advanced` never leaks stale simple rules during cutoff or upgrade checks.
pub async fn load_domain_quality_profile_in_tx(
    tx: &DatabaseTransaction,
    profile_id: QualityProfileId,
) -> Result<Option<QualityProfile>, DbErr> {
    let Some(row) = quality_profiles::Entity::find_by_id(profile_id.as_i64())
        .one(tx)
        .await?
    else {
        return Ok(None);
    };

    let items = quality_profile_items::Entity::find()
        .filter(quality_profile_items::Column::QualityProfileId.eq(row.id))
        .order_by_asc(quality_profile_items::Column::Position)
        .all(tx)
        .await?;
    let scores = quality_profile_format_scores::Entity::find()
        .filter(quality_profile_format_scores::Column::QualityProfileId.eq(row.id))
        .all(tx)
        .await?;

    let qualities = items
        .into_iter()
        .map(|item| QualityTierConfig {
            name: item.quality_name,
            allowed: item.allowed,
            min_mb_per_min: item.min_mb_per_min,
            max_mb_per_min: item.max_mb_per_min,
            group: item.group_name,
        })
        .collect();

    let mut format_scores = BTreeMap::new();
    for score in scores {
        format_scores.insert(CustomFormatId::new(score.custom_format_id), score.score);
    }

    let simple_config = if row.mode.eq_ignore_ascii_case("simple") {
        Some(
            row.simple_config_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<SimpleProfileConfig>(s).ok())
                .unwrap_or_default(),
        )
    } else {
        None
    };

    Ok(Some(QualityProfile {
        id: QualityProfileId::new(row.id),
        name: row.name,
        media_type: row.media_type,
        upgrade_allowed: row.upgrade_allowed,
        cutoff_quality: row.cutoff_quality,
        min_format_score: row.min_format_score,
        cutoff_format_score: row.cutoff_format_score,
        min_upgrade_increment: row.min_upgrade_increment,
        qualities,
        format_scores,
        source: row.source,
        external_id: row.external_id,
        simple_config,
    }))
}

/// Recompute episode availability/cutoff status and `version_targets` rollup columns
/// atomically inside the active `DatabaseTransaction`.
pub async fn recompute_target_rollups(
    tx: &DatabaseTransaction,
    version_target_id: VersionTargetId,
    profile: Option<&QualityProfile>,
    ruleset: Option<&CompiledRuleset>,
) -> Result<Option<TargetRollupSnapshot>, DbErr> {
    recompute_target_rollups_with_options(tx, version_target_id, profile, ruleset, false).await
}

/// Recompute episode availability/cutoff status and `version_targets` rollup columns inside `tx`,
/// optionally re-scoring all attached `media_files.custom_format_score` values against the current
/// `profile` and `ruleset`.
pub async fn recompute_target_rollups_with_options(
    tx: &DatabaseTransaction,
    version_target_id: VersionTargetId,
    profile: Option<&QualityProfile>,
    ruleset: Option<&CompiledRuleset>,
    rescore_files: bool,
) -> Result<Option<TargetRollupSnapshot>, DbErr> {
    let Some(target) = version_targets::Entity::find_by_id(version_target_id.as_i64())
        .one(tx)
        .await?
    else {
        return Ok(None);
    };

    let item = media_items::Entity::find_by_id(target.media_item_id)
        .one(tx)
        .await?;
    let media_type = item
        .as_ref()
        .map(|m| m.media_type.as_str())
        .unwrap_or("movie");
    let runtime_mins = item.as_ref().and_then(|m| m.runtime_mins);
    let original_language = item.as_ref().and_then(|m| m.original_language.as_deref());

    let mut files = media_files::Entity::find()
        .filter(media_files::Column::VersionTargetId.eq(target.id))
        .all(tx)
        .await?;

    if rescore_files
        && let (Some(prof), Some(rs)) = (profile, ruleset)
    {
        for file in &mut files {
            let new_score =
                compute_file_cf_score(file, runtime_mins, original_language, prof, rs);
            if file.custom_format_score != Some(new_score) {
                media_files::Entity::update_many()
                    .col_expr(
                        media_files::Column::CustomFormatScore,
                        Expr::value(Some(new_score)),
                    )
                    .filter(media_files::Column::Id.eq(file.id))
                    .exec(tx)
                    .await?;
                file.custom_format_score = Some(new_score);
            }
        }
    }

    let file_count = i32::try_from(files.len()).unwrap_or(i32::MAX);
    let total_size_bytes = files
        .iter()
        .fold(0i64, |acc, f| acc.saturating_add(f.size_bytes.max(0)));

    let mut best_resolution: Option<(u8, String)> = None;
    let mut best_hdr: Option<(u8, String)> = None;
    let mut file_cutoff_map: HashMap<i64, bool> = HashMap::with_capacity(files.len());

    for file in &files {
        if let Some(res) = file
            .resolution
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let rank = resolution_rank(res);
            if rank > 0
                && best_resolution
                    .as_ref()
                    .is_none_or(|(best_r, _)| rank > *best_r)
            {
                best_resolution = Some((rank, res.to_string()));
            }
        }
        if let Some(hdr) = file
            .hdr_format
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let rank = hdr_rank(hdr);
            if rank > 0 && best_hdr.as_ref().is_none_or(|(best_r, _)| rank > *best_r) {
                best_hdr = Some((rank, hdr.to_string()));
            }
        }
        file_cutoff_map.insert(
            file.id,
            file_meets_cutoff(file, runtime_mins, original_language, profile, ruleset),
        );
    }

    let (
        monitored_episode_count,
        available_episode_count,
        missing_monitored_count,
        cutoff_met,
    ) = if media_type == "movie" {
        let missing = if target.monitored && file_count == 0 {
            1
        } else {
            0
        };
        let met = file_count > 0 && files.iter().any(|f| file_cutoff_map[&f.id]);
        (0, 0, missing, met)
    } else {
        let mut ep_has_any_file: HashMap<i64, bool> = HashMap::new();
        let mut ep_meets_cutoff: HashMap<i64, bool> = HashMap::new();

        if !files.is_empty() {
            let file_ids: Vec<i64> = files.iter().map(|f| f.id).collect();
            for chunk in file_ids.chunks(500) {
                let joins = media_file_episodes::Entity::find()
                    .filter(media_file_episodes::Column::MediaFileId.is_in(chunk.to_vec()))
                    .all(tx)
                    .await?;
                for j in joins {
                    ep_has_any_file.insert(j.episode_id, true);
                    if file_cutoff_map.get(&j.media_file_id).copied().unwrap_or(false) {
                        ep_meets_cutoff.insert(j.episode_id, true);
                    }
                }
            }
        }

        let target_eps = version_target_episodes::Entity::find()
            .filter(version_target_episodes::Column::VersionTargetId.eq(target.id))
            .all(tx)
            .await?;

        let now = Utc::now();
        let mut ep_is_aired: HashMap<i64, bool> = HashMap::with_capacity(target_eps.len());
        if !target_eps.is_empty() {
            let all_ep_ids: Vec<i64> = target_eps.iter().map(|vte| vte.episode_id).collect();
            for chunk in all_ep_ids.chunks(500) {
                let ep_rows = episodes::Entity::find()
                    .filter(episodes::Column::Id.is_in(chunk.to_vec()))
                    .all(tx)
                    .await?;
                for ep in ep_rows {
                    let aired = episode_has_aired(
                        ep.air_date.as_deref(),
                        ep.air_timestamp,
                        now,
                    );
                    ep_is_aired.insert(ep.id, aired);
                }
            }
        }

        let mut mon_cnt = 0i32;
        let mut aired_mon_cnt = 0i32;
        let mut avail_cnt = 0i32;
        let mut missing_cnt = 0i32;
        let mut all_monitored_met = true;
        let mut all_available_met = true;
        let mut buckets: [Vec<i64>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];

        for vte in target_eps {
            let new_has_file = ep_has_any_file.get(&vte.episode_id).copied().unwrap_or(false);
            let new_cutoff_met = ep_meets_cutoff
                .get(&vte.episode_id)
                .copied()
                .unwrap_or(false);
            let was_monitored = vte.monitored;
            let is_aired = ep_is_aired.get(&vte.episode_id).copied().unwrap_or(false);

            if (vte.has_file, vte.cutoff_met) != (new_has_file, new_cutoff_met) {
                let idx = (usize::from(new_has_file) << 1) | usize::from(new_cutoff_met);
                buckets[idx].push(vte.episode_id);
            }

            if was_monitored {
                mon_cnt = mon_cnt.saturating_add(1);
                if is_aired {
                    aired_mon_cnt = aired_mon_cnt.saturating_add(1);
                    if !new_has_file {
                        missing_cnt = missing_cnt.saturating_add(1);
                        all_monitored_met = false;
                    } else if !new_cutoff_met {
                        all_monitored_met = false;
                    }
                } else if new_has_file && !new_cutoff_met {
                    all_monitored_met = false;
                }
            }
            if new_has_file {
                avail_cnt = avail_cnt.saturating_add(1);
                if !new_cutoff_met {
                    all_available_met = false;
                }
            }
        }

        for (idx, ep_ids) in buckets.into_iter().enumerate() {
            if ep_ids.is_empty() {
                continue;
            }
            let new_has_file = (idx & 2) != 0;
            let new_cutoff_met = (idx & 1) != 0;
            for chunk in ep_ids.chunks(500) {
                version_target_episodes::Entity::update_many()
                    .col_expr(
                        version_target_episodes::Column::HasFile,
                        Expr::value(new_has_file),
                    )
                    .col_expr(
                        version_target_episodes::Column::CutoffMet,
                        Expr::value(new_cutoff_met),
                    )
                    .filter(version_target_episodes::Column::VersionTargetId.eq(target.id))
                    .filter(version_target_episodes::Column::EpisodeId.is_in(chunk.to_vec()))
                    .exec(tx)
                    .await?;
            }
        }

        let target_cutoff_met = if aired_mon_cnt > 0 {
            all_monitored_met
        } else {
            avail_cnt > 0 && all_available_met
        };

        (mon_cnt, avail_cnt, missing_cnt, target_cutoff_met)
    };

    let snapshot = TargetRollupSnapshot {
        file_count,
        total_size_bytes,
        monitored_episode_count,
        available_episode_count,
        missing_monitored_count,
        best_resolution: best_resolution.map(|(_, v)| v),
        best_hdr: best_hdr.map(|(_, v)| v),
        cutoff_met,
    };

    let mut active: version_targets::ActiveModel = target.into();
    active.file_count = Set(snapshot.file_count);
    active.total_size_bytes = Set(snapshot.total_size_bytes);
    active.monitored_episode_count = Set(snapshot.monitored_episode_count);
    active.available_episode_count = Set(snapshot.available_episode_count);
    active.missing_monitored_count = Set(snapshot.missing_monitored_count);
    active.best_resolution = Set(snapshot.best_resolution.clone());
    active.best_hdr = Set(snapshot.best_hdr.clone());
    active.cutoff_met = Set(snapshot.cutoff_met);
    active.updated_at = Set(Utc::now().fixed_offset());
    active.update(tx).await?;

    Ok(Some(snapshot))
}
