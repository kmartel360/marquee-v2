use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, DatabaseBackend, EntityTrait, PaginatorTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use marquee_db::{
    DbPools,
    entities::{
        download_clients, indexers, jobs, libraries, media_files, media_items, media_servers,
        outbox_events, root_folders, sessions, settings, tracked_downloads, version_targets,
    },
};
use marquee_domain::{JobState, OutboxState};
use marquee_integrations::http::redact_secrets_in_text;
use marquee_integrations::mediainfo::ffprobe_available;

use crate::config_store::ConfigStore;
use crate::crypto::SecretKeySource;
use crate::error::CoreError;
use crate::jobs::{JobContext, JobHandler};
use crate::settings::SettingsService;

pub const JOB_CONFIG_BACKUP: &str = "config_backup";
const MAX_LOG_LINES: usize = 2000;
const MAX_BACKUP_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LOG_TAIL_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LOG_DOWNLOAD_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemStatusView {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub database_backend: String,
    pub started_at: DateTime<Utc>,
    pub uptime_seconds: i64,
    pub ffprobe_available: bool,
    pub secret_key_source: String,
    pub config_dir: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HealthSeverity {
    Ok,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheckItem {
    pub source: String,
    pub severity: HealthSeverity,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskSpaceView {
    pub path: String,
    pub label: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemDiagnosticsView {
    pub database_backend: String,
    pub libraries: u64,
    pub media_items: u64,
    pub version_targets: u64,
    pub media_files: u64,
    pub download_clients: u64,
    pub indexers: u64,
    pub tracked_downloads: u64,
    pub active_sessions: u64,
    pub jobs_queued: u64,
    pub jobs_running: u64,
    pub jobs_failed: u64,
    pub outbox_pending: u64,
    pub outbox_dead: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsEntryView {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: Option<u64>,
    pub modified_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsBrowseResult {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<FsEntryView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntryView {
    pub filename: String,
    pub size_bytes: u64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupSnapshot {
    schema_version: i32,
    created_at: DateTime<Utc>,
    marquee_version: String,
    settings: Vec<BackupSettingRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupSettingRow {
    key: String,
    schema_version: i32,
    value_text: String,
    encrypted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRestoreSummary {
    pub filename: String,
    pub settings_restored: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogFileView {
    pub filename: String,
    pub size_bytes: u64,
    pub modified_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogTailView {
    pub filename: Option<String>,
    pub lines: Vec<String>,
    pub total_matched: usize,
}

#[derive(Clone)]
pub struct SystemService {
    db: DbPools,
    config: ConfigStore,
    settings: SettingsService,
    started_at: DateTime<Utc>,
    secret_key_source: SecretKeySource,
    data_dir: PathBuf,
    backup_dir: PathBuf,
    log_dir: PathBuf,
}

impl SystemService {
    pub fn new(
        db: DbPools,
        config: ConfigStore,
        settings: SettingsService,
        started_at: DateTime<Utc>,
        secret_key_source: SecretKeySource,
        data_dir: PathBuf,
    ) -> Self {
        let backup_dir = data_dir.join("backups");
        let log_dir = data_dir.join("logs");
        Self {
            db,
            config,
            settings,
            started_at,
            secret_key_source,
            data_dir,
            backup_dir,
            log_dir,
        }
    }

    pub fn with_dirs(mut self, backup_dir: PathBuf, log_dir: PathBuf) -> Self {
        self.backup_dir = backup_dir;
        self.log_dir = log_dir;
        self
    }

    pub fn backup_dir(&self) -> &Path {
        &self.backup_dir
    }

    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    fn backend_label(&self) -> &'static str {
        match self.db.read().conn().get_database_backend() {
            DatabaseBackend::Sqlite => "sqlite",
            DatabaseBackend::Postgres => "postgres",
            DatabaseBackend::MySql => "mysql",
            _ => "unknown",
        }
    }

    pub async fn status(&self) -> SystemStatusView {
        let now = Utc::now();
        let uptime_seconds = (now - self.started_at).num_seconds().max(0);
        let probe_ok = ffprobe_available().await;
        let key_source = match self.secret_key_source {
            SecretKeySource::EnvVar => "env",
            SecretKeySource::File => "file",
            SecretKeySource::Ephemeral => "ephemeral",
        };
        SystemStatusView {
            version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            database_backend: self.backend_label().to_string(),
            started_at: self.started_at,
            uptime_seconds,
            ffprobe_available: probe_ok,
            secret_key_source: key_source.to_string(),
            config_dir: self.data_dir.display().to_string(),
        }
    }

    pub async fn health(&self) -> Result<Vec<HealthCheckItem>, CoreError> {
        let conn = self.db.read().conn();
        let mut checks = Vec::new();

        // 1. Root folders accessibility
        let folders = root_folders::Entity::find().all(conn).await?;
        if folders.is_empty() {
            checks.push(HealthCheckItem {
                source: "RootFolderCheck".to_string(),
                severity: HealthSeverity::Warning,
                message: "No root folders are configured yet.".to_string(),
            });
        } else {
            let folder_paths: Vec<String> = folders.into_iter().map(|rf| rf.path).collect();
            let missing_paths = tokio::task::spawn_blocking(move || {
                folder_paths
                    .into_iter()
                    .filter(|p| {
                        let path = Path::new(p);
                        !path.exists() || !path.is_dir()
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .map_err(|e| CoreError::Internal(anyhow::anyhow!("health folder check panicked: {e}")))?;
            for missing in missing_paths {
                checks.push(HealthCheckItem {
                    source: "RootFolderCheck".to_string(),
                    severity: HealthSeverity::Error,
                    message: format!("Root folder '{missing}' is missing or inaccessible."),
                });
            }
        }

        // 2. Download clients & indexers
        let clients = download_clients::Entity::find()
            .filter(download_clients::Column::Enabled.eq(true))
            .all(conn)
            .await?;
        if clients.is_empty() {
            checks.push(HealthCheckItem {
                source: "DownloadClientCheck".to_string(),
                severity: HealthSeverity::Warning,
                message: "No enabled download clients configured.".to_string(),
            });
        }
        for c in &clients {
            if let Some(ref err) = c.last_error {
                checks.push(HealthCheckItem {
                    source: "DownloadClientCheck".to_string(),
                    severity: HealthSeverity::Warning,
                    message: format!("Download client '{}' reported an error: {err}", c.name),
                });
            }
        }

        let enabled_indexers = indexers::Entity::find()
            .filter(indexers::Column::Enabled.eq(true))
            .all(conn)
            .await?;
        if enabled_indexers.is_empty() {
            checks.push(HealthCheckItem {
                source: "IndexerCheck".to_string(),
                severity: HealthSeverity::Warning,
                message: "No enabled indexers configured.".to_string(),
            });
        }
        for idx in &enabled_indexers {
            if let Some(ref err) = idx.last_error {
                checks.push(HealthCheckItem {
                    source: "IndexerCheck".to_string(),
                    severity: HealthSeverity::Warning,
                    message: format!("Indexer '{}' reported an error: {err}", idx.name),
                });
            }
        }

        // 3. Media servers
        let failed_servers = media_servers::Entity::find()
            .filter(media_servers::Column::Enabled.eq(true))
            .filter(media_servers::Column::LastStatus.eq("error"))
            .all(conn)
            .await?;
        for srv in failed_servers {
            checks.push(HealthCheckItem {
                source: "MediaServerCheck".to_string(),
                severity: HealthSeverity::Warning,
                message: format!(
                    "Media server '{}' last sync failed: {}",
                    srv.name,
                    srv.last_error.as_deref().unwrap_or("unknown error")
                ),
            });
        }

        // 4. Dead-lettered outbox events
        let dead_outbox = outbox_events::Entity::find()
            .filter(outbox_events::Column::State.eq(OutboxState::Dead.as_str()))
            .count(conn)
            .await?;
        if dead_outbox > 0 {
            checks.push(HealthCheckItem {
                source: "OutboxCheck".to_string(),
                severity: HealthSeverity::Warning,
                message: format!("{dead_outbox} outbox event(s) are in dead-letter state."),
            });
        }

        // 5. Metadata API key
        let meta = self.settings.get_metadata().await?;
        if !meta.has_tmdb_api_key {
            checks.push(HealthCheckItem {
                source: "MetadataCheck".to_string(),
                severity: HealthSeverity::Warning,
                message: "TMDB API key is not configured.".to_string(),
            });
        }

        // 6. ffprobe availability
        let probe_ok = ffprobe_available().await;
        if !probe_ok {
            checks.push(HealthCheckItem {
                source: "MediaInfoCheck".to_string(),
                severity: HealthSeverity::Warning,
                message: "ffprobe was not found in PATH; media inspection will be limited."
                    .to_string(),
            });
        }

        Ok(checks)
    }

    pub async fn diskspace(&self) -> Result<Vec<DiskSpaceView>, CoreError> {
        let folders = root_folders::Entity::find()
            .all(self.db.read().conn())
            .await?;
        let mut paths: BTreeSet<PathBuf> = BTreeSet::new();
        for rf in folders {
            paths.insert(PathBuf::from(rf.path));
        }
        paths.insert(self.data_dir.clone());

        let path_list: Vec<PathBuf> = paths.into_iter().collect();
        let results = tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            for p in path_list {
                if !p.exists() {
                    continue;
                }
                if let Some((total, free)) = probe_disk_usage(&p) {
                    let used = total.saturating_sub(free);
                    out.push(DiskSpaceView {
                        path: p.to_string_lossy().to_string(),
                        label: p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("/")
                            .to_string(),
                        total_bytes: total,
                        free_bytes: free,
                        used_bytes: used,
                    });
                }
            }
            out
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("diskspace task join failed: {e}")))?;

        Ok(results)
    }

    pub async fn diagnostics(&self) -> Result<SystemDiagnosticsView, CoreError> {
        let conn = self.db.read().conn();
        let now = Utc::now().fixed_offset();
        Ok(SystemDiagnosticsView {
            database_backend: self.backend_label().to_string(),
            libraries: libraries::Entity::find().count(conn).await?,
            media_items: media_items::Entity::find().count(conn).await?,
            version_targets: version_targets::Entity::find().count(conn).await?,
            media_files: media_files::Entity::find().count(conn).await?,
            download_clients: download_clients::Entity::find().count(conn).await?,
            indexers: indexers::Entity::find().count(conn).await?,
            tracked_downloads: tracked_downloads::Entity::find().count(conn).await?,
            active_sessions: sessions::Entity::find()
                .filter(sessions::Column::ExpiresAt.gt(now))
                .count(conn)
                .await?,
            jobs_queued: jobs::Entity::find()
                .filter(jobs::Column::State.eq(JobState::Queued.as_str()))
                .count(conn)
                .await?,
            jobs_running: jobs::Entity::find()
                .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                .count(conn)
                .await?,
            jobs_failed: jobs::Entity::find()
                .filter(jobs::Column::State.eq(JobState::Failed.as_str()))
                .count(conn)
                .await?,
            outbox_pending: outbox_events::Entity::find()
                .filter(outbox_events::Column::State.eq(OutboxState::Pending.as_str()))
                .count(conn)
                .await?,
            outbox_dead: outbox_events::Entity::find()
                .filter(outbox_events::Column::State.eq(OutboxState::Dead.as_str()))
                .count(conn)
                .await?,
        })
    }

    pub async fn browse_fs(
        &self,
        path: Option<&str>,
        include_files: bool,
    ) -> Result<FsBrowseResult, CoreError> {
        let target = match path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(p),
            None => {
                if cfg!(windows) {
                    PathBuf::from("C:\\")
                } else {
                    PathBuf::from("/")
                }
            }
        };

        tokio::task::spawn_blocking(move || {
            let canonical = std::fs::canonicalize(&target).map_err(|e| {
                CoreError::validation(
                    format!("Cannot access path '{}': {e}", target.display()),
                    Some("path"),
                )
            })?;
            if !canonical.is_dir() {
                return Err(CoreError::validation(
                    format!("Path '{}' is not a directory", canonical.display()),
                    Some("path"),
                ));
            }
            let parent = canonical
                .parent()
                .map(|p| p.to_string_lossy().to_string());
            let mut entries = Vec::new();
            let rd = std::fs::read_dir(&canonical).map_err(|e| {
                CoreError::validation(
                    format!("Cannot read directory '{}': {e}", canonical.display()),
                    Some("path"),
                )
            })?;
            for item in rd.flatten() {
                let p = item.path();
                let Ok(meta) = item.metadata() else {
                    continue;
                };
                let is_dir = meta.is_dir();
                if !is_dir && !include_files {
                    continue;
                }
                let name = item.file_name().to_string_lossy().to_string();
                let modified_at = meta.modified().ok().map(DateTime::<Utc>::from);
                entries.push(FsEntryView {
                    name,
                    path: p.to_string_lossy().to_string(),
                    is_dir,
                    size_bytes: (!is_dir).then_some(meta.len()),
                    modified_at,
                });
            }
            entries.sort_by(|a, b| {
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            Ok(FsBrowseResult {
                path: canonical.to_string_lossy().to_string(),
                parent,
                entries,
            })
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("browse_fs task join failed: {e}")))?
    }

    fn validate_safe_filename(filename: &str) -> Result<String, CoreError> {
        let trimmed = filename.trim();
        if trimmed.is_empty()
            || trimmed.len() > 200
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.contains("..")
            || trimmed.starts_with('.')
            || trimmed.chars().any(char::is_control)
        {
            return Err(CoreError::validation(
                "Invalid filename",
                Some("filename"),
            ));
        }
        Ok(trimmed.to_string())
    }

    pub async fn list_backups(&self) -> Result<Vec<BackupEntryView>, CoreError> {
        let dir = self.backup_dir.clone();
        tokio::task::spawn_blocking(move || {
            if !dir.exists() {
                return Ok::<Vec<BackupEntryView>, CoreError>(Vec::new());
            }
            let mut out = Vec::new();
            for entry in std::fs::read_dir(&dir)
                .map_err(|e| CoreError::Internal(anyhow::anyhow!("Failed reading backup dir: {e}")))?
                .flatten()
            {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_file() || ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !fname.ends_with(".json") {
                    continue;
                }
                if let Ok(meta) = entry.metadata() {
                    let created_at = meta
                        .modified()
                        .ok()
                        .map(DateTime::<Utc>::from)
                        .unwrap_or_else(Utc::now);
                    out.push(BackupEntryView {
                        filename: fname.to_string(),
                        size_bytes: meta.len(),
                        created_at,
                    });
                }
            }
            out.sort_by_key(|b| std::cmp::Reverse(b.created_at));
            Ok(out)
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("list_backups join failed: {e}")))?
    }

    pub async fn create_backup(
        &self,
        label: Option<&str>,
    ) -> Result<BackupEntryView, CoreError> {
        let setting_rows = settings::Entity::find()
            .all(self.db.read().conn())
            .await?;
        let now = Utc::now();
        let snapshot = BackupSnapshot {
            schema_version: 1,
            created_at: now,
            marquee_version: env!("CARGO_PKG_VERSION").to_string(),
            settings: setting_rows
                .into_iter()
                .map(|r| BackupSettingRow {
                    key: r.key,
                    schema_version: r.schema_version,
                    value_text: r.value_text,
                    encrypted: r.encrypted,
                })
                .collect(),
        };
        let bytes = serde_json::to_vec_pretty(&snapshot)
            .map_err(|e| CoreError::Internal(anyhow::anyhow!("Failed serializing backup: {e}")))?;

        let suffix = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .take(40)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .map(|s| format!("-{s}"))
            .unwrap_or_default();
        let filename = format!(
            "marquee-backup-{}{suffix}.json",
            now.format("%Y%m%d-%H%M%S")
        );
        let dir = self.backup_dir.clone();
        let fname_clone = filename.clone();

        let size_bytes = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&dir).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Failed creating backup dir: {e}"))
            })?;
            let final_path = dir.join(&fname_clone);
            let tmp_path = dir.join(format!(".{fname_clone}.tmp"));
            std::fs::write(&tmp_path, &bytes).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Failed writing backup file: {e}"))
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
            }
            std::fs::rename(&tmp_path, &final_path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp_path);
                CoreError::Internal(anyhow::anyhow!("Failed finalizing backup file: {e}"))
            })?;
            Ok::<u64, CoreError>(bytes.len() as u64)
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("create_backup join failed: {e}")))??;

        tracing::info!(
            filename = %filename,
            size_bytes,
            "created configuration backup"
        );

        Ok(BackupEntryView {
            filename,
            size_bytes,
            created_at: now,
        })
    }

    pub async fn delete_backup(&self, filename: &str) -> Result<(), CoreError> {
        let safe = Self::validate_safe_filename(filename)?;
        if !safe.ends_with(".json") {
            return Err(CoreError::validation(
                "Backup filename must end with .json",
                Some("filename"),
            ));
        }
        let dir = self.backup_dir.clone();
        let safe_for_log = safe.clone();
        tokio::task::spawn_blocking(move || {
            let path = resolve_confined_regular_file(&dir, &safe, "Backup")?;
            std::fs::remove_file(&path).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Failed deleting backup '{safe}': {e}"))
            })?;
            Ok::<(), CoreError>(())
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("delete_backup join failed: {e}")))??;
        tracing::info!(filename = %safe_for_log, "deleted configuration backup");
        Ok(())
    }

    pub async fn read_backup_bytes(&self, filename: &str) -> Result<Vec<u8>, CoreError> {
        let safe = Self::validate_safe_filename(filename)?;
        if !safe.ends_with(".json") {
            return Err(CoreError::validation(
                "Backup filename must end with .json",
                Some("filename"),
            ));
        }
        let dir = self.backup_dir.clone();
        tokio::task::spawn_blocking(move || {
            let path = resolve_confined_regular_file(&dir, &safe, "Backup")?;
            let meta = std::fs::symlink_metadata(&path).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Failed stating backup '{safe}': {e}"))
            })?;
            if meta.len() > MAX_BACKUP_BYTES {
                return Err(CoreError::validation(
                    format!("Backup exceeds maximum allowed size ({MAX_BACKUP_BYTES} bytes)"),
                    Some("filename"),
                ));
            }
            std::fs::read(&path).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Failed reading backup '{safe}': {e}"))
            })
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("read_backup_bytes join failed: {e}")))?
    }

    pub async fn restore_backup_bytes(
        &self,
        filename: &str,
        raw: &[u8],
    ) -> Result<BackupRestoreSummary, CoreError> {
        let safe = Self::validate_safe_filename(filename)?;
        if raw.len() as u64 > MAX_BACKUP_BYTES {
            return Err(CoreError::validation(
                format!("Backup exceeds maximum allowed size ({MAX_BACKUP_BYTES} bytes)"),
                Some("content"),
            ));
        }
        let snapshot: BackupSnapshot = serde_json::from_slice(raw).map_err(|e| {
            CoreError::validation(format!("Invalid backup JSON: {e}"), Some("content"))
        })?;
        self.apply_backup_snapshot(safe, snapshot).await
    }

    async fn apply_backup_snapshot(
        &self,
        filename: String,
        snapshot: BackupSnapshot,
    ) -> Result<BackupRestoreSummary, CoreError> {
        for row in &snapshot.settings {
            if row.encrypted {
                self.config
                    .can_decrypt_setting(&row.key, &row.value_text)
                    .map_err(|_| {
                        CoreError::validation(
                            format!(
                                "Encrypted setting '{}' in backup cannot be decrypted with the current SECRET_KEY",
                                row.key
                            ),
                            Some("filename"),
                        )
                    })?;
            }
        }

        let now = Utc::now().fixed_offset();
        let count = snapshot.settings.len();
        self.db
            .write_tx(|tx| {
                let rows = snapshot.settings.clone();
                Box::pin(async move {
                    use sea_orm::{Set, sea_query::OnConflict};
                    for row in rows {
                        let model = settings::ActiveModel {
                            key: Set(row.key),
                            schema_version: Set(row.schema_version),
                            value_text: Set(row.value_text),
                            encrypted: Set(row.encrypted),
                            updated_at: Set(now),
                        };
                        settings::Entity::insert(model)
                            .on_conflict(
                                OnConflict::column(settings::Column::Key)
                                    .update_columns([
                                        settings::Column::SchemaVersion,
                                        settings::Column::ValueText,
                                        settings::Column::Encrypted,
                                        settings::Column::UpdatedAt,
                                    ])
                                    .to_owned(),
                            )
                            .exec_without_returning(tx)
                            .await?;
                    }
                    Ok::<(), CoreError>(())
                })
            })
            .await?;

        self.config.invalidate_all();

        tracing::info!(
            filename = %filename,
            settings_restored = count,
            "restored configuration backup"
        );

        Ok(BackupRestoreSummary {
            filename,
            settings_restored: count,
        })
    }

    pub async fn restore_backup(&self, filename: &str) -> Result<BackupRestoreSummary, CoreError> {
        let raw = self.read_backup_bytes(filename).await?;
        self.restore_backup_bytes(filename, &raw).await
    }

    pub async fn list_log_files(&self) -> Result<Vec<LogFileView>, CoreError> {
        let dir = self.log_dir.clone();
        tokio::task::spawn_blocking(move || {
            if !dir.exists() {
                return Ok::<Vec<LogFileView>, CoreError>(Vec::new());
            }
            let mut out = Vec::new();
            for entry in std::fs::read_dir(&dir)
                .map_err(|e| CoreError::Internal(anyhow::anyhow!("Failed reading log dir: {e}")))?
                .flatten()
            {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_file() || ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if let Ok(meta) = entry.metadata() {
                    let modified_at = meta
                        .modified()
                        .ok()
                        .map(DateTime::<Utc>::from)
                        .unwrap_or_else(Utc::now);
                    out.push(LogFileView {
                        filename: fname.to_string(),
                        size_bytes: meta.len(),
                        modified_at,
                    });
                }
            }
            out.sort_by_key(|b| std::cmp::Reverse(b.modified_at));
            Ok(out)
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("list_log_files join failed: {e}")))?
    }

    pub async fn tail_logs(
        &self,
        filename: Option<&str>,
        max_lines: usize,
        level_filter: Option<&str>,
    ) -> Result<LogTailView, CoreError> {
        let limit = max_lines.clamp(1, MAX_LOG_LINES);
        let chosen = match filename.map(str::trim).filter(|s| !s.is_empty()) {
            Some(f) => Some(Self::validate_safe_filename(f)?),
            None => self.list_log_files().await?.into_iter().next().map(|f| f.filename),
        };
        let Some(fname) = chosen else {
            return Ok(LogTailView {
                filename: None,
                lines: Vec::new(),
                total_matched: 0,
            });
        };
        let dir = self.log_dir.clone();
        let level_upper = level_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_uppercase);
        let fname_clone = fname.clone();

        tokio::task::spawn_blocking(move || {
            use std::io::{Read, Seek, SeekFrom};

            let path = resolve_confined_regular_file(&dir, &fname_clone, "Log file")?;
            let mut file = std::fs::File::open(&path).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Failed opening log '{fname_clone}': {e}"))
            })?;
            let file_len = file
                .metadata()
                .map_err(|e| {
                    CoreError::Internal(anyhow::anyhow!("Failed stating log '{fname_clone}': {e}"))
                })?
                .len();
            let truncated = file_len > MAX_LOG_TAIL_BYTES;
            if truncated {
                file.seek(SeekFrom::End(-(MAX_LOG_TAIL_BYTES as i64)))
                    .map_err(|e| {
                        CoreError::Internal(anyhow::anyhow!(
                            "Failed seeking log '{fname_clone}': {e}"
                        ))
                    })?;
            }
            let mut buf = Vec::new();
            file.take(MAX_LOG_TAIL_BYTES)
                .read_to_end(&mut buf)
                .map_err(|e| {
                    CoreError::Internal(anyhow::anyhow!("Failed reading log '{fname_clone}': {e}"))
                })?;
            let raw = String::from_utf8_lossy(&buf);
            // If we seeked mid-line into a large file, drop the first partial line.
            let content = if truncated {
                raw.split_once('\n').map(|(_, rest)| rest).unwrap_or(&raw)
            } else {
                &raw
            };
            let matched: Vec<String> = content
                .lines()
                .filter(|line| {
                    if let Some(ref lvl) = level_upper {
                        line_matches_log_level(line, lvl)
                    } else {
                        true
                    }
                })
                .map(redact_secrets_in_text)
                .collect();
            let total_matched = matched.len();
            let start = total_matched.saturating_sub(limit);
            Ok(LogTailView {
                filename: Some(fname_clone),
                lines: matched[start..].to_vec(),
                total_matched,
            })
        })
        .await
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("tail_logs join failed: {e}")))?
    }

    /// Reads an entire confined log file (up to `MAX_LOG_DOWNLOAD_BYTES`) and redacts
    /// embedded URL and auth-header secrets before returning bytes for download.
    pub async fn read_log_file_redacted(&self, filename: &str) -> Result<Vec<u8>, CoreError> {
        let safe = Self::validate_safe_filename(filename)?;
        let dir = self.log_dir.clone();
        tokio::task::spawn_blocking(move || {
            let path = resolve_confined_regular_file(&dir, &safe, "Log file")?;
            let meta = std::fs::symlink_metadata(&path).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Failed stating log '{safe}': {e}"))
            })?;
            if meta.len() > MAX_LOG_DOWNLOAD_BYTES {
                return Err(CoreError::validation(
                    format!(
                        "Log file exceeds maximum download size ({MAX_LOG_DOWNLOAD_BYTES} bytes)"
                    ),
                    Some("filename"),
                ));
            }
            let raw = std::fs::read(&path).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Failed reading log '{safe}': {e}"))
            })?;
            let text = String::from_utf8_lossy(&raw);
            let mut out = String::with_capacity(text.len());
            for (idx, line) in text.lines().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                out.push_str(&redact_secrets_in_text(line));
            }
            if text.ends_with('\n') {
                out.push('\n');
            }
            Ok(out.into_bytes())
        })
        .await
        .map_err(|e| {
            CoreError::Internal(anyhow::anyhow!("read_log_file_redacted join failed: {e}"))
        })?
    }
}

/// Matches a log line against an uppercase level filter (`TRACE`, `DEBUG`, `INFO`, `WARN`, `ERROR`).
/// Supports both plain `tracing-subscriber` lines (`2026-...Z  WARN target: ...`),
/// JSON lines (`{"level":"WARN",...}`), and simple prefixed lines (`[WARN] ...` / `WARN ...`).
fn line_matches_log_level(line: &str, level_upper: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed)
            && let Some(lvl) = val.get("level").and_then(Value::as_str)
        {
            return lvl.eq_ignore_ascii_case(level_upper);
        }
        return false;
    }
    let mut parts = trimmed.split_whitespace();
    let Some(first) = parts.next() else {
        return false;
    };
    let looks_like_timestamp = first.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && (first.contains('-') || first.contains(':'));
    if looks_like_timestamp {
        return parts
            .next()
            .map(|tok| tok.trim_matches(|c| matches!(c, '[' | ']' | ':')))
            .is_some_and(|tok| tok.eq_ignore_ascii_case(level_upper));
    }
    first
        .trim_matches(|c| matches!(c, '[' | ']' | ':'))
        .eq_ignore_ascii_case(level_upper)
}

fn resolve_confined_regular_file(
    dir: &Path,
    safe_filename: &str,
    label: &str,
) -> Result<PathBuf, CoreError> {
    let candidate = dir.join(safe_filename);
    let meta = match std::fs::symlink_metadata(&candidate) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(CoreError::NotFound(format!(
                "{label} '{safe_filename}' not found"
            )));
        }
        Err(e) => {
            return Err(CoreError::Internal(anyhow::anyhow!(
                "Failed inspecting {label} '{safe_filename}': {e}"
            )));
        }
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(CoreError::validation(
            format!("{label} '{safe_filename}' must be a regular non-symlink file"),
            Some("filename"),
        ));
    }
    let canon_dir = std::fs::canonicalize(dir).map_err(|e| {
        CoreError::Internal(anyhow::anyhow!("Failed canonicalizing directory: {e}"))
    })?;
    let canon_file = std::fs::canonicalize(&candidate).map_err(|e| {
        CoreError::Internal(anyhow::anyhow!("Failed canonicalizing {label}: {e}"))
    })?;
    if !canon_file.starts_with(&canon_dir) {
        return Err(CoreError::validation(
            format!("{label} '{safe_filename}' escapes its confined directory"),
            Some("filename"),
        ));
    }
    Ok(canon_file)
}

fn probe_disk_usage(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        let output = std::process::Command::new("df")
            .arg("-Pk")
            .arg("--")
            .arg(path)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let data_line = stdout.lines().nth(1)?;
        let cols: Vec<&str> = data_line.split_whitespace().collect();
        // Locate the `<N>%` capacity column so filesystem or mount paths containing spaces
        // cannot shift the numeric 1024-blocks / Used / Available columns.
        let cap_idx = cols
            .iter()
            .position(|c| c.ends_with('%') && c[..c.len() - 1].parse::<u64>().is_ok())?;
        if cap_idx < 3 {
            return None;
        }
        let total_kb = cols[cap_idx - 3].parse::<u64>().ok()?;
        let avail_kb = cols[cap_idx - 1].parse::<u64>().ok()?;
        Some((total_kb.saturating_mul(1024), avail_kb.saturating_mul(1024)))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Scheduled/on-demand job handler for `config_backup`.
pub struct ConfigBackupJobHandler;

#[async_trait]
impl JobHandler for ConfigBackupJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let label = ctx.payload.get("label").and_then(Value::as_str);
        let entry = ctx.runtime.system.create_backup(label).await?;
        Ok(Some(json!({
            "filename": entry.filename,
            "size_bytes": entry.size_bytes,
            "created_at": entry.created_at,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_matches_log_level_handles_plain_and_json_without_substring_false_positives() {
        let info_with_error_word =
            "2026-12-11T21:55:34.365Z  INFO marquee_server::router: path=/api/v1/logs/tail error_count=0";
        let error_line =
            "2026-12-11T21:55:34.365Z ERROR marquee_server::error: internal server error";
        let info_mediainfo =
            "2026-12-11T21:55:34.365Z  WARN marquee_core::system: MediaInfoCheck warning";
        let json_warn =
            r#"{"timestamp":"2026-12-11T21:55:34Z","level":"WARN","fields":{"message":"error retrying"}}"#;
        let prefixed = "[TRACE] verbose diagnostic";

        assert!(line_matches_log_level(info_with_error_word, "INFO"));
        assert!(!line_matches_log_level(info_with_error_word, "ERROR"));
        assert!(line_matches_log_level(error_line, "ERROR"));
        assert!(!line_matches_log_level(info_mediainfo, "INFO"));
        assert!(line_matches_log_level(info_mediainfo, "WARN"));
        assert!(line_matches_log_level(json_warn, "WARN"));
        assert!(!line_matches_log_level(json_warn, "ERROR"));
        assert!(line_matches_log_level(prefixed, "TRACE"));
    }
}
