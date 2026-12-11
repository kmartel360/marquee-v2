use std::collections::HashSet;
use std::io::ErrorKind;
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
use sha2::{Digest, Sha256};
use uuid::Uuid;
use walkdir::WalkDir;

use crate::config_store::ConfigStore;
use crate::error::CoreError;

pub const CONFIG_KEY_MEDIA_MANAGEMENT: &str = "media_management";
pub const CONFIG_KEY_HYGIENE_POLICY: &str = "hygiene_policy";
pub const OUTBOX_TOPIC_MEDIA_SERVER_REFRESH: &str = "media_server.refresh_path";
pub const OUTBOX_TOPIC_NOTIFICATION_DISPATCH: &str = "notification.dispatch";
pub const OUTBOX_TOPIC_CROSS_SEED_WEBHOOK: &str = "cross_seed.webhook";

/// Build a fixed-length outbox `dedup_key` (always well below `VARCHAR(255)`).
pub fn hash_dedup_key(prefix: &str, value: &str) -> String {
    let digest = hex::encode(Sha256::digest(value.as_bytes()));
    format!("{prefix}:{digest}")
}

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

/// Returns `true` when `MARQUEE_READ_ONLY` is set in the process environment,
/// hard-locking Read-Only Safe Mode on across all services.
pub fn is_read_only_env_locked() -> bool {
    std::env::var("MARQUEE_READ_ONLY")
        .ok()
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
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
    if is_read_only_env_locked() {
        cfg.read_only_mode = true;
    }
    Ok(cfg)
}

pub async fn save_media_management_config(
    config_store: &ConfigStore,
    mut cfg: MediaManagementConfig,
) -> Result<MediaManagementConfig, CoreError> {
    if cfg.set_permissions {
        if parse_safe_unix_mode(&cfg.chmod_folder).is_none() {
            return Err(CoreError::validation(
                "Folder permissions (chmod) must be a valid 3- or 4-digit octal mode (e.g. 755 or 0755)",
                Some("chmod_folder"),
            ));
        }
        if parse_safe_unix_mode(&cfg.chmod_file).is_none() {
            return Err(CoreError::validation(
                "File permissions (chmod) must be a valid 3- or 4-digit octal mode (e.g. 644 or 0644)",
                Some("chmod_file"),
            ));
        }
    }
    cfg.normalize();
    if is_read_only_env_locked() {
        cfg.read_only_mode = true;
    }
    if let Some(ref bin) = cfg.recycle_bin_path {
        validate_recycle_bin_path(Path::new(bin))?;
    }
    config_store
        .set_json(CONFIG_KEY_MEDIA_MANAGEMENT, &cfg, 1)
        .await?;
    Ok(cfg)
}

fn validate_recycle_bin_path(bin_path: &Path) -> Result<(), CoreError> {
    let raw = bin_path.to_string_lossy();
    if raw.chars().any(char::is_control) {
        return Err(CoreError::validation(
            "recycle_bin_path must not contain control characters or NUL bytes",
            Some("recycle_bin_path"),
        ));
    }
    if !bin_path.is_absolute() || bin_path.parent().is_none() {
        return Err(CoreError::validation(
            "recycle_bin_path must be an absolute non-root directory path",
            Some("recycle_bin_path"),
        ));
    }
    if bin_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(CoreError::validation(
            "recycle_bin_path must not contain '..' segments",
            Some("recycle_bin_path"),
        ));
    }
    if let Ok(meta) = std::fs::symlink_metadata(bin_path) {
        if meta.file_type().is_symlink() {
            return Err(CoreError::validation(
                "recycle_bin_path must not be a symlink",
                Some("recycle_bin_path"),
            ));
        }
        if !meta.file_type().is_dir() {
            return Err(CoreError::validation(
                "recycle_bin_path must point to a directory",
                Some("recycle_bin_path"),
            ));
        }
    }
    Ok(())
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
    if raw_str.chars().any(char::is_control) {
        return Err(CoreError::validation(
            "Path contains control characters or NUL bytes",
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

    // Fast path when `candidate` is directly rooted under `root` or `root_canon`:
    // inspect every component below `root_canon` using `symlink_metadata` so neither
    // existing in-root symlinks nor dangling symlinks can pass.
    if let Ok(rel) = candidate
        .strip_prefix(root)
        .or_else(|_| candidate.strip_prefix(&root_canon))
    {
        return resolve_no_symlink_tail(&root_canon, rel, candidate, &root_canon);
    }

    // General path: walk upward using `symlink_metadata` (never `exists()`, which
    // misclassifies dangling symlinks as non-existent ancestors).
    let mut existing = candidate.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        match std::fs::symlink_metadata(&existing) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(CoreError::validation(
                        format!(
                            "Symlink '{}' is not permitted inside root '{}'",
                            existing.display(),
                            root_canon.display()
                        ),
                        Some("path"),
                    ));
                }
                break;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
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
            Err(e) => {
                return Err(CoreError::validation(
                    format!("Path '{}' cannot be inspected: {e}", existing.display()),
                    Some("path"),
                ));
            }
        }
    }

    let ancestor_canon = std::fs::canonicalize(&existing).map_err(|e| {
        CoreError::validation(
            format!("Path ancestor '{}' cannot be resolved: {e}", existing.display()),
            Some("path"),
        )
    })?;
    let rel_anc = ancestor_canon.strip_prefix(&root_canon).map_err(|_| {
        CoreError::validation(
            format!(
                "Path '{}' escapes root folder '{}'",
                candidate.display(),
                root_canon.display()
            ),
            Some("path"),
        )
    })?;
    let checked_anc = resolve_no_symlink_tail(&root_canon, rel_anc, candidate, &root_canon)?;
    let mut tail_path = PathBuf::new();
    for part in tail.into_iter().rev() {
        tail_path.push(part);
    }
    resolve_no_symlink_tail(&checked_anc, &tail_path, candidate, &root_canon)
}

fn resolve_no_symlink_tail(
    base: &Path,
    tail: &Path,
    orig_candidate: &Path,
    root_canon: &Path,
) -> Result<PathBuf, CoreError> {
    let mut cur = base.to_path_buf();
    let mut missing_started = false;
    for comp in tail.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => {
                cur.push(part);
                if !missing_started {
                    match std::fs::symlink_metadata(&cur) {
                        Ok(meta) => {
                            if meta.file_type().is_symlink() {
                                return Err(CoreError::validation(
                                    format!(
                                        "Symlink '{}' is not permitted inside root '{}'",
                                        cur.display(),
                                        root_canon.display()
                                    ),
                                    Some("path"),
                                ));
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound => {
                            missing_started = true;
                        }
                        Err(e) => {
                            return Err(CoreError::validation(
                                format!("Path '{}' cannot be inspected: {e}", cur.display()),
                                Some("path"),
                            ));
                        }
                    }
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::validation(
                    format!(
                        "Path '{}' escapes root folder '{}'",
                        orig_candidate.display(),
                        root_canon.display()
                    ),
                    Some("path"),
                ));
            }
        }
    }
    if !cur.starts_with(root_canon) {
        return Err(CoreError::validation(
            format!(
                "Path '{}' escapes root folder '{}'",
                orig_candidate.display(),
                root_canon.display()
            ),
            Some("path"),
        ));
    }
    Ok(cur)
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

/// Resolves the effective base directory for a target's `folder_path` inside `root_path`.
/// For standalone movie targets where `folder_path` points to an existing regular file
/// (e.g. `"Movie.2024.mkv"` or `"Collection/Movie.2024.mkv"`), returns `(parent_dir, true)`.
pub fn resolve_target_base_dir(
    root_path: &Path,
    folder_path: &str,
) -> Result<(PathBuf, bool), CoreError> {
    let target_path = resolve_target_dir(root_path, folder_path)?;
    let is_standalone_file = std::fs::symlink_metadata(&target_path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false);
    if is_standalone_file {
        let parent = target_path.parent().unwrap_or(root_path).to_path_buf();
        let checked_parent = ensure_within_root(root_path, &parent)?;
        Ok((checked_parent, true))
    } else {
        Ok((target_path, false))
    }
}

pub(crate) fn probe_available_disk_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let mut cur = path.to_path_buf();
        while !cur.exists() {
            if !cur.pop() {
                return None;
            }
        }
        let output = std::process::Command::new("df")
            .arg("-Pk")
            .arg("--")
            .arg(&cur)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let data_line = stdout.lines().nth(1)?;
        let cols: Vec<&str> = data_line.split_whitespace().collect();
        let cap_idx = cols
            .iter()
            .position(|c| c.ends_with('%') && c[..c.len() - 1].parse::<u64>().is_ok())?;
        if cap_idx < 3 {
            return None;
        }
        let avail_kb = cols[cap_idx - 1].parse::<u64>().ok()?;
        Some(avail_kb.saturating_mul(1024))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

pub fn check_minimum_free_space(
    dest_dir: &Path,
    minimum_free_space_mb: u64,
    extra_required_bytes: u64,
) -> Result<(), CoreError> {
    if minimum_free_space_mb == 0 && extra_required_bytes == 0 {
        return Ok(());
    }
    let Some(avail_bytes) = probe_available_disk_bytes(dest_dir) else {
        return Ok(());
    };
    let min_bytes = minimum_free_space_mb.saturating_mul(1024 * 1024);
    let needed_bytes = min_bytes.saturating_add(extra_required_bytes);
    if avail_bytes < needed_bytes {
        let avail_mb = avail_bytes / (1024 * 1024);
        let needed_mb = needed_bytes.div_ceil(1024 * 1024);
        return Err(CoreError::BadRequest(format!(
            "Insufficient free disk space at '{}': {} MB available, {} MB required (minimum free space: {} MB)",
            dest_dir.display(),
            avail_mb,
            needed_mb,
            minimum_free_space_mb
        )));
    }
    Ok(())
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

fn is_cross_device_error(err: &std::io::Error) -> bool {
    if err.kind() == ErrorKind::CrossesDevices {
        return true;
    }
    #[cfg(unix)]
    {
        err.raw_os_error() == Some(18) // EXDEV
    }
    #[cfg(windows)]
    {
        err.raw_os_error() == Some(17) // ERROR_NOT_SAME_DEVICE
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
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
        let same_parent = matches!(
            (
                src.parent().and_then(|p| std::fs::canonicalize(p).ok()),
                dest.parent().and_then(|p| std::fs::canonicalize(p).ok()),
            ),
            (Some(sp), Some(dp)) if sp == dp
        );
        let casing_matches = src_c.file_name() == dest.file_name();
        if mode != TransferMode::Move || (same_parent && casing_matches) {
            return Ok(TransferOutcome::AlreadyInPlace);
        }
        // Handle true case-only rename safely via intermediate temp sibling.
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
            Err(e) if is_cross_device_error(&e) => {
                copy_to_tmp_and_rename(src, &tmp, dest)?;
                if let Err(rm_err) = std::fs::remove_file(src) {
                    let _ = std::fs::remove_file(dest);
                    return Err(CoreError::Internal(anyhow::anyhow!(
                        "Moved file copied to '{}' but failed removing source '{}': {rm_err}",
                        dest.display(),
                        src.display()
                    )));
                }
                TransferOutcome::Moved
            }
            Err(e) => {
                return Err(CoreError::Internal(anyhow::anyhow!(
                    "Failed moving '{}' to '{}': {e}",
                    src.display(),
                    dest.display()
                )));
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

#[cfg(unix)]
fn parse_safe_unix_mode(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if !(3..=4).contains(&trimmed.len()) || !trimmed.chars().all(|c| matches!(c, '0'..='7')) {
        return None;
    }
    let mode = u32::from_str_radix(trimmed, 8).ok()?;
    if mode <= 0o777 && (mode & 0o700) != 0 {
        Some(mode)
    } else {
        None
    }
}

pub(crate) fn create_dir_all_with_perms(dir: &Path, dir_mode: Option<&str>) -> Result<(), CoreError> {
    let mut to_create = Vec::new();
    let mut cur = dir.to_path_buf();
    while !cur.exists() {
        to_create.push(cur.clone());
        if !cur.pop() {
            break;
        }
    }
    if !to_create.is_empty() {
        std::fs::create_dir_all(dir).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!(
                "Failed creating directory '{}': {e}",
                dir.display()
            ))
        })?;
        #[cfg(unix)]
        if let Some(mode) = dir_mode.and_then(parse_safe_unix_mode) {
            use std::os::unix::fs::PermissionsExt;
            for created_dir in to_create.into_iter().rev() {
                if let Ok(meta) = std::fs::symlink_metadata(&created_dir)
                    && !meta.file_type().is_symlink()
                    && meta.file_type().is_dir()
                {
                    let _ = std::fs::set_permissions(
                        &created_dir,
                        std::fs::Permissions::from_mode(mode),
                    );
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = dir_mode;
    Ok(())
}

fn apply_file_permissions(path: &Path, perms: Option<(&str, &str)>) {
    #[cfg(unix)]
    if let Some((_, file_mode)) = perms
        && let Some(mode) = parse_safe_unix_mode(file_mode)
        && let Ok(meta) = std::fs::symlink_metadata(path)
        && !meta.file_type().is_symlink()
        && meta.file_type().is_file()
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
    validate_recycle_bin_path(recycle_bin_path)?;
    create_dir_all_with_perms(recycle_bin_path, None)?;

    let raw_rel = match (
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

    let safe_rel = raw_rel
        .as_deref()
        .and_then(|p| normalize_rel_path(p).ok())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            logical_path
                .file_name()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("deleted_file"))
        });

    let mut dest = ensure_within_root(recycle_bin_path, &recycle_bin_path.join(&safe_rel))?;
    if std::fs::symlink_metadata(&dest).is_ok() {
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
        let parent_dir = dest.parent().unwrap_or(recycle_bin_path);
        dest = ensure_within_root(recycle_bin_path, &parent_dir.join(renamed))?;
    }

    atomic_transfer_file(src_path, &dest, TransferMode::Move, None)?;
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&dest) {
        let _ = file.set_modified(SystemTime::now());
    }
    Ok(dest)
}

pub fn prune_empty_dirs_up_to(start_dir: &Path, stop_at_root: &Path) -> usize {
    let Ok(root_canon) = std::fs::canonicalize(stop_at_root) else {
        return 0;
    };
    let mut removed = 0usize;
    let mut current = start_dir.to_path_buf();
    loop {
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if !meta.file_type().is_symlink() && meta.file_type().is_dir() => {}
            _ => break,
        }
        let Ok(curr_canon) = std::fs::canonicalize(&current) else {
            break;
        };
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
    if cleanup_days == 0 {
        return Ok(RecycleBinCleanupSummary::default());
    }
    validate_recycle_bin_path(recycle_bin_path)?;
    match std::fs::symlink_metadata(recycle_bin_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(CoreError::validation(
                    "recycle_bin_path must be a non-symlink directory",
                    Some("recycle_bin_path"),
                ));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(RecycleBinCleanupSummary::default());
        }
        Err(e) => {
            return Err(CoreError::Internal(anyhow::anyhow!(
                "Failed inspecting recycle bin '{}': {e}",
                recycle_bin_path.display()
            )));
        }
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
