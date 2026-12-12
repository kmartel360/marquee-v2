use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use chrono::Utc;
use marquee_domain::{EpisodeId, MediaItemId, MonitorPreset, QualityProfileId, VersionTargetId};
use sea_orm::sea_query::Expr;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};

use marquee_db::entities::{episodes, version_target_episodes, version_targets};
use marquee_db::rollups::{load_domain_quality_profile_in_tx, recompute_target_rollups};

use crate::catalog::evaluate_monitor_preset;
use crate::error::CoreError;
use crate::events::DomainEvent;
use super::{MAX_BATCH_INPUT, TargetService};
use super::types::VersionTargetDetail;

impl TargetService {

    pub async fn apply_monitor_preset(
        &self,
        target_id: VersionTargetId,
        preset: MonitorPreset,
    ) -> Result<VersionTargetDetail, CoreError> {
        let ruleset = self.quality.compiled_ruleset().await?;
        let now_utc = Utc::now();
        let now = now_utc.fixed_offset();

        let media_item_id = self
            .db
            .write_tx(|tx| {
                let ruleset = Arc::clone(&ruleset);
                Box::pin(async move {
                    let Some(target) = version_targets::Entity::find_by_id(target_id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Version target {} not found",
                            target_id.as_i64()
                        )));
                    };
                    let item_id = target.media_item_id;
                    let profile = match target.quality_profile_id {
                        Some(pid) => {
                            load_domain_quality_profile_in_tx(tx, QualityProfileId::new(pid))
                                .await?
                        }
                        None => None,
                    };
                    let was_monitored = target.monitored;
                    let mut active: version_targets::ActiveModel = target.into();
                    active.monitor_preset = Set(preset.as_str().to_string());
                    if preset != MonitorPreset::None && !was_monitored {
                        active.monitored = Set(true);
                    }
                    active.updated_at = Set(now);
                    active.update(tx).await?;

                    let ep_rows = episodes::Entity::find()
                        .filter(episodes::Column::MediaItemId.eq(item_id))
                        .all(tx)
                        .await?;
                    let ep_map: HashMap<i64, episodes::Model> =
                        ep_rows.into_iter().map(|e| (e.id, e)).collect();
                    let latest_season = ep_map
                        .values()
                        .map(|e| e.season_number)
                        .filter(|&s| s > 0)
                        .max();

                    let vtes = version_target_episodes::Entity::find()
                        .filter(
                            version_target_episodes::Column::VersionTargetId
                                .eq(target_id.as_i64()),
                        )
                        .all(tx)
                        .await?;
                    let mut to_monitor: Vec<i64> = Vec::new();
                    let mut to_unmonitor: Vec<i64> = Vec::new();
                    for vte in vtes {
                        if let Some(ep) = ep_map.get(&vte.episode_id) {
                            let new_mon = evaluate_monitor_preset(
                                preset,
                                ep.season_number,
                                ep.episode_number,
                                ep.air_date.as_deref(),
                                ep.air_timestamp.map(|ts| ts.with_timezone(&Utc)),
                                vte.has_file,
                                latest_season,
                                now_utc,
                            );
                            if vte.monitored != new_mon {
                                if new_mon {
                                    to_monitor.push(vte.episode_id);
                                } else {
                                    to_unmonitor.push(vte.episode_id);
                                }
                            }
                        }
                    }

                    for (mon_val, ep_ids) in [(true, to_monitor), (false, to_unmonitor)] {
                        for chunk in ep_ids.chunks(MAX_BATCH_INPUT) {
                            version_target_episodes::Entity::update_many()
                                .col_expr(
                                    version_target_episodes::Column::Monitored,
                                    Expr::value(mon_val),
                                )
                                .filter(
                                    version_target_episodes::Column::VersionTargetId
                                        .eq(target_id.as_i64()),
                                )
                                .filter(
                                    version_target_episodes::Column::EpisodeId.is_in(chunk.to_vec()),
                                )
                                .exec(tx)
                                .await?;
                        }
                    }

                    recompute_target_rollups(tx, target_id, profile.as_ref(), Some(ruleset.as_ref()))
                        .await?;
                    Ok::<_, CoreError>(MediaItemId::new(item_id))
                })
            })
            .await?;

        self.events.publish(DomainEvent::MediaUpdated {
            media_item_id,
            reason: "target.monitor_preset_applied".to_string(),
        });

        self.get_target(target_id).await
    }

    pub async fn set_episode_monitoring(
        &self,
        target_id: VersionTargetId,
        episode_ids: &[EpisodeId],
        monitored: bool,
    ) -> Result<VersionTargetDetail, CoreError> {
        let raw_ep_ids: Vec<i64> = episode_ids
            .iter()
            .map(|id| id.as_i64())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if raw_ep_ids.len() > MAX_BATCH_INPUT {
            return Err(CoreError::validation(
                format!("episode_ids cannot exceed {MAX_BATCH_INPUT} items"),
                Some("episode_ids"),
            ));
        }
        let ruleset = self.quality.compiled_ruleset().await?;

        let media_item_id = self
            .db
            .write_tx(|tx| {
                let raw_ep_ids = raw_ep_ids.clone();
                let ruleset = Arc::clone(&ruleset);
                Box::pin(async move {
                    let Some(target) = version_targets::Entity::find_by_id(target_id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Version target {} not found",
                            target_id.as_i64()
                        )));
                    };
                    let profile = match target.quality_profile_id {
                        Some(pid) => {
                            load_domain_quality_profile_in_tx(tx, QualityProfileId::new(pid))
                                .await?
                        }
                        None => None,
                    };
                    if !raw_ep_ids.is_empty() {
                        version_target_episodes::Entity::update_many()
                            .col_expr(
                                version_target_episodes::Column::Monitored,
                                Expr::value(monitored),
                            )
                            .filter(
                                version_target_episodes::Column::VersionTargetId
                                    .eq(target_id.as_i64()),
                            )
                            .filter(
                                version_target_episodes::Column::EpisodeId
                                    .is_in(raw_ep_ids.clone()),
                            )
                            .exec(tx)
                            .await?;

                        if monitored && !target.monitored {
                            // Backfill any missing sibling episode rows as unmonitored so promoting
                            // the parent target never implicitly monitors unselected seasons/episodes.
                            let existing_vte_ep_ids: BTreeSet<i64> =
                                version_target_episodes::Entity::find()
                                    .filter(
                                        version_target_episodes::Column::VersionTargetId
                                            .eq(target_id.as_i64()),
                                    )
                                    .all(tx)
                                    .await?
                                    .into_iter()
                                    .map(|v| v.episode_id)
                                    .collect();
                            let newly_monitored_set: BTreeSet<i64> =
                                raw_ep_ids.iter().copied().collect();
                            let all_ep_rows = episodes::Entity::find()
                                .filter(episodes::Column::MediaItemId.eq(target.media_item_id))
                                .all(tx)
                                .await?;
                            let missing_models: Vec<version_target_episodes::ActiveModel> =
                                all_ep_rows
                                    .into_iter()
                                    .filter(|ep| !existing_vte_ep_ids.contains(&ep.id))
                                    .map(|ep| version_target_episodes::ActiveModel {
                                        version_target_id: Set(target_id.as_i64()),
                                        episode_id: Set(ep.id),
                                        monitored: Set(newly_monitored_set.contains(&ep.id)),
                                        has_file: Set(false),
                                        cutoff_met: Set(false),
                                    })
                                    .collect();
                            for chunk in missing_models.chunks(MAX_BATCH_INPUT) {
                                version_target_episodes::Entity::insert_many(chunk.to_vec())
                                    .on_conflict_do_nothing()
                                    .exec(tx)
                                    .await?;
                            }

                            let mut active: version_targets::ActiveModel = target.clone().into();
                            active.monitored = Set(true);
                            active.updated_at = Set(Utc::now().fixed_offset());
                            active.update(tx).await?;
                        }
                    }
                    recompute_target_rollups(tx, target_id, profile.as_ref(), Some(ruleset.as_ref()))
                        .await?;
                    Ok::<_, CoreError>(MediaItemId::new(target.media_item_id))
                })
            })
            .await?;

        self.events.publish(DomainEvent::MediaUpdated {
            media_item_id,
            reason: "target.episodes_monitoring_updated".to_string(),
        });

        self.get_target(target_id).await
    }

    pub async fn set_season_monitoring(
        &self,
        target_id: VersionTargetId,
        season_number: i32,
        monitored: bool,
    ) -> Result<VersionTargetDetail, CoreError> {
        let conn = self.db.read().conn();
        let Some(target_ro) = version_targets::Entity::find_by_id(target_id.as_i64())
            .one(conn)
            .await?
        else {
            return Err(CoreError::NotFound(format!(
                "Version target {} not found",
                target_id.as_i64()
            )));
        };
        let ep_ids: Vec<EpisodeId> = episodes::Entity::find()
            .filter(episodes::Column::MediaItemId.eq(target_ro.media_item_id))
            .filter(episodes::Column::SeasonNumber.eq(season_number))
            .all(conn)
            .await?
            .into_iter()
            .map(|e| EpisodeId::new(e.id))
            .collect();
        self.set_episode_monitoring(target_id, &ep_ids, monitored)
            .await
    }

}
