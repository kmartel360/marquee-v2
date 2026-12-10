use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use marquee_db::DbPools;
use marquee_db::entities::{
    episodes, libraries, media_file_episodes, media_files, media_items, root_folders,
    version_target_episodes, version_targets,
};
use marquee_db::rollups::recompute_target_rollups;
use marquee_domain::parser::{
    ParsedRelease, extract_bare_episode_number, extract_season_from_folder,
    is_anime_extra_filename, is_video_file, parse_release_name,
};
use marquee_domain::{
    EpisodeId, LibraryId, MediaFileId, MediaItemId, QualityProfileId, RootFolderId, VersionTargetId,
};
use marquee_integrations::mediainfo::{MediaInfoProber, ProbedMediaInfo};
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use crate::config_store::ConfigStore;
use crate::error::CoreError;
use crate::events::{DomainEvent, EventBus};
use crate::jobs::{JobContext, JobHandler};
use crate::media_fs::{
    ensure_within_root, extract_file_metadata, is_ignored_dir_name, is_within_recycle_bin,
    load_media_management_config, normalize_rel_path, resolve_target_dir,
};
use crate::quality::QualityService;
use crate::targets::TargetService;

pub const JOB_LIBRARY_SCAN: &str = "library_scan";
pub const JOB_LIBRARY_RESCAN: &str = "library_rescan";

const MAX_SCAN_DEPTH: usize = 8;
const MAX_UNMATCHED_FILES: usize = 10_000;
const PROBE_FAILED_SENTINEL: &str = r#"{"probe_failed":true}"#;
const SCAN_DB_BATCH_CHUNK: usize = 250;

fn is_probe_failed_sentinel(raw: Option<&str>) -> bool {
    raw.is_some_and(|s| s.trim() == PROBE_FAILED_SENTINEL || s.contains("\"probe_failed\":true"))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ScanOptions {
    pub force_reprobe: bool,
    pub prune_missing: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            force_reprobe: false,
            prune_missing: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnmatchedFile {
    pub root_folder_id: RootFolderId,
    pub relative_path: String,
    pub size_bytes: i64,
    pub parsed_title: String,
    pub parsed_year: Option<i32>,
    pub parsed_season: Option<i32>,
    pub parsed_episodes: Vec<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetScanReport {
    pub target_id: VersionTargetId,
    pub media_item_id: MediaItemId,
    pub files_scanned: usize,
    pub files_added: usize,
    pub files_updated: usize,
    pub files_unchanged: usize,
    pub files_probed: usize,
    pub files_pruned: usize,
    pub unmapped_video_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryScanReport {
    pub library_id: LibraryId,
    pub targets_scanned: usize,
    pub files_scanned: usize,
    pub files_added: usize,
    pub files_updated: usize,
    pub files_unchanged: usize,
    pub files_probed: usize,
    pub files_pruned: usize,
    pub unmatched_files: Vec<UnmatchedFile>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
struct DiscoveredVideoFile {
    abs_path: PathBuf,
    relative_path: String,
    file_name: String,
    parent_dir_name: Option<String>,
    size_bytes: i64,
}

#[derive(Clone)]
pub struct ScannerService {
    db: DbPools,
    config_store: ConfigStore,
    quality: QualityService,
    targets: TargetService,
    events: EventBus,
    prober: MediaInfoProber,
}

impl ScannerService {
    pub fn new(
        db: DbPools,
        config_store: ConfigStore,
        quality: QualityService,
        targets: TargetService,
        events: EventBus,
        ffprobe_semaphore: Arc<Semaphore>,
    ) -> Self {
        Self {
            db,
            config_store,
            quality,
            targets,
            events,
            prober: MediaInfoProber::with_semaphore(ffprobe_semaphore),
        }
    }

    pub async fn scan_target(
        &self,
        target_id: VersionTargetId,
        opts: ScanOptions,
        cancel: CancellationToken,
    ) -> Result<TargetScanReport, CoreError> {
        let (target, root_folder, media_item, existing_files, file_ep_map, item_episodes) = {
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
            let existing_files = media_files::Entity::find()
                .filter(media_files::Column::VersionTargetId.eq(target.id))
                .order_by_asc(media_files::Column::Id)
                .all(conn)
                .await?;
            let mut file_ep_map: HashMap<i64, Vec<EpisodeId>> = HashMap::new();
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
                        .push(EpisodeId::new(j.episode_id));
                }
            }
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
            (
                target,
                root_folder,
                media_item,
                existing_files,
                file_ep_map,
                item_episodes,
            )
        };

        let cfg = load_media_management_config(&self.config_store).await?;
        let profile = match target.quality_profile_id {
            Some(pid) => Some(
                self.quality
                    .get_domain_profile(QualityProfileId::new(pid))
                    .await?,
            ),
            None => None,
        };
        let ruleset = self.quality.compiled_ruleset().await?;

        let mut report = TargetScanReport {
            target_id,
            media_item_id: MediaItemId::new(media_item.id),
            files_scanned: 0,
            files_added: 0,
            files_updated: 0,
            files_unchanged: 0,
            files_probed: 0,
            files_pruned: 0,
            unmapped_video_files: Vec::new(),
        };

        let root_path = PathBuf::from(&root_folder.path);
        let root_path_chk = root_path.clone();
        let target_folder_rel = target.folder_path.clone();
        let (target_dir, root_is_empty, target_exists) = tokio::task::spawn_blocking(move || {
            let root_exists = root_path_chk.exists() && root_path_chk.is_dir();
            let root_is_empty = if root_exists {
                std::fs::read_dir(&root_path_chk)
                    .map(|mut rd| rd.next().is_none())
                    .unwrap_or(true)
            } else {
                true
            };
            let target_dir = resolve_target_dir(&root_path_chk, &target_folder_rel)?;
            let target_exists = target_dir.exists();
            Ok::<_, CoreError>((target_dir, root_is_empty, target_exists))
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("Scan dir resolution panicked: {e}")))??;

        let can_prune = opts.prune_missing && !(root_is_empty && !existing_files.is_empty());

        let mut existing_by_path: HashMap<String, &media_files::Model> = existing_files
            .iter()
            .map(|f| (f.relative_path.clone(), f))
            .collect();

        if !target_exists {
            if can_prune && !existing_files.is_empty() {
                let mut unmonitor_ep_ids = BTreeSet::new();
                for existing in &existing_files {
                    if let Some(ep_ids) = file_ep_map.get(&existing.id) {
                        unmonitor_ep_ids.extend(ep_ids.iter().map(|e| e.as_i64()));
                    }
                    self.targets
                        .remove_media_file(MediaFileId::new(existing.id))
                        .await?;
                    report.files_pruned += 1;
                }
                if cfg.unmonitor_deleted_media && report.files_pruned > 0 {
                    self.apply_unmonitor_deleted(
                        target_id,
                        &media_item.media_type,
                        unmonitor_ep_ids,
                        profile.as_ref(),
                        ruleset.as_ref(),
                    )
                    .await?;
                }
            }
            return Ok(report);
        }

        let ffprobe_ok = if cfg.use_ffprobe {
            self.prober.is_available().await
        } else {
            false
        };

        let recycle_bin = cfg.recycle_bin_path.as_deref().map(PathBuf::from);
        let discovered = discover_video_files_in_dir(
            root_path.clone(),
            target_dir.clone(),
            recycle_bin,
        )
        .await?;

        report.files_scanned = discovered.len();
        let mut seen_paths: HashSet<String> = HashSet::with_capacity(discovered.len());
        let valid_ep_set: HashSet<i64> = item_episodes.iter().map(|e| e.id).collect();

        struct PendingScanFile {
            relative_path: String,
            size_bytes: i64,
            part_number: Option<i32>,
            meta: crate::media_fs::ExtractedFileMetadata,
            source_name: String,
            media_info_json: Option<String>,
            episode_ids: Vec<i64>,
            target_edition: Option<String>,
        }
        let mut pending_upserts: Vec<PendingScanFile> = Vec::new();

        for file in discovered {
            if cancel.is_cancelled() {
                return Err(CoreError::BadRequest("Scan cancelled".to_string()));
            }
            seen_paths.insert(file.relative_path.clone());

            let existing_opt = existing_by_path.remove(&file.relative_path);
            let existing_ep_ids: Vec<EpisodeId> = existing_opt
                .and_then(|e| file_ep_map.get(&e.id))
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|eid| valid_ep_set.contains(&eid.as_i64()))
                .collect();

            let unchanged = existing_opt.is_some_and(|e| {
                e.size_bytes == file.size_bytes
                    && !opts.force_reprobe
                    && (!cfg.use_ffprobe || !ffprobe_ok || e.media_info_json.is_some())
                    && (media_item.media_type == "movie" || !existing_ep_ids.is_empty())
            });
            if unchanged {
                report.files_unchanged += 1;
                continue;
            }

            let source_name = existing_opt
                .and_then(|e| e.original_filename.as_deref())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&file.file_name);

            let matched_episode_ids: Vec<i64> = if media_item.media_type != "movie" {
                if !existing_ep_ids.is_empty() {
                    existing_ep_ids.iter().map(|e| e.as_i64()).collect()
                } else {
                    let parsed_for_matching = parse_release_name(source_name);
                    let mut ep_ids = match_episodes_for_file(
                        &media_item.media_type,
                        &parsed_for_matching,
                        &file.file_name,
                        file.parent_dir_name.as_deref(),
                        &item_episodes,
                    );
                    if ep_ids.is_empty() && source_name != file.file_name {
                        let fallback_parsed = parse_release_name(&file.file_name);
                        ep_ids = match_episodes_for_file(
                            &media_item.media_type,
                            &fallback_parsed,
                            &file.file_name,
                            file.parent_dir_name.as_deref(),
                            &item_episodes,
                        );
                    }
                    if ep_ids.is_empty() {
                        report.unmapped_video_files.push(file.relative_path);
                        continue;
                    }
                    ep_ids.into_iter().map(|e| e.as_i64()).collect()
                }
            } else {
                Vec::new()
            };

            let probed = if cfg.use_ffprobe && ffprobe_ok {
                let p = self.prober.probe_file(&file.abs_path).await;
                if p.is_some() {
                    report.files_probed += 1;
                }
                p
            } else {
                None
            };

            let existing_real_json = existing_opt
                .and_then(|e| e.media_info_json.clone())
                .filter(|s| !is_probe_failed_sentinel(Some(s)));
            let preserved_probed = if probed.is_none() {
                existing_real_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<ProbedMediaInfo>(s).ok())
            } else {
                None
            };

            let meta = extract_file_metadata(
                &file.relative_path,
                Some(source_name),
                file.size_bytes,
                media_item.runtime_mins,
                media_item.original_language.as_deref(),
                probed.as_ref().or(preserved_probed.as_ref()),
                profile.as_ref(),
                Some(ruleset.as_ref()),
            );

            let final_media_info_json = if probed.is_some() {
                meta.media_info_json.clone()
            } else if let Some(prev) = existing_real_json {
                Some(prev)
            } else if cfg.use_ffprobe {
                Some(PROBE_FAILED_SENTINEL.to_string())
            } else {
                existing_opt.and_then(|e| e.media_info_json.clone())
            };

            if existing_opt.is_some() {
                report.files_updated += 1;
            } else {
                report.files_added += 1;
            }

            pending_upserts.push(PendingScanFile {
                relative_path: file.relative_path,
                size_bytes: file.size_bytes,
                part_number: existing_opt.and_then(|e| e.part_number),
                meta,
                source_name: source_name.to_string(),
                media_info_json: final_media_info_json,
                episode_ids: matched_episode_ids,
                target_edition: target.edition.clone(),
            });
        }

        let mut pruned_ids: Vec<i64> = Vec::new();
        let mut pruned_ep_ids: BTreeSet<i64> = BTreeSet::new();
        if can_prune {
            for existing in &existing_files {
                if !seen_paths.contains(&existing.relative_path) {
                    if let Some(ep_ids) = file_ep_map.get(&existing.id) {
                        pruned_ep_ids.extend(ep_ids.iter().map(|e| e.as_i64()));
                    }
                    pruned_ids.push(existing.id);
                    report.files_pruned += 1;
                }
            }
        }

        if !pending_upserts.is_empty() || !pruned_ids.is_empty() {
            let now = Utc::now().fixed_offset();
            let media_item_type = media_item.media_type.clone();
            let unmonitor_deleted = cfg.unmonitor_deleted_media;
            let profile_tx = profile.clone();
            let ruleset_tx = Arc::clone(&ruleset);

            self.db
                .write_tx(|tx| {
                    Box::pin(async move {
                        let Some(target_row) =
                            version_targets::Entity::find_by_id(target_id.as_i64())
                                .one(tx)
                                .await?
                        else {
                            return Err(CoreError::NotFound(format!(
                                "Version target {} not found",
                                target_id.as_i64()
                            )));
                        };

                        if !pending_upserts.is_empty() {
                            let ep_by_rel: HashMap<String, Vec<i64>> = pending_upserts
                                .iter()
                                .map(|p| (p.relative_path.clone(), p.episode_ids.clone()))
                                .collect();
                            let models: Vec<media_files::ActiveModel> = pending_upserts
                                .into_iter()
                                .map(|p| media_files::ActiveModel {
                                    version_target_id: Set(target_row.id),
                                    relative_path: Set(p.relative_path),
                                    size_bytes: Set(p.size_bytes),
                                    part_number: Set(p.part_number),
                                    resolution: Set(clean_opt_len_str(p.meta.resolution, 32)),
                                    video_codec: Set(clean_opt_len_str(p.meta.video_codec, 32)),
                                    hdr_format: Set(clean_opt_len_str(p.meta.hdr_format, 32)),
                                    audio_codec: Set(clean_opt_len_str(p.meta.audio_codec, 32)),
                                    audio_channels: Set(clean_opt_len_str(
                                        p.meta.audio_channels,
                                        16,
                                    )),
                                    audio_languages: Set(clean_opt_len_str(
                                        p.meta.audio_languages_csv,
                                        255,
                                    )),
                                    subtitle_languages: Set(clean_opt_len_str(
                                        p.meta.subtitle_languages_csv,
                                        255,
                                    )),
                                    release_group: Set(clean_opt_len_str(
                                        p.meta.release_group,
                                        64,
                                    )),
                                    quality_source: Set(clean_opt_len_str(
                                        p.meta.quality_source,
                                        32,
                                    )),
                                    quality_tier: Set(clean_opt_len_str(p.meta.quality_tier, 64)),
                                    custom_format_score: Set(p.meta.custom_format_score),
                                    edition: Set(clean_opt_len_str(
                                        p.meta.edition.or(p.target_edition),
                                        128,
                                    )),
                                    original_filename: Set(clean_opt_len_str(
                                        Some(p.source_name),
                                        512,
                                    )),
                                    media_info_json: Set(p.media_info_json),
                                    discovered_at: Set(now),
                                    ..Default::default()
                                })
                                .collect();

                            for chunk in models.chunks(SCAN_DB_BATCH_CHUNK) {
                                match media_files::Entity::insert_many(chunk.to_vec())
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
                            }

                            let all_target_files = media_files::Entity::find()
                                .filter(media_files::Column::VersionTargetId.eq(target_row.id))
                                .all(tx)
                                .await?;
                            let touched_ids: Vec<i64> = all_target_files
                                .iter()
                                .filter(|f| ep_by_rel.contains_key(&f.relative_path))
                                .map(|f| f.id)
                                .collect();
                            for chunk in touched_ids.chunks(SCAN_DB_BATCH_CHUNK) {
                                media_file_episodes::Entity::delete_many()
                                    .filter(
                                        media_file_episodes::Column::MediaFileId
                                            .is_in(chunk.to_vec()),
                                    )
                                    .exec(tx)
                                    .await?;
                            }
                            let mut join_models: Vec<media_file_episodes::ActiveModel> = Vec::new();
                            for f in &all_target_files {
                                if let Some(ep_ids) = ep_by_rel.get(&f.relative_path) {
                                    for &eid in ep_ids {
                                        join_models.push(media_file_episodes::ActiveModel {
                                            media_file_id: Set(f.id),
                                            episode_id: Set(eid),
                                        });
                                    }
                                }
                            }
                            for chunk in join_models.chunks(SCAN_DB_BATCH_CHUNK) {
                                media_file_episodes::Entity::insert_many(chunk.to_vec())
                                    .exec(tx)
                                    .await?;
                            }
                        }

                        if !pruned_ids.is_empty() {
                            for chunk in pruned_ids.chunks(SCAN_DB_BATCH_CHUNK) {
                                media_files::Entity::delete_many()
                                    .filter(media_files::Column::Id.is_in(chunk.to_vec()))
                                    .exec(tx)
                                    .await?;
                            }
                            if unmonitor_deleted {
                                let remaining_files = media_files::Entity::find()
                                    .filter(media_files::Column::VersionTargetId.eq(target_row.id))
                                    .all(tx)
                                    .await?;
                                if media_item_type == "movie" {
                                    if remaining_files.is_empty() && target_row.monitored {
                                        let mut active: version_targets::ActiveModel =
                                            target_row.clone().into();
                                        active.monitored = Set(false);
                                        active.updated_at = Set(now);
                                        active.update(tx).await?;
                                    }
                                } else if !pruned_ep_ids.is_empty() {
                                    let remaining_ids: Vec<i64> =
                                        remaining_files.iter().map(|f| f.id).collect();
                                    let still_covered: HashSet<i64> = if remaining_ids.is_empty() {
                                        HashSet::new()
                                    } else {
                                        media_file_episodes::Entity::find()
                                            .filter(
                                                media_file_episodes::Column::MediaFileId
                                                    .is_in(remaining_ids),
                                            )
                                            .all(tx)
                                            .await?
                                            .into_iter()
                                            .map(|j| j.episode_id)
                                            .collect()
                                    };
                                    let to_unmonitor: Vec<i64> = pruned_ep_ids
                                        .into_iter()
                                        .filter(|eid| !still_covered.contains(eid))
                                        .collect();
                                    for chunk in to_unmonitor.chunks(SCAN_DB_BATCH_CHUNK) {
                                        version_target_episodes::Entity::update_many()
                                            .col_expr(
                                                version_target_episodes::Column::Monitored,
                                                Expr::value(false),
                                            )
                                            .filter(
                                                version_target_episodes::Column::VersionTargetId
                                                    .eq(target_row.id),
                                            )
                                            .filter(
                                                version_target_episodes::Column::EpisodeId
                                                    .is_in(chunk.to_vec()),
                                            )
                                            .exec(tx)
                                            .await?;
                                    }
                                }
                            }
                        }

                        recompute_target_rollups(
                            tx,
                            target_id,
                            profile_tx.as_ref(),
                            Some(ruleset_tx.as_ref()),
                        )
                        .await?;
                        Ok::<_, CoreError>(())
                    })
                })
                .await?;

            self.events.publish(DomainEvent::MediaUpdated {
                media_item_id: MediaItemId::new(media_item.id),
                reason: "scan.target_updated".to_string(),
            });
        }

        Ok(report)
    }

    pub async fn scan_library(
        &self,
        library_id: LibraryId,
        opts: ScanOptions,
        cancel: CancellationToken,
    ) -> Result<LibraryScanReport, CoreError> {
        let (library, rfs, targets) = {
            let conn = self.db.read().conn();
            let library = libraries::Entity::find_by_id(library_id.as_i64())
                .one(conn)
                .await?
                .ok_or_else(|| {
                    CoreError::NotFound(format!("Library {} not found", library_id.as_i64()))
                })?;
            let rfs = root_folders::Entity::find()
                .filter(root_folders::Column::LibraryId.eq(library.id))
                .order_by_asc(root_folders::Column::Id)
                .all(conn)
                .await?;
            let targets = version_targets::Entity::find()
                .filter(version_targets::Column::LibraryId.eq(library.id))
                .order_by_asc(version_targets::Column::Id)
                .all(conn)
                .await?;
            (library, rfs, targets)
        };

        let cfg = load_media_management_config(&self.config_store).await?;
        let rf_map: HashMap<i64, String> = rfs.iter().map(|r| (r.id, r.path.clone())).collect();

        let mut report = LibraryScanReport {
            library_id: LibraryId::new(library.id),
            targets_scanned: 0,
            files_scanned: 0,
            files_added: 0,
            files_updated: 0,
            files_unchanged: 0,
            files_probed: 0,
            files_pruned: 0,
            unmatched_files: Vec::new(),
            warnings: Vec::new(),
        };

        let target_dir_pairs: Vec<(String, String)> = targets
            .iter()
            .filter_map(|t| {
                rf_map
                    .get(&t.root_folder_id)
                    .map(|r| (r.clone(), t.folder_path.clone()))
            })
            .collect();
        let mut owned_dirs: HashSet<PathBuf> = tokio::task::spawn_blocking(move || {
            let mut set = HashSet::new();
            for (root_str, folder_str) in target_dir_pairs {
                if let Ok(td) = resolve_target_dir(Path::new(&root_str), &folder_str) {
                    if let Ok(canon) = std::fs::canonicalize(&td) {
                        set.insert(canon);
                    } else {
                        set.insert(td);
                    }
                }
            }
            set
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("Resolve target dirs panicked: {e}")))?;

        let _ = &mut owned_dirs;
        for target in &targets {
            if cancel.is_cancelled() {
                return Err(CoreError::BadRequest("Library scan cancelled".to_string()));
            }
            match self
                .scan_target(VersionTargetId::new(target.id), opts, cancel.clone())
                .await
            {
                Ok(target_report) => {
                    report.targets_scanned += 1;
                    report.files_scanned += target_report.files_scanned;
                    report.files_added += target_report.files_added;
                    report.files_updated += target_report.files_updated;
                    report.files_unchanged += target_report.files_unchanged;
                    report.files_probed += target_report.files_probed;
                    report.files_pruned += target_report.files_pruned;
                    for unmapped in target_report.unmapped_video_files {
                        report.warnings.push(format!(
                            "Unmapped video file in target {}: {}",
                            target_report.target_id, unmapped
                        ));
                    }
                }
                Err(err) => {
                    if cancel.is_cancelled() {
                        return Err(err);
                    }
                    report.warnings.push(format!(
                        "Target {} ('{}') scan failed: {err}",
                        target.id, target.label
                    ));
                }
            }
        }

        let recycle_bin = cfg.recycle_bin_path.as_deref().map(PathBuf::from);
        let mut truncated = false;
        for rf in rfs {
            if cancel.is_cancelled() {
                return Err(CoreError::BadRequest("Library scan cancelled".to_string()));
            }
            let rf_path = PathBuf::from(&rf.path);
            let rf_check_path = rf_path.clone();
            let rf_accessible = tokio::task::spawn_blocking(move || {
                rf_check_path.exists() && rf_check_path.is_dir()
            })
            .await
            .unwrap_or(false);
            if !rf_accessible {
                report.warnings.push(format!(
                    "Root folder '{}' does not exist or is not a directory",
                    rf.path
                ));
                continue;
            }
            let remaining = MAX_UNMATCHED_FILES.saturating_sub(report.unmatched_files.len());
            if remaining == 0 {
                truncated = true;
                continue;
            }
            let (found, hit_cap) = discover_unmatched_files(
                RootFolderId::new(rf.id),
                rf_path,
                owned_dirs.clone(),
                recycle_bin.clone(),
                remaining,
            )
            .await?;
            report.unmatched_files.extend(found);
            if hit_cap {
                truncated = true;
            }
        }
        if truncated {
            report.warnings.push(format!(
                "Unmatched discovery capped at {MAX_UNMATCHED_FILES} files"
            ));
        }

        Ok(report)
    }

    async fn apply_unmonitor_deleted(
        &self,
        target_id: VersionTargetId,
        media_type: &str,
        pruned_episode_ids: BTreeSet<i64>,
        profile: Option<&marquee_domain::quality::QualityProfile>,
        ruleset: &marquee_domain::quality::CompiledRuleset,
    ) -> Result<(), CoreError> {
        let media_type = media_type.to_string();
        let profile = profile.cloned();
        let ruleset = ruleset.clone();
        let now = Utc::now().fixed_offset();

        let modified_item = self
            .db
            .write_tx(|tx| {
                let media_type = media_type.clone();
                let pruned_episode_ids = pruned_episode_ids.clone();
                let profile = profile.clone();
                let ruleset = ruleset.clone();
                Box::pin(async move {
                    let Some(target) = version_targets::Entity::find_by_id(target_id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Ok::<Option<MediaItemId>, CoreError>(None);
                    };

                    let mut changed = false;
                    let remaining_files = media_files::Entity::find()
                        .filter(media_files::Column::VersionTargetId.eq(target.id))
                        .all(tx)
                        .await?;

                    if media_type == "movie" {
                        if remaining_files.is_empty() && target.monitored {
                            let mut active: version_targets::ActiveModel = target.clone().into();
                            active.monitored = Set(false);
                            active.updated_at = Set(now);
                            active.update(tx).await?;
                            changed = true;
                        }
                    } else if !pruned_episode_ids.is_empty() {
                        let remaining_ids: Vec<i64> = remaining_files.iter().map(|f| f.id).collect();
                        let still_covered: HashSet<i64> = if remaining_ids.is_empty() {
                            HashSet::new()
                        } else {
                            media_file_episodes::Entity::find()
                                .filter(
                                    media_file_episodes::Column::MediaFileId.is_in(remaining_ids),
                                )
                                .all(tx)
                                .await?
                                .into_iter()
                                .map(|j| j.episode_id)
                                .collect()
                        };

                        for ep_id in pruned_episode_ids {
                            if still_covered.contains(&ep_id) {
                                continue;
                            }
                            if let Some(vte) = version_target_episodes::Entity::find()
                                .filter(
                                    version_target_episodes::Column::VersionTargetId.eq(target.id),
                                )
                                .filter(version_target_episodes::Column::EpisodeId.eq(ep_id))
                                .one(tx)
                                .await?
                                && vte.monitored
                            {
                                let mut active: version_target_episodes::ActiveModel = vte.into();
                                active.monitored = Set(false);
                                active.update(tx).await?;
                                changed = true;
                            }
                        }
                    }

                    if changed {
                        recompute_target_rollups(
                            tx,
                            target_id,
                            profile.as_ref(),
                            Some(&ruleset),
                        )
                        .await?;
                        Ok(Some(MediaItemId::new(target.media_item_id)))
                    } else {
                        Ok(None)
                    }
                })
            })
            .await?;

        if let Some(mid) = modified_item {
            self.events.publish(DomainEvent::MediaUpdated {
                media_item_id: mid,
                reason: "scan.unmonitored_deleted".to_string(),
            });
        }

        Ok(())
    }
}

pub struct LibraryScanJobHandler;

#[async_trait]
impl JobHandler for LibraryScanJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let force_reprobe = ctx
            .payload
            .get("force_reprobe")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| ctx.kind == JOB_LIBRARY_RESCAN);
        let prune_missing = ctx
            .payload
            .get("prune_missing")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let opts = ScanOptions {
            force_reprobe,
            prune_missing,
        };

        if let Some(tid) = ctx
            .payload
            .get("version_target_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok()))
        {
            ctx.report_progress(0, 1, Some(format!("Scanning target {tid}")))
                .await?;
            let report = ctx
                .runtime
                .scanner
                .scan_target(VersionTargetId::new(tid), opts, ctx.cancel.clone())
                .await?;
            ctx.report_progress(1, 1, Some("Target scan completed".to_string()))
                .await?;
            return Ok(Some(json!({
                "report": report,
                "message": format!("Scanned target {tid}"),
            })));
        }

        if let Some(lid) = ctx
            .payload
            .get("library_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok()))
        {
            ctx.report_progress(0, 1, Some(format!("Scanning library {lid}")))
                .await?;
            let report = ctx
                .runtime
                .scanner
                .scan_library(LibraryId::new(lid), opts, ctx.cancel.clone())
                .await?;
            ctx.report_progress(
                1,
                1,
                Some(format!(
                    "Library scan completed ({} target(s), {} added, {} pruned)",
                    report.targets_scanned, report.files_added, report.files_pruned
                )),
            )
            .await?;
            return Ok(Some(json!({
                "report": report,
                "message": format!("Scanned library {lid}"),
            })));
        }

        let enabled_libs = {
            let conn = ctx.runtime.db.read().conn();
            libraries::Entity::find()
                .filter(libraries::Column::Enabled.eq(true))
                .order_by_asc(libraries::Column::Id)
                .all(conn)
                .await?
        };
        let total = i32::try_from(enabled_libs.len()).unwrap_or(i32::MAX);
        let mut reports = Vec::with_capacity(enabled_libs.len());
        for (idx, lib) in enabled_libs.into_iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                anyhow::bail!("Library scan job cancelled");
            }
            let current = i32::try_from(idx).unwrap_or(i32::MAX);
            ctx.report_progress(current, total, Some(format!("Scanning library '{}'", lib.name)))
                .await?;
            let report = ctx
                .runtime
                .scanner
                .scan_library(LibraryId::new(lib.id), opts, ctx.cancel.clone())
                .await?;
            reports.push(report);
        }
        ctx.report_progress(total, total, Some("All enabled libraries scanned".to_string()))
            .await?;

        Ok(Some(json!({
            "libraries": reports,
            "message": format!("Scanned {} enabled library(ies)", total),
        })))
    }
}

async fn discover_video_files_in_dir(
    root_path: PathBuf,
    target_dir: PathBuf,
    recycle_bin: Option<PathBuf>,
) -> Result<Vec<DiscoveredVideoFile>, CoreError> {
    tokio::task::spawn_blocking(move || {
        let root_canon = std::fs::canonicalize(&root_path).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!(
                "Failed canonicalizing root '{}': {e}",
                root_path.display()
            ))
        })?;
        let target_canon = std::fs::canonicalize(&target_dir).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!(
                "Failed canonicalizing target dir '{}': {e}",
                target_dir.display()
            ))
        })?;
        let target_base_name = target_canon
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_string);

        let mut files = Vec::new();
        let walker = WalkDir::new(&target_canon)
            .follow_links(false)
            .max_depth(MAX_SCAN_DEPTH)
            .into_iter()
            .filter_entry(|entry| {
                if entry.depth() == 0 {
                    return true;
                }
                if entry.file_type().is_symlink() {
                    return false;
                }
                if entry.file_type().is_dir() {
                    let name = entry.file_name().to_str().unwrap_or("");
                    if is_ignored_dir_name(name) {
                        return false;
                    }
                    if is_within_recycle_bin(entry.path(), recycle_bin.as_deref()) {
                        return false;
                    }
                }
                true
            });

        for entry in walker.filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if ensure_within_root(&root_canon, path).is_err() {
                continue;
            }
            if !is_video_file(path) {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_anime_extra_filename(file_name) {
                continue;
            }
            let Ok(rel) = path.strip_prefix(&target_canon) else {
                continue;
            };
            let Ok(relative_path) = normalize_rel_path(rel) else {
                continue;
            };
            let size_bytes = entry
                .metadata()
                .map(|m| i64::try_from(m.len()).unwrap_or(i64::MAX))
                .unwrap_or(0);
            let parent_dir_name = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .map(str::to_string)
                .filter(|name| target_base_name.as_deref() != Some(name.as_str()));

            files.push(DiscoveredVideoFile {
                abs_path: path.to_path_buf(),
                relative_path,
                file_name: file_name.to_string(),
                parent_dir_name,
                size_bytes,
            });
        }

        files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(files)
    })
    .await
    .map_err(|e| CoreError::Internal(anyhow::anyhow!("Directory walk task panicked: {e}")))?
}

async fn discover_unmatched_files(
    root_folder_id: RootFolderId,
    rf_path: PathBuf,
    owned_dirs: HashSet<PathBuf>,
    recycle_bin: Option<PathBuf>,
    max_items: usize,
) -> Result<(Vec<UnmatchedFile>, bool), CoreError> {
    tokio::task::spawn_blocking(move || {
        let rf_canon = std::fs::canonicalize(&rf_path).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!(
                "Failed canonicalizing root '{}': {e}",
                rf_path.display()
            ))
        })?;

        let mut out = Vec::new();
        let mut hit_cap = false;
        let walker = WalkDir::new(&rf_canon)
            .follow_links(false)
            .max_depth(MAX_SCAN_DEPTH)
            .into_iter()
            .filter_entry(|entry| {
                if entry.depth() == 0 {
                    return true;
                }
                if entry.file_type().is_symlink() {
                    return false;
                }
                if entry.file_type().is_dir() {
                    let name = entry.file_name().to_str().unwrap_or("");
                    if is_ignored_dir_name(name) {
                        return false;
                    }
                    if is_within_recycle_bin(entry.path(), recycle_bin.as_deref()) {
                        return false;
                    }
                    if owned_dirs.contains(entry.path()) {
                        return false;
                    }
                }
                true
            });

        for entry in walker.filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if ensure_within_root(&rf_canon, path).is_err() || !is_video_file(path) {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_anime_extra_filename(file_name) {
                continue;
            }
            let Ok(rel) = path.strip_prefix(&rf_canon) else {
                continue;
            };
            let Ok(relative_path) = normalize_rel_path(rel) else {
                continue;
            };
            if out.len() >= max_items {
                hit_cap = true;
                break;
            }

            let parsed = parse_release_name(file_name);
            let parsed_episodes = if !parsed.episodes.is_empty() {
                parsed.episodes
            } else {
                parsed.episode.into_iter().collect()
            };
            let size_bytes = entry
                .metadata()
                .map(|m| i64::try_from(m.len()).unwrap_or(i64::MAX))
                .unwrap_or(0);

            out.push(UnmatchedFile {
                root_folder_id,
                relative_path,
                size_bytes,
                parsed_title: parsed.title,
                parsed_year: parsed.year,
                parsed_season: parsed.season,
                parsed_episodes,
            });
        }

        out.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok((out, hit_cap))
    })
    .await
    .map_err(|e| CoreError::Internal(anyhow::anyhow!("Unmatched walk task panicked: {e}")))?
}

fn match_episodes_for_file(
    media_type: &str,
    parsed: &ParsedRelease,
    file_name: &str,
    parent_dir_name: Option<&str>,
    episodes: &[episodes::Model],
) -> Vec<EpisodeId> {
    if episodes.is_empty() {
        return Vec::new();
    }

    let folder_season = parent_dir_name.and_then(extract_season_from_folder);
    let season = parsed.season.or(folder_season);

    let ep_nums: Vec<i32> = if !parsed.episodes.is_empty() {
        parsed.episodes.clone()
    } else if let Some(ep) = parsed.episode {
        vec![ep]
    } else if folder_season.is_some() {
        extract_bare_episode_number(file_name).into_iter().collect()
    } else {
        Vec::new()
    };

    let mut matched_ids = BTreeSet::new();

    // 1. Standard (season, episode) first; fall back to scene (scene_season, scene_episode) per token.
    if let Some(s) = season
        && !ep_nums.is_empty()
    {
        for &ep_num in &ep_nums {
            let mut found_canonical = false;
            for ep in episodes {
                if ep.season_number == s && ep.episode_number == ep_num {
                    matched_ids.insert(ep.id);
                    found_canonical = true;
                }
            }
            if !found_canonical {
                for ep in episodes {
                    if ep.scene_season_number == Some(s) && ep.scene_episode_number == Some(ep_num) {
                        matched_ids.insert(ep.id);
                    }
                }
            }
        }
    }

    // 2. Daily show air-date matching (YYYY-MM-DD).
    if matched_ids.is_empty()
        && let Some(ref air_date) = parsed.air_date
    {
        for ep in episodes {
            if ep.air_date.as_deref() == Some(air_date.as_str()) {
                matched_ids.insert(ep.id);
            }
        }
    }

    // 3. Anime / absolute episode matching (single or bounded range).
    if matched_ids.is_empty()
        && (media_type == "anime" || parsed.season.is_none())
        && let Some(abs_start) = parsed.absolute_episode
    {
        let abs_end = parsed
            .absolute_episode_end
            .filter(|&end| end >= abs_start && end - abs_start <= 50)
            .unwrap_or(abs_start);
        for abs_num in abs_start..=abs_end {
            let mut found_canonical = false;
            for ep in episodes {
                if ep.absolute_number == Some(abs_num) {
                    matched_ids.insert(ep.id);
                    found_canonical = true;
                }
            }
            if !found_canonical {
                for ep in episodes {
                    if ep.scene_absolute_number == Some(abs_num) {
                        matched_ids.insert(ep.id);
                    }
                }
            }
        }
    }

    matched_ids.into_iter().map(EpisodeId::new).collect()
}

fn clean_opt_len_str(raw: Option<String>, max_len: usize) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(max_len).collect())
}
