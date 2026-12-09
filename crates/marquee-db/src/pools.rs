use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result};
use sea_orm::{
    AccessMode, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    DatabaseTransaction, DatabaseBackend, DbErr, IsolationLevel, SqlxSqliteConnector, Statement,
    TransactionTrait,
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
}

impl DbPools {
    pub fn engine(&self) -> DbEngine {
        self.engine
    }

    pub fn read(&self) -> ReadDb<'_> {
        ReadDb(&self.reader)
    }

    pub fn writer_conn(&self) -> &DatabaseConnection {
        &self.writer
    }

    /// Connect to SQLite or PostgreSQL, apply migrations, and seed built-in defaults.
    pub async fn connect_and_migrate(database_url: &str) -> Result<Self> {
        let is_sqlite = database_url.starts_with("sqlite:");

        if is_sqlite {
            let is_memory = database_url.contains(":memory:");
            if !is_memory {
                ensure_sqlite_parent_dir(database_url)?;
            }

            let writer_opts = SqliteConnectOptions::from_str(database_url)
                .context("Invalid SQLite database URL")?
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(15))
                .pragma("cache_size", "-32000")
                .pragma("temp_store", "MEMORY")
                .pragma("mmap_size", "134217728");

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
                let reader_opts = SqliteConnectOptions::from_str(database_url)
                    .context("Invalid SQLite reader URL")?
                    .read_only(true)
                    .foreign_keys(true)
                    .busy_timeout(Duration::from_secs(15))
                    .pragma("cache_size", "-32000")
                    .pragma("temp_store", "MEMORY")
                    .pragma("mmap_size", "134217728");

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
            };
            seed::seed_defaults(&pools)
                .await
                .context("Failed to seed default v2 records")?;

            tracing::info!(engine = ?pools.engine, "database connected, migrated, and seeded");
            Ok(pools)
        } else {
            let mut opts = ConnectOptions::new(database_url.to_string());
            opts.connect_timeout(Duration::from_secs(10))
                .acquire_timeout(Duration::from_secs(10))
                .sqlx_logging(false)
                .max_connections(20)
                .min_connections(1);

            let conn = Database::connect(opts)
                .await
                .context("Failed to connect to PostgreSQL database")?;

            Migrator::up(&conn, None)
                .await
                .context("Failed to run PostgreSQL migrations")?;

            let pools = Self {
                reader: conn.clone(),
                writer: conn,
                engine: DbEngine::Postgres,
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
    /// with `BEGIN IMMEDIATE` semantics (`AccessMode::ReadWrite`), preventing deferred
    /// read-to-write lock upgrade `SQLITE_BUSY` errors.
    pub async fn begin_write(&self) -> Result<DatabaseTransaction, DbErr> {
        match self.engine {
            DbEngine::Sqlite => {
                self.writer
                    .begin_with_config(None, Some(AccessMode::ReadWrite))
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
}

fn ensure_sqlite_parent_dir(url: &str) -> Result<()> {
    let without_scheme = url.strip_prefix("sqlite://").or_else(|| url.strip_prefix("sqlite:"));
    let Some(raw_path) = without_scheme else {
        return Ok(());
    };
    let path_only = raw_path.split('?').next().unwrap_or(raw_path);
    if path_only.is_empty() || path_only == ":memory:" {
        return Ok(());
    }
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
