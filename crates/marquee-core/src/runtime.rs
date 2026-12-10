use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use marquee_db::DbPools;

use crate::auth::AuthService;
use crate::config_store::ConfigStore;
use crate::crypto::SecretKey;
use crate::events::EventBus;
use crate::jobs::JobEngine;
use crate::libraries::LibraryService;
use crate::outbox::OutboxDispatcher;
use crate::tags::TagService;

/// Instance-owned runtime container holding all pools, services, semaphores,
/// event buses, and cooperative shutdown primitives (zero process-global `OnceLock` statics).
#[derive(Clone)]
pub struct AppRuntime {
    pub db: DbPools,
    pub secret_key: Arc<SecretKey>,
    pub config_store: ConfigStore,
    pub auth: AuthService,
    pub tags: TagService,
    pub libraries: LibraryService,
    pub jobs: JobEngine,
    pub outbox: OutboxDispatcher,
    pub events: EventBus,
    pub shutdown: CancellationToken,
    pub tasks: TaskTracker,
    pub ffprobe_semaphore: Arc<Semaphore>,
    pub started_at: DateTime<Utc>,
}

impl AppRuntime {
    pub fn new(db: DbPools, secret_key: Arc<SecretKey>) -> Self {
        let tasks = TaskTracker::new();
        let events = EventBus::new();
        let config_store = ConfigStore::new(db.clone(), secret_key.clone());
        let auth = AuthService::new(db.clone()).with_task_tracker(tasks.clone());
        let tags = TagService::new(db.clone());
        let libraries = LibraryService::new(db.clone());
        let jobs = JobEngine::new(db.clone(), events.clone());
        let outbox = OutboxDispatcher::new(db.clone());

        Self {
            db,
            secret_key,
            config_store,
            auth,
            tags,
            libraries,
            jobs,
            outbox,
            events,
            shutdown: CancellationToken::new(),
            tasks,
            ffprobe_semaphore: Arc::new(Semaphore::new(2)),
            started_at: Utc::now(),
        }
    }

    /// Initiate cooperative shutdown and wait up to `drain_timeout` for background
    /// tasks tracked by `TaskTracker` to finish cleanly, then run SQLite maintenance/checkpoint.
    pub async fn shutdown_gracefully(&self, drain_timeout: Duration) -> bool {
        self.shutdown.cancel();
        self.tasks.close();
        let drained = tokio::time::timeout(drain_timeout, self.tasks.wait())
            .await
            .is_ok();
        self.db.checkpoint().await;
        drained
    }
}
