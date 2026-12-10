use std::collections::HashMap;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseTransaction, DbErr, EntityTrait, QueryFilter, Set,
};

use marquee_domain::VersionTargetId;
use marquee_domain::parser::parse_release_name;
use marquee_domain::quality::{
    CompiledRuleset, QualityProfile, ScoreContext, effective_quality_rank, resolve_quality_name,
    score_release_with_context,
};

use crate::entities::{
    media_file_episodes, media_files, media_items, version_target_episodes, version_targets,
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
    if lower == "dv" || lower.contains("dolby vision") || lower.contains("dovi") {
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
        return true;
    };

    if file_rank < cutoff_rank {
        return true;
    }
    if file_rank > cutoff_rank {
        return false;
    }

    let file_score = match file.custom_format_score {
        Some(score) => score,
        None => {
            if let Some(rs) = ruleset {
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
                score_release_with_context(source_name, profile, rs, &ctx).custom_format_score
            } else {
                0
            }
        }
    };

    file_score >= profile.effective_cutoff_format_score()
}

/// Recompute episode availability/cutoff status and `version_targets` rollup columns
/// atomically inside the active `DatabaseTransaction`.
pub async fn recompute_target_rollups(
    tx: &DatabaseTransaction,
    version_target_id: VersionTargetId,
    profile: Option<&QualityProfile>,
    ruleset: Option<&CompiledRuleset>,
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

    let files = media_files::Entity::find()
        .filter(media_files::Column::VersionTargetId.eq(target.id))
        .all(tx)
        .await?;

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
            let joins = media_file_episodes::Entity::find()
                .filter(media_file_episodes::Column::MediaFileId.is_in(file_ids))
                .all(tx)
                .await?;
            for j in joins {
                ep_has_any_file.insert(j.episode_id, true);
                if file_cutoff_map.get(&j.media_file_id).copied().unwrap_or(false) {
                    ep_meets_cutoff.insert(j.episode_id, true);
                }
            }
        }

        let target_eps = version_target_episodes::Entity::find()
            .filter(version_target_episodes::Column::VersionTargetId.eq(target.id))
            .all(tx)
            .await?;

        let mut mon_cnt = 0i32;
        let mut avail_cnt = 0i32;
        let mut missing_cnt = 0i32;
        let mut all_monitored_met = true;
        let mut all_available_met = true;

        for vte in target_eps {
            let new_has_file = ep_has_any_file.get(&vte.episode_id).copied().unwrap_or(false);
            let new_cutoff_met = ep_meets_cutoff
                .get(&vte.episode_id)
                .copied()
                .unwrap_or(false);
            let was_monitored = vte.monitored;

            if (vte.has_file, vte.cutoff_met) != (new_has_file, new_cutoff_met) {
                let mut active: version_target_episodes::ActiveModel = vte.into();
                active.has_file = Set(new_has_file);
                active.cutoff_met = Set(new_cutoff_met);
                active.update(tx).await?;
            }

            if was_monitored {
                mon_cnt = mon_cnt.saturating_add(1);
                if !new_has_file {
                    missing_cnt = missing_cnt.saturating_add(1);
                    all_monitored_met = false;
                } else if !new_cutoff_met {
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

        let target_cutoff_met = if mon_cnt > 0 {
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
