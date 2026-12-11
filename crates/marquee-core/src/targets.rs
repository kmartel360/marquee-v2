use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use marquee_domain::naming::MediaManagementConfig;
use marquee_domain::quality::QualityProfile;
use marquee_domain::{
    EpisodeId, ExternalIdProvider, ImportExclusionId, LibraryId, MediaFileId, MediaItemId,
    MediaType, MinimumAvailability, MonitorPreset, QualityProfileId, RootFolderId, SourceKind,
    TagId, VersionTargetId,
};
use sea_orm::sea_query::{Expr, ExprTrait, OnConflict, Query};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, DatabaseConnection, DatabaseTransaction, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set,
};
use serde::Serialize;

use marquee_db::entities::{
    episodes, import_exclusions, libraries, library_default_tags, media_external_ids,
    media_file_episodes, media_files, media_items, root_folders, tags, version_target_episodes,
    version_target_tags, version_targets,
};
use marquee_db::rollups::{
    load_domain_quality_profile_in_tx, recompute_target_rollups,
    recompute_target_rollups_with_options,
};
use marquee_db::{DbPools, PageRequest, Paginated};

use crate::catalog::evaluate_monitor_preset;
use crate::config_store::ConfigStore;
use crate::error::{CoreError, is_foreign_key_violation, is_unique_violation};
use crate::events::{DomainEvent, EventBus};
use crate::media_fs::{
    create_dir_all_with_perms, ensure_within_root, load_media_management_config,
    move_to_recycle_bin, prune_empty_dirs_up_to, resolve_target_dir,
};
use crate::quality::QualityService;

const MAX_BATCH_INPUT: usize = 500;
const CUTOFF_RECOMPUTE_CHUNK_SIZE: usize = 25;

#[derive(Debug, Clone, Serialize)]
pub struct VersionTargetSummary {
    pub id: VersionTargetId,
    pub media_item_id: MediaItemId,
    pub library_id: LibraryId,
    pub root_folder_id: RootFolderId,
    pub label: String,
    pub folder_path: String,
    pub quality_profile_id: Option<QualityProfileId>,
    pub monitored: bool,
    pub monitor_preset: MonitorPreset,
    pub edition: Option<String>,
    pub minimum_availability: MinimumAvailability,
    pub use_season_folders: bool,
    pub source_kind: SourceKind,
    pub file_count: i32,
    pub total_size_bytes: i64,
    pub monitored_episode_count: i32,
    pub available_episode_count: i32,
    pub missing_monitored_count: i32,
    pub best_resolution: Option<String>,
    pub best_hdr: Option<String>,
    pub cutoff_met: bool,
    pub tag_ids: Vec<TagId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TargetEpisodeView {
    pub episode_id: EpisodeId,
    pub season_number: i32,
    pub episode_number: i32,
    pub monitored: bool,
    pub has_file: bool,
    pub cutoff_met: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MediaFileView {
    pub id: MediaFileId,
    pub version_target_id: VersionTargetId,
    pub relative_path: String,
    pub size_bytes: i64,
    pub part_number: Option<i32>,
    pub resolution: Option<String>,
    pub video_codec: Option<String>,
    pub hdr_format: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<String>,
    pub audio_languages: Option<String>,
    pub subtitle_languages: Option<String>,
    pub release_group: Option<String>,
    pub quality_source: Option<String>,
    pub quality_tier: Option<String>,
    pub custom_format_score: Option<i32>,
    pub edition: Option<String>,
    pub original_filename: Option<String>,
    pub media_info_json: Option<String>,
    pub episode_ids: Vec<EpisodeId>,
    pub discovered_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VersionTargetDetail {
    pub summary: VersionTargetSummary,
    pub files: Vec<MediaFileView>,
    pub episodes: Vec<TargetEpisodeView>,
}

#[derive(Debug, Clone)]
pub struct CreateVersionTargetInput {
    pub media_item_id: MediaItemId,
    pub library_id: LibraryId,
    pub root_folder_id: RootFolderId,
    pub label: String,
    pub folder_path: String,
    pub quality_profile_id: Option<QualityProfileId>,
    pub monitored: bool,
    pub monitor_preset: MonitorPreset,
    pub edition: Option<String>,
    pub minimum_availability: MinimumAvailability,
    pub use_season_folders: bool,
    pub source_kind: SourceKind,
    pub tag_ids: Vec<TagId>,
    pub inherit_library_defaults: bool,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateVersionTargetInput {
    pub label: Option<String>,
    pub folder_path: Option<String>,
    pub root_folder_id: Option<RootFolderId>,
    pub quality_profile_id: Option<Option<QualityProfileId>>,
    pub monitored: Option<bool>,
    pub monitor_preset: Option<MonitorPreset>,
    pub edition: Option<Option<String>>,
    pub minimum_availability: Option<MinimumAvailability>,
    pub use_season_folders: Option<bool>,
    pub tag_ids: Option<Vec<TagId>>,
}

#[derive(Debug, Clone, Default)]
pub struct TargetListFilter {
    pub library_id: Option<LibraryId>,
    pub media_item_id: Option<MediaItemId>,
    pub monitored: Option<bool>,
    pub wanted_missing: bool,
    pub wanted_cutoff: bool,
    pub tag_id: Option<TagId>,
    pub quality_profile_id: Option<QualityProfileId>,
}

#[derive(Debug, Clone)]
pub struct BulkUpdateTargetsInput {
    pub target_ids: Vec<VersionTargetId>,
    pub monitored: Option<bool>,
    pub quality_profile_id: Option<Option<QualityProfileId>>,
    pub root_folder_id: Option<RootFolderId>,
    pub minimum_availability: Option<MinimumAvailability>,
    pub add_tag_ids: Vec<TagId>,
    pub remove_tag_ids: Vec<TagId>,
}

#[derive(Debug, Clone)]
pub struct UpsertMediaFileInput {
    pub version_target_id: VersionTargetId,
    pub relative_path: String,
    pub size_bytes: i64,
    pub part_number: Option<i32>,
    pub resolution: Option<String>,
    pub video_codec: Option<String>,
    pub hdr_format: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<String>,
    pub audio_languages: Option<String>,
    pub subtitle_languages: Option<String>,
    pub release_group: Option<String>,
    pub quality_source: Option<String>,
    pub quality_tier: Option<String>,
    pub custom_format_score: Option<i32>,
    pub edition: Option<String>,
    pub original_filename: Option<String>,
    pub media_info_json: Option<String>,
    pub episode_ids: Vec<EpisodeId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportExclusionView {
    pub id: ImportExclusionId,
    pub media_type: MediaType,
    pub tmdb_id: i32,
    pub title: String,
    pub year: Option<i32>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct AddImportExclusionInput {
    pub media_type: MediaType,
    pub tmdb_id: i32,
    pub title: String,
    pub year: Option<i32>,
}

#[derive(Clone)]
pub struct TargetService {
    db: DbPools,
    quality: QualityService,
    config_store: ConfigStore,
    events: EventBus,
}

impl TargetService {
    pub fn new(
        db: DbPools,
        quality: QualityService,
        config_store: ConfigStore,
        events: EventBus,
    ) -> Self {
        Self {
            db,
            quality,
            config_store,
            events,
        }
    }

    pub async fn create_target(
        &self,
        input: CreateVersionTargetInput,
    ) -> Result<VersionTargetDetail, CoreError> {
        let label = validate_label(&input.label)?;
        let folder_path = validate_folder_path(&input.folder_path)?;
        let edition = clean_opt_len(input.edition, 128);
        let explicit_tags = dedup_tag_ids(input.tag_ids);
        if explicit_tags.len() > MAX_BATCH_INPUT {
            return Err(CoreError::validation(
                format!("tag_ids cannot exceed {MAX_BATCH_INPUT} items"),
                Some("tag_ids"),
            ));
        }
        let ruleset = self.quality.compiled_ruleset().await?;
        let now_utc = Utc::now();
        let now = now_utc.fixed_offset();

        let target_id = self
            .db
            .write_tx(|tx| {
                let label = label.clone();
                let folder_path = folder_path.clone();
                let edition = edition.clone();
                let explicit_tags = explicit_tags.clone();
                let ruleset = Arc::clone(&ruleset);
                Box::pin(async move {
                    let Some(item) = media_items::Entity::find_by_id(input.media_item_id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Media item {} not found",
                            input.media_item_id.as_i64()
                        )));
                    };
                    let Some(lib) = libraries::Entity::find_by_id(input.library_id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Library {} not found",
                            input.library_id.as_i64()
                        )));
                    };
                    if lib.media_type != item.media_type {
                        return Err(CoreError::validation(
                            format!(
                                "Library '{}' expects '{}' media, cannot attach '{}' item",
                                lib.name, lib.media_type, item.media_type
                            ),
                            Some("library_id"),
                        ));
                    }
                    let Some(rf) = root_folders::Entity::find_by_id(input.root_folder_id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Root folder {} not found",
                            input.root_folder_id.as_i64()
                        )));
                    };
                    if rf.library_id != lib.id {
                        return Err(CoreError::validation(
                            "Root folder does not belong to the specified library",
                            Some("root_folder_id"),
                        ));
                    }
                    ensure_folder_within_root(&folder_path, &rf.path)?;

                    let resolved_profile_id = if let Some(pid) = input.quality_profile_id {
                        Some(pid)
                    } else if input.inherit_library_defaults
                        && input.source_kind == SourceKind::Scan
                    {
                        match lib.scan_quality_profile_mode.as_str() {
                            "library_default" => {
                                lib.default_quality_profile_id.map(QualityProfileId::new)
                            }
                            "explicit" => lib
                                .scan_quality_profile_id
                                .or(lib.default_quality_profile_id)
                                .map(QualityProfileId::new),
                            _ => None, // "none": keep existing files without assigning a profile
                        }
                    } else {
                        None
                    };

                    let profile = match resolved_profile_id {
                        Some(pid) => load_domain_quality_profile_in_tx(tx, pid).await?,
                        None => None,
                    };
                    if resolved_profile_id.is_some() && profile.is_none() {
                        return Err(CoreError::validation(
                            "Referenced library, root folder, or quality profile does not exist",
                            Some("quality_profile_id"),
                        ));
                    }

                    verify_tags_exist(tx, &explicit_tags).await?;
                    let mut all_tag_ids: BTreeSet<i64> =
                        explicit_tags.iter().map(|t| t.as_i64()).collect();
                    if input.inherit_library_defaults {
                        let lib_tags = library_default_tags::Entity::find()
                            .filter(library_default_tags::Column::LibraryId.eq(lib.id))
                            .all(tx)
                            .await?;
                        for lt in lib_tags {
                            all_tag_ids.insert(lt.tag_id);
                        }
                    }

                    let inserted = version_targets::ActiveModel {
                        media_item_id: Set(item.id),
                        library_id: Set(lib.id),
                        root_folder_id: Set(rf.id),
                        label: Set(label),
                        folder_path: Set(folder_path),
                        quality_profile_id: Set(resolved_profile_id
                            .map(QualityProfileId::as_i64)),
                        monitored: Set(input.monitored),
                        monitor_preset: Set(input.monitor_preset.as_str().to_string()),
                        edition: Set(edition),
                        minimum_availability: Set(input
                            .minimum_availability
                            .as_str()
                            .to_string()),
                        use_season_folders: Set(input.use_season_folders),
                        source_kind: Set(input.source_kind.as_str().to_string()),
                        file_count: Set(0),
                        total_size_bytes: Set(0),
                        monitored_episode_count: Set(0),
                        available_episode_count: Set(0),
                        missing_monitored_count: Set(0),
                        best_resolution: Set(None),
                        best_hdr: Set(None),
                        cutoff_met: Set(false),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_foreign_key_violation(&e) {
                            CoreError::validation(
                                "Referenced library, root folder, or quality profile does not exist",
                                None::<&str>,
                            )
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    let tag_models: Vec<version_target_tags::ActiveModel> = all_tag_ids
                        .into_iter()
                        .map(|tid| version_target_tags::ActiveModel {
                            version_target_id: Set(inserted.id),
                            tag_id: Set(tid),
                        })
                        .collect();
                    for chunk in tag_models.chunks(MAX_BATCH_INPUT) {
                        version_target_tags::Entity::insert_many(chunk.to_vec())
                            .exec(tx)
                            .await?;
                    }

                    if item.media_type != "movie" {
                        let ep_rows = episodes::Entity::find()
                            .filter(episodes::Column::MediaItemId.eq(item.id))
                            .all(tx)
                            .await?;
                        let latest_season = ep_rows
                            .iter()
                            .map(|e| e.season_number)
                            .filter(|&s| s > 0)
                            .max();
                        let vte_models: Vec<version_target_episodes::ActiveModel> = ep_rows
                            .into_iter()
                            .map(|ep| {
                                let ep_mon = evaluate_monitor_preset(
                                    input.monitor_preset,
                                    ep.season_number,
                                    ep.episode_number,
                                    ep.air_date.as_deref(),
                                    ep.air_timestamp.map(|ts| ts.with_timezone(&Utc)),
                                    false,
                                    latest_season,
                                    now_utc,
                                );
                                version_target_episodes::ActiveModel {
                                    version_target_id: Set(inserted.id),
                                    episode_id: Set(ep.id),
                                    monitored: Set(ep_mon),
                                    has_file: Set(false),
                                    cutoff_met: Set(false),
                                }
                            })
                            .collect();
                        for chunk in vte_models.chunks(MAX_BATCH_INPUT) {
                            version_target_episodes::Entity::insert_many(chunk.to_vec())
                                .exec(tx)
                                .await?;
                        }
                    }

                    recompute_target_rollups(
                        tx,
                        VersionTargetId::new(inserted.id),
                        profile.as_ref(),
                        Some(ruleset.as_ref()),
                    )
                    .await?;

                    Ok::<_, CoreError>(VersionTargetId::new(inserted.id))
                })
            })
            .await?;

        if input.source_kind != SourceKind::Scan
            && let Ok(mm_cfg) = load_media_management_config(&self.config_store).await
            && mm_cfg.create_empty_folders
            && !mm_cfg.read_only_mode
        {
            let dir_path = PathBuf::from(&folder_path);
            let dir_mode = mm_cfg.set_permissions.then(|| mm_cfg.chmod_folder.clone());
            let create_res = tokio::task::spawn_blocking(move || {
                create_dir_all_with_perms(&dir_path, dir_mode.as_deref())
            })
            .await;
            match create_res {
                Ok(Err(err)) => {
                    tracing::warn!(
                        folder = %folder_path,
                        error = %err,
                        "Failed to pre-create empty media folder"
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        folder = %folder_path,
                        error = %err,
                        "Task panicked while pre-creating empty media folder"
                    );
                }
                Ok(Ok(())) => {}
            }
        }

        self.events.publish(DomainEvent::MediaUpdated {
            media_item_id: input.media_item_id,
            reason: "target.created".to_string(),
        });

        self.get_target(target_id).await
    }

    pub async fn get_target(&self, id: VersionTargetId) -> Result<VersionTargetDetail, CoreError> {
        let conn = self.db.read().conn();
        let Some(row) = version_targets::Entity::find_by_id(id.as_i64())
            .one(conn)
            .await?
        else {
            return Err(CoreError::NotFound(format!(
                "Version target {} not found",
                id.as_i64()
            )));
        };
        let tag_ids = load_target_tags(conn, row.id).await?;
        let summary = model_to_target_summary(row, tag_ids);
        let files = load_target_files(conn, id.as_i64()).await?;
        let ep_rows = load_target_episodes(conn, id.as_i64()).await?;
        Ok(VersionTargetDetail {
            summary,
            files,
            episodes: ep_rows,
        })
    }

    pub async fn list_targets(
        &self,
        filter: TargetListFilter,
        page: PageRequest,
    ) -> Result<Paginated<VersionTargetSummary>, CoreError> {
        let conn = self.db.read().conn();
        let norm = page.normalized();
        let mut cond = Condition::all();

        if let Some(lid) = filter.library_id {
            cond = cond.add(version_targets::Column::LibraryId.eq(lid.as_i64()));
        }
        if let Some(mid) = filter.media_item_id {
            cond = cond.add(version_targets::Column::MediaItemId.eq(mid.as_i64()));
        }
        if let Some(mon) = filter.monitored {
            cond = cond.add(version_targets::Column::Monitored.eq(mon));
        }
        if filter.wanted_missing {
            cond = cond.add(version_targets::Column::Monitored.eq(true));
            cond = cond.add(version_targets::Column::MissingMonitoredCount.gt(0));
        }
        if filter.wanted_cutoff {
            cond = cond.add(version_targets::Column::Monitored.eq(true));
            cond = cond.add(version_targets::Column::FileCount.gt(0));
            cond = cond.add(version_targets::Column::CutoffMet.eq(false));
        }
        if let Some(qpid) = filter.quality_profile_id {
            cond = cond.add(version_targets::Column::QualityProfileId.eq(qpid.as_i64()));
        }
        if let Some(tid) = filter.tag_id {
            let sub = Query::select()
                .column(version_target_tags::Column::VersionTargetId)
                .from(version_target_tags::Entity)
                .and_where(Expr::col(version_target_tags::Column::TagId).eq(tid.as_i64()))
                .to_owned();
            cond = cond.add(version_targets::Column::Id.in_subquery(sub));
        }

        let total = version_targets::Entity::find()
            .filter(cond.clone())
            .count(conn)
            .await?;
        let rows = version_targets::Entity::find()
            .filter(cond)
            .order_by_asc(version_targets::Column::Id)
            .offset(norm.offset)
            .limit(norm.page_size)
            .all(conn)
            .await?;

        let mut tags_map = load_targets_tags_map(conn, &rows).await?;
        let items = rows
            .into_iter()
            .map(|r| {
                let tags = tags_map.remove(&r.id).unwrap_or_default();
                model_to_target_summary(r, tags)
            })
            .collect();
        Ok(Paginated::new(items, norm, total))
    }

    pub async fn update_target(
        &self,
        id: VersionTargetId,
        input: UpdateVersionTargetInput,
    ) -> Result<VersionTargetDetail, CoreError> {
        let clean_label = input.label.as_deref().map(validate_label).transpose()?;
        let clean_path = input
            .folder_path
            .as_deref()
            .map(validate_folder_path)
            .transpose()?;
        let clean_tags = input.tag_ids.map(dedup_tag_ids);
        if clean_tags
            .as_ref()
            .is_some_and(|t| t.len() > MAX_BATCH_INPUT)
        {
            return Err(CoreError::validation(
                format!("tag_ids cannot exceed {MAX_BATCH_INPUT} items"),
                Some("tag_ids"),
            ));
        }

        let ruleset = self.quality.compiled_ruleset().await?;
        let now = Utc::now().fixed_offset();

        let media_item_id = self
            .db
            .write_tx(|tx| {
                let clean_label = clean_label.clone();
                let clean_path = clean_path.clone();
                let clean_tags = clean_tags.clone();
                let edition = input.edition.clone();
                let ruleset = Arc::clone(&ruleset);
                Box::pin(async move {
                    let Some(existing) = version_targets::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Version target {} not found",
                            id.as_i64()
                        )));
                    };
                    let lib_id = existing.library_id;
                    let item_id = existing.media_item_id;
                    let eff_rf_id = input
                        .root_folder_id
                        .map(RootFolderId::as_i64)
                        .unwrap_or(existing.root_folder_id);
                    let Some(rf) = root_folders::Entity::find_by_id(eff_rf_id)
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Root folder {eff_rf_id} not found"
                        )));
                    };
                    if rf.library_id != lib_id {
                        return Err(CoreError::validation(
                            "Root folder does not belong to target's library",
                            Some("root_folder_id"),
                        ));
                    }
                    let eff_folder_path = clean_path
                        .as_deref()
                        .unwrap_or(&existing.folder_path);
                    ensure_folder_within_root(eff_folder_path, &rf.path)?;

                    if let Some(ref tids) = clean_tags {
                        verify_tags_exist(tx, tids).await?;
                    }

                    let rescore_files = input.quality_profile_id.is_some();
                    let effective_pid = match input.quality_profile_id {
                        Some(opt) => opt,
                        None => existing.quality_profile_id.map(QualityProfileId::new),
                    };
                    let profile = match effective_pid {
                        Some(pid) => {
                            let loaded = load_domain_quality_profile_in_tx(tx, pid).await?;
                            if input.quality_profile_id.is_some() && loaded.is_none() {
                                return Err(CoreError::validation(
                                    "Referenced root folder or quality profile does not exist",
                                    Some("quality_profile_id"),
                                ));
                            }
                            loaded
                        }
                        None => None,
                    };

                    let mut active: version_targets::ActiveModel = existing.into();
                    if let Some(l) = clean_label {
                        active.label = Set(l);
                    }
                    if let Some(p) = clean_path {
                        active.folder_path = Set(p);
                    }
                    if let Some(rfid) = input.root_folder_id {
                        active.root_folder_id = Set(rfid.as_i64());
                    }
                    if let Some(opt_pid) = input.quality_profile_id {
                        active.quality_profile_id = Set(opt_pid.map(QualityProfileId::as_i64));
                    }
                    if let Some(mon) = input.monitored {
                        active.monitored = Set(mon);
                    }
                    if let Some(preset) = input.monitor_preset {
                        active.monitor_preset = Set(preset.as_str().to_string());
                    }
                    if let Some(ed) = edition {
                        active.edition = Set(clean_opt_len(ed, 128));
                    }
                    if let Some(avail) = input.minimum_availability {
                        active.minimum_availability = Set(avail.as_str().to_string());
                    }
                    if let Some(sf) = input.use_season_folders {
                        active.use_season_folders = Set(sf);
                    }
                    active.updated_at = Set(now);
                    active.update(tx).await.map_err(|e| {
                        if is_foreign_key_violation(&e) {
                            CoreError::validation(
                                "Referenced root folder or quality profile does not exist",
                                None::<&str>,
                            )
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    if let Some(tids) = clean_tags {
                        version_target_tags::Entity::delete_many()
                            .filter(version_target_tags::Column::VersionTargetId.eq(id.as_i64()))
                            .exec(tx)
                            .await?;
                        if !tids.is_empty() {
                            let tag_models: Vec<version_target_tags::ActiveModel> = tids
                                .into_iter()
                                .map(|tid| version_target_tags::ActiveModel {
                                    version_target_id: Set(id.as_i64()),
                                    tag_id: Set(tid.as_i64()),
                                })
                                .collect();
                            version_target_tags::Entity::insert_many(tag_models)
                                .exec(tx)
                                .await?;
                        }
                    }

                    recompute_target_rollups_with_options(
                        tx,
                        id,
                        profile.as_ref(),
                        Some(ruleset.as_ref()),
                        rescore_files,
                    )
                    .await?;
                    Ok::<_, CoreError>(MediaItemId::new(item_id))
                })
            })
            .await?;

        self.events.publish(DomainEvent::MediaUpdated {
            media_item_id,
            reason: "target.updated".to_string(),
        });

        self.get_target(id).await
    }

    pub async fn delete_media_item(
        &self,
        id: MediaItemId,
        delete_files: bool,
        add_import_exclusion: bool,
    ) -> Result<(), CoreError> {
        let now = Utc::now().fixed_offset();

        let disk_plan = if delete_files {
            let mm_cfg = load_media_management_config(&self.config_store).await?;
            if mm_cfg.read_only_mode {
                return Err(CoreError::Forbidden(
                    "Read-Only Safe Mode is enabled; deleting media files from disk is blocked"
                        .to_string(),
                ));
            }
            let deletions = self.collect_disk_deletions_for_media(id).await?;
            Some((mm_cfg, deletions))
        } else {
            None
        };

        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let Some(item) = media_items::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Media item {} not found",
                            id.as_i64()
                        )));
                    };

                    if add_import_exclusion {
                        record_import_exclusion_in_tx(tx, &item, now).await?;
                    }

                    media_items::Entity::delete_by_id(item.id).exec(tx).await?;
                    Ok::<_, CoreError>(())
                })
            })
            .await?;

        if let Some((mm_cfg, deletions)) = disk_plan {
            delete_disk_files(&mm_cfg, deletions).await?;
        }

        self.events.publish(DomainEvent::MediaUpdated {
            media_item_id: id,
            reason: "media.deleted".to_string(),
        });
        Ok(())
    }

    pub async fn delete_target(
        &self,
        id: VersionTargetId,
        delete_files: bool,
        add_import_exclusion: bool,
    ) -> Result<(), CoreError> {
        let now = Utc::now().fixed_offset();

        let disk_plan = if delete_files {
            let mm_cfg = load_media_management_config(&self.config_store).await?;
            if mm_cfg.read_only_mode {
                return Err(CoreError::Forbidden(
                    "Read-Only Safe Mode is enabled; deleting media files from disk is blocked"
                        .to_string(),
                ));
            }
            let deletions = self.collect_disk_deletions_for_target(id).await?;
            Some((mm_cfg, deletions))
        } else {
            None
        };

        let media_item_id = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let Some(target) = version_targets::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Version target {} not found",
                            id.as_i64()
                        )));
                    };
                    let item_id = target.media_item_id;

                    if add_import_exclusion
                        && let Some(item) = media_items::Entity::find_by_id(item_id).one(tx).await?
                    {
                        record_import_exclusion_in_tx(tx, &item, now).await?;
                    }

                    version_targets::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;

                    let remaining = version_targets::Entity::find()
                        .filter(version_targets::Column::MediaItemId.eq(item_id))
                        .count(tx)
                        .await?;
                    if remaining == 0 {
                        media_items::Entity::delete_by_id(item_id).exec(tx).await?;
                    }

                    Ok::<_, CoreError>(MediaItemId::new(item_id))
                })
            })
            .await?;

        if let Some((mm_cfg, deletions)) = disk_plan {
            delete_disk_files(&mm_cfg, deletions).await?;
        }

        self.events.publish(DomainEvent::MediaUpdated {
            media_item_id,
            reason: "target.deleted".to_string(),
        });
        Ok(())
    }

    async fn collect_disk_deletions_for_media(
        &self,
        media_item_id: MediaItemId,
    ) -> Result<Vec<DiskFileDeletion>, CoreError> {
        let conn = self.db.read().conn();
        if media_items::Entity::find_by_id(media_item_id.as_i64())
            .one(conn)
            .await?
            .is_none()
        {
            return Err(CoreError::NotFound(format!(
                "Media item {} not found",
                media_item_id.as_i64()
            )));
        }
        let targets = version_targets::Entity::find()
            .filter(version_targets::Column::MediaItemId.eq(media_item_id.as_i64()))
            .all(conn)
            .await?;
        collect_disk_deletions_for_targets(conn, &targets).await
    }

    async fn collect_disk_deletions_for_target(
        &self,
        target_id: VersionTargetId,
    ) -> Result<Vec<DiskFileDeletion>, CoreError> {
        let conn = self.db.read().conn();
        let Some(target) = version_targets::Entity::find_by_id(target_id.as_i64())
            .one(conn)
            .await?
        else {
            return Err(CoreError::NotFound(format!(
                "Version target {} not found",
                target_id.as_i64()
            )));
        };
        collect_disk_deletions_for_targets(conn, &[target]).await
    }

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

    pub async fn bulk_update_targets(
        &self,
        input: BulkUpdateTargetsInput,
    ) -> Result<Vec<VersionTargetSummary>, CoreError> {
        let target_ids: Vec<i64> = input
            .target_ids
            .into_iter()
            .map(VersionTargetId::as_i64)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if target_ids.is_empty() {
            return Ok(Vec::new());
        }
        if target_ids.len() > MAX_BATCH_INPUT {
            return Err(CoreError::validation(
                format!("target_ids cannot exceed {MAX_BATCH_INPUT} items"),
                Some("target_ids"),
            ));
        }

        let add_tags = dedup_tag_ids(input.add_tag_ids);
        let remove_tags = dedup_tag_ids(input.remove_tag_ids);
        if add_tags.len() > MAX_BATCH_INPUT {
            return Err(CoreError::validation(
                format!("add_tag_ids cannot exceed {MAX_BATCH_INPUT} items"),
                Some("add_tag_ids"),
            ));
        }
        if remove_tags.len() > MAX_BATCH_INPUT {
            return Err(CoreError::validation(
                format!("remove_tag_ids cannot exceed {MAX_BATCH_INPUT} items"),
                Some("remove_tag_ids"),
            ));
        }

        let ruleset = self.quality.compiled_ruleset().await?;
        let now = Utc::now().fixed_offset();
        let rescore_files = input.quality_profile_id.is_some();

        let updated_ids = self
            .db
            .write_tx(|tx| {
                let target_ids = target_ids.clone();
                let add_tags = add_tags.clone();
                let remove_tags = remove_tags.clone();
                let ruleset = Arc::clone(&ruleset);
                Box::pin(async move {
                    verify_tags_exist(tx, &add_tags).await?;

                    let rf_row = if let Some(rfid) = input.root_folder_id {
                        let Some(rf) = root_folders::Entity::find_by_id(rfid.as_i64())
                            .one(tx)
                            .await?
                        else {
                            return Err(CoreError::NotFound(format!(
                                "Root folder {} not found",
                                rfid.as_i64()
                            )));
                        };
                        Some(rf)
                    } else {
                        None
                    };

                    if let Some(Some(new_pid)) = input.quality_profile_id {
                        let exists = load_domain_quality_profile_in_tx(tx, new_pid)
                            .await?
                            .is_some();
                        if !exists {
                            return Err(CoreError::validation(
                                "Referenced quality profile does not exist",
                                Some("quality_profile_id"),
                            ));
                        }
                    }

                    let targets = version_targets::Entity::find()
                        .filter(version_targets::Column::Id.is_in(target_ids.clone()))
                        .all(tx)
                        .await?;
                    if targets.len() != target_ids.len() {
                        return Err(CoreError::NotFound(
                            "One or more version targets do not exist".to_string(),
                        ));
                    }
                    if let Some(ref rf) = rf_row {
                        for t in &targets {
                            if t.library_id != rf.library_id {
                                return Err(CoreError::validation(
                                    "Bulk root_folder_id does not belong to every selected target's library",
                                    Some("root_folder_id"),
                                ));
                            }
                            ensure_folder_within_root(&t.folder_path, &rf.path)?;
                        }
                    }

                    let mut profiles_by_id: HashMap<i64, Option<QualityProfile>> = HashMap::new();
                    for t in targets {
                        let tid = t.id;
                        let effective_pid = match input.quality_profile_id {
                            Some(opt) => opt.map(QualityProfileId::as_i64),
                            None => t.quality_profile_id,
                        };
                        let mut active: version_targets::ActiveModel = t.into();
                        if let Some(m) = input.monitored {
                            active.monitored = Set(m);
                        }
                        if let Some(opt_pid) = input.quality_profile_id {
                            active.quality_profile_id = Set(opt_pid.map(QualityProfileId::as_i64));
                        }
                        if let Some(rfid) = input.root_folder_id {
                            active.root_folder_id = Set(rfid.as_i64());
                        }
                        if let Some(avail) = input.minimum_availability {
                            active.minimum_availability = Set(avail.as_str().to_string());
                        }
                        active.updated_at = Set(now);
                        active.update(tx).await?;

                        if !remove_tags.is_empty() {
                            let rm_raw: Vec<i64> =
                                remove_tags.iter().map(|tg| tg.as_i64()).collect();
                            version_target_tags::Entity::delete_many()
                                .filter(version_target_tags::Column::VersionTargetId.eq(tid))
                                .filter(version_target_tags::Column::TagId.is_in(rm_raw))
                                .exec(tx)
                                .await?;
                        }
                        for tag_id in &add_tags {
                            match version_target_tags::Entity::insert(
                                version_target_tags::ActiveModel {
                                    version_target_id: Set(tid),
                                    tag_id: Set(tag_id.as_i64()),
                                },
                            )
                            .on_conflict(
                                OnConflict::columns([
                                    version_target_tags::Column::VersionTargetId,
                                    version_target_tags::Column::TagId,
                                ])
                                .do_nothing()
                                .to_owned(),
                            )
                            .exec(tx)
                            .await
                            {
                                Ok(_) | Err(sea_orm::DbErr::RecordNotInserted) => {}
                                Err(e) => return Err(e.into()),
                            }
                        }

                        let profile_opt = if let Some(pid) = effective_pid {
                            if let Some(cached) = profiles_by_id.get(&pid) {
                                cached.as_ref()
                            } else {
                                let loaded = load_domain_quality_profile_in_tx(
                                    tx,
                                    QualityProfileId::new(pid),
                                )
                                .await?;
                                profiles_by_id.insert(pid, loaded);
                                profiles_by_id.get(&pid).and_then(|o| o.as_ref())
                            }
                        } else {
                            None
                        };
                        recompute_target_rollups_with_options(
                            tx,
                            VersionTargetId::new(tid),
                            profile_opt,
                            Some(ruleset.as_ref()),
                            rescore_files,
                        )
                        .await?;
                    }

                    Ok::<_, CoreError>(target_ids)
                })
            })
            .await?;

        let read_conn = self.db.read().conn();
        let rows = version_targets::Entity::find()
            .filter(version_targets::Column::Id.is_in(updated_ids))
            .order_by_asc(version_targets::Column::Id)
            .all(read_conn)
            .await?;
        let mut tags_map = load_targets_tags_map(read_conn, &rows).await?;
        for row in &rows {
            self.events.publish(DomainEvent::MediaUpdated {
                media_item_id: MediaItemId::new(row.media_item_id),
                reason: "target.bulk_updated".to_string(),
            });
        }
        Ok(rows
            .into_iter()
            .map(|r| {
                let tags = tags_map.remove(&r.id).unwrap_or_default();
                model_to_target_summary(r, tags)
            })
            .collect())
    }

    pub async fn upsert_media_file(
        &self,
        input: UpsertMediaFileInput,
    ) -> Result<MediaFileView, CoreError> {
        let rel_path = validate_relative_file_path(&input.relative_path)?;
        if input.size_bytes < 0 {
            return Err(CoreError::validation(
                "size_bytes must not be negative",
                Some("size_bytes"),
            ));
        }

        let ep_ids_raw: Vec<i64> = input
            .episode_ids
            .iter()
            .map(|e| e.as_i64())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ep_ids_raw.len() > MAX_BATCH_INPUT {
            return Err(CoreError::validation(
                format!("episode_ids cannot exceed {MAX_BATCH_INPUT} items"),
                Some("episode_ids"),
            ));
        }
        let ruleset = self.quality.compiled_ruleset().await?;
        let now = Utc::now().fixed_offset();

        let (file_model, media_item_id) = self
            .db
            .write_tx(|tx| {
                let input = input.clone();
                let rel_path = rel_path.clone();
                let ep_ids_raw = ep_ids_raw.clone();
                let ruleset = Arc::clone(&ruleset);
                Box::pin(async move {
                    let Some(target) =
                        version_targets::Entity::find_by_id(input.version_target_id.as_i64())
                            .one(tx)
                            .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Version target {} not found",
                            input.version_target_id.as_i64()
                        )));
                    };
                    let profile = match target.quality_profile_id {
                        Some(pid) => {
                            load_domain_quality_profile_in_tx(tx, QualityProfileId::new(pid))
                                .await?
                        }
                        None => None,
                    };

                    if !ep_ids_raw.is_empty() {
                        let matching_eps = episodes::Entity::find()
                            .filter(episodes::Column::Id.is_in(ep_ids_raw.clone()))
                            .filter(episodes::Column::MediaItemId.eq(target.media_item_id))
                            .all(tx)
                            .await?;
                        if matching_eps.len() != ep_ids_raw.len() {
                            return Err(CoreError::validation(
                                "One or more episode_ids do not belong to the target's media item",
                                Some("episode_ids"),
                            ));
                        }
                    }

                    let active_model = media_files::ActiveModel {
                        version_target_id: Set(target.id),
                        relative_path: Set(rel_path.clone()),
                        size_bytes: Set(input.size_bytes),
                        part_number: Set(input.part_number),
                        resolution: Set(clean_opt_len(input.resolution, 32)),
                        video_codec: Set(clean_opt_len(input.video_codec, 32)),
                        hdr_format: Set(clean_opt_len(input.hdr_format, 32)),
                        audio_codec: Set(clean_opt_len(input.audio_codec, 32)),
                        audio_channels: Set(clean_opt_len(input.audio_channels, 16)),
                        audio_languages: Set(clean_opt_len(input.audio_languages, 255)),
                        subtitle_languages: Set(clean_opt_len(input.subtitle_languages, 255)),
                        release_group: Set(clean_opt_len(input.release_group, 64)),
                        quality_source: Set(clean_opt_len(input.quality_source, 32)),
                        quality_tier: Set(clean_opt_len(input.quality_tier, 64)),
                        custom_format_score: Set(input.custom_format_score),
                        edition: Set(clean_opt_len(input.edition, 128)),
                        original_filename: Set(clean_opt_len(input.original_filename, 512)),
                        media_info_json: Set(input.media_info_json),
                        discovered_at: Set(now),
                        ..Default::default()
                    };
                    match media_files::Entity::insert(active_model)
                        .on_conflict(
                            OnConflict::columns([
                                media_files::Column::VersionTargetId,
                                media_files::Column::RelativePath,
                            ])
                            .update_columns([
                                media_files::Column::SizeBytes,
                                media_files::Column::PartNumber,
                                media_files::Column::Resolution,
                                media_files::Column::VideoCodec,
                                media_files::Column::HdrFormat,
                                media_files::Column::AudioCodec,
                                media_files::Column::AudioChannels,
                                media_files::Column::AudioLanguages,
                                media_files::Column::SubtitleLanguages,
                                media_files::Column::ReleaseGroup,
                                media_files::Column::QualitySource,
                                media_files::Column::QualityTier,
                                media_files::Column::CustomFormatScore,
                                media_files::Column::Edition,
                                media_files::Column::OriginalFilename,
                                media_files::Column::MediaInfoJson,
                            ])
                            .to_owned(),
                        )
                        .exec(tx)
                        .await
                    {
                        Ok(_) | Err(sea_orm::DbErr::RecordNotInserted) => {}
                        Err(e) => return Err(e.into()),
                    }
                    let saved = media_files::Entity::find()
                        .filter(media_files::Column::VersionTargetId.eq(target.id))
                        .filter(media_files::Column::RelativePath.eq(&rel_path))
                        .one(tx)
                        .await?
                        .ok_or_else(|| {
                            CoreError::Internal(anyhow::anyhow!(
                                "Upserted media_file disappeared before lookup"
                            ))
                        })?;

                    media_file_episodes::Entity::delete_many()
                        .filter(media_file_episodes::Column::MediaFileId.eq(saved.id))
                        .exec(tx)
                        .await?;
                    if !ep_ids_raw.is_empty() {
                        let mfe_models: Vec<media_file_episodes::ActiveModel> = ep_ids_raw
                            .iter()
                            .map(|eid| media_file_episodes::ActiveModel {
                                media_file_id: Set(saved.id),
                                episode_id: Set(*eid),
                            })
                            .collect();
                        media_file_episodes::Entity::insert_many(mfe_models)
                            .exec(tx)
                            .await?;
                    }

                    recompute_target_rollups(
                        tx,
                        VersionTargetId::new(target.id),
                        profile.as_ref(),
                        Some(ruleset.as_ref()),
                    )
                    .await?;

                    Ok::<_, CoreError>((saved, MediaItemId::new(target.media_item_id)))
                })
            })
            .await?;

        self.events.publish(DomainEvent::MediaUpdated {
            media_item_id,
            reason: "target.file_upserted".to_string(),
        });

        Ok(model_to_media_file_view(
            file_model,
            ep_ids_raw.into_iter().map(EpisodeId::new).collect(),
        ))
    }

    pub async fn get_media_file(&self, file_id: MediaFileId) -> Result<MediaFileView, CoreError> {
        let conn = self.db.read().conn();
        let row = media_files::Entity::find_by_id(file_id.as_i64())
            .one(conn)
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Media file {} not found", file_id.as_i64()))
            })?;
        let ep_ids: Vec<EpisodeId> = media_file_episodes::Entity::find()
            .filter(media_file_episodes::Column::MediaFileId.eq(row.id))
            .all(conn)
            .await?
            .into_iter()
            .map(|j| EpisodeId::new(j.episode_id))
            .collect();
        Ok(model_to_media_file_view(row, ep_ids))
    }

    /// Bulk-load media files for a batch of version targets (chunked to avoid SQL parameter limits).
    pub async fn list_media_files_for_targets(
        &self,
        target_ids: &[VersionTargetId],
    ) -> Result<HashMap<VersionTargetId, Vec<MediaFileView>>, CoreError> {
        if target_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let conn = self.db.read().conn();
        let raw_ids: Vec<i64> = target_ids
            .iter()
            .map(|id| id.as_i64())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let mut rows = Vec::new();
        for chunk in raw_ids.chunks(500) {
            let mut batch = media_files::Entity::find()
                .filter(media_files::Column::VersionTargetId.is_in(chunk.to_vec()))
                .order_by_asc(media_files::Column::Id)
                .all(conn)
                .await?;
            rows.append(&mut batch);
        }

        let file_ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        let mut ep_map: HashMap<i64, Vec<EpisodeId>> = HashMap::new();
        for chunk in file_ids.chunks(500) {
            let joins = media_file_episodes::Entity::find()
                .filter(media_file_episodes::Column::MediaFileId.is_in(chunk.to_vec()))
                .all(conn)
                .await?;
            for j in joins {
                ep_map
                    .entry(j.media_file_id)
                    .or_default()
                    .push(EpisodeId::new(j.episode_id));
            }
        }

        let mut out: HashMap<VersionTargetId, Vec<MediaFileView>> = HashMap::new();
        for r in rows {
            let tid = VersionTargetId::new(r.version_target_id);
            let eps = ep_map.remove(&r.id).unwrap_or_default();
            out.entry(tid)
                .or_default()
                .push(model_to_media_file_view(r, eps));
        }
        Ok(out)
    }

    pub async fn remove_media_file(&self, file_id: MediaFileId) -> Result<MediaFileView, CoreError> {
        let ruleset = self.quality.compiled_ruleset().await?;

        // Resolve disk path outside the write transaction (never hold write_tx across disk I/O).
        let disk_deletion = {
            let conn = self.db.read().conn();
            let Some(row) = media_files::Entity::find_by_id(file_id.as_i64())
                .one(conn)
                .await?
            else {
                return Err(CoreError::NotFound(format!(
                    "Media file {} not found",
                    file_id.as_i64()
                )));
            };
            if let Some(target) = version_targets::Entity::find_by_id(row.version_target_id)
                .one(conn)
                .await?
                && let Some(rf) = root_folders::Entity::find_by_id(target.root_folder_id)
                    .one(conn)
                    .await?
            {
                let root_path = PathBuf::from(&rf.path);
                if root_path.exists() {
                    let target_dir = resolve_target_dir(&root_path, &target.folder_path)?;
                    let file_path = target_dir.join(&row.relative_path);
                    Some(DiskFileDeletion {
                        root_path,
                        target_dir,
                        file_path,
                    })
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(del) = disk_deletion {
            let mm_cfg = load_media_management_config(&self.config_store).await?;
            delete_disk_files(&mm_cfg, vec![del]).await?;
        }

        let (deleted_row, media_item_id, ep_ids) = self
            .db
            .write_tx(|tx| {
                let ruleset = Arc::clone(&ruleset);
                Box::pin(async move {
                    let Some(row) = media_files::Entity::find_by_id(file_id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Media file {} not found",
                            file_id.as_i64()
                        )));
                    };
                    let ep_ids: Vec<EpisodeId> = media_file_episodes::Entity::find()
                        .filter(media_file_episodes::Column::MediaFileId.eq(row.id))
                        .all(tx)
                        .await?
                        .into_iter()
                        .map(|j| EpisodeId::new(j.episode_id))
                        .collect();
                    let target = version_targets::Entity::find_by_id(row.version_target_id)
                        .one(tx)
                        .await?;
                    let profile = match target.as_ref().and_then(|t| t.quality_profile_id) {
                        Some(pid) => {
                            load_domain_quality_profile_in_tx(tx, QualityProfileId::new(pid))
                                .await?
                        }
                        None => None,
                    };
                    media_files::Entity::delete_by_id(row.id).exec(tx).await?;
                    if let Some(ref t) = target {
                        recompute_target_rollups(
                            tx,
                            VersionTargetId::new(t.id),
                            profile.as_ref(),
                            Some(ruleset.as_ref()),
                        )
                        .await?;
                    }
                    Ok::<_, CoreError>((
                        row,
                        target.map(|t| MediaItemId::new(t.media_item_id)),
                        ep_ids,
                    ))
                })
            })
            .await?;

        if let Some(mid) = media_item_id {
            self.events.publish(DomainEvent::MediaUpdated {
                media_item_id: mid,
                reason: "target.file_removed".to_string(),
            });
        }

        Ok(model_to_media_file_view(deleted_row, ep_ids))
    }

    pub async fn recompute_cutoffs_for_profile(
        &self,
        profile_id: QualityProfileId,
    ) -> Result<usize, CoreError> {
        let ruleset = self.quality.compiled_ruleset().await?;
        let target_ids: Vec<i64> = version_targets::Entity::find()
            .filter(version_targets::Column::QualityProfileId.eq(profile_id.as_i64()))
            .order_by_asc(version_targets::Column::Id)
            .all(self.db.read().conn())
            .await?
            .into_iter()
            .map(|t| t.id)
            .collect();

        let mut updated = 0usize;
        for chunk in target_ids.chunks(CUTOFF_RECOMPUTE_CHUNK_SIZE) {
            let chunk_vec = chunk.to_vec();
            let ruleset = Arc::clone(&ruleset);
            let chunk_updated = self
                .db
                .write_tx(|tx| {
                    Box::pin(async move {
                        let Some(profile) =
                            load_domain_quality_profile_in_tx(tx, profile_id).await?
                        else {
                            return Ok::<_, CoreError>(0);
                        };
                        let targets = version_targets::Entity::find()
                            .filter(version_targets::Column::Id.is_in(chunk_vec))
                            .filter(
                                version_targets::Column::QualityProfileId.eq(profile_id.as_i64()),
                            )
                            .all(tx)
                            .await?;
                        let mut count = 0usize;
                        for t in targets {
                            recompute_target_rollups_with_options(
                                tx,
                                VersionTargetId::new(t.id),
                                Some(&profile),
                                Some(ruleset.as_ref()),
                                true,
                            )
                            .await?;
                            count += 1;
                        }
                        Ok::<_, CoreError>(count)
                    })
                })
                .await?;
            updated += chunk_updated;
        }

        Ok(updated)
    }

    pub async fn list_import_exclusions(
        &self,
        page: PageRequest,
    ) -> Result<Paginated<ImportExclusionView>, CoreError> {
        let conn = self.db.read().conn();
        let norm = page.normalized();
        let total = import_exclusions::Entity::find().count(conn).await?;
        let rows = import_exclusions::Entity::find()
            .order_by_desc(import_exclusions::Column::CreatedAt)
            .order_by_desc(import_exclusions::Column::Id)
            .offset(norm.offset)
            .limit(norm.page_size)
            .all(conn)
            .await?;
        let items = rows.into_iter().map(model_to_exclusion_view).collect();
        Ok(Paginated::new(items, norm, total))
    }

    pub async fn add_import_exclusion(
        &self,
        input: AddImportExclusionInput,
    ) -> Result<ImportExclusionView, CoreError> {
        let title = input.title.trim().to_string();
        if title.is_empty() || title.len() > 255 {
            return Err(CoreError::validation(
                "Import exclusion title must be between 1 and 255 characters",
                Some("title"),
            ));
        }
        if input.tmdb_id <= 0 {
            return Err(CoreError::validation(
                "tmdb_id must be positive",
                Some("tmdb_id"),
            ));
        }
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let title = title.clone();
                Box::pin(async move {
                    import_exclusions::ActiveModel {
                        media_type: Set(input.media_type.as_str().to_string()),
                        tmdb_id: Set(input.tmdb_id),
                        title: Set(title),
                        year: Set(input.year),
                        created_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("Media item is already import-excluded".to_string())
                        } else {
                            CoreError::from(e)
                        }
                    })
                })
            })
            .await?;

        Ok(model_to_exclusion_view(saved))
    }

    pub async fn remove_import_exclusion(
        &self,
        id: ImportExclusionId,
    ) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = import_exclusions::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Import exclusion {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    pub async fn is_excluded(
        &self,
        media_type: MediaType,
        tmdb_id: i32,
    ) -> Result<bool, CoreError> {
        let count = import_exclusions::Entity::find()
            .filter(import_exclusions::Column::MediaType.eq(media_type.as_str()))
            .filter(import_exclusions::Column::TmdbId.eq(tmdb_id))
            .count(self.db.read().conn())
            .await?;
        Ok(count > 0)
    }
}

struct DiskFileDeletion {
    root_path: PathBuf,
    target_dir: PathBuf,
    file_path: PathBuf,
}

async fn record_import_exclusion_in_tx(
    tx: &DatabaseTransaction,
    item: &media_items::Model,
    now: chrono::DateTime<chrono::FixedOffset>,
) -> Result<(), CoreError> {
    let provider = if item.media_type == MediaType::Movie.as_str() {
        ExternalIdProvider::TmdbMovie
    } else {
        ExternalIdProvider::TmdbTv
    };
    if let Some(ext) = media_external_ids::Entity::find()
        .filter(media_external_ids::Column::MediaItemId.eq(item.id))
        .filter(media_external_ids::Column::Provider.eq(provider.as_str()))
        .one(tx)
        .await?
        && let Ok(tmdb_id) = ext.external_id.trim().parse::<i32>()
        && tmdb_id > 0
    {
        match import_exclusions::Entity::insert(import_exclusions::ActiveModel {
            media_type: Set(item.media_type.clone()),
            tmdb_id: Set(tmdb_id),
            title: Set(item.title.clone()),
            year: Set(item.year),
            created_at: Set(now),
            ..Default::default()
        })
        .on_conflict(
            OnConflict::columns([
                import_exclusions::Column::MediaType,
                import_exclusions::Column::TmdbId,
            ])
            .do_nothing()
            .to_owned(),
        )
        .exec(tx)
        .await
        {
            Ok(_) | Err(sea_orm::DbErr::RecordNotInserted) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

async fn collect_disk_deletions_for_targets(
    conn: &DatabaseConnection,
    targets: &[version_targets::Model],
) -> Result<Vec<DiskFileDeletion>, CoreError> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let rf_ids: Vec<i64> = targets
        .iter()
        .map(|t| t.root_folder_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let rf_map: HashMap<i64, String> = root_folders::Entity::find()
        .filter(root_folders::Column::Id.is_in(rf_ids))
        .all(conn)
        .await?
        .into_iter()
        .map(|r| (r.id, r.path))
        .collect();

    let target_ids: Vec<i64> = targets.iter().map(|t| t.id).collect();
    let files = media_files::Entity::find()
        .filter(media_files::Column::VersionTargetId.is_in(target_ids))
        .all(conn)
        .await?;

    let mut files_by_target: HashMap<i64, Vec<String>> = HashMap::new();
    for f in files {
        files_by_target
            .entry(f.version_target_id)
            .or_default()
            .push(f.relative_path);
    }

    let mut out = Vec::new();
    for t in targets {
        let Some(root_str) = rf_map.get(&t.root_folder_id) else {
            continue;
        };
        let root_path = PathBuf::from(root_str);
        if !root_path.exists() {
            continue;
        }
        let target_dir = resolve_target_dir(&root_path, &t.folder_path)?;
        for rel in files_by_target.remove(&t.id).unwrap_or_default() {
            let file_path = target_dir.join(&rel);
            out.push(DiskFileDeletion {
                root_path: root_path.clone(),
                target_dir: target_dir.clone(),
                file_path,
            });
        }
    }
    Ok(out)
}

async fn delete_disk_files(
    mm_cfg: &MediaManagementConfig,
    deletions: Vec<DiskFileDeletion>,
) -> Result<(), CoreError> {
    if deletions.is_empty() {
        return Ok(());
    }
    if mm_cfg.read_only_mode {
        return Err(CoreError::validation(
            "Cannot delete media files while Read-Only Safe Mode is enabled",
            Some("delete_files"),
        ));
    }

    let recycle_bin = mm_cfg
        .recycle_bin_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let prune_empty = mm_cfg.delete_empty_folders;

    tokio::task::spawn_blocking(move || {
        for d in deletions {
            if std::fs::symlink_metadata(&d.file_path).is_ok() {
                let safe_path = ensure_within_root(&d.root_path, &d.file_path)?;
                if let Some(ref rb) = recycle_bin {
                    move_to_recycle_bin(&safe_path, &d.root_path, Path::new(rb))?;
                } else if let Err(err) = std::fs::remove_file(&safe_path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(CoreError::Internal(anyhow::anyhow!(
                        "Failed to delete '{}': {err}",
                        safe_path.display()
                    )));
                }
                if prune_empty {
                    if let Some(parent) = safe_path.parent() {
                        prune_empty_dirs_up_to(parent, &d.root_path);
                    }
                    prune_empty_dirs_up_to(&d.target_dir, &d.root_path);
                }
            }
        }
        Ok::<_, CoreError>(())
    })
    .await
    .map_err(|e| CoreError::Internal(anyhow::anyhow!("Disk deletion task failed: {e}")))?
}

fn validate_label(raw: &str) -> Result<String, CoreError> {
    let clean = raw.trim().to_string();
    if clean.is_empty() || clean.len() > 64 {
        return Err(CoreError::validation(
            "Target label must be between 1 and 64 characters",
            Some("label"),
        ));
    }
    Ok(clean)
}

fn validate_folder_path(raw: &str) -> Result<String, CoreError> {
    let clean = raw.trim().to_string();
    if clean.is_empty() || clean.len() > 512 {
        return Err(CoreError::validation(
            "folder_path must be between 1 and 512 characters",
            Some("folder_path"),
        ));
    }
    if clean.chars().any(char::is_control) {
        return Err(CoreError::validation(
            "folder_path must not contain control characters or NUL bytes",
            Some("folder_path"),
        ));
    }
    if clean.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(CoreError::validation(
            "folder_path must not contain '..' traversal segments",
            Some("folder_path"),
        ));
    }
    Ok(clean)
}

#[derive(Debug, PartialEq, Eq)]
enum LexicalRootKind {
    Posix,
    Drive(String),
    Unc(String, String),
    Relative,
}

fn split_lexical_path(raw: &str) -> Result<(LexicalRootKind, Vec<String>), &'static str> {
    let norm = raw.trim().replace('\\', "/");
    let stripped = norm.strip_prefix("//?/").unwrap_or(&norm);
    let (kind, rest) = if let Some(after_unc) = stripped.strip_prefix("//") {
        let mut parts = after_unc.splitn(3, '/');
        let srv = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        if srv.is_empty() || share.is_empty() {
            return Err("invalid UNC path");
        }
        (
            LexicalRootKind::Unc(srv.to_ascii_lowercase(), share.to_ascii_lowercase()),
            parts.next().unwrap_or(""),
        )
    } else if let Some(rest_posix) = stripped.strip_prefix('/') {
        (LexicalRootKind::Posix, rest_posix)
    } else if stripped.len() >= 2
        && stripped.as_bytes()[0].is_ascii_alphabetic()
        && stripped.as_bytes()[1] == b':'
    {
        let drive = stripped[..2].to_ascii_lowercase();
        let after = &stripped[2..];
        let rest_drive = after
            .strip_prefix('/')
            .ok_or("drive-relative path is not allowed")?;
        (LexicalRootKind::Drive(drive), rest_drive)
    } else {
        (LexicalRootKind::Relative, stripped)
    };

    let mut comps = Vec::new();
    for seg in rest.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err("path contains '..' traversal");
        }
        comps.push(seg.to_string());
    }
    Ok((kind, comps))
}

fn ensure_folder_within_root(folder_path: &str, root_path: &str) -> Result<(), CoreError> {
    let (f_kind, f_comps) = split_lexical_path(folder_path)
        .map_err(|msg| CoreError::validation(format!("Invalid folder_path: {msg}"), Some("folder_path")))?;
    if f_kind == LexicalRootKind::Relative {
        if f_comps.is_empty() {
            return Err(CoreError::validation(
                "Relative folder_path must not be empty",
                Some("folder_path"),
            ));
        }
        if f_comps.first().is_some_and(|s| {
            s.len() >= 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':'
        }) {
            return Err(CoreError::validation(
                "folder_path must not start with a drive-relative prefix",
                Some("folder_path"),
            ));
        }
        return Ok(());
    }

    let (r_kind, r_comps) = split_lexical_path(root_path).map_err(|_| {
        CoreError::validation("Root folder has an invalid path", Some("root_folder_id"))
    })?;
    if r_kind == LexicalRootKind::Relative || f_kind != r_kind || f_comps.len() < r_comps.len() {
        return Err(CoreError::validation(
            "folder_path must reside inside the selected root folder",
            Some("folder_path"),
        ));
    }
    let case_insensitive = matches!(
        r_kind,
        LexicalRootKind::Drive(_) | LexicalRootKind::Unc(_, _)
    );
    let matches_prefix = r_comps.iter().zip(f_comps.iter()).all(|(r, f)| {
        if case_insensitive {
            r.eq_ignore_ascii_case(f)
        } else {
            r == f
        }
    });
    if !matches_prefix {
        return Err(CoreError::validation(
            "folder_path must reside inside the selected root folder",
            Some("folder_path"),
        ));
    }
    Ok(())
}

fn validate_relative_file_path(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err(CoreError::validation(
            "relative_path must be between 1 and 512 characters",
            Some("relative_path"),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(CoreError::validation(
            "relative_path must not contain control characters or NUL bytes",
            Some("relative_path"),
        ));
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') || normalized.ends_with('/') {
        return Err(CoreError::validation(
            "relative_path must be a clean relative path without leading or trailing slashes",
            Some("relative_path"),
        ));
    }
    let mut segments = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(CoreError::validation(
                "relative_path must contain only normal path segments",
                Some("relative_path"),
            ));
        }
        segments.push(seg);
    }
    if segments.first().is_some_and(|s| s.contains(':')) {
        return Err(CoreError::validation(
            "relative_path must not contain a drive or stream prefix",
            Some("relative_path"),
        ));
    }
    Ok(segments.join("/"))
}

fn clean_opt_len(raw: Option<String>, max_len: usize) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(max_len).collect())
}

fn dedup_tag_ids(raw: Vec<TagId>) -> Vec<TagId> {
    raw.into_iter()
        .map(TagId::as_i64)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(TagId::new)
        .collect()
}

async fn verify_tags_exist(tx: &DatabaseTransaction, tag_ids: &[TagId]) -> Result<(), CoreError> {
    if tag_ids.is_empty() {
        return Ok(());
    }
    let raw: Vec<i64> = tag_ids.iter().map(|t| t.as_i64()).collect();
    let found = tags::Entity::find()
        .filter(tags::Column::Id.is_in(raw.clone()))
        .all(tx)
        .await?
        .len();
    if found != raw.len() {
        return Err(CoreError::validation(
            "One or more referenced tag IDs do not exist",
            Some("tag_ids"),
        ));
    }
    Ok(())
}

async fn load_target_tags(conn: &DatabaseConnection, target_id: i64) -> Result<Vec<TagId>, CoreError> {
    let rows = version_target_tags::Entity::find()
        .filter(version_target_tags::Column::VersionTargetId.eq(target_id))
        .all(conn)
        .await?;
    let mut ids: Vec<TagId> = rows.into_iter().map(|r| TagId::new(r.tag_id)).collect();
    ids.sort_by_key(|t| t.as_i64());
    Ok(ids)
}

async fn load_targets_tags_map(
    conn: &DatabaseConnection,
    targets: &[version_targets::Model],
) -> Result<HashMap<i64, Vec<TagId>>, CoreError> {
    if targets.is_empty() {
        return Ok(HashMap::new());
    }
    let ids: Vec<i64> = targets.iter().map(|t| t.id).collect();
    let rows = version_target_tags::Entity::find()
        .filter(version_target_tags::Column::VersionTargetId.is_in(ids))
        .all(conn)
        .await?;
    let mut map: HashMap<i64, Vec<TagId>> = HashMap::new();
    for r in rows {
        map.entry(r.version_target_id)
            .or_default()
            .push(TagId::new(r.tag_id));
    }
    for v in map.values_mut() {
        v.sort_by_key(|t| t.as_i64());
    }
    Ok(map)
}

async fn load_target_files(
    conn: &DatabaseConnection,
    target_id: i64,
) -> Result<Vec<MediaFileView>, CoreError> {
    let files = media_files::Entity::find()
        .filter(media_files::Column::VersionTargetId.eq(target_id))
        .order_by_asc(media_files::Column::RelativePath)
        .all(conn)
        .await?;
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let file_ids: Vec<i64> = files.iter().map(|f| f.id).collect();
    let joins = media_file_episodes::Entity::find()
        .filter(media_file_episodes::Column::MediaFileId.is_in(file_ids))
        .all(conn)
        .await?;
    let mut ep_map: HashMap<i64, Vec<EpisodeId>> = HashMap::new();
    for j in joins {
        ep_map
            .entry(j.media_file_id)
            .or_default()
            .push(EpisodeId::new(j.episode_id));
    }
    for v in ep_map.values_mut() {
        v.sort_by_key(|e| e.as_i64());
    }
    Ok(files
        .into_iter()
        .map(|f| {
            let eps = ep_map.remove(&f.id).unwrap_or_default();
            model_to_media_file_view(f, eps)
        })
        .collect())
}

async fn load_target_episodes(
    conn: &DatabaseConnection,
    target_id: i64,
) -> Result<Vec<TargetEpisodeView>, CoreError> {
    let vtes = version_target_episodes::Entity::find()
        .filter(version_target_episodes::Column::VersionTargetId.eq(target_id))
        .all(conn)
        .await?;
    if vtes.is_empty() {
        return Ok(Vec::new());
    }
    let ep_ids: Vec<i64> = vtes.iter().map(|v| v.episode_id).collect();
    let ep_rows = episodes::Entity::find()
        .filter(episodes::Column::Id.is_in(ep_ids))
        .all(conn)
        .await?;
    let ep_map: HashMap<i64, (i32, i32)> = ep_rows
        .into_iter()
        .map(|e| (e.id, (e.season_number, e.episode_number)))
        .collect();
    let mut out: Vec<TargetEpisodeView> = vtes
        .into_iter()
        .filter_map(|v| {
            ep_map.get(&v.episode_id).map(|&(s, e)| TargetEpisodeView {
                episode_id: EpisodeId::new(v.episode_id),
                season_number: s,
                episode_number: e,
                monitored: v.monitored,
                has_file: v.has_file,
                cutoff_met: v.cutoff_met,
            })
        })
        .collect();
    out.sort_by_key(|v| (v.season_number, v.episode_number));
    Ok(out)
}

fn model_to_target_summary(row: version_targets::Model, tag_ids: Vec<TagId>) -> VersionTargetSummary {
    VersionTargetSummary {
        id: VersionTargetId::new(row.id),
        media_item_id: MediaItemId::new(row.media_item_id),
        library_id: LibraryId::new(row.library_id),
        root_folder_id: RootFolderId::new(row.root_folder_id),
        label: row.label,
        folder_path: row.folder_path,
        quality_profile_id: row.quality_profile_id.map(QualityProfileId::new),
        monitored: row.monitored,
        monitor_preset: row
            .monitor_preset
            .parse::<MonitorPreset>()
            .unwrap_or(MonitorPreset::All),
        edition: row.edition,
        minimum_availability: row
            .minimum_availability
            .parse::<MinimumAvailability>()
            .unwrap_or(MinimumAvailability::Released),
        use_season_folders: row.use_season_folders,
        source_kind: row.source_kind.parse::<SourceKind>().unwrap_or(SourceKind::Manual),
        file_count: row.file_count,
        total_size_bytes: row.total_size_bytes,
        monitored_episode_count: row.monitored_episode_count,
        available_episode_count: row.available_episode_count,
        missing_monitored_count: row.missing_monitored_count,
        best_resolution: row.best_resolution,
        best_hdr: row.best_hdr,
        cutoff_met: row.cutoff_met,
        tag_ids,
        created_at: row.created_at.with_timezone(&Utc),
        updated_at: row.updated_at.with_timezone(&Utc),
    }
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

fn model_to_exclusion_view(m: import_exclusions::Model) -> ImportExclusionView {
    ImportExclusionView {
        id: ImportExclusionId::new(m.id),
        media_type: m.media_type.parse::<MediaType>().unwrap_or(MediaType::Movie),
        tmdb_id: m.tmdb_id,
        title: m.title,
        year: m.year,
        created_at: m.created_at.with_timezone(&Utc),
    }
}
