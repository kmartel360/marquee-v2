use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use marquee_domain::QualityProfileId;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use marquee_db::DbPools;
use marquee_integrations::http::HttpClientFactory;
use marquee_integrations::resilience::HttpResilience;

use crate::acquisition::cdh::{
    CdhJobHandler, MissingUpgradeSweepJobHandler, ProcessDelayedGrabsJobHandler, RssSyncJobHandler,
};
use crate::acquisition::{
    AcquisitionService, JOB_COMPLETED_DOWNLOAD_HANDLING, JOB_MISSING_UPGRADE_SWEEP,
    JOB_PROCESS_DELAYED_GRABS, JOB_RSS_SYNC,
};
use crate::auth::AuthService;
use crate::catalog::CatalogService;
use crate::config_store::ConfigStore;
use crate::crypto::SecretKey;
use crate::events::EventBus;
use crate::importer::{ImportService, JOB_RECYCLE_BIN_CLEANUP, RecycleBinCleanupJobHandler};
use crate::jobs::{JobContext, JobEngine, JobHandler};
use crate::libraries::LibraryService;
use crate::outbox::OutboxDispatcher;
use crate::quality::{JOB_RECOMPUTE_PROFILE_CUTOFFS, QualityService};
use crate::scanner::{
    JOB_LIBRARY_RESCAN, JOB_LIBRARY_SCAN, LibraryScanJobHandler, ScannerService,
};
use crate::tags::TagService;
use crate::targets::TargetService;

struct RecomputeProfileCutoffsHandler;

#[async_trait]
impl JobHandler for RecomputeProfileCutoffsHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let profile_id = ctx
            .payload
            .get("quality_profile_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok()))
            .ok_or_else(|| anyhow::anyhow!("Missing quality_profile_id in job payload"))?;
        let recomputed = ctx
            .runtime
            .targets
            .recompute_cutoffs_for_profile(QualityProfileId::new(profile_id))
            .await?;
        Ok(Some(json!({
            "quality_profile_id": profile_id,
            "targets_recomputed": recomputed,
        })))
    }
}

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
    pub quality: QualityService,
    pub catalog: CatalogService,
    pub targets: TargetService,
    pub scanner: ScannerService,
    pub importer: ImportService,
    pub acquisition: AcquisitionService,
    pub http_factory: HttpClientFactory,
    pub http_resilience: HttpResilience,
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
        Self::with_http_factory(db, secret_key, HttpClientFactory::new_default())
    }

    pub fn with_http_factory(
        db: DbPools,
        secret_key: Arc<SecretKey>,
        http_factory: HttpClientFactory,
    ) -> Self {
        let tasks = TaskTracker::new();
        let events = EventBus::new();
        let config_store = ConfigStore::new(db.clone(), secret_key.clone());
        let auth = AuthService::new(db.clone()).with_task_tracker(tasks.clone());
        let jobs = JobEngine::new(db.clone(), events.clone());
        let quality = QualityService::new(db.clone()).with_jobs(jobs.clone());
        let tags = TagService::new(db.clone()).with_quality(quality.clone());
        let libraries = LibraryService::new(db.clone());
        let catalog = CatalogService::new(db.clone(), events.clone());
        let targets = TargetService::new(db.clone(), quality.clone(), events.clone());
        let outbox = OutboxDispatcher::new(db.clone());
        let ffprobe_semaphore = Arc::new(Semaphore::new(2));
        let http_resilience = HttpResilience::new();
        let scanner = ScannerService::new(
            db.clone(),
            config_store.clone(),
            quality.clone(),
            targets.clone(),
            events.clone(),
            ffprobe_semaphore.clone(),
        );
        let importer = ImportService::new(
            db.clone(),
            config_store.clone(),
            quality.clone(),
            events.clone(),
            ffprobe_semaphore.clone(),
        );
        let acquisition = AcquisitionService::new(
            db.clone(),
            secret_key.clone(),
            config_store.clone(),
            quality.clone(),
            importer.clone(),
            events.clone(),
            http_factory.clone(),
            http_resilience.clone(),
        );

        jobs.register_handler_sync(
            JOB_RECOMPUTE_PROFILE_CUTOFFS,
            Arc::new(RecomputeProfileCutoffsHandler),
        );
        jobs.register_handler_sync(JOB_LIBRARY_SCAN, Arc::new(LibraryScanJobHandler));
        jobs.register_handler_sync(JOB_LIBRARY_RESCAN, Arc::new(LibraryScanJobHandler));
        jobs.register_handler_sync(JOB_RECYCLE_BIN_CLEANUP, Arc::new(RecycleBinCleanupJobHandler));
        jobs.register_handler_sync(JOB_RSS_SYNC, Arc::new(RssSyncJobHandler));
        jobs.register_handler_sync(
            JOB_MISSING_UPGRADE_SWEEP,
            Arc::new(MissingUpgradeSweepJobHandler),
        );
        jobs.register_handler_sync(JOB_COMPLETED_DOWNLOAD_HANDLING, Arc::new(CdhJobHandler));
        jobs.register_handler_sync(
            JOB_PROCESS_DELAYED_GRABS,
            Arc::new(ProcessDelayedGrabsJobHandler),
        );

        Self {
            db,
            secret_key,
            config_store,
            auth,
            tags,
            libraries,
            quality,
            catalog,
            targets,
            scanner,
            importer,
            acquisition,
            http_factory,
            http_resilience,
            jobs,
            outbox,
            events,
            shutdown: CancellationToken::new(),
            tasks,
            ffprobe_semaphore,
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
