use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use chrono::Utc;
use marquee_db::DbPools;
use marquee_db::entities::{
    episodes, import_exclusions, libraries, media_external_ids, media_file_episodes, media_files,
    media_items, root_folders, version_target_episodes, version_targets,
};
use marquee_db::rollups::recompute_target_rollups;
use marquee_domain::parser::{
    ParsedRelease, extract_bare_episode_number, extract_season_from_folder,
    is_anime_extra_filename, is_video_file, parse_release_name,
};
use marquee_domain::{
    EpisodeId, EpisodeOrdering, ExternalIdProvider, LibraryId, MediaItemId, MediaType,
    MinimumAvailability, MonitorPreset, QualityProfileId, RootFolderId, ScanProfileMode,
    SeriesType, SourceKind, VersionTargetId,
};
use marquee_integrations::mediainfo::{MediaInfoProber, ProbedMediaInfo};
use marquee_integrations::metadata::TmdbClient;
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use crate::catalog::{
    CatalogService, UpsertEpisodeInput, UpsertMovieInput, UpsertSeasonInput, UpsertSeriesInput,
};
use crate::config_store::ConfigStore;
use crate::error::CoreError;
use crate::events::{DomainEvent, EventBus};
use crate::jobs::{JobContext, JobHandler};
use crate::media_fs::{
    ensure_within_root, extract_file_metadata, is_ignored_dir_name, is_within_recycle_bin,
    load_media_management_config, normalize_rel_path, resolve_target_dir,
};
use crate::quality::QualityService;
use crate::settings::SettingsService;
use crate::targets::{CreateVersionTargetInput, TargetService, UpdateVersionTargetInput};

pub const JOB_LIBRARY_SCAN: &str = "library_scan";
pub const JOB_LIBRARY_RESCAN: &str = "library_rescan";
pub const JOB_LIBRARY_SCAN_ALL: &str = "library_scan_all";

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
    pub items_discovered: usize,
    pub tmdb_matched: usize,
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

#[derive(Debug, Clone)]
struct DiscoveredCandidate {
    root_folder_id: RootFolderId,
    folder_rel: String,
    is_standalone_file: bool,
    is_multi_version_sibling: bool,
    files: Vec<UnmatchedFile>,
}

/// Detect multi-part movie file markers (`CD1`, `Part 2`, `Disc 1`, `Pt.1`, etc.) so split
/// movie parts stay grouped into a single target instead of being treated as separate versions.
fn extract_movie_part_number(file_name: &str) -> Option<u32> {
    let stem = file_name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(file_name);
    let tokens: Vec<String> = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();
    for (idx, tok) in tokens.iter().enumerate() {
        for prefix in ["cd", "part", "pt", "disc", "disk"] {
            if let Some(rest) = tok.strip_prefix(prefix) {
                if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(n) = rest.parse::<u32>()
                        && (1..=9).contains(&n)
                    {
                        return Some(n);
                    }
                } else if rest.is_empty()
                    && let Some(next) = tokens.get(idx + 1)
                    && next.chars().all(|c| c.is_ascii_digit())
                    && let Ok(n) = next.parse::<u32>()
                    && (1..=9).contains(&n)
                {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn format_resolution_label(resolution: Option<&str>) -> Option<&'static str> {
    let res = resolution?.trim().to_ascii_lowercase();
    match res.as_str() {
        "2160p" | "4k" | "uhd" => Some("4K"),
        "1080p" => Some("1080p"),
        "720p" => Some("720p"),
        "576p" | "480p" | "sd" => Some("SD"),
        _ => None,
    }
}

fn group_discovered_candidates(
    root_folder_id: RootFolderId,
    media_type: MediaType,
    found: Vec<UnmatchedFile>,
    unmatched_out: &mut Vec<UnmatchedFile>,
) -> Vec<DiscoveredCandidate> {
    let mut out = Vec::new();
    if media_type != MediaType::Movie {
        // Series / Anime: group by top-level show folder directly under the root folder.
        let mut grouped: BTreeMap<String, Vec<UnmatchedFile>> = BTreeMap::new();
        for uf in found {
            if let Some((first_segment, _rest)) = uf.relative_path.split_once('/') {
                grouped
                    .entry(first_segment.to_string())
                    .or_default()
                    .push(uf);
            } else {
                // Standalone video file directly inside a series/anime root without a show folder.
                unmatched_out.push(uf);
            }
        }
        for (folder_rel, files) in grouped {
            out.push(DiscoveredCandidate {
                root_folder_id,
                folder_rel,
                is_standalone_file: false,
                is_multi_version_sibling: false,
                files,
            });
        }
        return out;
    }

    // Movies: group by immediate parent directory so nested collection/franchise folders
    // (e.g. `Star Wars Collection/Star Wars (1977)/...`) are discovered as distinct movies.
    let mut by_parent: BTreeMap<String, Vec<UnmatchedFile>> = BTreeMap::new();
    for uf in found {
        let parent = uf
            .relative_path
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_default();
        by_parent.entry(parent).or_default().push(uf);
    }

    for (parent_dir, files) in by_parent {
        if parent_dir.is_empty() {
            // Standalone movie files directly in the root folder.
            for uf in files {
                out.push(DiscoveredCandidate {
                    root_folder_id,
                    folder_rel: uf.relative_path.clone(),
                    is_standalone_file: true,
                    is_multi_version_sibling: false,
                    files: vec![uf],
                });
            }
            continue;
        }

        if files.len() == 1 {
            out.push(DiscoveredCandidate {
                root_folder_id,
                folder_rel: parent_dir,
                is_standalone_file: false,
                is_multi_version_sibling: false,
                files,
            });
            continue;
        }

        // Multiple video files inside the same folder:
        // Keep together only if they are multi-part splits (CD1/CD2, Part 1/Part 2) of one movie.
        let all_parts = files.iter().all(|f| {
            let leaf = f.relative_path.rsplit('/').next().unwrap_or(&f.relative_path);
            extract_movie_part_number(leaf).is_some()
        });
        if all_parts {
            out.push(DiscoveredCandidate {
                root_folder_id,
                folder_rel: parent_dir,
                is_standalone_file: false,
                is_multi_version_sibling: false,
                files,
            });
            continue;
        }

        // Otherwise split each video file into its own candidate so both:
        // - flat multi-movie directories (`Collection/MovieA.mkv`, `Collection/MovieB.mkv`), and
        // - Plex/Jellyfin multi-version directories (`Dune (2021)/Dune - 1080p.mkv`, `Dune - 2160p.mkv`)
        // are indexed cleanly as distinct items or distinct version targets.
        let mut title_counts: HashMap<String, usize> = HashMap::new();
        for f in &files {
            let key = f.parsed_title.trim().to_ascii_lowercase();
            if !key.is_empty() {
                *title_counts.entry(key).or_insert(0) += 1;
            }
        }
        for uf in files {
            let title_key = uf.parsed_title.trim().to_ascii_lowercase();
            let is_sibling = title_counts.get(&title_key).copied().unwrap_or(0) > 1;
            out.push(DiscoveredCandidate {
                root_folder_id,
                folder_rel: uf.relative_path.clone(),
                is_standalone_file: true,
                is_multi_version_sibling: is_sibling,
                files: vec![uf],
            });
        }
    }

    out
}

#[derive(Clone)]
pub struct ScannerService {
    db: DbPools,
    config_store: ConfigStore,
    quality: QualityService,
    catalog: CatalogService,
    targets: TargetService,
    settings: SettingsService,
    events: EventBus,
    prober: MediaInfoProber,
}

impl ScannerService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: DbPools,
        config_store: ConfigStore,
        quality: QualityService,
        catalog: CatalogService,
        targets: TargetService,
        settings: SettingsService,
        events: EventBus,
        ffprobe_semaphore: Arc<Semaphore>,
    ) -> Self {
        Self {
            db,
            config_store,
            quality,
            catalog,
            targets,
            settings,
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
        let (
            target,
            root_folder,
            media_item,
            existing_files,
            file_ep_map,
            item_episodes,
            sibling_owned_paths,
        ) = {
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
                for chunk in fids.chunks(SCAN_DB_BATCH_CHUNK) {
                    let joins = media_file_episodes::Entity::find()
                        .filter(media_file_episodes::Column::MediaFileId.is_in(chunk.to_vec()))
                        .all(conn)
                        .await?;
                    for j in joins {
                        file_ep_map
                            .entry(j.media_file_id)
                            .or_default()
                            .push(EpisodeId::new(j.episode_id));
                    }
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
            // Sibling-file ownership safeguard: when multiple version targets share the same
            // (root_folder_id, folder_path) under shared_folder layout, exclude relative_paths
            // already owned by sibling targets so scan_target never steals or double-counts them.
            let sibling_target_ids: Vec<i64> = version_targets::Entity::find()
                .select_only()
                .column(version_targets::Column::Id)
                .filter(version_targets::Column::RootFolderId.eq(target.root_folder_id))
                .filter(version_targets::Column::FolderPath.eq(&target.folder_path))
                .filter(version_targets::Column::Id.ne(target.id))
                .into_tuple()
                .all(conn)
                .await?;
            let mut sibling_owned_paths: HashSet<String> = HashSet::new();
            if !sibling_target_ids.is_empty() {
                for chunk in sibling_target_ids.chunks(SCAN_DB_BATCH_CHUNK) {
                    let paths: Vec<String> = media_files::Entity::find()
                        .select_only()
                        .column(media_files::Column::RelativePath)
                        .filter(media_files::Column::VersionTargetId.is_in(chunk.to_vec()))
                        .into_tuple()
                        .all(conn)
                        .await?;
                    sibling_owned_paths.extend(paths);
                }
            }
            (
                target,
                root_folder,
                media_item,
                existing_files,
                file_ep_map,
                item_episodes,
                sibling_owned_paths,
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
                let pruned_ids: Vec<i64> = existing_files.iter().map(|e| e.id).collect();
                let mut unmonitor_ep_ids = BTreeSet::new();
                for existing in &existing_files {
                    if let Some(ep_ids) = file_ep_map.get(&existing.id) {
                        unmonitor_ep_ids.extend(ep_ids.iter().map(|e| e.as_i64()));
                    }
                }
                report.files_pruned = pruned_ids.len();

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
                                return Ok::<_, CoreError>(());
                            };

                            for chunk in pruned_ids.chunks(SCAN_DB_BATCH_CHUNK) {
                                media_files::Entity::delete_many()
                                    .filter(media_files::Column::Id.is_in(chunk.to_vec()))
                                    .exec(tx)
                                    .await?;
                            }

                            if unmonitor_deleted {
                                if media_item_type == "movie" {
                                    if target_row.monitored {
                                        let mut active: version_targets::ActiveModel =
                                            target_row.into();
                                        active.monitored = Set(false);
                                        active.updated_at = Set(now);
                                        active.update(tx).await?;
                                    }
                                } else if !unmonitor_ep_ids.is_empty() {
                                    let ep_vec: Vec<i64> = unmonitor_ep_ids.into_iter().collect();
                                    for chunk in ep_vec.chunks(SCAN_DB_BATCH_CHUNK) {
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

                            recompute_target_rollups(
                                tx,
                                target_id,
                                profile_tx.as_ref(),
                                Some(ruleset_tx.as_ref()),
                            )
                            .await?;
                            Ok(())
                        })
                    })
                    .await?;

                self.events.publish(DomainEvent::MediaUpdated {
                    media_item_id: MediaItemId::new(media_item.id),
                    reason: "scan.target_pruned".to_string(),
                });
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

        let discovered: Vec<_> = if sibling_owned_paths.is_empty() {
            discovered
        } else {
            discovered
                .into_iter()
                .filter(|f| {
                    existing_by_path.contains_key(&f.relative_path)
                        || !sibling_owned_paths.contains(&f.relative_path)
                })
                .collect()
        };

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
                                        let mut covered = HashSet::new();
                                        for chunk in remaining_ids.chunks(SCAN_DB_BATCH_CHUNK) {
                                            let rows = media_file_episodes::Entity::find()
                                                .filter(
                                                    media_file_episodes::Column::MediaFileId
                                                        .is_in(chunk.to_vec()),
                                                )
                                                .all(tx)
                                                .await?;
                                            covered.extend(rows.into_iter().map(|j| j.episode_id));
                                        }
                                        covered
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
        self.scan_library_with_progress(library_id, opts, cancel, None)
            .await
    }

    pub async fn scan_library_with_progress(
        &self,
        library_id: LibraryId,
        opts: ScanOptions,
        cancel: CancellationToken,
        progress: Option<&JobContext>,
    ) -> Result<LibraryScanReport, CoreError> {
        let scan_started = Instant::now();
        let (library, rfs, targets, excluded_tmdb_ids) = {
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
            let excluded_tmdb_ids: HashSet<i32> = import_exclusions::Entity::find()
                .filter(import_exclusions::Column::MediaType.eq(&library.media_type))
                .all(conn)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|e| e.tmdb_id)
                .collect();
            (library, rfs, targets, excluded_tmdb_ids)
        };

        let media_type = MediaType::from_str(&library.media_type).unwrap_or(MediaType::Movie);
        let scan_profile_mode =
            ScanProfileMode::from_str(&library.scan_quality_profile_mode).unwrap_or(ScanProfileMode::None);
        let default_monitor_preset =
            MonitorPreset::from_str(&library.default_monitor_preset).unwrap_or(MonitorPreset::All);
        let default_min_avail =
            MinimumAvailability::from_str(&library.default_minimum_availability)
                .unwrap_or(MinimumAvailability::Released);
        let resolved_scan_profile_id = match scan_profile_mode {
            ScanProfileMode::None | ScanProfileMode::BestMatch => None,
            ScanProfileMode::LibraryDefault => {
                library.default_quality_profile_id.map(QualityProfileId::new)
            }
            ScanProfileMode::Explicit => library.scan_quality_profile_id.map(QualityProfileId::new),
        };
        let best_match_ctx = if scan_profile_mode == ScanProfileMode::BestMatch {
            let simple_profiles = self
                .quality
                .list_simple_domain_profiles_for_media_type(media_type)
                .await?;
            let ruleset = self.quality.compiled_ruleset().await?;
            let bad_groups = self.quality.active_bad_groups().await;
            Some((simple_profiles, ruleset, bad_groups))
        } else {
            None
        };

        let cfg = load_media_management_config(&self.config_store).await?;
        let tmdb_client = self.settings.tmdb_client().await.ok();
        let rf_map: HashMap<i64, String> = rfs.iter().map(|r| (r.id, r.path.clone())).collect();

        let mut report = LibraryScanReport {
            library_id: LibraryId::new(library.id),
            targets_scanned: 0,
            items_discovered: 0,
            tmdb_matched: 0,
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
        let owned_dirs: HashSet<PathBuf> = tokio::task::spawn_blocking(move || {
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

        // Discover unowned video files on disk across all root folders first so we know total work.
        let recycle_bin = cfg.recycle_bin_path.as_deref().map(PathBuf::from);
        let mut discovered_candidates: Vec<DiscoveredCandidate> = Vec::new();
        let mut truncated = false;
        let mut discovered_file_budget = MAX_UNMATCHED_FILES;

        for rf in &rfs {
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
                tracing::warn!(
                    library_id = library.id,
                    library = %library.name,
                    root_folder = %rf.path,
                    "root folder missing or inaccessible during library scan"
                );
                report.warnings.push(format!(
                    "Root folder '{}' does not exist or is not a directory",
                    rf.path
                ));
                continue;
            }
            if discovered_file_budget == 0 {
                truncated = true;
                continue;
            }
            let (found, hit_cap) = discover_unmatched_files(
                RootFolderId::new(rf.id),
                rf_path,
                owned_dirs.clone(),
                recycle_bin.clone(),
                discovered_file_budget,
            )
            .await?;
            discovered_file_budget = discovered_file_budget.saturating_sub(found.len());
            if hit_cap {
                truncated = true;
            }

            discovered_candidates.extend(group_discovered_candidates(
                RootFolderId::new(rf.id),
                media_type,
                found,
                &mut report.unmatched_files,
            ));
        }
        if truncated {
            report.warnings.push(format!(
                "Disk discovery capped at {MAX_UNMATCHED_FILES} files"
            ));
        }

        let total_work = targets.len() + discovered_candidates.len();
        let total_i32 = i32::try_from(total_work.max(1)).unwrap_or(i32::MAX);
        let mut processed: usize = 0;

        tracing::info!(
            library_id = library.id,
            library = %library.name,
            media_type = %library.media_type,
            root_folders = rfs.len(),
            existing_targets = targets.len(),
            new_candidates = discovered_candidates.len(),
            tmdb_configured = tmdb_client.is_some(),
            "starting library scan"
        );

        if let Some(ctx) = progress {
            let _ = ctx
                .report_progress(
                    0,
                    total_i32,
                    Some(format!(
                        "Scanning '{}' ({} item(s))",
                        library.name, total_work
                    )),
                )
                .await;
        }

        // 1. Rescan existing targets (retrying TMDB match for any unmatched items when TMDB is configured).
        let tmdb_matched_items: HashSet<i64> = if tmdb_client.is_some() && !targets.is_empty() {
            let item_ids: Vec<i64> = targets
                .iter()
                .map(|t| t.media_item_id)
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            let conn = self.db.read().conn();
            let mut matched = HashSet::new();
            for chunk in item_ids.chunks(500) {
                if let Ok(rows) = media_external_ids::Entity::find()
                    .filter(media_external_ids::Column::MediaItemId.is_in(chunk.to_vec()))
                    .filter(media_external_ids::Column::Provider.is_in([
                        ExternalIdProvider::TmdbMovie.as_str(),
                        ExternalIdProvider::TmdbTv.as_str(),
                    ]))
                    .all(conn)
                    .await
                {
                    matched.extend(rows.into_iter().map(|r| r.media_item_id));
                }
            }
            matched
        } else {
            HashSet::new()
        };
        let mut attempted_rematch_items: HashSet<i64> = HashSet::new();

        for target in &targets {
            if cancel.is_cancelled() {
                tracing::info!(library_id = library.id, library = %library.name, "library scan cancelled");
                return Err(CoreError::BadRequest("Library scan cancelled".to_string()));
            }
            if let Some(ctx) = progress {
                let cur = i32::try_from(processed).unwrap_or(i32::MAX);
                let _ = ctx
                    .report_progress(
                        cur,
                        total_i32,
                        Some(format!("Scanning '{}': {}", library.name, target.folder_path)),
                    )
                    .await;
            }
            if let Some(ref client) = tmdb_client
                && !tmdb_matched_items.contains(&target.media_item_id)
                && attempted_rematch_items.insert(target.media_item_id)
            {
                let parsed = parse_release_name(&target.folder_path);
                let title_hint = if !parsed.title.trim().is_empty() {
                    parsed.title.as_str()
                } else {
                    target.folder_path.as_str()
                };
                let embedded_id = extract_embedded_tmdb_id(&target.folder_path);
                let matched_tid = if let Some(tid) = embedded_id {
                    Some(tid)
                } else if media_type == MediaType::Movie {
                    let mut hits = client
                        .search_movie(title_hint, parsed.year)
                        .await
                        .unwrap_or_default();
                    if hits.is_empty() && parsed.year.is_some() {
                        hits = client.search_movie(title_hint, None).await.unwrap_or_default();
                    }
                    hits.into_iter().next().map(|h| h.tmdb_id)
                } else {
                    let mut hits = client
                        .search_tv(title_hint, parsed.year)
                        .await
                        .unwrap_or_default();
                    if hits.is_empty() && parsed.year.is_some() {
                        hits = client.search_tv(title_hint, None).await.unwrap_or_default();
                    }
                    hits.into_iter().next().map(|h| h.tmdb_id)
                };

                if let Some(tid) = matched_tid
                    && !excluded_tmdb_ids.contains(&tid)
                {
                    match self
                        .catalog
                        .refresh_metadata_with_tmdb(
                            MediaItemId::new(target.media_item_id),
                            client,
                            Some(tid),
                        )
                        .await
                    {
                        Ok(_) => {
                            report.tmdb_matched += 1;
                            tracing::info!(
                                media_item_id = target.media_item_id,
                                tmdb_id = tid,
                                folder = %target.folder_path,
                                "auto-matched previously unmatched item via TMDB"
                            );
                        }
                        Err(err) => {
                            tracing::debug!(
                                media_item_id = target.media_item_id,
                                tmdb_id = tid,
                                error = %err,
                                "skipping auto-rematch for existing item"
                            );
                        }
                    }
                }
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
                    tracing::warn!(
                        library_id = library.id,
                        target_id = target.id,
                        folder = %target.folder_path,
                        error = %err,
                        "target scan failed"
                    );
                    report.warnings.push(format!(
                        "Target {} ('{}') scan failed: {err}",
                        target.id, target.label
                    ));
                }
            }
            processed += 1;
        }

        // 2. Index newly discovered folders / standalone movie files.
        for candidate in discovered_candidates {
            if cancel.is_cancelled() {
                tracing::info!(library_id = library.id, library = %library.name, "library scan cancelled");
                return Err(CoreError::BadRequest("Library scan cancelled".to_string()));
            }

            let leaf_name = candidate
                .folder_rel
                .rsplit('/')
                .next()
                .unwrap_or(&candidate.folder_rel);
            let parent_name = candidate
                .folder_rel
                .rsplit_once('/')
                .map(|(dir, _)| dir.rsplit('/').next().unwrap_or(dir));
            let parsed = parse_release_name(leaf_name);
            let parent_parsed = parent_name.map(parse_release_name);
            let fallback_title = if !parsed.title.trim().is_empty() {
                parsed.title.clone()
            } else if let Some(pt) = parent_parsed
                .as_ref()
                .map(|p| p.title.trim())
                .filter(|t| !t.is_empty())
            {
                pt.to_string()
            } else {
                candidate
                    .files
                    .first()
                    .map(|f| f.parsed_title.clone())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| leaf_name.to_string())
            };
            let fallback_year = parsed
                .year
                .or_else(|| candidate.files.first().and_then(|f| f.parsed_year))
                .or_else(|| parent_parsed.as_ref().and_then(|p| p.year));
            let embedded_tmdb_id = extract_embedded_tmdb_id(leaf_name)
                .or_else(|| parent_name.and_then(extract_embedded_tmdb_id))
                .or_else(|| {
                    candidate
                        .files
                        .first()
                        .and_then(|f| extract_embedded_tmdb_id(&f.relative_path))
                });
            let effective_edition = parsed
                .edition
                .clone()
                .or_else(|| parent_parsed.as_ref().and_then(|p| p.edition.clone()));
            let effective_resolution = parsed.resolution.clone().or_else(|| {
                candidate
                    .files
                    .first()
                    .and_then(|f| {
                        let f_leaf = f.relative_path.rsplit('/').next().unwrap_or(&f.relative_path);
                        parse_release_name(f_leaf).resolution
                    })
                    .or_else(|| parent_parsed.as_ref().and_then(|p| p.resolution.clone()))
            });

            if let Some(ctx) = progress {
                let cur = i32::try_from(processed).unwrap_or(i32::MAX);
                let _ = ctx
                    .report_progress(
                        cur,
                        total_i32,
                        Some(format!("Scanning '{}': {}", library.name, fallback_title)),
                    )
                    .await;
            }

            let upsert_outcome = self
                .match_and_upsert_discovered_item(
                    media_type,
                    &fallback_title,
                    fallback_year,
                    embedded_tmdb_id,
                    tmdb_client.as_ref(),
                    &excluded_tmdb_ids,
                )
                .await;

            let (media_item_id, was_tmdb_matched) = match upsert_outcome {
                Ok(Some(res)) => res,
                Ok(None) => {
                    // Excluded via import_exclusions
                    processed += 1;
                    continue;
                }
                Err(err) => {
                    tracing::warn!(
                        library_id = library.id,
                        folder = %candidate.folder_rel,
                        error = %err,
                        "failed to index discovered item"
                    );
                    report.warnings.push(format!(
                        "Failed to index '{}': {err}",
                        candidate.folder_rel
                    ));
                    report.unmatched_files.extend(candidate.files);
                    processed += 1;
                    continue;
                }
            };

            if was_tmdb_matched {
                report.tmdb_matched += 1;
            } else {
                // Keep unmatched files reported for visibility & Fix Match workflows.
                report.unmatched_files.extend(candidate.files.clone());
            }

            // Pick a unique, human-readable target label (Edition / Resolution / Default).
            let target_label = self
                .pick_target_label(
                    media_item_id,
                    LibraryId::new(library.id),
                    effective_edition.as_deref(),
                    effective_resolution.as_deref(),
                    candidate.is_multi_version_sibling,
                    leaf_name,
                )
                .await
                .unwrap_or_else(|_| "Default".to_string());

            let create_res = self
                .targets
                .create_target(CreateVersionTargetInput {
                    media_item_id,
                    library_id: LibraryId::new(library.id),
                    root_folder_id: candidate.root_folder_id,
                    label: target_label,
                    folder_path: candidate.folder_rel.clone(),
                    quality_profile_id: resolved_scan_profile_id,
                    monitored: library.monitor_on_scan,
                    monitor_preset: default_monitor_preset,
                    edition: effective_edition,
                    minimum_availability: default_min_avail,
                    use_season_folders: if candidate.is_standalone_file {
                        false
                    } else {
                        library.default_use_season_folders
                    },
                    source_kind: SourceKind::Scan,
                    tag_ids: Vec::new(),
                    inherit_library_defaults: false,
                })
                .await;

            match create_res {
                Ok(created_target) => {
                    report.items_discovered += 1;
                    match self
                        .scan_target(created_target.summary.id, opts, cancel.clone())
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

                            if let Some((ref simple_profiles, ref ruleset, ref bad_groups)) =
                                best_match_ctx
                            {
                                let (scanned_files, item_meta) = {
                                    let conn = self.db.read().conn();
                                    let files = media_files::Entity::find()
                                        .filter(
                                            media_files::Column::VersionTargetId
                                                .eq(created_target.summary.id.as_i64()),
                                        )
                                        .all(conn)
                                        .await
                                        .unwrap_or_default();
                                    let item = media_items::Entity::find_by_id(media_item_id.as_i64())
                                        .one(conn)
                                        .await
                                        .ok()
                                        .flatten();
                                    (files, item)
                                };
                                let runtime_mins =
                                    item_meta.as_ref().and_then(|m| m.runtime_mins);
                                let original_language = item_meta
                                    .as_ref()
                                    .and_then(|m| m.original_language.as_deref());
                                let match_files: Vec<marquee_domain::quality::ProfileMatchFile<'_>> =
                                    scanned_files
                                        .iter()
                                        .map(|f| {
                                            let name = f
                                                .original_filename
                                                .as_deref()
                                                .filter(|s| !s.trim().is_empty())
                                                .unwrap_or(&f.relative_path);
                                            marquee_domain::quality::ProfileMatchFile {
                                                release_name: name,
                                                quality_tier: f.quality_tier.as_deref(),
                                                size_bytes: u64::try_from(f.size_bytes)
                                                    .ok()
                                                    .filter(|&s| s > 0),
                                                runtime_mins,
                                                original_language,
                                            }
                                        })
                                        .collect();

                                if let Some(matched_pid) =
                                    marquee_domain::quality::select_best_matching_simple_profile(
                                        media_type.as_str(),
                                        &match_files,
                                        simple_profiles,
                                        ruleset,
                                        bad_groups,
                                        library.default_quality_profile_id.map(QualityProfileId::new),
                                    )
                                    && let Err(err) = self
                                        .targets
                                        .update_target(
                                            created_target.summary.id,
                                            UpdateVersionTargetInput {
                                                quality_profile_id: Some(Some(matched_pid)),
                                                ..Default::default()
                                            },
                                        )
                                        .await
                                {
                                    tracing::warn!(
                                        library_id = library.id,
                                        target_id = %created_target.summary.id,
                                        profile_id = %matched_pid,
                                        error = %err,
                                        "failed assigning best-match simple quality profile"
                                    );
                                    report.warnings.push(format!(
                                        "Failed assigning best-match profile to target {}: {err}",
                                        created_target.summary.id
                                    ));
                                }
                            }
                        }
                        Err(err) => {
                            if cancel.is_cancelled() {
                                return Err(err);
                            }
                            tracing::warn!(
                                library_id = library.id,
                                target_id = %created_target.summary.id,
                                folder = %candidate.folder_rel,
                                error = %err,
                                "failed scanning newly created target"
                            );
                            report.warnings.push(format!(
                                "Newly discovered target '{}' scan failed: {err}",
                                candidate.folder_rel
                            ));
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        library_id = library.id,
                        folder = %candidate.folder_rel,
                        error = %err,
                        "failed creating version target during scan"
                    );
                    report.warnings.push(format!(
                        "Failed creating target for '{}': {err}",
                        candidate.folder_rel
                    ));
                }
            }

            processed += 1;
        }

        if let Some(ctx) = progress {
            let _ = ctx
                .report_progress(
                    total_i32,
                    total_i32,
                    Some(format!(
                        "Scanned '{}' ({} discovered, {} file(s) added, {} unchanged)",
                        library.name,
                        report.items_discovered,
                        report.files_added,
                        report.files_unchanged
                    )),
                )
                .await;
        }

        tracing::info!(
            library_id = library.id,
            library = %library.name,
            targets_scanned = report.targets_scanned,
            items_discovered = report.items_discovered,
            tmdb_matched = report.tmdb_matched,
            files_scanned = report.files_scanned,
            files_added = report.files_added,
            files_updated = report.files_updated,
            files_unchanged = report.files_unchanged,
            files_pruned = report.files_pruned,
            unmatched_files = report.unmatched_files.len(),
            warnings = report.warnings.len(),
            duration_ms = scan_started.elapsed().as_millis() as u64,
            "completed library scan"
        );

        Ok(report)
    }

    async fn pick_target_label(
        &self,
        media_item_id: MediaItemId,
        library_id: LibraryId,
        edition: Option<&str>,
        resolution: Option<&str>,
        is_multi_version_sibling: bool,
        leaf_hint: &str,
    ) -> Result<String, CoreError> {
        let existing = {
            let conn = self.db.read().conn();
            version_targets::Entity::find()
                .filter(version_targets::Column::MediaItemId.eq(media_item_id.as_i64()))
                .filter(version_targets::Column::LibraryId.eq(library_id.as_i64()))
                .all(conn)
                .await?
        };
        let has_existing = !existing.is_empty();
        let used: HashSet<String> = existing
            .into_iter()
            .map(|t| t.label.to_ascii_lowercase())
            .collect();

        let clean_edition = edition.map(str::trim).filter(|s| !s.is_empty());
        let res_label = format_resolution_label(resolution);

        // Prefer descriptive Edition / Resolution labels when multi-version or when edition is explicit.
        let mut preferred_candidates: Vec<String> = Vec::new();
        if let Some(ed) = clean_edition {
            preferred_candidates.push(ed.to_string());
            if let Some(rl) = res_label {
                preferred_candidates.push(format!("{ed} {rl}"));
            }
        }
        if (has_existing || is_multi_version_sibling)
            && let Some(rl) = res_label
        {
            preferred_candidates.push(rl.to_string());
        }
        if !has_existing && clean_edition.is_none() && !is_multi_version_sibling {
            preferred_candidates.push("Default".to_string());
        }
        if let Some(rl) = res_label {
            preferred_candidates.push(rl.to_string());
        }
        preferred_candidates.push("Default".to_string());

        for candidate in &preferred_candidates {
            if !used.contains(&candidate.to_ascii_lowercase()) {
                return Ok(candidate.clone());
            }
        }

        let clean_leaf: String = leaf_hint.chars().take(48).collect();
        if !clean_leaf.is_empty() && !used.contains(&clean_leaf.to_ascii_lowercase()) {
            return Ok(clean_leaf);
        }

        let base = clean_edition
            .or(res_label)
            .unwrap_or("Default");
        for idx in 2..=999 {
            let candidate = format!("{base} #{idx}");
            if !used.contains(&candidate.to_ascii_lowercase()) {
                return Ok(candidate);
            }
        }
        Ok(format!("{base} ({})", Utc::now().timestamp()))
    }

    async fn match_and_upsert_discovered_item(
        &self,
        media_type: MediaType,
        fallback_title: &str,
        fallback_year: Option<i32>,
        embedded_tmdb_id: Option<i32>,
        tmdb: Option<&TmdbClient>,
        excluded_tmdb_ids: &HashSet<i32>,
    ) -> Result<Option<(MediaItemId, bool)>, CoreError> {
        if media_type == MediaType::Movie {
            if let Some(client) = tmdb {
                let matched_tmdb_id = if let Some(tid) = embedded_tmdb_id {
                    Some(tid)
                } else {
                    let mut hits = client
                        .search_movie(fallback_title, fallback_year)
                        .await
                        .unwrap_or_default();
                    if hits.is_empty() && fallback_year.is_some() {
                        hits = client
                            .search_movie(fallback_title, None)
                            .await
                            .unwrap_or_default();
                    }
                    hits.into_iter().next().map(|h| h.tmdb_id)
                };

                if let Some(tid) = matched_tmdb_id {
                    if excluded_tmdb_ids.contains(&tid) {
                        tracing::info!(
                            title = %fallback_title,
                            tmdb_id = tid,
                            "skipping excluded movie during library scan"
                        );
                        return Ok(None);
                    }
                    match client.movie_details(tid).await {
                        Ok(details) => {
                            let mut external_ids = vec![(
                                ExternalIdProvider::TmdbMovie,
                                details.tmdb_id.to_string(),
                            )];
                            if let Some(ref imdb) = details.imdb_id {
                                external_ids.push((ExternalIdProvider::Imdb, imdb.clone()));
                            }
                            let col_tmdb_id = details.collection_tmdb_id;
                            let item = self
                                .catalog
                                .upsert_movie(UpsertMovieInput {
                                    title: details.title,
                                    year: details.year.or(fallback_year),
                                    overview: details.overview,
                                    status: Some(details.status),
                                    poster_url: details.poster_url,
                                    backdrop_url: details.backdrop_url,
                                    runtime_mins: details.runtime_mins,
                                    content_rating: details.content_rating,
                                    original_language: details.original_language,
                                    collection_id: None,
                                    in_cinemas_date: details.in_cinemas_date,
                                    digital_release_date: details.digital_release_date,
                                    physical_release_date: details.physical_release_date,
                                    external_ids,
                                    aliases: Vec::new(),
                                    genres: details.genres,
                                    synced_now: true,
                                })
                                .await?;
                            if let Some(col_tid) = col_tmdb_id
                                && let Err(err) = self
                                    .catalog
                                    .ensure_collection_from_tmdb(client, col_tid)
                                    .await
                            {
                                tracing::warn!(
                                    media_item_id = %item.id,
                                    collection_tmdb_id = col_tid,
                                    error = %err,
                                    "failed syncing collection during library scan"
                                );
                            }
                            return Ok(Some((item.id, true)));
                        }
                        Err(err) => {
                            tracing::warn!(
                                title = %fallback_title,
                                tmdb_id = tid,
                                error = %err,
                                "failed fetching TMDB movie details during scan; creating unmatched item"
                            );
                        }
                    }
                }
            }

            let item = self
                .catalog
                .upsert_movie(UpsertMovieInput {
                    title: fallback_title.to_string(),
                    year: fallback_year,
                    overview: None,
                    status: Some("released".to_string()),
                    poster_url: None,
                    backdrop_url: None,
                    runtime_mins: None,
                    content_rating: None,
                    original_language: None,
                    collection_id: None,
                    in_cinemas_date: None,
                    digital_release_date: None,
                    physical_release_date: None,
                    external_ids: Vec::new(),
                    aliases: Vec::new(),
                    genres: Vec::new(),
                    synced_now: false,
                })
                .await?;
            return Ok(Some((item.id, false)));
        }

        // Series / Anime
        let series_type = if media_type == MediaType::Anime {
            SeriesType::Anime
        } else {
            SeriesType::Standard
        };

        if let Some(client) = tmdb {
            let matched_tmdb_id = if let Some(tid) = embedded_tmdb_id {
                Some(tid)
            } else {
                let mut hits = client
                    .search_tv(fallback_title, fallback_year)
                    .await
                    .unwrap_or_default();
                if hits.is_empty() && fallback_year.is_some() {
                    hits = client
                        .search_tv(fallback_title, None)
                        .await
                        .unwrap_or_default();
                }
                hits.into_iter().next().map(|h| h.tmdb_id)
            };

            if let Some(tid) = matched_tmdb_id {
                if excluded_tmdb_ids.contains(&tid) {
                    tracing::info!(
                        title = %fallback_title,
                        tmdb_id = tid,
                        "skipping excluded series during library scan"
                    );
                    return Ok(None);
                }
                match client.tv_details(tid).await {
                    Ok(details) => {
                        // Fetch season episodes outside any DB transaction.
                        let mut seasons_input = Vec::new();
                        for s in &details.seasons {
                            let eps = client
                                .tv_season_episodes(tid, s.season_number)
                                .await
                                .unwrap_or_default();
                            seasons_input.push(UpsertSeasonInput {
                                season_number: s.season_number,
                                name: s.name.clone(),
                                overview: s.overview.clone(),
                                poster_url: s.poster_url.clone(),
                                air_date: s.air_date.clone(),
                                episodes: eps
                                    .into_iter()
                                    .map(|e| UpsertEpisodeInput {
                                        episode_number: e.episode_number,
                                        absolute_number: None,
                                        scene_season_number: None,
                                        scene_episode_number: None,
                                        scene_absolute_number: None,
                                        title: e.title,
                                        overview: e.overview,
                                        air_date: e.air_date,
                                        air_timestamp: None,
                                        runtime_mins: e.runtime_mins,
                                    })
                                    .collect(),
                            });
                        }

                        let mut external_ids =
                            vec![(ExternalIdProvider::TmdbTv, details.tmdb_id.to_string())];
                        if let Some(tvdb) = details.tvdb_id {
                            external_ids.push((ExternalIdProvider::Tvdb, tvdb.to_string()));
                        }
                        if let Some(ref imdb) = details.imdb_id {
                            external_ids.push((ExternalIdProvider::Imdb, imdb.clone()));
                        }
                        let item = self
                            .catalog
                            .upsert_series(UpsertSeriesInput {
                                media_type,
                                title: details.title,
                                year: details.year.or(fallback_year),
                                overview: details.overview,
                                status: Some(details.status),
                                poster_url: details.poster_url,
                                backdrop_url: details.backdrop_url,
                                runtime_mins: details.runtime_mins,
                                content_rating: details.content_rating,
                                original_language: details.original_language,
                                series_type,
                                broadcast_type: None,
                                network_name: None,
                                episode_ordering: EpisodeOrdering::TmdbAired,
                                tmdb_episode_group_id: None,
                                external_ids,
                                aliases: Vec::new(),
                                genres: details.genres,
                                synced_now: true,
                            })
                            .await?;
                        if !seasons_input.is_empty() {
                            let _ = self
                                .catalog
                                .sync_seasons_and_episodes(
                                    item.id,
                                    seasons_input,
                                    Some(&self.quality),
                                )
                                .await;
                        }
                        return Ok(Some((item.id, true)));
                    }
                    Err(err) => {
                        tracing::warn!(
                            title = %fallback_title,
                            tmdb_id = tid,
                            error = %err,
                            "failed fetching TMDB TV details during scan; creating unmatched item"
                        );
                    }
                }
            }
        }

        let item = self
            .catalog
            .upsert_series(UpsertSeriesInput {
                media_type,
                title: fallback_title.to_string(),
                year: fallback_year,
                overview: None,
                status: Some("continuing".to_string()),
                poster_url: None,
                backdrop_url: None,
                runtime_mins: None,
                content_rating: None,
                original_language: None,
                series_type,
                broadcast_type: None,
                network_name: None,
                episode_ordering: EpisodeOrdering::TmdbAired,
                tmdb_episode_group_id: None,
                external_ids: Vec::new(),
                aliases: Vec::new(),
                genres: Vec::new(),
                synced_now: false,
            })
            .await?;
        Ok(Some((item.id, false)))
    }
}

const MAX_JOB_RESULT_PREVIEW_ITEMS: usize = 50;

fn compact_scan_report_json(report: &LibraryScanReport) -> Value {
    let unmatched_preview: Vec<&str> = report
        .unmatched_files
        .iter()
        .take(MAX_JOB_RESULT_PREVIEW_ITEMS)
        .map(|u| u.relative_path.as_str())
        .collect();
    let warnings_preview: Vec<&str> = report
        .warnings
        .iter()
        .take(MAX_JOB_RESULT_PREVIEW_ITEMS)
        .map(String::as_str)
        .collect();
    json!({
        "library_id": report.library_id,
        "targets_scanned": report.targets_scanned,
        "items_discovered": report.items_discovered,
        "tmdb_matched": report.tmdb_matched,
        "files_scanned": report.files_scanned,
        "files_added": report.files_added,
        "files_updated": report.files_updated,
        "files_unchanged": report.files_unchanged,
        "files_probed": report.files_probed,
        "files_pruned": report.files_pruned,
        "unmatched_files_count": report.unmatched_files.len(),
        "unmatched_files_preview": unmatched_preview,
        "warnings_count": report.warnings.len(),
        "warnings_preview": warnings_preview,
    })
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
            let report = ctx
                .runtime
                .scanner
                .scan_library_with_progress(
                    LibraryId::new(lid),
                    opts,
                    ctx.cancel.clone(),
                    Some(&ctx),
                )
                .await?;
            return Ok(Some(json!({
                "report": compact_scan_report_json(&report),
                "message": format!(
                    "Scanned library {} ({} discovered, {} file(s) added, {} pruned)",
                    lid, report.items_discovered, report.files_added, report.files_pruned
                ),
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
                .scan_library_with_progress(
                    LibraryId::new(lib.id),
                    opts,
                    ctx.cancel.clone(),
                    Some(&ctx),
                )
                .await?;
            reports.push(compact_scan_report_json(&report));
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

        // Support standalone movie files placed directly in a root folder (where target_dir is a file).
        if target_canon.is_file() {
            let file_name = target_canon
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string);
            if ensure_within_root(&root_canon, &target_canon).is_ok()
                && is_video_file(&target_canon)
                && let Some(file_name) = file_name
                && !is_anime_extra_filename(&file_name)
            {
                let size_bytes = std::fs::metadata(&target_canon)
                    .map(|m| i64::try_from(m.len()).unwrap_or(i64::MAX))
                    .unwrap_or(0);
                return Ok(vec![DiscoveredVideoFile {
                    abs_path: target_canon,
                    relative_path: file_name.clone(),
                    file_name,
                    parent_dir_name: None,
                    size_bytes,
                }]);
            }
            return Ok(Vec::new());
        }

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
            if owned_dirs.contains(path) {
                continue;
            }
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

/// Extracts an embedded TMDB numeric ID from folder or file names such as
/// `{tmdb-438631}`, `[tmdbid-438631]`, or `{tmdb=438631}`.
fn extract_embedded_tmdb_id(text: &str) -> Option<i32> {
    let lower = text.to_ascii_lowercase();
    for marker in ["{tmdb-", "[tmdb-", "{tmdbid-", "[tmdbid-", "{tmdb=", "[tmdb=", "tmdbid-"] {
        if let Some(pos) = lower.find(marker) {
            let rest = &lower[pos + marker.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty()
                && let Ok(id) = digits.parse::<i32>()
                && id > 0
            {
                return Some(id);
            }
        }
    }
    None
}
