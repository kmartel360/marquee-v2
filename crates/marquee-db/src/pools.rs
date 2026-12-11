use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sea_orm::{
    AccessMode, ConnectOptions, ConnectionTrait, Database, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, DbErr, IsolationLevel, SqliteTransactionMode, SqlxSqliteConnector,
    Statement, TransactionOptions, TransactionTrait,
    sqlx::ConnectOptions as SqlxConnectOptions,
    sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use serde::Serialize;
use utoipa::ToSchema;

use crate::migration::{Migrator, MigratorTrait};
use crate::seed;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DbEngine {
    Sqlite,
    Postgres,
}

impl DbEngine {
    pub fn from_backend(backend: DatabaseBackend) -> Self {
        match backend {
            DatabaseBackend::Postgres => Self::Postgres,
            _ => Self::Sqlite,
        }
    }
}

/// Read-only database handle passed to query repositories and HTTP `GET` handlers
/// so accidental writes during reads are prevented at compile time.
#[derive(Clone, Copy)]
pub struct ReadDb<'a>(pub(crate) &'a DatabaseConnection);

impl<'a> ReadDb<'a> {
    pub fn conn(&self) -> &'a DatabaseConnection {
        self.0
    }
}

#[derive(Clone)]
pub struct DbPools {
    reader: DatabaseConnection,
    writer: DatabaseConnection,
    engine: DbEngine,
    is_in_memory_sqlite: bool,
}

impl DbPools {
    pub fn engine(&self) -> DbEngine {
        self.engine
    }

    pub fn read(&self) -> ReadDb<'_> {
        ReadDb(&self.reader)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn writer_conn(&self) -> &DatabaseConnection {
        &self.writer
    }

    /// Connect to SQLite or PostgreSQL, apply migrations, and seed built-in defaults.
    pub async fn connect_and_migrate(database_url: &str) -> Result<Self> {
        let trimmed = database_url.trim();
        let lower = trimmed.to_ascii_lowercase();
        let is_sqlite = lower.starts_with("sqlite:");
        let is_postgres = lower.starts_with("postgres://") || lower.starts_with("postgresql://");

        if !is_sqlite && !is_postgres {
            bail!("Unsupported database URL scheme (expected sqlite: or postgres:// / postgresql://)");
        }

        if is_sqlite {
            let is_memory = lower.contains(":memory:") || lower.contains("mode=memory");
            if !is_memory {
                ensure_sqlite_parent_dir(trimmed)?;
            }

            let mut writer_opts = SqliteConnectOptions::from_str(trimmed)
                .context("Invalid SQLite database URL")?
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(15))
                .pragma("cache_size", "-32000")
                .pragma("temp_store", "MEMORY")
                .pragma("mmap_size", "134217728");
            writer_opts = SqlxConnectOptions::disable_statement_logging(writer_opts);

            let writer_pool = SqlitePoolOptions::new()
                .max_connections(1)
                .min_connections(1)
                .acquire_timeout(Duration::from_secs(15))
                .connect_with(writer_opts)
                .await
                .context("Failed to connect SQLite writer pool")?;

            let writer = SqlxSqliteConnector::from_sqlx_sqlite_pool(writer_pool);

            Migrator::up(&writer, None)
                .await
                .context("Failed to run SQLite migrations")?;

            let reader = if is_memory {
                writer.clone()
            } else {
                // Connect the read-only pool AFTER migrations create the DB file & WAL mode.
                let mut reader_opts = SqliteConnectOptions::from_str(trimmed)
                    .context("Invalid SQLite reader URL")?
                    .read_only(true)
                    .foreign_keys(true)
                    .busy_timeout(Duration::from_secs(15))
                    .pragma("cache_size", "-32000")
                    .pragma("temp_store", "MEMORY")
                    .pragma("mmap_size", "134217728");
                reader_opts = SqlxConnectOptions::disable_statement_logging(reader_opts);

                let reader_pool = SqlitePoolOptions::new()
                    .max_connections(8)
                    .min_connections(1)
                    .acquire_timeout(Duration::from_secs(15))
                    .connect_with(reader_opts)
                    .await
                    .context("Failed to connect SQLite reader pool")?;

                SqlxSqliteConnector::from_sqlx_sqlite_pool(reader_pool)
            };

            let pools = Self {
                reader,
                writer,
                engine: DbEngine::Sqlite,
                is_in_memory_sqlite: is_memory,
            };
            seed::seed_defaults(&pools)
                .await
                .context("Failed to seed default v2 records")?;

            tracing::info!(engine = ?pools.engine, "database connected, migrated, and seeded");
            Ok(pools)
        } else {
            let mut writer_opts = ConnectOptions::new(trimmed.to_string());
            writer_opts
                .connect_timeout(Duration::from_secs(10))
                .acquire_timeout(Duration::from_secs(10))
                .idle_timeout(Duration::from_secs(300))
                .max_lifetime(Duration::from_secs(1800))
                .sqlx_logging(false)
                .max_connections(20)
                .min_connections(1);

            let writer = Database::connect(writer_opts)
                .await
                .context("Failed to connect to PostgreSQL database")?;

            Migrator::up(&writer, None)
                .await
                .context("Failed to run PostgreSQL migrations")?;

            let reader_url = build_postgres_reader_url(trimmed)?;
            let mut reader_opts = ConnectOptions::new(reader_url);
            reader_opts
                .connect_timeout(Duration::from_secs(10))
                .acquire_timeout(Duration::from_secs(10))
                .idle_timeout(Duration::from_secs(300))
                .max_lifetime(Duration::from_secs(1800))
                .sqlx_logging(false)
                .max_connections(20)
                .min_connections(1);

            let reader = Database::connect(reader_opts)
                .await
                .context("Failed to connect to PostgreSQL read-only pool")?;

            let pools = Self {
                reader,
                writer,
                engine: DbEngine::Postgres,
                is_in_memory_sqlite: false,
            };
            seed::seed_defaults(&pools)
                .await
                .context("Failed to seed default v2 records")?;

            tracing::info!(engine = ?pools.engine, "database connected, migrated, and seeded");
            Ok(pools)
        }
    }

    /// Begin a serialized write transaction.
    ///
    /// On SQLite this runs on the single-connection writer pool (`max_connections = 1`)
    /// with `BEGIN IMMEDIATE` semantics (`SqliteTransactionMode::Immediate`), preventing
    /// deferred read-to-write lock upgrade `SQLITE_BUSY` errors.
    pub async fn begin_write(&self) -> Result<DatabaseTransaction, DbErr> {
        match self.engine {
            DbEngine::Sqlite => {
                self.writer
                    .begin_with_options(TransactionOptions {
                        isolation_level: None,
                        access_mode: None,
                        sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
                    })
                    .await
            }
            DbEngine::Postgres => {
                self.writer
                    .begin_with_config(Some(IsolationLevel::ReadCommitted), Some(AccessMode::ReadWrite))
                    .await
            }
        }
    }

    /// Execute `f` inside a serialized write transaction, committing on `Ok` and
    /// rolling back on `Err`.
    pub async fn write_tx<F, T, E>(&self, f: F) -> std::result::Result<T, E>
    where
        F: for<'c> FnOnce(
                &'c DatabaseTransaction,
            ) -> Pin<Box<dyn Future<Output = std::result::Result<T, E>> + Send + 'c>>
            + Send,
        T: Send,
        E: From<DbErr> + Send,
    {
        let tx = self.begin_write().await?;
        match f(&tx).await {
            Ok(val) => {
                tx.commit().await?;
                Ok(val)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    pub async fn health_check(&self) -> Result<DbEngine> {
        let backend = self.reader.get_database_backend();
        self.reader
            .execute_raw(Statement::from_string(backend, "SELECT 1"))
            .await
            .context("Database health check query failed")?;
        Ok(DbEngine::from_backend(backend))
    }

    /// Perform best-effort maintenance and WAL checkpointing without closing active pools.
    pub async fn checkpoint(&self) {
        if self.engine == DbEngine::Sqlite {
            let backend = self.writer.get_database_backend();
            if let Err(err) = self
                .writer
                .execute_raw(Statement::from_string(backend, "PRAGMA optimize;"))
                .await
            {
                tracing::debug!(error = ?err, "sqlite PRAGMA optimize skipped on shutdown");
            }
            if let Err(err) = self
                .writer
                .execute_raw(Statement::from_string(
                    backend,
                    "PRAGMA wal_checkpoint(PASSIVE);",
                ))
                .await
            {
                tracing::debug!(error = ?err, "sqlite wal_checkpoint skipped on shutdown");
            }
        }
    }

    /// Perform best-effort maintenance/checkpointing and close pools on final process exit.
    pub async fn close_gracefully(&self) {
        if self.engine == DbEngine::Sqlite && !self.is_in_memory_sqlite {
            // Close reader snapshots first so WAL checkpoint can truncate cleanly.
            let _ = self.reader.clone().close().await;
            self.checkpoint().await;
            let _ = self.writer.clone().close().await;
        } else {
            self.checkpoint().await;
            let _ = self.reader.clone().close().await;
            if self.engine == DbEngine::Postgres {
                let _ = self.writer.clone().close().await;
            }
        }
    }
}

fn build_postgres_reader_url(raw: &str) -> Result<String> {
    let mut parsed = url::Url::parse(raw).context("Invalid PostgreSQL database URL")?;
    let mut existing_options: Option<String> = None;
    let mut preserved = Vec::new();
    for (k, v) in parsed.query_pairs() {
        if k == "options" {
            existing_options = Some(v.into_owned());
        } else {
            preserved.push((k.into_owned(), v.into_owned()));
        }
    }
    let ro_flag = "-c default_transaction_read_only=on";
    let merged_options = match existing_options {
        Some(prev) if !prev.trim().is_empty() => format!("{prev} {ro_flag}"),
        _ => ro_flag.to_string(),
    };
    {
        let mut qp = parsed.query_pairs_mut();
        qp.clear();
        for (k, v) in preserved {
            qp.append_pair(&k, &v);
        }
        qp.append_pair("options", &merged_options);
    }
    Ok(parsed.to_string())
}

fn sqlite_path_from_url(url: &str) -> Option<&str> {
    let without_scheme = url
        .strip_prefix("sqlite://")
        .or_else(|| url.strip_prefix("sqlite:"))?;
    let without_file = without_scheme
        .strip_prefix("file:")
        .unwrap_or(without_scheme);
    let path_only = without_file.split('?').next().unwrap_or(without_file);
    if path_only.is_empty() || path_only == ":memory:" {
        return None;
    }
    Some(path_only)
}

fn ensure_sqlite_parent_dir(url: &str) -> Result<()> {
    let Some(path_only) = sqlite_path_from_url(url) else {
        return Ok(());
    };
    if let Some(parent) = Path::new(path_only).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!(
                "Failed to create SQLite parent directory at {}",
                parent.display()
            )
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::sqlite_path_from_url;

    #[test]
    fn sqlite_path_from_url_handles_standard_and_file_uri_forms() {
        assert_eq!(
            sqlite_path_from_url("sqlite:///data/marquee.db?mode=rwc"),
            Some("/data/marquee.db")
        );
        assert_eq!(
            sqlite_path_from_url("sqlite:file:/data/marquee.db?mode=rwc"),
            Some("/data/marquee.db")
        );
        assert_eq!(sqlite_path_from_url("sqlite::memory:"), None);
        assert_eq!(sqlite_path_from_url("sqlite:file::memory:?cache=shared"), None);
        assert_eq!(sqlite_path_from_url("postgres://user:pass@host/db"), None);
    }
}
