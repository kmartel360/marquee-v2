use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use marquee_db::entities::{
    active_download_claims, activity_history, download_blocklist, download_clients, episodes,
    media_items, tracked_download_episodes, tracked_downloads,
};
use marquee_domain::hygiene::{CompiledHygienePolicy, HygieneVerdict};
use marquee_domain::parser::{
    extract_bare_episode_number, extract_season_from_folder, is_anime_extra_filename,
    is_video_file, parse_release_name,
};
use marquee_domain::{
    ActivityEventType, DownloadClientId, DownloadEvent, DownloadProtocol, DownloadState,
    EpisodeId, MediaItemId, TrackedDownloadId, VersionTargetId,
};
use marquee_integrations::downloads::{QueueItem, RemotePathMappingRule, apply_remote_path_mappings};
use marquee_integrations::http::redact_urls_in_text;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use crate::error::CoreError;
use crate::events::DomainEvent;
use crate::importer::{ImportFileRequest, ImportFileResult, ImportMode};
use crate::jobs::{JobContext, JobHandler};
use crate::media_fs::{
    ensure_within_root, is_ignored_dir_name, load_hygiene_policy, load_media_management_config,
};

use super::AcquisitionService;
use super::grab::{TrackedDownloadView, model_to_tracked_view};
use super::search::match_release_to_item_episodes;

pub const JOB_RSS_SYNC: &str = "rss_sync";
pub const JOB_MISSING_UPGRADE_SWEEP: &str = "missing_upgrade_sweep";
pub const JOB_TARGET_SEARCH: &str = "target_search";
pub const JOB_COMPLETED_DOWNLOAD_HANDLING: &str = "completed_download_handling";
pub const JOB_PROCESS_DELAYED_GRABS: &str = "process_delayed_grabs";
pub const JOB_PROWLARR_SYNC: &str = "prowlarr_sync";

#[derive(Debug, Clone, Serialize)]
pub struct QueueEntryView {
    pub item: QueueItem,
    pub tracked_download: Option<TrackedDownloadView>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CdhCycleSummary {
    pub clients_polled: usize,
    pub tracked_checked: usize,
    pub imported: usize,
    pub seeding_completed: usize,
    pub failed: usize,
    pub needs_manual: usize,
    pub removed: usize,
    pub errors: Vec<String>,
}

struct DiscoveredDownloadFiles {
    all_paths: Vec<PathBuf>,
    video_files: Vec<(PathBuf, Option<String>, u64)>,
}

impl AcquisitionService {
    pub async fn list_queue(&self) -> Result<Vec<QueueEntryView>, CoreError> {
        let (clients, active_rows, ep_map) = {
            let conn = self.db.read().conn();
            let clients = download_clients::Entity::find()
                .filter(download_clients::Column::Enabled.eq(true))
                .order_by_asc(download_clients::Column::Priority)
                .all(conn)
                .await?;
            let active_rows = tracked_downloads::Entity::find()
                .filter(
                    tracked_downloads::Column::State
                        .is_not_in(["imported", "failed", "removed"]),
                )
                .all(conn)
                .await?;
            let ep_map = load_tracked_episodes_map(conn, &active_rows).await?;
            (clients, active_rows, ep_map)
        };
        let mappings = self.load_remote_path_rules().await?;

        let mut tracked_by_key: HashMap<(i64, String), TrackedDownloadView> = HashMap::new();
        for r in active_rows {
            if let Some(ref ext_id) = r.external_id {
                let eps = ep_map.get(&r.id).cloned().unwrap_or_default();
                tracked_by_key.insert(
                    (r.client_id, ext_id.to_ascii_lowercase()),
                    model_to_tracked_view(r, eps),
                );
            }
        }

        let mut entries = Vec::new();
        for c in clients {
            let adapter = match self.build_client_adapter(&c) {
                Ok(a) => a,
                Err(_) => continue,
            };
            let Ok(mut items) = adapter.list_queue().await else {
                continue;
            };
            let cid_str = c.id.to_string();
            for item in &mut items {
                apply_mapped_path(&c.base_url, &cid_str, item, &mappings);
                let tracked = tracked_by_key
                    .get(&(c.id, item.external_id.to_ascii_lowercase()))
                    .cloned();
                entries.push(QueueEntryView {
                    item: item.clone(),
                    tracked_download: tracked,
                });
            }
        }

        Ok(entries)
    }

    pub async fn remove_queue_item(
        &self,
        client_id: DownloadClientId,
        external_id: &str,
        delete_files: bool,
        blocklist: bool,
    ) -> Result<(), CoreError> {
        let client_row = download_clients::Entity::find_by_id(client_id.as_i64())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Download client {} not found", client_id.as_i64()))
            })?;

        let adapter = self.build_client_adapter(&client_row)?;
        adapter
            .remove(external_id, delete_files)
            .await
            .map_err(|e| {
                CoreError::BadRequest(format!(
                    "Failed removing download '{}' from '{}': {}",
                    external_id,
                    client_row.name,
                    redact_urls_in_text(&e.to_string())
                ))
            })?;

        let now = Utc::now().fixed_offset();
        let ext_lower = external_id.trim().to_ascii_lowercase();
        let matched = tracked_downloads::Entity::find()
            .filter(tracked_downloads::Column::ClientId.eq(client_row.id))
            .filter(
                tracked_downloads::Column::State
                    .is_not_in(["imported", "failed", "removed"]),
            )
            .all(self.db.read().conn())
            .await?
            .into_iter()
            .find(|t| {
                t.external_id
                    .as_deref()
                    .is_some_and(|e| e.eq_ignore_ascii_case(&ext_lower))
            });

        if let Some(td) = matched {
            let cur_state = td
                .state
                .parse::<DownloadState>()
                .unwrap_or(DownloadState::Queued);
            let event = if blocklist {
                DownloadEvent::DownloadFailed
            } else {
                DownloadEvent::RemovedFromClient
            };
            if let Ok(next_state) = cur_state.transition(event) {
                let td_id = td.id;
                let client_name = client_row.name.clone();
                let _ = self
                    .db
                    .write_tx(|tx| {
                        Box::pin(async move {
                            let res = tracked_downloads::Entity::update_many()
                                .col_expr(
                                    tracked_downloads::Column::State,
                                    sea_orm::sea_query::Expr::value(next_state.as_str()),
                                )
                                .col_expr(
                                    tracked_downloads::Column::StatusMessage,
                                    sea_orm::sea_query::Expr::value(if blocklist {
                                        "Removed and blocklisted by user"
                                    } else {
                                        "Removed from download client"
                                    }),
                                )
                                .col_expr(
                                    tracked_downloads::Column::UpdatedAt,
                                    sea_orm::sea_query::Expr::value(now),
                                )
                                .filter(tracked_downloads::Column::Id.eq(td_id))
                                .filter(tracked_downloads::Column::State.eq(cur_state.as_str()))
                                .exec(tx)
                                .await?;
                            if res.rows_affected == 0 {
                                return Ok::<_, CoreError>(());
                            }
                            let Some(row) =
                                tracked_downloads::Entity::find_by_id(td_id).one(tx).await?
                            else {
                                return Ok::<_, CoreError>(());
                            };

                            active_download_claims::Entity::delete_many()
                                .filter(
                                    active_download_claims::Column::TrackedDownloadId.eq(td_id),
                                )
                                .exec(tx)
                                .await?;

                            if blocklist {
                                download_blocklist::ActiveModel {
                                    media_item_id: Set(row.media_item_id),
                                    indexer_name: Set(row.indexer_name.clone()),
                                    protocol: Set(row.protocol.clone()),
                                    release_title: Set(row.release_title.clone()),
                                    download_id: Set(row.external_id.clone()),
                                    reason: Set("Removed and blocklisted from queue".to_string()),
                                    created_at: Set(now),
                                    ..Default::default()
                                }
                                .insert(tx)
                                .await?;

                                activity_history::ActiveModel {
                                    event_type: Set(
                                        ActivityEventType::Blocklisted.as_str().to_string(),
                                    ),
                                    media_item_id: Set(row.media_item_id),
                                    version_target_id: Set(row.version_target_id),
                                    episode_id: Set(None),
                                    tracked_download_id: Set(Some(td_id)),
                                    source_title: Set(row.release_title),
                                    quality: Set(row.quality),
                                    custom_format_score: Set(row.custom_format_score),
                                    protocol: Set(Some(row.protocol)),
                                    indexer_name: Set(row.indexer_name),
                                    download_client_name: Set(Some(client_name)),
                                    details_json: Set(
                                        json!({ "external_id": row.external_id }).to_string()
                                    ),
                                    created_at: Set(now),
                                    ..Default::default()
                                }
                                .insert(tx)
                                .await?;
                            }
                            Ok::<_, CoreError>(())
                        })
                    })
                    .await;
            }
        }

        self.events.publish(DomainEvent::QueueUpdated);
        Ok(())
    }

    pub async fn recover_stuck_downloads(
        &self,
        submitting_max_age: Duration,
        importing_max_age: Duration,
    ) -> Result<usize, CoreError> {
        let now_utc = Utc::now();
        let now_fixed = now_utc.fixed_offset();
        let stuck_rows = tracked_downloads::Entity::find()
            .filter(tracked_downloads::Column::State.is_in(["submitting", "importing"]))
            .order_by_asc(tracked_downloads::Column::Id)
            .all(self.db.read().conn())
            .await?;
        if stuck_rows.is_empty() {
            return Ok(0);
        }

        let stale_importing: Vec<tracked_downloads::Model> = stuck_rows
            .iter()
            .filter(|r| {
                r.state == DownloadState::Importing.as_str()
                    && r.updated_at.with_timezone(&Utc) <= now_utc - importing_max_age
            })
            .cloned()
            .collect();
        let stale_submitting: Vec<tracked_downloads::Model> = stuck_rows
            .iter()
            .filter(|r| {
                r.state == DownloadState::Submitting.as_str()
                    && r.updated_at.with_timezone(&Utc) <= now_utc - submitting_max_age
            })
            .cloned()
            .collect();

        let mut recovered = 0usize;
        for td in stale_importing {
            if self
                .transition_simple(
                    td.id,
                    DownloadState::Importing,
                    DownloadState::NeedsManualImport,
                    Some("Recovered stalled importing download after timeout; manual import required"),
                    None,
                )
                .await?
            {
                recovered += 1;
            }
        }

        if !stale_submitting.is_empty() {
            let client_ids: Vec<i64> = stale_submitting
                .iter()
                .map(|r| r.client_id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let clients: HashMap<i64, download_clients::Model> = download_clients::Entity::find()
                .filter(download_clients::Column::Id.is_in(client_ids))
                .filter(download_clients::Column::Enabled.eq(true))
                .all(self.db.read().conn())
                .await?
                .into_iter()
                .map(|c| (c.id, c))
                .collect();

            let mut queues_by_client: HashMap<i64, Vec<QueueItem>> = HashMap::new();
            for (cid, client_row) in &clients {
                if let Ok(adapter) = self.build_client_adapter(client_row)
                    && let Ok(items) = adapter.list_queue().await
                {
                    queues_by_client.insert(*cid, items);
                }
            }

            let mut claimed_ext: HashSet<(i64, String)> = tracked_downloads::Entity::find()
                .filter(
                    tracked_downloads::Column::State
                        .is_not_in(["imported", "failed", "removed"]),
                )
                .all(self.db.read().conn())
                .await?
                .into_iter()
                .filter_map(|r| {
                    r.external_id
                        .filter(|e| !e.trim().is_empty())
                        .map(|e| (r.client_id, e.trim().to_ascii_lowercase()))
                })
                .collect();

            for td in stale_submitting {
                let matched_ext = queues_by_client.get(&td.client_id).and_then(|items| {
                    if let Some(ext) = td.external_id.as_deref().filter(|s| !s.trim().is_empty()) {
                        return items
                            .iter()
                            .find(|i| i.external_id.eq_ignore_ascii_case(ext.trim()))
                            .map(|i| i.external_id.clone());
                    }
                    let want_title = normalize_match_title(&td.release_title);
                    items
                        .iter()
                        .find(|i| {
                            !claimed_ext.contains(&(td.client_id, i.external_id.to_ascii_lowercase()))
                                && normalize_match_title(&i.title) == want_title
                                && category_matches(td.category.as_deref(), i.category.as_deref())
                        })
                        .map(|i| i.external_id.clone())
                });

                if let Some(ext_id) = matched_ext {
                    let td_id = td.id;
                    let ext_clone = ext_id.clone();
                    let updated = self
                        .db
                        .write_tx(|tx| {
                            let ext_clone = ext_clone.clone();
                            Box::pin(async move {
                                let res = tracked_downloads::Entity::update_many()
                                    .col_expr(
                                        tracked_downloads::Column::State,
                                        sea_orm::sea_query::Expr::value(
                                            DownloadState::Queued.as_str(),
                                        ),
                                    )
                                    .col_expr(
                                        tracked_downloads::Column::ExternalId,
                                        sea_orm::sea_query::Expr::value(Some(ext_clone)),
                                    )
                                    .col_expr(
                                        tracked_downloads::Column::StatusMessage,
                                        sea_orm::sea_query::Expr::value(
                                            "Reconciled in download client after interrupted submit",
                                        ),
                                    )
                                    .col_expr(
                                        tracked_downloads::Column::UpdatedAt,
                                        sea_orm::sea_query::Expr::value(now_fixed),
                                    )
                                    .filter(tracked_downloads::Column::Id.eq(td_id))
                                    .filter(
                                        tracked_downloads::Column::State
                                            .eq(DownloadState::Submitting.as_str()),
                                    )
                                    .exec(tx)
                                    .await?;
                                Ok::<_, CoreError>(res.rows_affected == 1)
                            })
                        })
                        .await?;
                    if updated {
                        claimed_ext.insert((td.client_id, ext_id.to_ascii_lowercase()));
                        recovered += 1;
                    }
                } else {
                    let td_id = td.id;
                    let release_title = td.release_title.clone();
                    let quality = td.quality.clone();
                    let protocol = td.protocol.clone();
                    let indexer_name = td.indexer_name.clone();
                    let client_name = clients.get(&td.client_id).map(|c| c.name.clone());
                    let reason = "Download submission stalled before confirmation in client";
                    let updated = self
                        .db
                        .write_tx(|tx| {
                            let release_title = release_title.clone();
                            let quality = quality.clone();
                            let protocol = protocol.clone();
                            let indexer_name = indexer_name.clone();
                            let client_name = client_name.clone();
                            Box::pin(async move {
                                let res = tracked_downloads::Entity::update_many()
                                    .col_expr(
                                        tracked_downloads::Column::State,
                                        sea_orm::sea_query::Expr::value(
                                            DownloadState::Failed.as_str(),
                                        ),
                                    )
                                    .col_expr(
                                        tracked_downloads::Column::StatusMessage,
                                        sea_orm::sea_query::Expr::value(reason),
                                    )
                                    .col_expr(
                                        tracked_downloads::Column::UpdatedAt,
                                        sea_orm::sea_query::Expr::value(now_fixed),
                                    )
                                    .filter(tracked_downloads::Column::Id.eq(td_id))
                                    .filter(
                                        tracked_downloads::Column::State
                                            .eq(DownloadState::Submitting.as_str()),
                                    )
                                    .exec(tx)
                                    .await?;
                                if res.rows_affected == 0 {
                                    return Ok::<_, CoreError>(false);
                                }
                                active_download_claims::Entity::delete_many()
                                    .filter(
                                        active_download_claims::Column::TrackedDownloadId.eq(td_id),
                                    )
                                    .exec(tx)
                                    .await?;
                                activity_history::ActiveModel {
                                    event_type: Set(ActivityEventType::Failed.as_str().to_string()),
                                    media_item_id: Set(td.media_item_id),
                                    version_target_id: Set(td.version_target_id),
                                    episode_id: Set(None),
                                    tracked_download_id: Set(Some(td_id)),
                                    source_title: Set(release_title),
                                    quality: Set(quality),
                                    custom_format_score: Set(td.custom_format_score),
                                    protocol: Set(Some(protocol)),
                                    indexer_name: Set(indexer_name),
                                    download_client_name: Set(client_name),
                                    details_json: Set(json!({ "reason": reason }).to_string()),
                                    created_at: Set(now_fixed),
                                    ..Default::default()
                                }
                                .insert(tx)
                                .await?;
                                Ok::<_, CoreError>(true)
                            })
                        })
                        .await?;
                    if updated {
                        recovered += 1;
                    }
                }
            }
        }

        if recovered > 0 {
            self.events.publish(DomainEvent::QueueUpdated);
        }
        Ok(recovered)
    }

    pub async fn process_completed_downloads(
        &self,
        cancel: CancellationToken,
    ) -> Result<CdhCycleSummary, CoreError> {
        let _ = self
            .recover_stuck_downloads(Duration::minutes(5), Duration::minutes(15))
            .await?;

        let (clients, active_rows, ep_map) = {
            let conn = self.db.read().conn();
            let clients = download_clients::Entity::find()
                .filter(download_clients::Column::Enabled.eq(true))
                .order_by_asc(download_clients::Column::Priority)
                .all(conn)
                .await?;
            let active_rows = tracked_downloads::Entity::find()
                .filter(
                    tracked_downloads::Column::State
                        .is_not_in(["imported", "failed", "removed"]),
                )
                .order_by_asc(tracked_downloads::Column::Id)
                .all(conn)
                .await?;
            let ep_map = load_tracked_episodes_map(conn, &active_rows).await?;
            (clients, active_rows, ep_map)
        };

        let mappings = self.load_remote_path_rules().await?;
        let media_cfg = load_media_management_config(&self.config_store).await?;
        let hygiene = load_hygiene_policy(&self.config_store).await?;
        let compiled_hygiene = CompiledHygienePolicy::compile(&hygiene);

        let mut summary = CdhCycleSummary::default();
        let clients_by_id: HashMap<i64, download_clients::Model> =
            clients.iter().map(|c| (c.id, c.clone())).collect();
        let mut claimed_ext_ids: HashSet<(i64, String)> = active_rows
            .iter()
            .filter_map(|r| {
                r.external_id
                    .as_deref()
                    .filter(|e| !e.trim().is_empty())
                    .map(|e| (r.client_id, e.trim().to_ascii_lowercase()))
            })
            .collect();
        let mut polled_clients: HashMap<i64, bool> = HashMap::new();
        let mut live_items: HashMap<(i64, String), QueueItem> = HashMap::new();

        for c in &clients {
            if cancel.is_cancelled() {
                return Err(CoreError::BadRequest("CDH cancelled".into()));
            }
            let adapter = match self.build_client_adapter(c) {
                Ok(a) => a,
                Err(e) => {
                    tracing::warn!(
                        client_id = c.id,
                        client_name = %c.name,
                        error = %redact_urls_in_text(&e.to_string()),
                        "CDH failed to initialize download client adapter"
                    );
                    summary.errors.push(format!("{}: {}", c.name, e));
                    continue;
                }
            };
            let now = Utc::now().fixed_offset();
            match adapter.list_queue().await {
                Ok(mut items) => {
                    summary.clients_polled += 1;
                    polled_clients.insert(c.id, true);
                    let cid_str = c.id.to_string();
                    for mut item in items.drain(..) {
                        apply_mapped_path(&c.base_url, &cid_str, &mut item, &mappings);
                        live_items.insert((c.id, item.external_id.to_ascii_lowercase()), item);
                    }
                    let cid = c.id;
                    let _ = self
                        .db
                        .write_tx(|tx| {
                            Box::pin(async move {
                                if let Some(row) =
                                    download_clients::Entity::find_by_id(cid).one(tx).await?
                                {
                                    let mut active: download_clients::ActiveModel = row.into();
                                    active.last_error = Set(None);
                                    active.last_checked_at = Set(Some(now));
                                    active.update(tx).await?;
                                }
                                Ok::<_, CoreError>(())
                            })
                        })
                        .await;
                }
                Err(err) => {
                    let msg = redact_urls_in_text(&err.to_string());
                    tracing::warn!(
                        client_id = c.id,
                        client_name = %c.name,
                        error = %msg,
                        "CDH failed to poll download client queue"
                    );
                    summary.errors.push(format!("{}: {}", c.name, msg));
                    let cid = c.id;
                    let _ = self
                        .db
                        .write_tx(|tx| {
                            let msg = msg.clone();
                            Box::pin(async move {
                                if let Some(row) =
                                    download_clients::Entity::find_by_id(cid).one(tx).await?
                                {
                                    let mut active: download_clients::ActiveModel = row.into();
                                    active.last_error = Set(Some(msg));
                                    active.last_checked_at = Set(Some(now));
                                    active.update(tx).await?;
                                }
                                Ok::<_, CoreError>(())
                            })
                        })
                        .await;
                }
            }
        }

        let mut any_changed = false;
        for td in active_rows {
            if cancel.is_cancelled() {
                return Err(CoreError::BadRequest("CDH cancelled".into()));
            }
            if !polled_clients.get(&td.client_id).copied().unwrap_or(false) {
                continue;
            }
            let Some(client_row) = clients_by_id.get(&td.client_id) else {
                continue;
            };
            summary.tracked_checked += 1;

            let cur_state = td
                .state
                .parse::<DownloadState>()
                .unwrap_or(DownloadState::Queued);
            if cur_state == DownloadState::Submitting {
                continue;
            }

            let ext_id = match td.external_id.as_deref() {
                Some(e) if !e.trim().is_empty() => e.trim().to_string(),
                _ => {
                    let want_title = normalize_match_title(&td.release_title);
                    let candidates: Vec<&QueueItem> = live_items
                        .values()
                        .filter(|item| {
                            !claimed_ext_ids
                                .contains(&(td.client_id, item.external_id.to_ascii_lowercase()))
                                && normalize_match_title(&item.title) == want_title
                                && category_matches(td.category.as_deref(), item.category.as_deref())
                        })
                        .collect();
                    if candidates.len() == 1 {
                        let matched_ext = candidates[0].external_id.trim().to_string();
                        let td_id = td.id;
                        let ext_store = matched_ext.clone();
                        let now_fix = Utc::now().fixed_offset();
                        let saved = self
                            .db
                            .write_tx(|tx| {
                                let ext_store = ext_store.clone();
                                Box::pin(async move {
                                    let res = tracked_downloads::Entity::update_many()
                                        .col_expr(
                                            tracked_downloads::Column::ExternalId,
                                            sea_orm::sea_query::Expr::value(Some(ext_store)),
                                        )
                                        .col_expr(
                                            tracked_downloads::Column::UpdatedAt,
                                            sea_orm::sea_query::Expr::value(now_fix),
                                        )
                                        .filter(tracked_downloads::Column::Id.eq(td_id))
                                        .filter(tracked_downloads::Column::ExternalId.is_null())
                                        .exec(tx)
                                        .await?;
                                    Ok::<_, CoreError>(res.rows_affected == 1)
                                })
                            })
                            .await?;
                        if saved {
                            claimed_ext_ids
                                .insert((td.client_id, matched_ext.to_ascii_lowercase()));
                            any_changed = true;
                            matched_ext
                        } else {
                            continue;
                        }
                    } else if td.grabbed_at.with_timezone(&Utc) <= Utc::now() - Duration::minutes(10)
                    {
                        if let Ok(next_state) = cur_state.transition(DownloadEvent::DownloadFailed) {
                            let _ = self
                                .fail_and_blocklist_tracked(
                                    &td,
                                    cur_state,
                                    client_row,
                                    next_state,
                                    "Tracked download has no external_id and could not be matched in client after 10 minutes",
                                    ActivityEventType::Failed,
                                )
                                .await?;
                            any_changed = true;
                            summary.failed += 1;
                        }
                        continue;
                    } else {
                        continue;
                    }
                }
            };
            let live_opt = live_items.get(&(td.client_id, ext_id.to_ascii_lowercase()));

            let Some(live) = live_opt else {
                if let Ok(next_state) = cur_state.transition(DownloadEvent::RemovedFromClient)
                    && self
                        .transition_simple(
                            td.id,
                            cur_state,
                            next_state,
                            Some("Removed from client"),
                            None,
                        )
                        .await?
                {
                    any_changed = true;
                    if next_state == DownloadState::Imported {
                        summary.seeding_completed += 1;
                    } else {
                        summary.removed += 1;
                    }
                }
                continue;
            };

            let status = live.status.to_ascii_lowercase();
            let protocol = td
                .protocol
                .parse::<DownloadProtocol>()
                .unwrap_or(DownloadProtocol::Torrent);

            // Handle client-reported failure
            if status == "failed" {
                if let Ok(next_state) = cur_state.transition(DownloadEvent::DownloadFailed) {
                    let msg = live
                        .error_message
                        .clone()
                        .unwrap_or_else(|| "Download failed in client".to_string());
                    if self
                        .fail_and_blocklist_tracked(
                            &td,
                            cur_state,
                            client_row,
                            next_state,
                            &redact_urls_in_text(&msg),
                            ActivityEventType::Failed,
                        )
                        .await?
                    {
                        any_changed = true;
                        summary.failed += 1;
                        if client_row.remove_failed
                            && let Ok(adapter) = self.build_client_adapter(client_row)
                        {
                            let _ = adapter.remove(&ext_id, true).await;
                        }
                    }
                }
                continue;
            }

            // Early torrent file-list hygiene screening while active
            if protocol == DownloadProtocol::Torrent
                && !td.files_checked
                && cur_state.holds_active_claim()
                && let Ok(adapter) = self.build_client_adapter(client_row)
                && let Ok(entries) = adapter.list_files(&ext_id).await
                && !entries.is_empty()
            {
                let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
                match compiled_hygiene.inspect(&paths) {
                    HygieneVerdict::Clean | HygieneVerdict::PackedArchiveOnly => {
                        let td_id = td.id;
                        let _ = self
                            .db
                            .write_tx(|tx| {
                                Box::pin(async move {
                                    tracked_downloads::Entity::update_many()
                                        .col_expr(
                                            tracked_downloads::Column::FilesChecked,
                                            sea_orm::sea_query::Expr::value(true),
                                        )
                                        .filter(tracked_downloads::Column::Id.eq(td_id))
                                        .filter(tracked_downloads::Column::FilesChecked.eq(false))
                                        .exec(tx)
                                        .await?;
                                    Ok::<_, CoreError>(())
                                })
                            })
                            .await;
                    }
                    HygieneVerdict::Blocked {
                        reason,
                        offending_file,
                    } => {
                        if let Ok(next_state) =
                            cur_state.transition(DownloadEvent::DownloadFailed)
                        {
                            let msg = format!(
                                "Blocked by download hygiene policy: {reason} ({offending_file})"
                            );
                            if self
                                .fail_and_blocklist_tracked(
                                    &td,
                                    cur_state,
                                    client_row,
                                    next_state,
                                    &msg,
                                    ActivityEventType::ImportFailed,
                                )
                                .await?
                            {
                                any_changed = true;
                                summary.failed += 1;
                                if let Ok(adapter) = self.build_client_adapter(client_row) {
                                    let _ = adapter.remove(&ext_id, true).await;
                                }
                                continue;
                            }
                        }
                    }
                }
            }

            // ImportedSeeding -> completed when seeding finishes
            if cur_state == DownloadState::ImportedSeeding {
                if status == "completed"
                    && let Ok(next_state) = cur_state.transition(DownloadEvent::SeedingCompleted)
                    && self
                        .transition_simple(
                            td.id,
                            cur_state,
                            next_state,
                            Some("Seeding completed"),
                            None,
                        )
                        .await?
                {
                    any_changed = true;
                    summary.seeding_completed += 1;
                    if client_row.remove_completed
                        && let Ok(adapter) = self.build_client_adapter(client_row)
                    {
                        let _ = adapter.remove(&ext_id, true).await;
                    }
                }
                continue;
            }

            // Active progress transition Queued -> Downloading or Relocating
            if matches!(
                status.as_str(),
                "downloading" | "verifying" | "repairing" | "unpacking" | "paused"
            ) {
                if cur_state == DownloadState::Queued
                    && let Ok(next_state) = cur_state.transition(DownloadEvent::DownloadStarted)
                    && self
                        .transition_simple(
                            td.id,
                            cur_state,
                            next_state,
                            live.status_detail.as_deref(),
                            None,
                        )
                        .await?
                {
                    any_changed = true;
                }
                continue;
            }
            if status == "moving" {
                if let Ok(next_state) = cur_state.transition(DownloadEvent::RelocationStarted)
                    && self
                        .transition_simple(
                            td.id,
                            cur_state,
                            next_state,
                            live.status_detail.as_deref(),
                            None,
                        )
                        .await?
                {
                    any_changed = true;
                }
                continue;
            }

            // Completed / Seeding -> run Import pipeline
            if matches!(status.as_str(), "completed" | "seeding")
                && matches!(
                    cur_state,
                    DownloadState::Queued | DownloadState::Downloading | DownloadState::Relocating
                )
            {
                if media_cfg.read_only_mode {
                    tracing::warn!(
                        tracked_download_id = td.id,
                        release_title = %td.release_title,
                        "CDH skipping completed download import because Read-Only Safe Mode is active"
                    );
                    continue;
                }
                let Ok(importing_state) = cur_state.transition(DownloadEvent::ImportStarted) else {
                    continue;
                };
                if !self
                    .transition_simple(
                        td.id,
                        cur_state,
                        importing_state,
                        Some("Importing"),
                        None,
                    )
                    .await?
                {
                    continue;
                }
                any_changed = true;

                let mapped_path = live
                    .mapped_output_path
                    .as_deref()
                    .or(live.remote_output_path.as_deref())
                    .map(PathBuf::from);
                let Some(output_path) = mapped_path else {
                    tracing::warn!(
                        tracked_download_id = td.id,
                        release_title = %td.release_title,
                        client_name = %client_row.name,
                        "CDH moving download to NeedsManualImport: download completed without an output path"
                    );
                    let manual = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    let _ = self
                        .transition_simple(
                            td.id,
                            importing_state,
                            manual,
                            Some("Download completed without an output path"),
                            None,
                        )
                        .await?;
                    summary.needs_manual += 1;
                    continue;
                };

                let Some(target_id) = td.version_target_id.map(VersionTargetId::new) else {
                    tracing::warn!(
                        tracked_download_id = td.id,
                        release_title = %td.release_title,
                        "CDH moving download to NeedsManualImport: no version target attached"
                    );
                    let manual = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    let _ = self
                        .transition_simple(
                            td.id,
                            importing_state,
                            manual,
                            Some("No version target attached to tracked download"),
                            None,
                        )
                        .await?;
                    summary.needs_manual += 1;
                    continue;
                };

                let disc = match discover_output_files(output_path.clone()).await {
                    Ok(d) => d,
                    Err(e) => {
                        let reason = format!(
                            "Output path inaccessible: {}",
                            redact_urls_in_text(&e.to_string())
                        );
                        tracing::warn!(
                            tracked_download_id = td.id,
                            release_title = %td.release_title,
                            output_path = %output_path.display(),
                            remote_output_path = ?live.remote_output_path,
                            mapped_output_path = ?live.mapped_output_path,
                            error = %reason,
                            "CDH moving download to NeedsManualImport: output path inaccessible (check PUID/PGID permissions and Remote Path Mappings)"
                        );
                        let manual = importing_state
                            .transition(DownloadEvent::ImportNeedsManual)
                            .unwrap_or(DownloadState::NeedsManualImport);
                        let _ = self
                            .transition_simple(
                                td.id,
                                importing_state,
                                manual,
                                Some(&reason),
                                None,
                            )
                            .await?;
                        summary.needs_manual += 1;
                        continue;
                    }
                };

                let all_str: Vec<String> = disc
                    .all_paths
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect();
                let all_refs: Vec<&str> = all_str.iter().map(String::as_str).collect();
                match compiled_hygiene.inspect(&all_refs) {
                    HygieneVerdict::Clean => {}
                    HygieneVerdict::PackedArchiveOnly => {
                        let manual = importing_state
                            .transition(DownloadEvent::ImportNeedsManual)
                            .unwrap_or(DownloadState::NeedsManualImport);
                        let _ = self
                            .transition_simple(
                                td.id,
                                importing_state,
                                manual,
                                Some("Download contains packed archives awaiting extraction"),
                                None,
                            )
                            .await?;
                        summary.needs_manual += 1;
                        continue;
                    }
                    HygieneVerdict::Blocked {
                        reason,
                        offending_file,
                    } => {
                        let failed = importing_state
                            .transition(DownloadEvent::DownloadFailed)
                            .unwrap_or(DownloadState::Failed);
                        let msg = format!(
                            "Blocked by download hygiene policy: {reason} ({offending_file})"
                        );
                        let _ = self
                            .fail_and_blocklist_tracked(
                                &td,
                                importing_state,
                                client_row,
                                failed,
                                &msg,
                                ActivityEventType::ImportFailed,
                            )
                            .await?;
                        summary.failed += 1;
                        if client_row.remove_failed
                            && let Ok(adapter) = self.build_client_adapter(client_row)
                        {
                            let _ = adapter.remove(&ext_id, true).await;
                        }
                        continue;
                    }
                }

                if disc.video_files.is_empty() {
                    tracing::warn!(
                        tracked_download_id = td.id,
                        release_title = %td.release_title,
                        output_path = %output_path.display(),
                        "CDH moving download to NeedsManualImport: no video files found in completed download"
                    );
                    let manual = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    let _ = self
                        .transition_simple(
                            td.id,
                            importing_state,
                            manual,
                            Some("No video files found in completed download"),
                            None,
                        )
                        .await?;
                    summary.needs_manual += 1;
                    continue;
                }

                let td_eps = ep_map.get(&td.id).cloned().unwrap_or_default();
                let import_plan = match self
                    .plan_import_files(&td, &disc.video_files, &td_eps)
                    .await
                {
                    Ok(p) => p,
                    Err(reason) => {
                        let clean_reason = redact_urls_in_text(&reason);
                        tracing::warn!(
                            tracked_download_id = td.id,
                            release_title = %td.release_title,
                            error = %clean_reason,
                            "CDH moving download to NeedsManualImport: could not plan file import"
                        );
                        let manual = importing_state
                            .transition(DownloadEvent::ImportNeedsManual)
                            .unwrap_or(DownloadState::NeedsManualImport);
                        let _ = self
                            .transition_simple(
                                td.id,
                                importing_state,
                                manual,
                                Some(&clean_reason),
                                None,
                            )
                            .await?;
                        summary.needs_manual += 1;
                        continue;
                    }
                };

                let mut import_errors = Vec::new();
                for (video_path, file_eps) in import_plan {
                    let mode = if protocol == DownloadProtocol::Torrent {
                        if media_cfg.use_hardlinks {
                            ImportMode::HardlinkOrCopy
                        } else {
                            ImportMode::Copy
                        }
                    } else {
                        ImportMode::Move
                    };
                    if let Err(e) = self
                        .importer
                        .import_file(ImportFileRequest {
                            source_path: video_path.clone(),
                            version_target_id: target_id,
                            episode_ids: file_eps,
                            mode,
                            replace_existing: true,
                            tracked_download_id: Some(TrackedDownloadId::new(td.id)),
                            source_title: Some(td.release_title.clone()),
                            protocol: Some(protocol),
                            indexer_name: td.indexer_name.clone(),
                            download_client_name: Some(client_row.name.clone()),
                        })
                        .await
                    {
                        let name = video_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("file");
                        import_errors.push(format!("{name}: {}", redact_urls_in_text(&e.to_string())));
                    }
                }

                if !import_errors.is_empty() {
                    tracing::warn!(
                        tracked_download_id = td.id,
                        release_title = %td.release_title,
                        errors = %import_errors.join("; "),
                        "CDH moving download to NeedsManualImport: import_file failed"
                    );
                    let manual = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    let _ = self
                        .transition_simple(
                            td.id,
                            importing_state,
                            manual,
                            Some(&format!(
                                "Import requires manual intervention: {}",
                                import_errors.join("; ")
                            )),
                            None,
                        )
                        .await?;
                    summary.needs_manual += 1;
                    continue;
                }

                let (event, msg) = if protocol == DownloadProtocol::Torrent && status == "seeding" {
                    (
                        DownloadEvent::ImportSucceededSeeding,
                        "Imported; seeding in torrent client",
                    )
                } else {
                    (DownloadEvent::ImportSucceededFinal, "Imported")
                };
                if let Ok(final_state) = importing_state.transition(event)
                    && self
                        .transition_simple(
                            td.id,
                            importing_state,
                            final_state,
                            Some(msg),
                            Some(Utc::now()),
                        )
                        .await?
                {
                    summary.imported += 1;
                    if final_state == DownloadState::Imported
                        && client_row.remove_completed
                        && let Ok(adapter) = self.build_client_adapter(client_row)
                    {
                        let _ = adapter.remove(&ext_id, true).await;
                    }
                }
            }
        }

        if any_changed {
            self.events.publish(DomainEvent::QueueUpdated);
        }

        Ok(summary)
    }

    pub async fn manual_import_tracked_download(
        &self,
        tracked_id: TrackedDownloadId,
        file_path: PathBuf,
        target_id: VersionTargetId,
        episode_ids: Vec<EpisodeId>,
    ) -> Result<ImportFileResult, CoreError> {
        let media_cfg = load_media_management_config(&self.config_store).await?;
        if media_cfg.read_only_mode {
            return Err(CoreError::validation(
                "Cannot manually import downloads while read_only_mode is enabled",
                Some("read_only_mode"),
            ));
        }

        if !file_path.is_absolute()
            || file_path
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(CoreError::validation(
                "Manual import file_path must be a clean absolute path without '..'",
                Some("file_path"),
            ));
        }

        let td = tracked_downloads::Entity::find_by_id(tracked_id.as_i64())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Tracked download {} not found", tracked_id.as_i64()))
            })?;
        let cur_state = td
            .state
            .parse::<DownloadState>()
            .unwrap_or(DownloadState::NeedsManualImport);
        let importing_state = cur_state
            .transition(DownloadEvent::ManualImportStarted)
            .map_err(|e| CoreError::validation(e.to_string(), Some("state")))?;

        let client_row = download_clients::Entity::find_by_id(td.client_id)
            .one(self.db.read().conn())
            .await?;

        let mut allowed_roots: Vec<PathBuf> = Vec::new();
        let mappings = self.load_remote_path_rules().await?;
        if let Some(ref c) = client_row {
            if let Some(ref seed_path) = c.seed_relocate_path
                && !seed_path.trim().is_empty()
            {
                allowed_roots.push(PathBuf::from(seed_path.trim()));
            }
            let cid_str = c.id.to_string();
            for m in &mappings {
                if m.host == c.base_url || m.host == cid_str {
                    allowed_roots.push(PathBuf::from(m.local_path.trim()));
                }
            }
            if let Some(ref ext_id) = td.external_id
                && !ext_id.trim().is_empty()
                && let Ok(adapter) = self.build_client_adapter(c)
                && let Ok(items) = adapter.list_queue().await
                && let Some(mut item) = items
                    .into_iter()
                    .find(|i| i.external_id.eq_ignore_ascii_case(ext_id.trim()))
            {
                apply_mapped_path(&c.base_url, &cid_str, &mut item, &mappings);
                if let Some(p) = item.mapped_output_path.or(item.remote_output_path) {
                    allowed_roots.push(PathBuf::from(p));
                }
            }
        }

        if allowed_roots.is_empty() {
            return Err(CoreError::validation(
                "No allowed download root could be verified for manual import",
                Some("file_path"),
            ));
        }
        let mut confined_path: Option<PathBuf> = None;
        for root in &allowed_roots {
            if let Ok(resolved) = ensure_within_root(root, &file_path) {
                confined_path = Some(resolved);
                break;
            }
        }
        let safe_file_path = confined_path.ok_or_else(|| {
            CoreError::validation(
                "Manual import file_path escapes allowed download client roots",
                Some("file_path"),
            )
        })?;

        let check_path = safe_file_path.clone();
        tokio::task::spawn_blocking(move || {
            let meta = std::fs::symlink_metadata(&check_path).map_err(|e| {
                CoreError::validation(
                    format!("Manual import file_path not readable: {e}"),
                    Some("file_path"),
                )
            })?;
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(CoreError::validation(
                    "Manual import file_path must be a non-symlink regular file",
                    Some("file_path"),
                ));
            }
            if !is_video_file(&check_path) {
                return Err(CoreError::validation(
                    "Manual import file_path must be a supported video file",
                    Some("file_path"),
                ));
            }
            Ok::<_, CoreError>(())
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("Manual import path check panicked: {e}")))??;

        if !self
            .transition_simple(
                td.id,
                cur_state,
                importing_state,
                Some("Manual import started"),
                None,
            )
            .await?
        {
            return Err(CoreError::Conflict(format!(
                "Tracked download {} state changed concurrently",
                td.id
            )));
        }

        let protocol = td
            .protocol
            .parse::<DownloadProtocol>()
            .unwrap_or(DownloadProtocol::Torrent);
        let mode = if protocol == DownloadProtocol::Torrent {
            if media_cfg.use_hardlinks {
                ImportMode::HardlinkOrCopy
            } else {
                ImportMode::Copy
            }
        } else {
            ImportMode::Auto
        };
        let res = self
            .importer
            .import_file(ImportFileRequest {
                source_path: safe_file_path,
                version_target_id: target_id,
                episode_ids: episode_ids.clone(),
                mode,
                replace_existing: true,
                tracked_download_id: Some(tracked_id),
                source_title: Some(td.release_title.clone()),
                protocol: Some(protocol),
                indexer_name: td.indexer_name.clone(),
                download_client_name: client_row.as_ref().map(|c| c.name.clone()),
            })
            .await;

        match res {
            Ok(imported) => {
                let remaining_claims = if !episode_ids.is_empty() {
                    let td_id_raw = td.id;
                    let claim_keys: Vec<String> = episode_ids
                        .iter()
                        .map(|eid| format!("target:{}:ep:{}", target_id.as_i64(), eid.as_i64()))
                        .collect();
                    self.db
                        .write_tx(|tx| {
                            let claim_keys = claim_keys.clone();
                            Box::pin(async move {
                                active_download_claims::Entity::delete_many()
                                    .filter(
                                        active_download_claims::Column::TrackedDownloadId
                                            .eq(td_id_raw),
                                    )
                                    .filter(
                                        active_download_claims::Column::ClaimKey.is_in(claim_keys),
                                    )
                                    .exec(tx)
                                    .await?;
                                let rem = active_download_claims::Entity::find()
                                    .filter(
                                        active_download_claims::Column::TrackedDownloadId
                                            .eq(td_id_raw),
                                    )
                                    .all(tx)
                                    .await?;
                                Ok::<_, CoreError>(rem.len())
                            })
                        })
                        .await?
                } else {
                    0
                };

                if remaining_claims > 0 {
                    let revert = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    let _ = self
                        .transition_simple(
                            td.id,
                            importing_state,
                            revert,
                            Some(&format!(
                                "Partially manually imported; {remaining_claims} episode claim(s) remaining"
                            )),
                            None,
                        )
                        .await?;
                } else {
                    let final_state = importing_state
                        .transition(DownloadEvent::ImportSucceededFinal)
                        .unwrap_or(DownloadState::Imported);
                    let _ = self
                        .transition_simple(
                            td.id,
                            importing_state,
                            final_state,
                            Some("Manually imported"),
                            Some(Utc::now()),
                        )
                        .await?;
                }
                self.events.publish(DomainEvent::QueueUpdated);
                Ok(imported)
            }
            Err(err) => {
                let revert = importing_state
                    .transition(DownloadEvent::ImportNeedsManual)
                    .unwrap_or(DownloadState::NeedsManualImport);
                let _ = self
                    .transition_simple(
                        td.id,
                        importing_state,
                        revert,
                        Some(&format!(
                            "Manual import failed: {}",
                            redact_urls_in_text(&err.to_string())
                        )),
                        None,
                    )
                    .await?;
                self.events.publish(DomainEvent::QueueUpdated);
                Err(err)
            }
        }
    }

    async fn plan_import_files(
        &self,
        td: &tracked_downloads::Model,
        video_files: &[(PathBuf, Option<String>, u64)],
        td_ep_ids: &[EpisodeId],
    ) -> Result<Vec<(PathBuf, Vec<EpisodeId>)>, String> {
        let Some(item_id) = td.media_item_id else {
            return Err("Tracked download has no media_item_id".to_string());
        };
        let conn = self.db.read().conn();
        let item = media_items::Entity::find_by_id(item_id)
            .one(conn)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Referenced media item does not exist".to_string())?;

        if item.media_type == "movie" {
            // Pick largest video file for single-movie release
            let mut best: Option<(u64, PathBuf)> = None;
            for (path, _, len) in video_files {
                if best.as_ref().is_none_or(|(b_len, _)| *len > *b_len) {
                    best = Some((*len, path.clone()));
                }
            }
            let Some((_, path)) = best else {
                return Err("No movie video file found".to_string());
            };
            return Ok(vec![(path, Vec::new())]);
        }

        if video_files.len() == 1 && !td_ep_ids.is_empty() {
            return Ok(vec![(video_files[0].0.clone(), td_ep_ids.to_vec())]);
        }

        let item_episodes = episodes::Entity::find()
            .filter(episodes::Column::MediaItemId.eq(item.id))
            .order_by_asc(episodes::Column::SeasonNumber)
            .order_by_asc(episodes::Column::EpisodeNumber)
            .all(conn)
            .await
            .map_err(|e| e.to_string())?;

        let mut plan = Vec::with_capacity(video_files.len());
        for (path, parent_dir, _) in video_files {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let parsed = parse_release_name(file_name);
            let (mut eps, _) =
                match_release_to_item_episodes(&item.media_type, &parsed, &item_episodes);

            if eps.is_empty()
                && let Some(dir_name) = parent_dir.as_deref()
                && let Some(folder_season) = extract_season_from_folder(dir_name)
                && let Some(bare_ep) = extract_bare_episode_number(file_name)
            {
                let mut set = BTreeSet::new();
                for ep in &item_episodes {
                    if (ep.season_number == folder_season && ep.episode_number == bare_ep)
                        || (ep.scene_season_number == Some(folder_season)
                            && ep.scene_episode_number == Some(bare_ep))
                    {
                        set.insert(ep.id);
                    }
                }
                eps = set.into_iter().map(EpisodeId::new).collect();
            }

            if eps.is_empty() {
                return Err(format!(
                    "Could not map completed file '{}' to an episode",
                    file_name
                ));
            }
            plan.push((path.clone(), eps));
        }

        Ok(plan)
    }

    async fn transition_simple(
        &self,
        td_id: i64,
        expected_state: DownloadState,
        next_state: DownloadState,
        status_message: Option<&str>,
        imported_at: Option<chrono::DateTime<Utc>>,
    ) -> Result<bool, CoreError> {
        let now = Utc::now().fixed_offset();
        let release_claim = !next_state.holds_active_claim();
        let msg = status_message.map(str::to_string);
        self.db
            .write_tx(|tx| {
                let msg = msg.clone();
                Box::pin(async move {
                    let mut upd = tracked_downloads::Entity::update_many()
                        .col_expr(
                            tracked_downloads::Column::State,
                            sea_orm::sea_query::Expr::value(next_state.as_str()),
                        )
                        .col_expr(
                            tracked_downloads::Column::UpdatedAt,
                            sea_orm::sea_query::Expr::value(now),
                        );
                    if let Some(m) = msg {
                        upd = upd.col_expr(
                            tracked_downloads::Column::StatusMessage,
                            sea_orm::sea_query::Expr::value(m),
                        );
                    }
                    if let Some(imp) = imported_at {
                        upd = upd.col_expr(
                            tracked_downloads::Column::ImportedAt,
                            sea_orm::sea_query::Expr::value(Some(imp.fixed_offset())),
                        );
                    }
                    let res = upd
                        .filter(tracked_downloads::Column::Id.eq(td_id))
                        .filter(tracked_downloads::Column::State.eq(expected_state.as_str()))
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Ok::<_, CoreError>(false);
                    }
                    if release_claim {
                        active_download_claims::Entity::delete_many()
                            .filter(active_download_claims::Column::TrackedDownloadId.eq(td_id))
                            .exec(tx)
                            .await?;
                    }
                    Ok::<_, CoreError>(true)
                })
            })
            .await
    }

    async fn fail_and_blocklist_tracked(
        &self,
        td: &tracked_downloads::Model,
        expected_state: DownloadState,
        client_row: &download_clients::Model,
        next_state: DownloadState,
        reason: &str,
        history_event: ActivityEventType,
    ) -> Result<bool, CoreError> {
        let td_id = td.id;
        let now = Utc::now().fixed_offset();
        let reason_owned = reason.to_string();
        let client_name = client_row.name.clone();
        let updated = self
            .db
            .write_tx(|tx| {
                let reason_owned = reason_owned.clone();
                let client_name = client_name.clone();
                Box::pin(async move {
                    let res = tracked_downloads::Entity::update_many()
                        .col_expr(
                            tracked_downloads::Column::State,
                            sea_orm::sea_query::Expr::value(next_state.as_str()),
                        )
                        .col_expr(
                            tracked_downloads::Column::StatusMessage,
                            sea_orm::sea_query::Expr::value(reason_owned.clone()),
                        )
                        .col_expr(
                            tracked_downloads::Column::UpdatedAt,
                            sea_orm::sea_query::Expr::value(now),
                        )
                        .filter(tracked_downloads::Column::Id.eq(td_id))
                        .filter(tracked_downloads::Column::State.eq(expected_state.as_str()))
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Ok::<_, CoreError>(false);
                    }
                    if let Some(row) = tracked_downloads::Entity::find_by_id(td_id).one(tx).await?
                    {
                        active_download_claims::Entity::delete_many()
                            .filter(active_download_claims::Column::TrackedDownloadId.eq(td_id))
                            .exec(tx)
                            .await?;

                        download_blocklist::ActiveModel {
                            media_item_id: Set(row.media_item_id),
                            indexer_name: Set(row.indexer_name.clone()),
                            protocol: Set(row.protocol.clone()),
                            release_title: Set(row.release_title.clone()),
                            download_id: Set(row.external_id.clone()),
                            reason: Set(reason_owned.clone()),
                            created_at: Set(now),
                            ..Default::default()
                        }
                        .insert(tx)
                        .await?;

                        activity_history::ActiveModel {
                            event_type: Set(history_event.as_str().to_string()),
                            media_item_id: Set(row.media_item_id),
                            version_target_id: Set(row.version_target_id),
                            episode_id: Set(None),
                            tracked_download_id: Set(Some(td_id)),
                            source_title: Set(row.release_title),
                            quality: Set(row.quality),
                            custom_format_score: Set(row.custom_format_score),
                            protocol: Set(Some(row.protocol)),
                            indexer_name: Set(row.indexer_name),
                            download_client_name: Set(Some(client_name)),
                            details_json: Set(json!({ "reason": reason_owned }).to_string()),
                            created_at: Set(now),
                            ..Default::default()
                        }
                        .insert(tx)
                        .await?;
                    }
                    Ok::<_, CoreError>(true)
                })
            })
            .await?;

        if updated {
            self.events.publish(DomainEvent::DownloadFailed {
                tracked_download_id: TrackedDownloadId::new(td_id),
                media_item_id: td.media_item_id.map(MediaItemId::new),
                title: td.release_title.clone(),
                reason: reason.to_string(),
            });
        }
        Ok(updated)
    }
}

pub struct RssSyncJobHandler;
#[async_trait]
impl JobHandler for RssSyncJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        ctx.report_progress(0, 1, Some("Running RSS sync".to_string()))
            .await?;
        let summary = ctx.runtime.acquisition.rss_sync(ctx.cancel.clone()).await?;
        ctx.report_progress(
            1,
            1,
            Some(format!(
                "RSS sync finished ({} polled, {} grabbed, {} delayed)",
                summary.indexers_polled, summary.grabs_triggered, summary.delayed_grabs
            )),
        )
        .await?;
        Ok(Some(json!({
            "summary": summary,
            "message": format!("RSS sync polled {} indexer(s)", summary.indexers_polled),
        })))
    }
}

pub struct TargetSearchJobHandler;
#[async_trait]
impl JobHandler for TargetSearchJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let raw_target_id = ctx
            .payload
            .get("version_target_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .ok_or_else(|| anyhow::anyhow!("target_search payload missing version_target_id"))?;
        let target_id = VersionTargetId::new(raw_target_id);
        let season = ctx
            .payload
            .get("season")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok());
        let episode = ctx
            .payload
            .get("episode")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok());

        let target = ctx.runtime.targets.get_target(target_id).await?;
        let item = ctx
            .runtime
            .catalog
            .get_item(target.summary.media_item_id)
            .await?;

        // Populate TMDB metadata (imdb_id, runtime, collection, TV seasons/episodes) if not synced yet.
        if item.last_metadata_sync_at.is_none()
            && let Ok(tmdb) = ctx.runtime.settings.tmdb_client().await
        {
            let _ = ctx
                .report_progress(
                    0,
                    2,
                    Some(format!("Syncing TMDB metadata for {}", item.title)),
                )
                .await;
            if let Err(err) = ctx
                .runtime
                .catalog
                .refresh_metadata_with_tmdb(item.id, &tmdb, None)
                .await
            {
                tracing::warn!(
                    media_item_id = %item.id,
                    version_target_id = %target_id,
                    error = %err,
                    "target_search metadata refresh failed; continuing with search"
                );
            }
        }

        if ctx.cancel.is_cancelled() {
            anyhow::bail!("Target search cancelled");
        }

        let _ = ctx
            .report_progress(1, 2, Some(format!("Searching indexers for {}", item.title)))
            .await;

        let outcome = ctx
            .runtime
            .acquisition
            .auto_search_and_grab_detailed(target_id, season, episode)
            .await?;
        let acceptable = outcome.search.releases.iter().filter(|r| r.accepted).count();
        let message = if outcome.grabbed > 0 {
            format!(
                "Grabbed {} release(s) for {} ({} acceptable of {})",
                outcome.grabbed,
                item.title,
                acceptable,
                outcome.search.releases.len()
            )
        } else if outcome.delayed > 0 {
            format!(
                "Held {} release(s) in delay profile for {}",
                outcome.delayed, item.title
            )
        } else {
            format!(
                "Searched {} indexer(s) for {}: {} acceptable of {} release(s)",
                outcome.search.indexers_queried,
                item.title,
                acceptable,
                outcome.search.releases.len()
            )
        };

        let _ = ctx.report_progress(2, 2, Some(message.clone())).await;

        Ok(Some(json!({
            "version_target_id": target_id,
            "indexers_queried": outcome.search.indexers_queried,
            "releases_found": outcome.search.releases.len(),
            "acceptable_releases": acceptable,
            "grabbed": outcome.grabbed,
            "delayed": outcome.delayed,
            "indexer_errors": outcome.search.indexer_errors,
            "grab_errors": outcome.grab_errors,
            "message": message,
        })))
    }
}

pub struct MissingUpgradeSweepJobHandler;
#[async_trait]
impl JobHandler for MissingUpgradeSweepJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let max_targets = ctx
            .payload
            .get("max_targets")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(25);
        ctx.report_progress(0, 1, Some("Sweeping missing/cutoff targets".to_string()))
            .await?;
        let summary = ctx
            .runtime
            .acquisition
            .missing_upgrade_sweep(max_targets, ctx.cancel.clone())
            .await?;
        ctx.report_progress(
            1,
            1,
            Some(format!(
                "Sweep checked {} target(s), {} grabbed",
                summary.targets_checked, summary.grabs_triggered
            )),
        )
        .await?;
        Ok(Some(json!({
            "summary": summary,
            "message": format!("Swept {} target(s)", summary.targets_checked),
        })))
    }
}

pub struct CdhJobHandler;
#[async_trait]
impl JobHandler for CdhJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        ctx.report_progress(0, 1, Some("Checking completed downloads".to_string()))
            .await?;
        let summary = ctx
            .runtime
            .acquisition
            .process_completed_downloads(ctx.cancel.clone())
            .await?;
        let summary_msg = format!(
            "CDH checked {} tracked, imported {}, needs_manual {}, failed {}, errors {}",
            summary.tracked_checked,
            summary.imported,
            summary.needs_manual,
            summary.failed,
            summary.errors.len()
        );
        ctx.report_progress(1, 1, Some(summary_msg.clone())).await?;
        Ok(Some(json!({
            "summary": summary,
            "message": summary_msg,
        })))
    }
}

pub struct ProcessDelayedGrabsJobHandler;
#[async_trait]
impl JobHandler for ProcessDelayedGrabsJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        ctx.report_progress(0, 1, Some("Processing due delayed grabs".to_string()))
            .await?;
        let summary = ctx
            .runtime
            .acquisition
            .process_due_delayed_grabs()
            .await?;
        ctx.report_progress(
            1,
            1,
            Some(format!(
                "Processed {} delayed grab(s): {} grabbed",
                summary.checked, summary.grabbed
            )),
        )
        .await?;
        Ok(Some(json!({
            "summary": summary,
            "message": format!("Processed {} delayed grab(s)", summary.checked),
        })))
    }
}

pub struct ProwlarrSyncJobHandler;
#[async_trait]
impl JobHandler for ProwlarrSyncJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let cfg = ctx.runtime.acquisition.get_prowlarr_config().await?;
        if !cfg.has_api_key || cfg.base_url.trim().is_empty() {
            return Ok(Some(json!({
                "skipped": true,
                "message": "Prowlarr sync skipped (not configured)",
            })));
        }
        ctx.report_progress(0, 1, Some("Syncing indexers & clients from Prowlarr".to_string()))
            .await?;
        let sync_indexers = ctx.payload.get("sync_indexers").and_then(Value::as_bool);
        let sync_download_clients = ctx
            .payload
            .get("sync_download_clients")
            .and_then(Value::as_bool);
        let summary = ctx
            .runtime
            .acquisition
            .sync_prowlarr(None, None, sync_indexers, sync_download_clients)
            .await?;
        tracing::info!(
            indexers_created = summary.indexers_created,
            indexers_updated = summary.indexers_updated,
            clients_created = summary.download_clients_created,
            clients_updated = summary.download_clients_updated,
            "completed scheduled Prowlarr sync"
        );
        ctx.report_progress(
            1,
            1,
            Some(format!(
                "Prowlarr sync finished (+{} / ~{} indexers, +{} / ~{} clients)",
                summary.indexers_created,
                summary.indexers_updated,
                summary.download_clients_created,
                summary.download_clients_updated
            )),
        )
        .await?;
        Ok(Some(json!({
            "summary": summary,
            "message": format!(
                "Prowlarr synced {} indexer(s)",
                summary.indexers_created + summary.indexers_updated
            ),
        })))
    }
}

fn apply_mapped_path(
    base_url: &str,
    client_id: &str,
    item: &mut QueueItem,
    mappings: &[RemotePathMappingRule],
) {
    if item.mapped_output_path.is_none()
        && let Some(ref remote) = item.remote_output_path
    {
        item.mapped_output_path = Some(apply_remote_path_mappings(
            base_url, client_id, remote, mappings,
        ));
    }
}

async fn load_tracked_episodes_map(
    conn: &sea_orm::DatabaseConnection,
    rows: &[tracked_downloads::Model],
) -> Result<HashMap<i64, Vec<EpisodeId>>, CoreError> {
    if rows.is_empty() {
        return Ok(HashMap::new());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let joins = tracked_download_episodes::Entity::find()
        .filter(tracked_download_episodes::Column::TrackedDownloadId.is_in(ids))
        .all(conn)
        .await?;
    let mut map: HashMap<i64, Vec<EpisodeId>> = HashMap::new();
    for j in joins {
        map.entry(j.tracked_download_id)
            .or_default()
            .push(EpisodeId::new(j.episode_id));
    }
    for v in map.values_mut() {
        v.sort_by_key(|e| e.as_i64());
    }
    Ok(map)
}

async fn discover_output_files(output_path: PathBuf) -> Result<DiscoveredDownloadFiles, CoreError> {
    if output_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(CoreError::validation(
            "Completed download path cannot contain '..' components",
            Some("output_path"),
        ));
    }
    tokio::task::spawn_blocking(move || {
        let meta = std::fs::symlink_metadata(&output_path).map_err(|e| {
            CoreError::NotFound(format!(
                "Output path '{}' does not exist: {e}",
                output_path.display()
            ))
        })?;
        if meta.file_type().is_symlink() {
            return Err(CoreError::validation(
                "Completed download path cannot be a symlink",
                Some("output_path"),
            ));
        }

        let mut all_paths = Vec::new();
        let mut video_files = Vec::new();

        if meta.file_type().is_file() {
            all_paths.push(output_path.clone());
            if is_video_file(&output_path)
                && let Some(name) = output_path.file_name().and_then(|s| s.to_str())
                && !is_anime_extra_filename(name)
            {
                let parent = output_path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .map(str::to_string);
                video_files.push((output_path, parent, meta.len()));
            }
            return Ok(DiscoveredDownloadFiles {
                all_paths,
                video_files,
            });
        }

        let walker = WalkDir::new(&output_path)
            .follow_links(false)
            .max_depth(6)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                !e.file_type().is_symlink()
            });

        for entry in walker.filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path().to_path_buf();
            all_paths.push(p.clone());

            let in_ignored_dir = p
                .strip_prefix(&output_path)
                .ok()
                .and_then(Path::parent)
                .is_some_and(|rel| {
                    rel.components().any(|c| {
                        c.as_os_str()
                            .to_str()
                            .is_some_and(is_ignored_dir_name)
                    })
                });
            if in_ignored_dir {
                continue;
            }

            if is_video_file(&p)
                && let Some(name) = p.file_name().and_then(|s| s.to_str())
                && !is_anime_extra_filename(name)
            {
                let parent = p
                    .parent()
                    .and_then(|par| par.file_name())
                    .and_then(|s| s.to_str())
                    .map(str::to_string);
                let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                video_files.push((p, parent, size_bytes));
            }
        }
        video_files.sort_by(|a, b| a.0.cmp(&b.0));

        Ok(DiscoveredDownloadFiles {
            all_paths,
            video_files,
        })
    })
    .await
    .map_err(|e| CoreError::Internal(anyhow::anyhow!("Discovery task panicked: {e}")))?
}

fn normalize_match_title(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn category_matches(expected: Option<&str>, actual: Option<&str>) -> bool {
    match (
        expected.map(str::trim).filter(|s| !s.is_empty()),
        actual.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => true,
    }
}
