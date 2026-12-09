use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use marquee_db::DbPools;

use crate::events::EventBus;

/// Instance-owned runtime container holding all pools, semaphores, event buses,
/// and cooperative shutdown primitives (zero process-global `OnceLock` statics).
#[derive(Clone)]
pub struct AppRuntime {
    pub db: DbPools,
    pub events: EventBus,
    pub shutdown: CancellationToken,
    pub tasks: TaskTracker,
    pub ffprobe_semaphore: Arc<Semaphore>,
    pub started_at: DateTime<Utc>,
}

impl AppRuntime {
    pub fn new(db: DbPools) -> Self {
        Self {
            db,
            events: EventBus::new(),
            shutdown: CancellationToken::new(),
            tasks: TaskTracker::new(),
            ffprobe_semaphore: Arc::new(Semaphore::new(2)),
            started_at: Utc::now(),
        }
    }

    /// Initiate cooperative shutdown and wait up to `drain_timeout` for background
    /// tasks tracked by `TaskTracker` to finish cleanly.
    pub async fn shutdown_gracefully(&self, drain_timeout: Duration) -> bool {
        self.shutdown.cancel();
        self.tasks.close();
        tokio::time::timeout(drain_timeout, self.tasks.wait())
            .await
            .is_ok()
    }
}
