use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use async_trait::async_trait;
use chrono::Utc;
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
use marquee_integrations::http::redact_url_secrets;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use crate::error::CoreError;
use crate::events::DomainEvent;
use crate::importer::{ImportFileRequest, ImportFileResult, ImportMode};
use crate::jobs::{JobContext, JobHandler};
use crate::media_fs::{is_ignored_dir_name, load_hygiene_policy};

use super::AcquisitionService;
use super::grab::{TrackedDownloadView, model_to_tracked_view};
use super::search::match_release_to_item_episodes;

pub const JOB_RSS_SYNC: &str = "rss_sync";
pub const JOB_MISSING_UPGRADE_SWEEP: &str = "missing_upgrade_sweep";
pub const JOB_COMPLETED_DOWNLOAD_HANDLING: &str = "completed_download_handling";
pub const JOB_PROCESS_DELAYED_GRABS: &str = "process_delayed_grabs";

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
    video_files: Vec<(PathBuf, Option<String>)>,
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
                    redact_url_secrets(&e.to_string())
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
                            let Some(row) =
                                tracked_downloads::Entity::find_by_id(td_id).one(tx).await?
                            else {
                                return Ok::<_, CoreError>(());
                            };
                            let mut active: tracked_downloads::ActiveModel = row.clone().into();
                            active.state = Set(next_state.as_str().to_string());
                            active.status_message = Set(Some(if blocklist {
                                "Removed and blocklisted by user".to_string()
                            } else {
                                "Removed from download client".to_string()
                            }));
                            active.updated_at = Set(now);
                            active.update(tx).await?;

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

    pub async fn process_completed_downloads(
        &self,
        cancel: CancellationToken,
    ) -> Result<CdhCycleSummary, CoreError> {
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
        let hygiene = load_hygiene_policy(&self.config_store).await?;
        let compiled_hygiene = CompiledHygienePolicy::compile(&hygiene);

        let mut summary = CdhCycleSummary::default();
        let clients_by_id: HashMap<i64, download_clients::Model> =
            clients.iter().map(|c| (c.id, c.clone())).collect();
        let mut polled_clients: HashMap<i64, bool> = HashMap::new();
        let mut live_items: HashMap<(i64, String), QueueItem> = HashMap::new();

        for c in &clients {
            if cancel.is_cancelled() {
                return Err(CoreError::BadRequest("CDH cancelled".into()));
            }
            let adapter = match self.build_client_adapter(c) {
                Ok(a) => a,
                Err(e) => {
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
                    let msg = redact_url_secrets(&err.to_string());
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
                _ => continue,
            };
            let live_opt = live_items.get(&(td.client_id, ext_id.to_ascii_lowercase()));

            let Some(live) = live_opt else {
                if let Ok(next_state) = cur_state.transition(DownloadEvent::RemovedFromClient) {
                    self.transition_simple(&td, next_state, Some("Removed from client"), None)
                        .await?;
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
                    self.fail_and_blocklist_tracked(
                        &td,
                        client_row,
                        next_state,
                        &msg,
                        ActivityEventType::Failed,
                    )
                    .await?;
                    any_changed = true;
                    summary.failed += 1;
                    if client_row.remove_failed
                        && let Ok(adapter) = self.build_client_adapter(client_row)
                    {
                        let _ = adapter.remove(&ext_id, true).await;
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
                                    if let Some(row) =
                                        tracked_downloads::Entity::find_by_id(td_id)
                                            .one(tx)
                                            .await?
                                    {
                                        let mut active: tracked_downloads::ActiveModel = row.into();
                                        active.files_checked = Set(true);
                                        active.update(tx).await?;
                                    }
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
                            self.fail_and_blocklist_tracked(
                                &td,
                                client_row,
                                next_state,
                                &msg,
                                ActivityEventType::ImportFailed,
                            )
                            .await?;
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

            // ImportedSeeding -> completed when seeding finishes
            if cur_state == DownloadState::ImportedSeeding {
                if status == "completed"
                    && let Ok(next_state) = cur_state.transition(DownloadEvent::SeedingCompleted)
                {
                    self.transition_simple(&td, next_state, Some("Seeding completed"), None)
                        .await?;
                    any_changed = true;
                    summary.seeding_completed += 1;
                    if client_row.remove_completed
                        && let Ok(adapter) = self.build_client_adapter(client_row)
                    {
                        let _ = adapter.remove(&ext_id, false).await;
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
                {
                    self.transition_simple(&td, next_state, live.status_detail.as_deref(), None)
                        .await?;
                    any_changed = true;
                }
                continue;
            }
            if status == "moving" {
                if let Ok(next_state) = cur_state.transition(DownloadEvent::RelocationStarted) {
                    self.transition_simple(&td, next_state, live.status_detail.as_deref(), None)
                        .await?;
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
                let Ok(importing_state) = cur_state.transition(DownloadEvent::ImportStarted) else {
                    continue;
                };
                self.transition_simple(&td, importing_state, Some("Importing"), None)
                    .await?;
                any_changed = true;

                let mapped_path = live
                    .mapped_output_path
                    .as_deref()
                    .or(live.remote_output_path.as_deref())
                    .map(PathBuf::from);
                let Some(output_path) = mapped_path else {
                    let manual = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    self.transition_simple(
                        &td,
                        manual,
                        Some("Download completed without an output path"),
                        None,
                    )
                    .await?;
                    summary.needs_manual += 1;
                    continue;
                };

                let Some(target_id) = td.version_target_id.map(VersionTargetId::new) else {
                    let manual = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    self.transition_simple(
                        &td,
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
                        let manual = importing_state
                            .transition(DownloadEvent::ImportNeedsManual)
                            .unwrap_or(DownloadState::NeedsManualImport);
                        self.transition_simple(
                            &td,
                            manual,
                            Some(&format!("Output path inaccessible: {e}")),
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
                        self.transition_simple(
                            &td,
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
                        self.fail_and_blocklist_tracked(
                            &td,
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
                    let manual = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    self.transition_simple(
                        &td,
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
                        let manual = importing_state
                            .transition(DownloadEvent::ImportNeedsManual)
                            .unwrap_or(DownloadState::NeedsManualImport);
                        self.transition_simple(&td, manual, Some(&reason), None)
                            .await?;
                        summary.needs_manual += 1;
                        continue;
                    }
                };

                let mut import_err = None;
                for (video_path, file_eps) in import_plan {
                    let mode = if protocol == DownloadProtocol::Torrent {
                        ImportMode::Auto
                    } else {
                        ImportMode::Move
                    };
                    if let Err(e) = self
                        .importer
                        .import_file(ImportFileRequest {
                            source_path: video_path,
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
                        import_err = Some(e.to_string());
                        break;
                    }
                }

                if let Some(err_str) = import_err {
                    let manual = importing_state
                        .transition(DownloadEvent::ImportNeedsManual)
                        .unwrap_or(DownloadState::NeedsManualImport);
                    self.transition_simple(
                        &td,
                        manual,
                        Some(&format!("Import requires manual intervention: {err_str}")),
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
                if let Ok(final_state) = importing_state.transition(event) {
                    self.transition_simple(&td, final_state, Some(msg), Some(Utc::now()))
                        .await?;
                    summary.imported += 1;
                    if final_state == DownloadState::Imported
                        && client_row.remove_completed
                        && let Ok(adapter) = self.build_client_adapter(client_row)
                    {
                        let _ = adapter.remove(&ext_id, false).await;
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

        self.transition_simple(&td, importing_state, Some("Manual import started"), None)
            .await?;

        let protocol = td
            .protocol
            .parse::<DownloadProtocol>()
            .unwrap_or(DownloadProtocol::Torrent);
        let res = self
            .importer
            .import_file(ImportFileRequest {
                source_path: file_path,
                version_target_id: target_id,
                episode_ids,
                mode: ImportMode::Auto,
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
                let final_state = importing_state
                    .transition(DownloadEvent::ImportSucceededFinal)
                    .unwrap_or(DownloadState::Imported);
                self.transition_simple(
                    &td,
                    final_state,
                    Some("Manually imported"),
                    Some(Utc::now()),
                )
                .await?;
                self.events.publish(DomainEvent::QueueUpdated);
                Ok(imported)
            }
            Err(err) => {
                let revert = importing_state
                    .transition(DownloadEvent::ImportNeedsManual)
                    .unwrap_or(DownloadState::NeedsManualImport);
                self.transition_simple(
                    &td,
                    revert,
                    Some(&format!("Manual import failed: {err}")),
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
        video_files: &[(PathBuf, Option<String>)],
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
            for (path, _) in video_files {
                let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                if best.as_ref().is_none_or(|(b_len, _)| len > *b_len) {
                    best = Some((len, path.clone()));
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
        for (path, parent_dir) in video_files {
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
        td: &tracked_downloads::Model,
        next_state: DownloadState,
        status_message: Option<&str>,
        imported_at: Option<chrono::DateTime<Utc>>,
    ) -> Result<(), CoreError> {
        let td_id = td.id;
        let now = Utc::now().fixed_offset();
        let release_claim = !next_state.holds_active_claim();
        let msg = status_message.map(str::to_string);
        self.db
            .write_tx(|tx| {
                let msg = msg.clone();
                Box::pin(async move {
                    if let Some(row) = tracked_downloads::Entity::find_by_id(td_id).one(tx).await?
                    {
                        let mut active: tracked_downloads::ActiveModel = row.into();
                        active.state = Set(next_state.as_str().to_string());
                        if msg.is_some() {
                            active.status_message = Set(msg);
                        }
                        if let Some(imp) = imported_at {
                            active.imported_at = Set(Some(imp.fixed_offset()));
                        }
                        active.updated_at = Set(now);
                        active.update(tx).await?;
                    }
                    if release_claim {
                        active_download_claims::Entity::delete_many()
                            .filter(active_download_claims::Column::TrackedDownloadId.eq(td_id))
                            .exec(tx)
                            .await?;
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    async fn fail_and_blocklist_tracked(
        &self,
        td: &tracked_downloads::Model,
        client_row: &download_clients::Model,
        next_state: DownloadState,
        reason: &str,
        history_event: ActivityEventType,
    ) -> Result<(), CoreError> {
        let td_id = td.id;
        let now = Utc::now().fixed_offset();
        let reason_owned = reason.to_string();
        let client_name = client_row.name.clone();
        self.db
            .write_tx(|tx| {
                let reason_owned = reason_owned.clone();
                let client_name = client_name.clone();
                Box::pin(async move {
                    if let Some(row) = tracked_downloads::Entity::find_by_id(td_id).one(tx).await?
                    {
                        let mut active: tracked_downloads::ActiveModel = row.clone().into();
                        active.state = Set(next_state.as_str().to_string());
                        active.status_message = Set(Some(reason_owned.clone()));
                        active.updated_at = Set(now);
                        active.update(tx).await?;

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
                    Ok::<_, CoreError>(())
                })
            })
            .await?;

        self.events.publish(DomainEvent::DownloadFailed {
            tracked_download_id: TrackedDownloadId::new(td_id),
            media_item_id: td.media_item_id.map(MediaItemId::new),
            title: td.release_title.clone(),
            reason: reason.to_string(),
        });
        Ok(())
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
        ctx.report_progress(
            1,
            1,
            Some(format!(
                "CDH checked {} tracked download(s), {} imported",
                summary.tracked_checked, summary.imported
            )),
        )
        .await?;
        Ok(Some(json!({
            "summary": summary,
            "message": format!("CDH imported {} download(s)", summary.imported),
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
                video_files.push((output_path, parent));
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
                if e.file_type().is_symlink() {
                    return false;
                }
                if e.file_type().is_dir() {
                    let name = e.file_name().to_str().unwrap_or("");
                    return !is_ignored_dir_name(name);
                }
                true
            });

        for entry in walker.filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path().to_path_buf();
            all_paths.push(p.clone());
            if is_video_file(&p)
                && let Some(name) = p.file_name().and_then(|s| s.to_str())
                && !is_anime_extra_filename(name)
            {
                let parent = p
                    .parent()
                    .and_then(|par| par.file_name())
                    .and_then(|s| s.to_str())
                    .map(str::to_string);
                video_files.push((p, parent));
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
