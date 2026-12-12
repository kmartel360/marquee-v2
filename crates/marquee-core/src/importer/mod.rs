mod import_flow;
mod jobs;
mod naming;
mod organize;
mod relocation;
mod transfer;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use marquee_db::DbPools;
use marquee_db::entities::{
    activity_history, episodes, media_external_ids, media_file_episodes, media_files, media_items,
    root_folders, series_details, version_targets,
};
use marquee_domain::hygiene::HygienePolicy;
use marquee_domain::naming::MediaManagementConfig;
use marquee_domain::{
    ActivityEventType, ActivityHistoryId, DownloadProtocol, EpisodeId, MediaFileId,
    TrackedDownloadId, VersionTargetId,
};
use marquee_integrations::mediainfo::MediaInfoProber;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, Set,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::config_store::ConfigStore;
use crate::error::CoreError;
use crate::events::EventBus;
use crate::media_fs::{
    RecycleBinCleanupSummary, TransferOutcome, cleanup_expired_recycle_bin, load_hygiene_policy,
    load_media_management_config, save_hygiene_policy, save_media_management_config,
};
use crate::quality::QualityService;
use crate::routing::RoutingService;
use crate::targets::MediaFileView;

pub use self::jobs::{OrganizeApplyJobHandler, RecycleBinCleanupJobHandler};
use self::naming::clean_opt_len;

pub const JOB_RECYCLE_BIN_CLEANUP: &str = "recycle_bin_cleanup";
pub const JOB_ORGANIZE_APPLY: &str = "organize_apply";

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

pub(super) struct TargetImportContext {
    pub(super) target: version_targets::Model,
    pub(super) root_folder: root_folders::Model,
    pub(super) media_item: media_items::Model,
    pub(super) series_detail: Option<series_details::Model>,
    pub(super) external_ids: Vec<media_external_ids::Model>,
    pub(super) item_episodes: Vec<episodes::Model>,
    pub(super) existing_files: Vec<media_files::Model>,
    pub(super) file_ep_map: HashMap<i64, Vec<i64>>,
    pub(super) sibling_target_count: u64,
}

#[derive(Clone)]
pub struct ImportService {
    pub(super) db: DbPools,
    pub(super) config_store: ConfigStore,
    pub(super) quality: QualityService,
    pub(super) events: EventBus,
    pub(super) prober: MediaInfoProber,
    pub(super) routing: Option<RoutingService>,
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
            routing: None,
        }
    }

    pub fn with_routing(mut self, routing: RoutingService) -> Self {
        self.routing = Some(routing);
        self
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

    pub(super) async fn load_target_context(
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
            for chunk in fids.chunks(250) {
                let joins = media_file_episodes::Entity::find()
                    .filter(media_file_episodes::Column::MediaFileId.is_in(chunk.to_vec()))
                    .all(conn)
                    .await?;
                for j in joins {
                    file_ep_map
                        .entry(j.media_file_id)
                        .or_default()
                        .push(j.episode_id);
                }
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

    pub(super) async fn record_import_failed(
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
