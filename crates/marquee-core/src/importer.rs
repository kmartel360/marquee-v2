use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use marquee_db::DbPools;
use marquee_db::entities::{
    activity_history, episodes, media_external_ids, media_file_episodes, media_files, media_items,
    root_folders, series_details, version_targets,
};
use marquee_db::rollups::recompute_target_rollups;
use marquee_domain::hygiene::{CompiledHygienePolicy, HygienePolicy, HygieneVerdict};
use marquee_domain::naming::{
    EpisodeFormatKind, MediaManagementConfig, NamingContext, render_episode_filename,
    render_movie_filename, render_season_folder,
};
use marquee_domain::{
    ActivityEventType, ActivityHistoryId, DownloadProtocol, EpisodeId, LibraryId, MediaFileId,
    MediaItemId, QualityProfileId, TrackedDownloadId, VersionTargetId,
};
use marquee_integrations::mediainfo::{MediaInfoProber, ProbedMediaInfo};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, Set,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::config_store::ConfigStore;
use crate::error::CoreError;
use crate::events::{DomainEvent, EventBus};
use crate::jobs::{JobContext, JobHandler};
use crate::media_fs::{
    ExtractedFileMetadata, OUTBOX_TOPIC_MEDIA_SERVER_REFRESH, OUTBOX_TOPIC_NOTIFICATION_DISPATCH,
    RecycleBinCleanupSummary, TransferMode, TransferOutcome, atomic_transfer_file,
    cleanup_expired_recycle_bin, ensure_within_root, extract_file_metadata, load_hygiene_policy,
    load_media_management_config, move_to_recycle_bin, move_to_recycle_bin_as, normalize_rel_path,
    prune_empty_dirs_up_to, resolve_target_dir, save_hygiene_policy, save_media_management_config,
};
use crate::outbox::{OutboxDispatcher, OutboxEventInput};
use crate::quality::QualityService;
use crate::targets::MediaFileView;

pub const JOB_RECYCLE_BIN_CLEANUP: &str = "recycle_bin_cleanup";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    #[default]
    Auto,
    HardlinkOrCopy,
    Copy,
    Move,
}

#[derive(Debug, Clone)]
pub struct ImportFileRequest {
    pub source_path: PathBuf,
    pub version_target_id: VersionTargetId,
    pub episode_ids: Vec<EpisodeId>,
    pub mode: ImportMode,
    pub replace_existing: bool,
    pub tracked_download_id: Option<TrackedDownloadId>,
    pub source_title: Option<String>,
    pub protocol: Option<DownloadProtocol>,
    pub indexer_name: Option<String>,
    pub download_client_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportFileResult {
    pub media_file: MediaFileView,
    pub destination_path: PathBuf,
    pub relative_path: String,
    pub transfer_outcome: TransferOutcome,
    pub is_upgrade: bool,
    pub replaced_files: Vec<String>,
    pub recycled_paths: Vec<PathBuf>,
    pub extra_files_imported: Vec<String>,
    pub activity_history_id: ActivityHistoryId,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrganizePreviewItem {
    pub media_file_id: MediaFileId,
    pub current_relative_path: String,
    pub proposed_relative_path: String,
    pub changed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrganizeApplyReport {
    pub target_id: VersionTargetId,
    pub renamed_count: usize,
    pub skipped_count: usize,
    pub items: Vec<OrganizePreviewItem>,
}

struct TargetImportContext {
    target: version_targets::Model,
    root_folder: root_folders::Model,
    media_item: media_items::Model,
    series_detail: Option<series_details::Model>,
    external_ids: Vec<media_external_ids::Model>,
    item_episodes: Vec<episodes::Model>,
    existing_files: Vec<media_files::Model>,
    file_ep_map: HashMap<i64, Vec<i64>>,
    sibling_target_count: u64,
}

#[derive(Clone)]
pub struct ImportService {
    db: DbPools,
    config_store: ConfigStore,
    quality: QualityService,
    events: EventBus,
    prober: MediaInfoProber,
}

impl ImportService {
    pub fn new(
        db: DbPools,
        config_store: ConfigStore,
        quality: QualityService,
        events: EventBus,
        ffprobe_semaphore: Arc<Semaphore>,
    ) -> Self {
        Self {
            db,
            config_store,
            quality,
            events,
            prober: MediaInfoProber::with_semaphore(ffprobe_semaphore),
        }
    }

    pub async fn get_media_management_config(&self) -> Result<MediaManagementConfig, CoreError> {
        load_media_management_config(&self.config_store).await
    }

    pub async fn update_media_management_config(
        &self,
        cfg: MediaManagementConfig,
    ) -> Result<MediaManagementConfig, CoreError> {
        save_media_management_config(&self.config_store, cfg).await
    }

    pub async fn get_hygiene_policy(&self) -> Result<HygienePolicy, CoreError> {
        load_hygiene_policy(&self.config_store).await
    }

    pub async fn update_hygiene_policy(
        &self,
        policy: HygienePolicy,
    ) -> Result<HygienePolicy, CoreError> {
        save_hygiene_policy(&self.config_store, policy).await
    }

    pub async fn import_file(
        &self,
        req: ImportFileRequest,
    ) -> Result<ImportFileResult, CoreError> {
        let cfg = load_media_management_config(&self.config_store).await?;
        if cfg.read_only_mode {
            return Err(CoreError::Forbidden(
                "Read-Only Safe Mode is enabled; filesystem imports are blocked".to_string(),
            ));
        }
        let hygiene = load_hygiene_policy(&self.config_store).await?;

        let src_meta = tokio::fs::symlink_metadata(&req.source_path)
            .await
            .map_err(|e| {
                CoreError::validation(
                    format!(
                        "Source file '{}' is not accessible: {e}",
                        req.source_path.display()
                    ),
                    Some("source_path"),
                )
            })?;
        if src_meta.file_type().is_symlink() || !src_meta.file_type().is_file() {
            return Err(CoreError::validation(
                format!(
                    "Source path '{}' must be an existing regular file",
                    req.source_path.display()
                ),
                Some("source_path"),
            ));
        }
        let size_bytes = i64::try_from(src_meta.len()).unwrap_or(i64::MAX);

        let ctx = self.load_target_context(req.version_target_id).await?;
        let compiled_hygiene = CompiledHygienePolicy::compile(&hygiene);
        let src_str = req.source_path.to_string_lossy().to_string();
        let src_file_name = req
            .source_path
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| src_str.clone());

        match compiled_hygiene.inspect(&[src_str.as_str()]) {
            HygieneVerdict::Clean => {}
            HygieneVerdict::Blocked {
                reason,
                offending_file,
            } => {
                self.record_import_failed(
                    &ctx,
                    &req,
                    req.source_title
                        .as_deref()
                        .unwrap_or(&src_file_name),
                    &reason,
                    &offending_file,
                )
                .await;
                return Err(CoreError::validation(
                    format!("Import blocked by hygiene policy: {reason} ({offending_file})"),
                    Some("source_path"),
                ));
            }
            HygieneVerdict::PackedArchiveOnly => {
                self.record_import_failed(
                    &ctx,
                    &req,
                    req.source_title
                        .as_deref()
                        .unwrap_or(&src_file_name),
                    "packed_archive_only",
                    &src_str,
                )
                .await;
                return Err(CoreError::validation(
                    format!("Import blocked by hygiene policy: packed archive requires extraction ({src_str})"),
                    Some("source_path"),
                ));
            }
        }

        let ep_ids_raw: Vec<i64> = req
            .episode_ids
            .iter()
            .map(|e| e.as_i64())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let matched_episodes = if ctx.media_item.media_type == "movie" {
            if !ep_ids_raw.is_empty() {
                return Err(CoreError::validation(
                    "Movie imports cannot specify episode_ids",
                    Some("episode_ids"),
                ));
            }
            Vec::new()
        } else {
            if ep_ids_raw.is_empty() {
                return Err(CoreError::validation(
                    "Series/anime imports must specify at least one episode_id",
                    Some("episode_ids"),
                ));
            }
            let by_id: HashMap<i64, &episodes::Model> =
                ctx.item_episodes.iter().map(|e| (e.id, e)).collect();
            let mut matched = Vec::with_capacity(ep_ids_raw.len());
            for eid in &ep_ids_raw {
                let Some(ep) = by_id.get(eid) else {
                    return Err(CoreError::validation(
                        format!(
                            "Episode {} does not belong to media item {}",
                            eid, ctx.media_item.id
                        ),
                        Some("episode_ids"),
                    ));
                };
                matched.push((*ep).clone());
            }
            matched.sort_by_key(|e| (e.season_number, e.episode_number, e.id));
            matched
        };

        let profile = match ctx.target.quality_profile_id {
            Some(pid) => Some(
                self.quality
                    .get_domain_profile(QualityProfileId::new(pid))
                    .await?,
            ),
            None => None,
        };
        let ruleset = self.quality.compiled_ruleset().await?;

        let probed = if cfg.use_ffprobe {
            self.prober.probe_file(&req.source_path).await
        } else {
            None
        };

        let orig_name = req
            .source_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&src_file_name);
        let meta = extract_file_metadata(
            &src_file_name,
            Some(orig_name),
            size_bytes,
            ctx.media_item.runtime_mins,
            ctx.media_item.original_language.as_deref(),
            probed.as_ref(),
            profile.as_ref(),
            Some(ruleset.as_ref()),
        );

        let naming_ctx = build_naming_context(
            &ctx,
            &matched_episodes,
            &meta,
            Some(orig_name),
        );
        let ext = req
            .source_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mkv");
        let proposed_rel = render_relative_path(
            &cfg,
            &ctx,
            &matched_episodes,
            &naming_ctx,
            ext,
        );

        let root_path = PathBuf::from(&ctx.root_folder.path);
        let target_dir = resolve_target_dir(&root_path, &ctx.target.folder_path)?;

        let req_ep_set: HashSet<i64> = ep_ids_raw.iter().copied().collect();
        let superseded_files: Vec<&media_files::Model> = if req.replace_existing {
            if ctx.media_item.media_type == "movie" {
                ctx.existing_files.iter().collect()
            } else {
                ctx.existing_files
                    .iter()
                    .filter(|f| {
                        ctx.file_ep_map.get(&f.id).is_some_and(|eps| {
                            !eps.is_empty() && eps.iter().all(|id| req_ep_set.contains(id))
                        })
                    })
                    .collect()
            }
        } else {
            Vec::new()
        };

        let superseded_paths_abs: HashSet<PathBuf> = superseded_files
            .iter()
            .filter_map(|f| ensure_within_root(&root_path, &target_dir.join(&f.relative_path)).ok())
            .collect();
        let replaced_abs_paths: Vec<PathBuf> = superseded_paths_abs.iter().cloned().collect();

        let (dest_abs, final_rel_path) = resolve_non_colliding_destination(
            &root_path,
            &target_dir,
            &proposed_rel,
            &req.source_path,
            &superseded_paths_abs,
        )?;

        let transfer_mode = match req.mode {
            ImportMode::Auto => {
                if cfg.use_hardlinks {
                    TransferMode::HardlinkOrCopy
                } else {
                    TransferMode::Move
                }
            }
            ImportMode::HardlinkOrCopy => TransferMode::HardlinkOrCopy,
            ImportMode::Copy => TransferMode::Copy,
            ImportMode::Move => TransferMode::Move,
        };

        let source_path_clone = req.source_path.clone();
        let dest_abs_clone = dest_abs.clone();
        let cfg_clone = cfg.clone();
        let compiled_hygiene_clone = compiled_hygiene.clone();
        let disk_transfer = tokio::task::spawn_blocking(move || {
            transfer_primary_and_sidecars(
                &source_path_clone,
                &dest_abs_clone,
                &target_dir,
                transfer_mode,
                &cfg_clone,
                &compiled_hygiene_clone,
                &superseded_paths_abs,
            )
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("Disk transfer task panicked: {e}")))??;

        let is_upgrade = !superseded_files.is_empty();
        let superseded_ids: Vec<i64> = superseded_files.iter().map(|f| f.id).collect();
        let replaced_rel_paths: Vec<String> = superseded_files
            .iter()
            .map(|f| f.relative_path.clone())
            .collect();
        let primary_episode_id = matched_episodes.first().map(|e| e.id);
        let dest_parent_str = dest_abs
            .parent()
            .unwrap_or(dest_abs.as_path())
            .to_string_lossy()
            .to_string();

        let now = Utc::now().fixed_offset();
        let tx_res = self
            .db
            .write_tx(|tx| {
                let target_id = ctx.target.id;
                let media_item_id = ctx.media_item.id;
                let library_id = ctx.target.library_id;
                let item_title = ctx.media_item.title.clone();
                let final_rel_path = final_rel_path.clone();
                let ep_ids_raw = ep_ids_raw.clone();
                let superseded_ids = superseded_ids.clone();
                let replaced_rel_paths = replaced_rel_paths.clone();
                let extra_rel_paths = disk_transfer.extra_rel_paths.clone();
                let meta = meta.clone();
                let edition_clean = naming_ctx.edition.clone();
                let orig_name_clean = clean_opt_len(Some(orig_name.to_string()), 512);
                let req_source_title = clean_opt_len(req.source_title.clone(), 512)
                    .unwrap_or_else(|| src_file_name.chars().take(512).collect());
                let protocol_str = req.protocol.map(|p| p.as_str().to_string());
                let indexer_name = clean_opt_len(req.indexer_name.clone(), 128);
                let client_name = clean_opt_len(req.download_client_name.clone(), 128);
                let tracked_download_id = req.tracked_download_id.map(TrackedDownloadId::as_i64);
                let profile = profile.clone();
                let ruleset = Arc::clone(&ruleset);
                let dest_parent_str = dest_parent_str.clone();
                let outcome = disk_transfer.outcome;
                Box::pin(async move {
                    let existing_same = media_files::Entity::find()
                        .filter(media_files::Column::VersionTargetId.eq(target_id))
                        .filter(media_files::Column::RelativePath.eq(&final_rel_path))
                        .one(tx)
                        .await?;

                    let saved = if let Some(row) = existing_same {
                        let mut active: media_files::ActiveModel = row.into();
                        active.size_bytes = Set(size_bytes);
                        active.resolution = Set(clean_opt_len(meta.resolution.clone(), 32));
                        active.video_codec = Set(clean_opt_len(meta.video_codec.clone(), 32));
                        active.hdr_format = Set(clean_opt_len(meta.hdr_format.clone(), 32));
                        active.audio_codec = Set(clean_opt_len(meta.audio_codec.clone(), 32));
                        active.audio_channels = Set(clean_opt_len(meta.audio_channels.clone(), 16));
                        active.audio_languages =
                            Set(clean_opt_len(meta.audio_languages_csv.clone(), 255));
                        active.subtitle_languages =
                            Set(clean_opt_len(meta.subtitle_languages_csv.clone(), 255));
                        active.release_group = Set(clean_opt_len(meta.release_group.clone(), 64));
                        active.quality_source = Set(clean_opt_len(meta.quality_source.clone(), 32));
                        active.quality_tier = Set(clean_opt_len(meta.quality_tier.clone(), 64));
                        active.custom_format_score = Set(meta.custom_format_score);
                        active.edition = Set(clean_opt_len(edition_clean, 128));
                        active.original_filename = Set(orig_name_clean);
                        active.media_info_json = Set(meta.media_info_json.clone());
                        active.update(tx).await?
                    } else {
                        media_files::ActiveModel {
                            version_target_id: Set(target_id),
                            relative_path: Set(final_rel_path.clone()),
                            size_bytes: Set(size_bytes),
                            part_number: Set(None),
                            resolution: Set(clean_opt_len(meta.resolution.clone(), 32)),
                            video_codec: Set(clean_opt_len(meta.video_codec.clone(), 32)),
                            hdr_format: Set(clean_opt_len(meta.hdr_format.clone(), 32)),
                            audio_codec: Set(clean_opt_len(meta.audio_codec.clone(), 32)),
                            audio_channels: Set(clean_opt_len(meta.audio_channels.clone(), 16)),
                            audio_languages: Set(clean_opt_len(
                                meta.audio_languages_csv.clone(),
                                255,
                            )),
                            subtitle_languages: Set(clean_opt_len(
                                meta.subtitle_languages_csv.clone(),
                                255,
                            )),
                            release_group: Set(clean_opt_len(meta.release_group.clone(), 64)),
                            quality_source: Set(clean_opt_len(meta.quality_source.clone(), 32)),
                            quality_tier: Set(clean_opt_len(meta.quality_tier.clone(), 64)),
                            custom_format_score: Set(meta.custom_format_score),
                            edition: Set(clean_opt_len(edition_clean, 128)),
                            original_filename: Set(orig_name_clean),
                            media_info_json: Set(meta.media_info_json.clone()),
                            discovered_at: Set(now),
                            ..Default::default()
                        }
                        .insert(tx)
                        .await?
                    };

                    media_file_episodes::Entity::delete_many()
                        .filter(media_file_episodes::Column::MediaFileId.eq(saved.id))
                        .exec(tx)
                        .await?;
                    for eid in &ep_ids_raw {
                        media_file_episodes::ActiveModel {
                            media_file_id: Set(saved.id),
                            episode_id: Set(*eid),
                        }
                        .insert(tx)
                        .await?;
                    }

                    let delete_ids: Vec<i64> = superseded_ids
                        .into_iter()
                        .filter(|&id| id != saved.id)
                        .collect();
                    if !delete_ids.is_empty() {
                        media_files::Entity::delete_many()
                            .filter(media_files::Column::Id.is_in(delete_ids))
                            .exec(tx)
                            .await?;
                    }

                    recompute_target_rollups(
                        tx,
                        VersionTargetId::new(target_id),
                        profile.as_ref(),
                        Some(ruleset.as_ref()),
                    )
                    .await?;

                    let event_type = if is_upgrade {
                        ActivityEventType::Upgraded
                    } else {
                        ActivityEventType::Imported
                    };
                    let details_json = json!({
                        "relative_path": final_rel_path,
                        "transfer_outcome": outcome,
                        "replaced_files": replaced_rel_paths,
                        "extra_files": extra_rel_paths,
                        "size_bytes": size_bytes,
                    })
                    .to_string();

                    let history_row = activity_history::ActiveModel {
                        event_type: Set(event_type.as_str().to_string()),
                        media_item_id: Set(Some(media_item_id)),
                        version_target_id: Set(Some(target_id)),
                        episode_id: Set(primary_episode_id),
                        tracked_download_id: Set(tracked_download_id),
                        source_title: Set(req_source_title.clone()),
                        quality: Set(clean_opt_len(meta.quality_tier.clone(), 64)),
                        custom_format_score: Set(meta.custom_format_score),
                        protocol: Set(protocol_str),
                        indexer_name: Set(indexer_name),
                        download_client_name: Set(client_name),
                        details_json: Set(details_json),
                        created_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await?;

                    OutboxDispatcher::enqueue_in_tx(
                        tx,
                        OutboxEventInput {
                            topic: OUTBOX_TOPIC_MEDIA_SERVER_REFRESH.to_string(),
                            dedup_key: Some(format!("refresh:{dest_parent_str}")),
                            payload: json!({
                                "library_id": LibraryId::new(library_id),
                                "media_item_id": MediaItemId::new(media_item_id),
                                "version_target_id": VersionTargetId::new(target_id),
                                "path": dest_parent_str,
                            }),
                        },
                    )
                    .await?;

                    OutboxDispatcher::enqueue_in_tx(
                        tx,
                        OutboxEventInput {
                            topic: OUTBOX_TOPIC_NOTIFICATION_DISPATCH.to_string(),
                            dedup_key: None,
                            payload: json!({
                                "event": if is_upgrade { "on_upgrade" } else { "on_import" },
                                "media_item_id": MediaItemId::new(media_item_id),
                                "version_target_id": VersionTargetId::new(target_id),
                                "title": item_title,
                                "source_title": req_source_title,
                                "quality": meta.quality_tier,
                                "is_upgrade": is_upgrade,
                                "relative_path": final_rel_path,
                            }),
                        },
                    )
                    .await?;

                    Ok::<_, CoreError>((saved, ActivityHistoryId::new(history_row.id)))
                })
            })
            .await;

        let (saved_row, history_id) = match tx_res {
            Ok(pair) => pair,
            Err(err) => {
                let rollback_outcome = disk_transfer.outcome;
                let dest_rollback = dest_abs.clone();
                let extra_rollback = disk_transfer.extra_abs_paths.clone();
                let backup_rollback = disk_transfer.same_path_backup.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if rollback_outcome != TransferOutcome::AlreadyInPlace {
                        let _ = std::fs::remove_file(&dest_rollback);
                    }
                    for extra in extra_rollback {
                        let _ = std::fs::remove_file(extra);
                    }
                    if let Some((bak, orig)) = backup_rollback
                        && bak.exists()
                    {
                        let _ = std::fs::rename(bak, orig);
                    }
                })
                .await;
                return Err(err);
            }
        };

        // Post-commit old-file retirement (only after DB transaction succeeded cleanly).
        let cfg_retire = cfg.clone();
        let root_retire = root_path.clone();
        let same_path_backup = disk_transfer.same_path_backup;
        let dest_abs_retire = dest_abs.clone();
        let retired = tokio::task::spawn_blocking(move || {
            let mut recycled = Vec::new();
            let recycle_bin = cfg_retire.recycle_bin_path.as_deref().map(PathBuf::from);
            if let Some((bak_path, orig_path)) = same_path_backup
                && bak_path.exists()
            {
                if let Some(ref bin) = recycle_bin {
                    if let Ok(rec_path) =
                        move_to_recycle_bin_as(&bak_path, &orig_path, &root_retire, bin)
                    {
                        recycled.push(rec_path);
                    }
                } else {
                    let _ = std::fs::remove_file(&bak_path);
                }
            }
            for old_path in replaced_abs_paths {
                if old_path == dest_abs_retire || !old_path.exists() {
                    continue;
                }
                if let Some(ref bin) = recycle_bin {
                    if let Ok(rec_path) = move_to_recycle_bin(&old_path, &root_retire, bin) {
                        recycled.push(rec_path);
                    }
                } else {
                    let _ = std::fs::remove_file(&old_path);
                }
                if cfg_retire.delete_empty_folders
                    && let Some(parent) = old_path.parent()
                {
                    prune_empty_dirs_up_to(parent, &root_retire);
                }
            }
            recycled
        })
        .await
        .unwrap_or_default();

        self.events.publish(DomainEvent::MediaUpdated {
            media_item_id: MediaItemId::new(ctx.media_item.id),
            reason: if is_upgrade {
                "media.upgraded".to_string()
            } else {
                "media.imported".to_string()
            },
        });

        if let Some(td_id) = req.tracked_download_id {
            self.events.publish(DomainEvent::DownloadImported {
                tracked_download_id: td_id,
                media_item_id: Some(MediaItemId::new(ctx.media_item.id)),
                title: ctx.media_item.title.clone(),
                is_upgrade,
            });
        }

        let media_file = model_to_media_file_view(
            saved_row,
            ep_ids_raw.into_iter().map(EpisodeId::new).collect(),
        );

        Ok(ImportFileResult {
            media_file,
            destination_path: dest_abs,
            relative_path: final_rel_path,
            transfer_outcome: disk_transfer.outcome,
            is_upgrade,
            replaced_files: replaced_rel_paths,
            recycled_paths: retired,
            extra_files_imported: disk_transfer.extra_rel_paths,
            activity_history_id: history_id,
        })
    }

    pub async fn preview_organize(
        &self,
        target_id: VersionTargetId,
    ) -> Result<Vec<OrganizePreviewItem>, CoreError> {
        let mut cfg = load_media_management_config(&self.config_store).await?;
        // Organize explicitly previews template formatting even if auto-rename on import is disabled.
        cfg.rename_movies = true;
        cfg.rename_episodes = true;

        let ctx = self.load_target_context(target_id).await?;
        let profile = match ctx.target.quality_profile_id {
            Some(pid) => Some(
                self.quality
                    .get_domain_profile(QualityProfileId::new(pid))
                    .await?,
            ),
            None => None,
        };
        let ruleset = self.quality.compiled_ruleset().await?;

        let ep_map: HashMap<i64, &episodes::Model> =
            ctx.item_episodes.iter().map(|e| (e.id, e)).collect();

        let mut used_proposals: HashSet<String> = HashSet::new();
        let mut items = Vec::with_capacity(ctx.existing_files.len());

        for file in &ctx.existing_files {
            let mut matched_eps: Vec<episodes::Model> = ctx
                .file_ep_map
                .get(&file.id)
                .into_iter()
                .flatten()
                .filter_map(|eid| ep_map.get(eid).copied().cloned())
                .collect();
            matched_eps.sort_by_key(|e| (e.season_number, e.episode_number, e.id));

            let probed: Option<ProbedMediaInfo> = file
                .media_info_json
                .as_deref()
                .and_then(|raw| serde_json::from_str(raw).ok());
            let fallback_name = file
                .original_filename
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&file.relative_path);

            let meta = extract_file_metadata(
                &file.relative_path,
                Some(fallback_name),
                file.size_bytes,
                ctx.media_item.runtime_mins,
                ctx.media_item.original_language.as_deref(),
                probed.as_ref(),
                profile.as_ref(),
                Some(ruleset.as_ref()),
            );

            let naming_ctx = build_naming_context(
                &ctx,
                &matched_eps,
                &meta,
                file.original_filename.as_deref().or(Some(&file.relative_path)),
            );
            let ext = Path::new(&file.relative_path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("mkv");

            let base_rel = render_relative_path(
                &cfg,
                &ctx,
                &matched_eps,
                &naming_ctx,
                ext,
            );
            let proposed = ensure_unique_relative_in_set(&base_rel, &mut used_proposals);
            let changed = proposed != file.relative_path;

            items.push(OrganizePreviewItem {
                media_file_id: MediaFileId::new(file.id),
                current_relative_path: file.relative_path.clone(),
                proposed_relative_path: proposed,
                changed,
            });
        }

        Ok(items)
    }

    pub async fn apply_organize(
        &self,
        target_id: VersionTargetId,
    ) -> Result<OrganizeApplyReport, CoreError> {
        let cfg = load_media_management_config(&self.config_store).await?;
        if cfg.read_only_mode {
            return Err(CoreError::Forbidden(
                "Read-Only Safe Mode is enabled; organize renames are blocked".to_string(),
            ));
        }

        let preview = self.preview_organize(target_id).await?;
        let ctx = self.load_target_context(target_id).await?;
        let root_path = PathBuf::from(&ctx.root_folder.path);
        let target_dir = resolve_target_dir(&root_path, &ctx.target.folder_path)?;

        let mut renamed_count = 0usize;
        let mut skipped_count = 0usize;

        for item in &preview {
            if !item.changed {
                continue;
            }

            let src_abs = ensure_within_root(
                &root_path,
                &target_dir.join(&item.current_relative_path),
            )?;
            let dest_abs = ensure_within_root(
                &root_path,
                &target_dir.join(&item.proposed_relative_path),
            )?;

            if !src_abs.exists() {
                skipped_count += 1;
                continue;
            }

            // Skip overwriting an unrelated file at destination unless case-only rename of same file.
            let is_case_only_same = match (
                std::fs::canonicalize(&src_abs),
                std::fs::canonicalize(&dest_abs),
            ) {
                (Ok(sc), Ok(dc)) => sc == dc,
                _ => false,
            };
            if dest_abs.exists() && !is_case_only_same {
                skipped_count += 1;
                continue;
            }

            let src_clone = src_abs.clone();
            let dest_clone = dest_abs.clone();
            let cfg_clone = cfg.clone();
            tokio::task::spawn_blocking(move || {
                let perms = cfg_clone
                    .set_permissions
                    .then_some((cfg_clone.chmod_folder.as_str(), cfg_clone.chmod_file.as_str()));
                atomic_transfer_file(&src_clone, &dest_clone, TransferMode::Move, perms)
            })
            .await
            .map_err(|e| CoreError::Internal(anyhow::anyhow!("Organize rename panicked: {e}")))??;

            let now = Utc::now().fixed_offset();
            let dest_parent_str = dest_abs
                .parent()
                .unwrap_or(dest_abs.as_path())
                .to_string_lossy()
                .to_string();

            let db_res = self
                .db
                .write_tx(|tx| {
                    let media_file_id = item.media_file_id.as_i64();
                    let new_rel = item.proposed_relative_path.clone();
                    let old_rel = item.current_relative_path.clone();
                    let target_id_i64 = ctx.target.id;
                    let media_item_id = ctx.media_item.id;
                    let library_id = ctx.target.library_id;
                    let dest_parent_str = dest_parent_str.clone();
                    Box::pin(async move {
                        let Some(file_row) = media_files::Entity::find_by_id(media_file_id)
                            .one(tx)
                            .await?
                        else {
                            return Ok::<(), CoreError>(());
                        };
                        let title = file_row
                            .original_filename
                            .clone()
                            .unwrap_or_else(|| new_rel.clone());
                        let quality = file_row.quality_tier.clone();
                        let cf_score = file_row.custom_format_score;

                        let mut active: media_files::ActiveModel = file_row.into();
                        active.relative_path = Set(new_rel.clone());
                        active.update(tx).await?;

                        activity_history::ActiveModel {
                            event_type: Set(ActivityEventType::Relocated.as_str().to_string()),
                            media_item_id: Set(Some(media_item_id)),
                            version_target_id: Set(Some(target_id_i64)),
                            episode_id: Set(None),
                            tracked_download_id: Set(None),
                            source_title: Set(title.chars().take(512).collect()),
                            quality: Set(quality),
                            custom_format_score: Set(cf_score),
                            protocol: Set(None),
                            indexer_name: Set(None),
                            download_client_name: Set(None),
                            details_json: Set(
                                json!({
                                    "from": old_rel,
                                    "to": new_rel,
                                })
                                .to_string(),
                            ),
                            created_at: Set(now),
                            ..Default::default()
                        }
                        .insert(tx)
                        .await?;

                        OutboxDispatcher::enqueue_in_tx(
                            tx,
                            OutboxEventInput {
                                topic: OUTBOX_TOPIC_MEDIA_SERVER_REFRESH.to_string(),
                                dedup_key: Some(format!("refresh:{dest_parent_str}")),
                                payload: json!({
                                    "library_id": LibraryId::new(library_id),
                                    "media_item_id": MediaItemId::new(media_item_id),
                                    "version_target_id": VersionTargetId::new(target_id_i64),
                                    "path": dest_parent_str,
                                }),
                            },
                        )
                        .await?;

                        Ok(())
                    })
                })
                .await;

            if let Err(err) = db_res {
                // Roll back the disk move if DB update fails.
                let src_rollback = src_abs.clone();
                let dest_rollback = dest_abs.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = std::fs::rename(dest_rollback, src_rollback);
                })
                .await;
                return Err(err);
            }

            if cfg.delete_empty_folders
                && let Some(old_parent) = src_abs.parent()
            {
                let old_parent_buf = old_parent.to_path_buf();
                let root_buf = root_path.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    prune_empty_dirs_up_to(&old_parent_buf, &root_buf);
                })
                .await;
            }

            renamed_count += 1;
        }

        if renamed_count > 0 {
            self.events.publish(DomainEvent::MediaUpdated {
                media_item_id: MediaItemId::new(ctx.media_item.id),
                reason: "media.organized".to_string(),
            });
        }

        Ok(OrganizeApplyReport {
            target_id,
            renamed_count,
            skipped_count,
            items: preview,
        })
    }

    pub async fn cleanup_recycle_bin(&self) -> Result<RecycleBinCleanupSummary, CoreError> {
        let cfg = load_media_management_config(&self.config_store).await?;
        if cfg.read_only_mode {
            return Err(CoreError::Forbidden(
                "Read-Only Safe Mode is enabled; recycle bin cleanup is blocked".to_string(),
            ));
        }
        let Some(bin_path) = cfg.recycle_bin_path else {
            return Ok(RecycleBinCleanupSummary::default());
        };
        let cleanup_days = cfg.recycle_bin_cleanup_days;
        let path_buf = PathBuf::from(bin_path);
        tokio::task::spawn_blocking(move || cleanup_expired_recycle_bin(&path_buf, cleanup_days))
            .await
            .map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Recycle bin cleanup task panicked: {e}"))
            })?
    }

    async fn load_target_context(
        &self,
        target_id: VersionTargetId,
    ) -> Result<TargetImportContext, CoreError> {
        let conn = self.db.read().conn();
        let target = version_targets::Entity::find_by_id(target_id.as_i64())
            .one(conn)
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Version target {} not found", target_id.as_i64()))
            })?;
        let root_folder = root_folders::Entity::find_by_id(target.root_folder_id)
            .one(conn)
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Root folder {} not found", target.root_folder_id))
            })?;
        let media_item = media_items::Entity::find_by_id(target.media_item_id)
            .one(conn)
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Media item {} not found", target.media_item_id))
            })?;
        let series_detail = if media_item.media_type != "movie" {
            series_details::Entity::find_by_id(media_item.id)
                .one(conn)
                .await?
        } else {
            None
        };
        let external_ids = media_external_ids::Entity::find()
            .filter(media_external_ids::Column::MediaItemId.eq(media_item.id))
            .all(conn)
            .await?;
        let item_episodes = if media_item.media_type != "movie" {
            episodes::Entity::find()
                .filter(episodes::Column::MediaItemId.eq(media_item.id))
                .order_by_asc(episodes::Column::SeasonNumber)
                .order_by_asc(episodes::Column::EpisodeNumber)
                .all(conn)
                .await?
        } else {
            Vec::new()
        };
        let existing_files = media_files::Entity::find()
            .filter(media_files::Column::VersionTargetId.eq(target.id))
            .order_by_asc(media_files::Column::Id)
            .all(conn)
            .await?;
        let mut file_ep_map: HashMap<i64, Vec<i64>> = HashMap::new();
        if !existing_files.is_empty() {
            let fids: Vec<i64> = existing_files.iter().map(|f| f.id).collect();
            let joins = media_file_episodes::Entity::find()
                .filter(media_file_episodes::Column::MediaFileId.is_in(fids))
                .all(conn)
                .await?;
            for j in joins {
                file_ep_map
                    .entry(j.media_file_id)
                    .or_default()
                    .push(j.episode_id);
            }
        }
        let sibling_target_count = version_targets::Entity::find()
            .filter(version_targets::Column::MediaItemId.eq(media_item.id))
            .count(conn)
            .await?;

        Ok(TargetImportContext {
            target,
            root_folder,
            media_item,
            series_detail,
            external_ids,
            item_episodes,
            existing_files,
            file_ep_map,
            sibling_target_count,
        })
    }

    async fn record_import_failed(
        &self,
        ctx: &TargetImportContext,
        req: &ImportFileRequest,
        source_title: &str,
        reason: &str,
        offending_file: &str,
    ) {
        let now = Utc::now().fixed_offset();
        let target_id = ctx.target.id;
        let media_item_id = ctx.media_item.id;
        let tracked_download_id = req.tracked_download_id.map(TrackedDownloadId::as_i64);
        let source_title: String = source_title.trim().chars().take(512).collect();
        let protocol = req.protocol.map(|p| p.as_str().to_string());
        let indexer_name = clean_opt_len(req.indexer_name.clone(), 128);
        let client_name = clean_opt_len(req.download_client_name.clone(), 128);
        let details_json = json!({
            "reason": reason,
            "offending_file": offending_file,
        })
        .to_string();

        let _ = self
            .db
            .write_tx(|tx| {
                let source_title = source_title.clone();
                let protocol = protocol.clone();
                let indexer_name = indexer_name.clone();
                let client_name = client_name.clone();
                let details_json = details_json.clone();
                Box::pin(async move {
                    activity_history::ActiveModel {
                        event_type: Set(ActivityEventType::ImportFailed.as_str().to_string()),
                        media_item_id: Set(Some(media_item_id)),
                        version_target_id: Set(Some(target_id)),
                        episode_id: Set(None),
                        tracked_download_id: Set(tracked_download_id),
                        source_title: Set(source_title),
                        quality: Set(None),
                        custom_format_score: Set(None),
                        protocol: Set(protocol),
                        indexer_name: Set(indexer_name),
                        download_client_name: Set(client_name),
                        details_json: Set(details_json),
                        created_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await?;
                    Ok::<_, CoreError>(())
                })
            })
            .await;
    }
}

pub struct RecycleBinCleanupJobHandler;

#[async_trait]
impl JobHandler for RecycleBinCleanupJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        ctx.report_progress(0, 1, Some("Cleaning up recycle bin".to_string()))
            .await?;
        let summary = ctx.runtime.importer.cleanup_recycle_bin().await?;
        ctx.report_progress(
            1,
            1,
            Some(format!(
                "Removed {} expired file(s), freed {} byte(s)",
                summary.deleted_files, summary.freed_bytes
            )),
        )
        .await?;
        Ok(Some(json!({
            "summary": summary,
            "message": format!(
                "Removed {} expired recycle bin file(s)",
                summary.deleted_files
            ),
        })))
    }
}

struct DiskTransferResult {
    outcome: TransferOutcome,
    extra_rel_paths: Vec<String>,
    extra_abs_paths: Vec<PathBuf>,
    same_path_backup: Option<(PathBuf, PathBuf)>,
}

fn transfer_primary_and_sidecars(
    source_path: &Path,
    dest_abs: &Path,
    target_dir: &Path,
    mode: TransferMode,
    cfg: &MediaManagementConfig,
    hygiene: &CompiledHygienePolicy,
    superseded_paths: &HashSet<PathBuf>,
) -> Result<DiskTransferResult, CoreError> {
    let perms = cfg
        .set_permissions
        .then_some((cfg.chmod_folder.as_str(), cfg.chmod_file.as_str()));

    let is_same_file_in_place = match (
        std::fs::canonicalize(source_path),
        std::fs::canonicalize(dest_abs),
    ) {
        (Ok(sc), Ok(dc)) => sc == dc,
        _ => false,
    };

    let mut same_path_backup: Option<(PathBuf, PathBuf)> = None;
    if !is_same_file_in_place
        && dest_abs.exists()
        && let Ok(dest_canon) = std::fs::canonicalize(dest_abs)
        && superseded_paths.contains(&dest_canon)
        && let Some(parent) = dest_abs.parent()
    {
        let bak = parent.join(format!(".marquee-bak-{}", Uuid::new_v4().simple()));
        std::fs::rename(dest_abs, &bak).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!(
                "Failed staging backup of superseded file '{}': {e}",
                dest_abs.display()
            ))
        })?;
        same_path_backup = Some((bak, dest_abs.to_path_buf()));
    }

    let outcome = match atomic_transfer_file(source_path, dest_abs, mode, perms) {
        Ok(o) => o,
        Err(err) => {
            if let Some((bak, orig)) = &same_path_backup
                && bak.exists()
            {
                let _ = std::fs::rename(bak, orig);
            }
            return Err(err);
        }
    };

    let mut extra_rel_paths = Vec::new();
    let mut extra_abs_paths = Vec::new();
    if cfg.import_extra_files
        && outcome != TransferOutcome::AlreadyInPlace
        && !cfg.extra_file_extensions.is_empty()
        && let (Some(src_dir), Some(src_stem), Some(dest_dir), Some(dest_stem)) = (
            source_path.parent(),
            source_path.file_stem().and_then(|s| s.to_str()),
            dest_abs.parent(),
            dest_abs.file_stem().and_then(|s| s.to_str()),
        )
    {
        let prefix = format!("{src_stem}.");
        let prefix_lower = prefix.to_ascii_lowercase();
        let allowed_exts: HashSet<String> = cfg
            .extra_file_extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();

        if let Ok(entries) = std::fs::read_dir(src_dir) {
            for entry in entries.filter_map(Result::ok) {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() || !ft.is_file() {
                    continue;
                }
                let extra_src = entry.path();
                if extra_src == source_path {
                    continue;
                }
                let Some(name) = extra_src.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !name.to_ascii_lowercase().starts_with(&prefix_lower) {
                    continue;
                }
                let Some(ext) = extra_src.extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                if !allowed_exts.contains(&ext.to_ascii_lowercase()) {
                    continue;
                }
                let src_str_lossy = source_path.to_string_lossy();
                let extra_src_str = extra_src.to_string_lossy();
                if matches!(
                    hygiene.inspect(&[src_str_lossy.as_ref(), extra_src_str.as_ref()]),
                    HygieneVerdict::Blocked { .. }
                ) {
                    continue;
                }

                let suffix = &name[prefix.len()..];
                let dest_extra_name = format!("{dest_stem}.{suffix}");
                let dest_extra = dest_dir.join(&dest_extra_name);
                if atomic_transfer_file(&extra_src, &dest_extra, mode, perms).is_ok() {
                    if let Ok(rel) = dest_extra.strip_prefix(target_dir)
                        && let Ok(rel_norm) = normalize_rel_path(rel)
                    {
                        extra_rel_paths.push(rel_norm);
                    }
                    extra_abs_paths.push(dest_extra);
                }
            }
        }
    }

    Ok(DiskTransferResult {
        outcome,
        extra_rel_paths,
        extra_abs_paths,
        same_path_backup,
    })
}

fn resolve_non_colliding_destination(
    root_path: &Path,
    target_dir: &Path,
    proposed_rel: &str,
    source_path: &Path,
    superseded_paths: &HashSet<PathBuf>,
) -> Result<(PathBuf, String), CoreError> {
    let initial_abs = ensure_within_root(root_path, &target_dir.join(proposed_rel))?;
    if !initial_abs.exists() {
        return Ok((initial_abs, proposed_rel.to_string()));
    }

    if let (Ok(sc), Ok(dc)) = (
        std::fs::canonicalize(source_path),
        std::fs::canonicalize(&initial_abs),
    ) && (sc == dc || superseded_paths.contains(&dc))
    {
        return Ok((initial_abs, proposed_rel.to_string()));
    }

    let rel_path = Path::new(proposed_rel);
    let parent = rel_path.parent();
    let stem = rel_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let ext = rel_path.extension().and_then(|e| e.to_str());

    for n in 2..=99 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let candidate_rel_buf = match parent {
            Some(p) if !p.as_os_str().is_empty() => p.join(&candidate_name),
            _ => PathBuf::from(&candidate_name),
        };
        let candidate_rel = normalize_rel_path(&candidate_rel_buf)?;
        let candidate_abs = ensure_within_root(root_path, &target_dir.join(&candidate_rel))?;
        if !candidate_abs.exists() {
            return Ok((candidate_abs, candidate_rel));
        }
    }

    Err(CoreError::Conflict(format!(
        "Too many filename collisions at '{}'",
        initial_abs.display()
    )))
}

fn ensure_unique_relative_in_set(base_rel: &str, used: &mut HashSet<String>) -> String {
    if used.insert(base_rel.to_string()) {
        return base_rel.to_string();
    }
    let rel_path = Path::new(base_rel);
    let parent = rel_path.parent();
    let stem = rel_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let ext = rel_path.extension().and_then(|e| e.to_str());
    for n in 2..=999 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let joined = match parent {
            Some(p) if !p.as_os_str().is_empty() => {
                format!("{}/{name}", p.to_string_lossy().replace('\\', "/"))
            }
            _ => name,
        };
        if used.insert(joined.clone()) {
            return joined;
        }
    }
    base_rel.to_string()
}

fn build_naming_context(
    ctx: &TargetImportContext,
    matched_episodes: &[episodes::Model],
    meta: &ExtractedFileMetadata,
    original_filename: Option<&str>,
) -> NamingContext {
    let mut tmdb_id = None;
    let mut tvdb_id = None;
    let mut imdb_id = None;

    for ext in &ctx.external_ids {
        match ext.provider.as_str() {
            "tmdb_movie" | "tmdb_tv" => {
                if let Ok(id) = ext.external_id.parse::<i32>() {
                    tmdb_id = Some(id);
                }
            }
            "tvdb" => {
                if let Ok(id) = ext.external_id.parse::<i32>() {
                    tvdb_id = Some(id);
                }
            }
            "imdb" => {
                imdb_id = Some(ext.external_id.clone());
            }
            _ => {}
        }
    }

    let disambiguated_edition = ctx
        .target
        .edition
        .clone()
        .or_else(|| meta.edition.clone())
        .or_else(|| {
            if ctx.sibling_target_count > 1 && !ctx.target.label.eq_ignore_ascii_case("Default") {
                Some(ctx.target.label.clone())
            } else {
                None
            }
        });

    let primary_ep = matched_episodes.first();
    let ep_nums: Vec<i32> = matched_episodes.iter().map(|e| e.episode_number).collect();

    NamingContext {
        title: ctx.media_item.title.clone(),
        year: ctx.media_item.year,
        tmdb_id,
        tvdb_id,
        imdb_id,
        edition: disambiguated_edition,
        season: primary_ep.map(|e| e.season_number),
        episode: primary_ep.map(|e| e.episode_number),
        episodes: ep_nums,
        absolute_episode: primary_ep.and_then(|e| e.absolute_number),
        episode_title: primary_ep.and_then(|e| e.title.clone()),
        air_date: primary_ep.and_then(|e| e.air_date.clone()),
        quality_source: meta.quality_source.clone(),
        resolution: meta.resolution.clone(),
        video_codec: meta.video_codec.clone(),
        video_bit_depth: meta.video_bit_depth,
        hdr_format: meta.hdr_format.clone(),
        audio_codec: meta.audio_codec.clone(),
        audio_channels: meta.audio_channels.clone(),
        audio_languages: meta.audio_languages.clone(),
        release_group: meta.release_group.clone(),
        custom_formats: meta.rename_custom_formats.clone(),
        original_filename: original_filename.map(str::to_string),
    }
}

fn render_relative_path(
    cfg: &MediaManagementConfig,
    ctx: &TargetImportContext,
    matched_episodes: &[episodes::Model],
    naming_ctx: &NamingContext,
    extension: &str,
) -> String {
    if ctx.media_item.media_type == "movie" {
        return render_movie_filename(cfg, naming_ctx, extension);
    }

    let kind = if ctx.media_item.media_type == "anime" {
        EpisodeFormatKind::Anime
    } else {
        match ctx
            .series_detail
            .as_ref()
            .map(|sd| sd.series_type.as_str())
        {
            Some("anime") => EpisodeFormatKind::Anime,
            Some("daily") => EpisodeFormatKind::Daily,
            _ => EpisodeFormatKind::Standard,
        }
    };

    let ep_filename = render_episode_filename(cfg, naming_ctx, kind, extension);
    let primary_season = matched_episodes.first().map(|e| e.season_number).unwrap_or(1);
    if ctx.target.use_season_folders {
        let season_folder = render_season_folder(cfg, primary_season);
        format!("{season_folder}/{ep_filename}")
    } else {
        ep_filename
    }
}

fn clean_opt_len(raw: Option<String>, max_len: usize) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(max_len).collect())
}

fn model_to_media_file_view(f: media_files::Model, episode_ids: Vec<EpisodeId>) -> MediaFileView {
    MediaFileView {
        id: MediaFileId::new(f.id),
        version_target_id: VersionTargetId::new(f.version_target_id),
        relative_path: f.relative_path,
        size_bytes: f.size_bytes,
        part_number: f.part_number,
        resolution: f.resolution,
        video_codec: f.video_codec,
        hdr_format: f.hdr_format,
        audio_codec: f.audio_codec,
        audio_channels: f.audio_channels,
        audio_languages: f.audio_languages,
        subtitle_languages: f.subtitle_languages,
        release_group: f.release_group,
        quality_source: f.quality_source,
        quality_tier: f.quality_tier,
        custom_format_score: f.custom_format_score,
        edition: f.edition,
        original_filename: f.original_filename,
        media_info_json: f.media_info_json,
        episode_ids,
        discovered_at: f.discovered_at.with_timezone(&Utc),
    }
}
