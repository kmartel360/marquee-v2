use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::Utc;
use marquee_domain::hygiene::HygienePolicy;
use marquee_domain::naming::MediaManagementConfig;
use marquee_domain::parser::{ParsedRelease, parse_release_name};
use marquee_domain::quality::{
    CompiledRuleset, QualityProfile, ScoreContext, resolve_quality_name, score_release_with_context,
};
use marquee_integrations::mediainfo::ProbedMediaInfo;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use walkdir::WalkDir;

use crate::config_store::ConfigStore;
use crate::error::CoreError;

pub const CONFIG_KEY_MEDIA_MANAGEMENT: &str = "media_management";
pub const CONFIG_KEY_HYGIENE_POLICY: &str = "hygiene_policy";
pub const OUTBOX_TOPIC_MEDIA_SERVER_REFRESH: &str = "media_server.refresh_path";
pub const OUTBOX_TOPIC_NOTIFICATION_DISPATCH: &str = "notification.dispatch";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    HardlinkOrCopy,
    Copy,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferOutcome {
    Hardlinked,
    Copied,
    Moved,
    AlreadyInPlace,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecycleBinCleanupSummary {
    pub deleted_files: usize,
    pub freed_bytes: u64,
    pub pruned_dirs: usize,
}

#[derive(Debug, Clone)]
pub struct ExtractedFileMetadata {
    pub parsed: ParsedRelease,
    pub resolution: Option<String>,
    pub video_codec: Option<String>,
    pub video_bit_depth: Option<u8>,
    pub hdr_format: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<String>,
    pub audio_languages: Vec<String>,
    pub audio_languages_csv: Option<String>,
    pub subtitle_languages: Vec<String>,
    pub subtitle_languages_csv: Option<String>,
    pub release_group: Option<String>,
    pub quality_source: Option<String>,
    pub quality_tier: Option<String>,
    pub custom_format_score: Option<i32>,
    pub rename_custom_formats: Vec<String>,
    pub edition: Option<String>,
    pub media_info_json: Option<String>,
}

pub async fn load_media_management_config(
    config_store: &ConfigStore,
) -> Result<MediaManagementConfig, CoreError> {
    let mut cfg = match config_store
        .get_json::<MediaManagementConfig>(CONFIG_KEY_MEDIA_MANAGEMENT)
        .await?
    {
        Some((_, v)) => v,
        None => MediaManagementConfig::default(),
    };
    cfg.normalize();
    Ok(cfg)
}

pub async fn save_media_management_config(
    config_store: &ConfigStore,
    mut cfg: MediaManagementConfig,
) -> Result<MediaManagementConfig, CoreError> {
    cfg.normalize();
    if let Some(ref bin) = cfg.recycle_bin_path {
        if bin.contains('\0') {
            return Err(CoreError::validation(
                "recycle_bin_path must not contain NUL bytes",
                Some("recycle_bin_path"),
            ));
        }
        if Path::new(bin)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(CoreError::validation(
                "recycle_bin_path must not contain '..' segments",
                Some("recycle_bin_path"),
            ));
        }
    }
    config_store
        .set_json(CONFIG_KEY_MEDIA_MANAGEMENT, &cfg, 1)
        .await?;
    Ok(cfg)
}

pub async fn load_hygiene_policy(config_store: &ConfigStore) -> Result<HygienePolicy, CoreError> {
    let policy = match config_store
        .get_json::<HygienePolicy>(CONFIG_KEY_HYGIENE_POLICY)
        .await?
    {
        Some((_, v)) => v,
        None => HygienePolicy::default(),
    };
    Ok(policy)
}

pub async fn save_hygiene_policy(
    config_store: &ConfigStore,
    policy: HygienePolicy,
) -> Result<HygienePolicy, CoreError> {
    config_store
        .set_json(CONFIG_KEY_HYGIENE_POLICY, &policy, 1)
        .await?;
    Ok(policy)
}

pub fn normalize_rel_path(rel: &Path) -> Result<String, CoreError> {
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(s) => {
                let s = s.to_str().ok_or_else(|| {
                    CoreError::validation("Path contains invalid UTF-8", Some("relative_path"))
                })?;
                if s.contains('\0') {
                    return Err(CoreError::validation(
                        "Path contains NUL byte",
                        Some("relative_path"),
                    ));
                }
                parts.push(s.to_string());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::validation(
                    "Relative path cannot be absolute or contain '..'",
                    Some("relative_path"),
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err(CoreError::validation(
            "Relative path cannot be empty",
            Some("relative_path"),
        ));
    }
    Ok(parts.join("/"))
}

pub fn ensure_within_root(root: &Path, candidate: &Path) -> Result<PathBuf, CoreError> {
    let root_canon = std::fs::canonicalize(root).map_err(|e| {
        CoreError::validation(
            format!("Root folder '{}' is not accessible: {e}", root.display()),
            Some("root_folder"),
        )
    })?;
    if !root_canon.is_dir() {
        return Err(CoreError::validation(
            format!("Root folder '{}' is not a directory", root.display()),
            Some("root_folder"),
        ));
    }

    let raw_str = candidate.to_string_lossy();
    if raw_str.contains('\0') {
        return Err(CoreError::validation(
            "Path contains NUL byte",
            Some("path"),
        ));
    }
    for comp in candidate.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(CoreError::validation(
                "Path cannot contain '..' traversal segments",
                Some("path"),
            ));
        }
    }

    // If the candidate already exists, check both its symlink target and canonical path.
    if let Ok(meta) = std::fs::symlink_metadata(candidate) {
        if meta.file_type().is_symlink() {
            let link_canon = std::fs::canonicalize(candidate).map_err(|e| {
                CoreError::validation(
                    format!("Symlink '{}' cannot be resolved: {e}", candidate.display()),
                    Some("path"),
                )
            })?;
            if !link_canon.starts_with(&root_canon) {
                return Err(CoreError::validation(
                    format!(
                        "Path '{}' escapes root folder '{}'",
                        candidate.display(),
                        root_canon.display()
                    ),
                    Some("path"),
                ));
            }
            return Ok(link_canon);
        }
        let canon = std::fs::canonicalize(candidate).map_err(|e| {
            CoreError::validation(
                format!("Path '{}' cannot be canonicalized: {e}", candidate.display()),
                Some("path"),
            )
        })?;
        if !canon.starts_with(&root_canon) {
            return Err(CoreError::validation(
                format!(
                    "Path '{}' escapes root folder '{}'",
                    candidate.display(),
                    root_canon.display()
                ),
                Some("path"),
            ));
        }
        return Ok(canon);
    }

    // Candidate does not exist yet: walk upward to find the deepest existing ancestor,
    // verify no symlink on that ancestor escapes `root_canon`, and re-append non-existing parts.
    let mut existing = candidate.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|n| n.to_os_string()) else {
            return Err(CoreError::validation(
                format!("Path '{}' has no existing ancestor", candidate.display()),
                Some("path"),
            ));
        };
        tail.push(name);
        if !existing.pop() {
            return Err(CoreError::validation(
                format!("Path '{}' has no existing ancestor", candidate.display()),
                Some("path"),
            ));
        }
    }

    let ancestor_canon = std::fs::canonicalize(&existing).map_err(|e| {
        CoreError::validation(
            format!("Path ancestor '{}' cannot be resolved: {e}", existing.display()),
            Some("path"),
        )
    })?;
    if !ancestor_canon.starts_with(&root_canon) {
        return Err(CoreError::validation(
            format!(
                "Path '{}' escapes root folder '{}'",
                candidate.display(),
                root_canon.display()
            ),
            Some("path"),
        ));
    }

    let mut out = ancestor_canon;
    for part in tail.into_iter().rev() {
        out.push(part);
    }
    if !out.starts_with(&root_canon) {
        return Err(CoreError::validation(
            format!(
                "Path '{}' escapes root folder '{}'",
                candidate.display(),
                root_canon.display()
            ),
            Some("path"),
        ));
    }
    Ok(out)
}

pub fn resolve_target_dir(root_path: &Path, folder_path: &str) -> Result<PathBuf, CoreError> {
    let trimmed = folder_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(CoreError::validation(
            "Target folder_path cannot be empty",
            Some("folder_path"),
        ));
    }
    let p = Path::new(trimmed);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(CoreError::validation(
            "Target folder_path must not contain '..' segments",
            Some("folder_path"),
        ));
    }
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        root_path.join(p)
    };
    ensure_within_root(root_path, &joined)
}

pub fn is_ignored_dir_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.starts_with('.') {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "@eadir"
            | "#recycle"
            | "$recycle.bin"
            | "system volume information"
            | "bdmv"
            | "certificate"
            | "video_ts"
            | "audio_ts"
            | "extras"
            | "featurettes"
            | "behind the scenes"
            | "deleted scenes"
            | "interviews"
            | "scenes"
            | "shorts"
            | "trailers"
            | "sample"
            | "samples"
    )
}

pub fn is_within_recycle_bin(candidate: &Path, recycle_bin: Option<&Path>) -> bool {
    let Some(bin) = recycle_bin else {
        return false;
    };
    if candidate == bin {
        return true;
    }
    if let (Ok(c_canon), Ok(b_canon)) = (std::fs::canonicalize(candidate), std::fs::canonicalize(bin))
    {
        return c_canon.starts_with(&b_canon);
    }
    candidate.starts_with(bin)
}

pub fn atomic_transfer_file(
    src: &Path,
    dest: &Path,
    mode: TransferMode,
    perms: Option<(&str, &str)>,
) -> Result<TransferOutcome, CoreError> {
    if let (Ok(src_c), Ok(dest_c)) = (std::fs::canonicalize(src), std::fs::canonicalize(dest))
        && src_c == dest_c
    {
        if src == dest {
            return Ok(TransferOutcome::AlreadyInPlace);
        }
        // Handle case-only rename safely via intermediate temp sibling.
        let parent = dest.parent().ok_or_else(|| {
            CoreError::Internal(anyhow::anyhow!("Destination path has no parent directory"))
        })?;
        let tmp = parent.join(format!(".marquee-tmp-{}", Uuid::new_v4().simple()));
        std::fs::rename(src, &tmp).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!(
                "Failed staging case-only rename '{}' -> '{}': {e}",
                src.display(),
                tmp.display()
            ))
        })?;
        if let Err(e) = std::fs::rename(&tmp, dest) {
            let _ = std::fs::rename(&tmp, src);
            return Err(CoreError::Internal(anyhow::anyhow!(
                "Failed finishing rename '{}' -> '{}': {e}",
                tmp.display(),
                dest.display()
            )));
        }
        apply_file_permissions(dest, perms);
        return Ok(TransferOutcome::Moved);
    }

    let parent = dest.parent().ok_or_else(|| {
        CoreError::Internal(anyhow::anyhow!("Destination path has no parent directory"))
    })?;
    create_dir_all_with_perms(parent, perms.map(|(dir_mode, _)| dir_mode))?;

    let tmp = parent.join(format!(".marquee-tmp-{}", Uuid::new_v4().simple()));
    let _cleanup = TempFileGuard(&tmp);

    let outcome = match mode {
        TransferMode::HardlinkOrCopy => match std::fs::hard_link(src, &tmp) {
            Ok(()) => {
                std::fs::rename(&tmp, dest).map_err(|e| {
                    CoreError::Internal(anyhow::anyhow!(
                        "Failed renaming hardlinked temp '{}' to '{}': {e}",
                        tmp.display(),
                        dest.display()
                    ))
                })?;
                TransferOutcome::Hardlinked
            }
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
                copy_to_tmp_and_rename(src, &tmp, dest)?;
                TransferOutcome::Copied
            }
        },
        TransferMode::Copy => {
            copy_to_tmp_and_rename(src, &tmp, dest)?;
            TransferOutcome::Copied
        }
        TransferMode::Move => match std::fs::rename(src, dest) {
            Ok(()) => TransferOutcome::Moved,
            Err(_) => {
                copy_to_tmp_and_rename(src, &tmp, dest)?;
                std::fs::remove_file(src).map_err(|e| {
                    CoreError::Internal(anyhow::anyhow!(
                        "Moved file copied to '{}' but failed removing source '{}': {e}",
                        dest.display(),
                        src.display()
                    ))
                })?;
                TransferOutcome::Moved
            }
        },
    };

    apply_file_permissions(dest, perms);
    Ok(outcome)
}

struct TempFileGuard<'a>(&'a Path);

impl Drop for TempFileGuard<'_> {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_file(self.0);
        }
    }
}

fn copy_to_tmp_and_rename(src: &Path, tmp: &Path, dest: &Path) -> Result<(), CoreError> {
    std::fs::copy(src, tmp).map_err(|e| {
        CoreError::Internal(anyhow::anyhow!(
            "Failed copying '{}' to temp '{}': {e}",
            src.display(),
            tmp.display()
        ))
    })?;
    std::fs::rename(tmp, dest).map_err(|e| {
        CoreError::Internal(anyhow::anyhow!(
            "Failed renaming temp '{}' to '{}': {e}",
            tmp.display(),
            dest.display()
        ))
    })?;
    Ok(())
}

fn create_dir_all_with_perms(dir: &Path, dir_mode: Option<&str>) -> Result<(), CoreError> {
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!(
                "Failed creating directory '{}': {e}",
                dir.display()
            ))
        })?;
    }
    #[cfg(unix)]
    if let Some(mode_str) = dir_mode
        && let Ok(mode) = u32::from_str_radix(mode_str.trim(), 8)
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = dir_mode;
    Ok(())
}

fn apply_file_permissions(path: &Path, perms: Option<(&str, &str)>) {
    #[cfg(unix)]
    if let Some((_, file_mode)) = perms
        && let Ok(mode) = u32::from_str_radix(file_mode.trim(), 8)
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, perms);
}

pub fn move_to_recycle_bin(
    file_path: &Path,
    root_path: &Path,
    recycle_bin_path: &Path,
) -> Result<PathBuf, CoreError> {
    move_to_recycle_bin_as(file_path, file_path, root_path, recycle_bin_path)
}

pub fn move_to_recycle_bin_as(
    src_path: &Path,
    logical_path: &Path,
    root_path: &Path,
    recycle_bin_path: &Path,
) -> Result<PathBuf, CoreError> {
    let rel = match (
        std::fs::canonicalize(logical_path),
        std::fs::canonicalize(root_path),
    ) {
        (Ok(fc), Ok(rc)) if fc.starts_with(&rc) => fc
            .strip_prefix(&rc)
            .ok()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf),
        _ => logical_path
            .strip_prefix(root_path)
            .ok()
            .map(Path::to_path_buf),
    };

    let rel_target = rel.unwrap_or_else(|| {
        logical_path
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("deleted_file"))
    });

    let mut dest = recycle_bin_path.join(&rel_target);
    if dest.exists() {
        let ts = Utc::now().format("%Y%m%d%H%M%S").to_string();
        let short = &Uuid::new_v4().simple().to_string()[..8];
        let stem = dest
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("file");
        let ext = dest.extension().and_then(|e| e.to_str());
        let renamed = match ext {
            Some(e) if !e.is_empty() => format!("{stem}.{ts}.{short}.{e}"),
            _ => format!("{stem}.{ts}.{short}"),
        };
        dest = dest
            .parent()
            .unwrap_or(recycle_bin_path)
            .join(renamed);
    }

    atomic_transfer_file(src_path, &dest, TransferMode::Move, None)?;
    Ok(dest)
}

pub fn prune_empty_dirs_up_to(start_dir: &Path, stop_at_root: &Path) -> usize {
    let Ok(root_canon) = std::fs::canonicalize(stop_at_root) else {
        return 0;
    };
    let mut removed = 0usize;
    let mut current = start_dir.to_path_buf();
    while let Ok(curr_canon) = std::fs::canonicalize(&current) {
        if curr_canon == root_canon || !curr_canon.starts_with(&root_canon) {
            break;
        }
        let Ok(mut entries) = std::fs::read_dir(&curr_canon) else {
            break;
        };
        if entries.next().is_some() {
            break;
        }
        if std::fs::remove_dir(&curr_canon).is_err() {
            break;
        }
        removed += 1;
        if !current.pop() {
            break;
        }
    }
    removed
}

pub fn cleanup_expired_recycle_bin(
    recycle_bin_path: &Path,
    cleanup_days: u32,
) -> Result<RecycleBinCleanupSummary, CoreError> {
    if cleanup_days == 0 || !recycle_bin_path.exists() {
        return Ok(RecycleBinCleanupSummary::default());
    }
    let bin_canon = std::fs::canonicalize(recycle_bin_path).map_err(|e| {
        CoreError::Internal(anyhow::anyhow!(
            "Failed canonicalizing recycle bin '{}': {e}",
            recycle_bin_path.display()
        ))
    })?;
    let max_age = Duration::from_secs(u64::from(cleanup_days) * 86_400);
    let now = SystemTime::now();
    let mut summary = RecycleBinCleanupSummary::default();

    for entry in WalkDir::new(&bin_canon)
        .follow_links(false)
        .contents_first(true)
        .into_iter()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if path == bin_canon || entry.file_type().is_symlink() {
            continue;
        }
        if entry.file_type().is_file() {
            if let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
                && let Ok(elapsed) = now.duration_since(modified)
                && elapsed >= max_age
                && std::fs::remove_file(path).is_ok()
            {
                summary.deleted_files += 1;
                summary.freed_bytes = summary.freed_bytes.saturating_add(meta.len());
            }
        } else if entry.file_type().is_dir()
            && let Ok(mut rd) = std::fs::read_dir(path)
            && rd.next().is_none()
            && std::fs::remove_dir(path).is_ok()
        {
            summary.pruned_dirs += 1;
        }
    }

    Ok(summary)
}

#[allow(clippy::too_many_arguments)]
pub fn extract_file_metadata(
    relative_or_name: &str,
    original_filename: Option<&str>,
    size_bytes: i64,
    runtime_mins: Option<i32>,
    original_language: Option<&str>,
    probed: Option<&ProbedMediaInfo>,
    profile: Option<&QualityProfile>,
    ruleset: Option<&CompiledRuleset>,
) -> ExtractedFileMetadata {
    let parse_input = original_filename
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(relative_or_name);
    let mut parsed = parse_release_name(parse_input);

    let mut video_bit_depth = parsed.bit_depth;
    let mut audio_languages = parsed.languages.clone();
    let mut subtitle_languages: Vec<String> = Vec::new();
    let mut media_info_json = None;

    if let Some(info) = probed {
        if info.resolution.is_some() {
            parsed.resolution = info.resolution.clone();
        }
        if info.video_codec.is_some() {
            parsed.video_codec = info.video_codec.clone();
        }
        if info.video_bit_depth.is_some() {
            video_bit_depth = info.video_bit_depth;
        }
        if info.hdr_format.is_some() {
            parsed.hdr_format = info.hdr_format.clone();
        }
        if info.audio_codec.is_some() {
            parsed.audio_codec = info.audio_codec.clone();
        }
        if info.audio_channels.is_some() {
            parsed.audio_channels = info.audio_channels.clone();
        }
        if !info.audio_languages.is_empty() {
            audio_languages = info.audio_languages.clone();
        }
        if !info.subtitle_languages.is_empty() {
            subtitle_languages = info.subtitle_languages.clone();
        }
        media_info_json = serde_json::to_string(info).ok();
    }

    let quality_tier = Some(resolve_quality_name(&parsed));

    let (custom_format_score, rename_custom_formats) = match (profile, ruleset) {
        (Some(prof), Some(rs)) => {
            let ctx = ScoreContext {
                size_bytes: u64::try_from(size_bytes).ok().filter(|&s| s > 0),
                runtime_mins,
                original_language,
                ..Default::default()
            };
            let eval = score_release_with_context(parse_input, prof, rs, &ctx);
            let rename_ids: HashSet<String> = rs
                .custom_formats
                .iter()
                .filter(|cf| cf.format.include_when_renaming)
                .map(|cf| cf.format.id.to_string())
                .collect();
            let rename_names = eval
                .matched_formats
                .iter()
                .filter(|m| rename_ids.contains(&m.id))
                .map(|m| m.name.clone())
                .collect();
            (Some(eval.custom_format_score), rename_names)
        }
        _ => (None, Vec::new()),
    };

    let audio_languages_csv = join_csv(&audio_languages);
    let subtitle_languages_csv = join_csv(&subtitle_languages);

    ExtractedFileMetadata {
        resolution: parsed.resolution.clone(),
        video_codec: parsed.video_codec.clone(),
        video_bit_depth,
        hdr_format: parsed.hdr_format.clone(),
        audio_codec: parsed.audio_codec.clone(),
        audio_channels: parsed.audio_channels.clone(),
        audio_languages,
        audio_languages_csv,
        subtitle_languages,
        subtitle_languages_csv,
        release_group: parsed.release_group.clone(),
        quality_source: parsed.quality_source.clone(),
        quality_tier,
        custom_format_score,
        rename_custom_formats,
        edition: parsed.edition.clone(),
        parsed,
        media_info_json,
    }
}

fn join_csv(items: &[String]) -> Option<String> {
    let mut cleaned: Vec<String> = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !cleaned.iter().any(|existing| existing == trimmed) {
            cleaned.push(trimmed.to_string());
        }
    }
    (!cleaned.is_empty()).then(|| cleaned.join(","))
}
