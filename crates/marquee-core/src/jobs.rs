use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use moka::future::Cache;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    sea_query::{Expr, LockBehavior, LockType},
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, RwLock, Semaphore};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use marquee_db::{
    DbPools, PageRequest, Paginated,
    entities::{job_schedules, jobs},
};
use marquee_domain::{JobId, JobState, LibraryId, QueueClass, UserId};

use crate::error::{CoreError, is_unique_violation};
use crate::events::{DomainEvent, EventBus};
use crate::runtime::AppRuntime;

const LEASE_DURATION_SECS: i64 = 60;
const LEASE_RENEW_INTERVAL_SECS: u64 = 20;
const PROGRESS_MIN_INTERVAL: StdDuration = StdDuration::from_millis(250);

#[derive(Debug, Clone)]
pub struct EnqueueJobRequest {
    pub kind: String,
    pub queue_class: QueueClass,
    pub dedup_key: Option<String>,
    pub priority: i32,
    pub payload: Value,
    pub max_attempts: i32,
    pub created_by_user_id: Option<UserId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnqueueJobResult {
    pub job_id: JobId,
    pub kind: String,
    pub state: JobState,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobView {
    pub id: JobId,
    pub kind: String,
    pub queue_class: QueueClass,
    pub dedup_key: Option<String>,
    pub priority: i32,
    pub payload: Value,
    pub state: JobState,
    pub progress_current: i32,
    pub progress_total: i32,
    pub progress_message: Option<String>,
    pub result: Option<Value>,
    pub error_message: Option<String>,
    pub attempts: i32,
    pub max_attempts: i32,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobScheduleView {
    pub task_key: String,
    pub enabled: bool,
    pub interval_secs: i32,
    pub last_run_at: Option<DateTime<Utc>>,
    pub next_run_at: DateTime<Utc>,
    pub last_status: Option<String>,
    pub last_message: Option<String>,
    pub last_duration_ms: Option<i64>,
}

pub struct JobContext {
    pub job_id: JobId,
    pub kind: String,
    pub payload: Value,
    pub cancel: CancellationToken,
    pub runtime: Arc<AppRuntime>,
    attempt: i32,
    last_progress_emit: Arc<Mutex<Option<Instant>>>,
}

impl JobContext {
    pub async fn report_progress(
        &self,
        current: i32,
        total: i32,
        message: Option<String>,
    ) -> Result<(), CoreError> {
        let is_final = total > 0 && current >= total;
        let should_emit = if is_final {
            true
        } else {
            let mut guard = self
                .last_progress_emit
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            match *guard {
                Some(prev) if now.duration_since(prev) < PROGRESS_MIN_INTERVAL => false,
                _ => {
                    *guard = Some(now);
                    true
                }
            }
        };
        if !should_emit {
            return Ok(());
        }

        let msg_clone = message.clone();
        let attempt = self.attempt;
        let rows_affected = self
            .runtime
            .db
            .write_tx(|tx| {
                let msg = msg_clone.clone();
                let job_id = self.job_id.as_i64();
                Box::pin(async move {
                    let res = jobs::Entity::update_many()
                        .col_expr(jobs::Column::ProgressCurrent, Expr::value(current))
                        .col_expr(jobs::Column::ProgressTotal, Expr::value(total))
                        .col_expr(jobs::Column::ProgressMessage, Expr::value(msg))
                        .filter(jobs::Column::Id.eq(job_id))
                        .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                        .filter(jobs::Column::Attempts.eq(attempt))
                        .exec(tx)
                        .await?;
                    Ok::<u64, CoreError>(res.rows_affected)
                })
            })
            .await?;

        if rows_affected > 0 {
            self.runtime.events.publish(DomainEvent::JobProgress {
                job_id: self.job_id,
                kind: self.kind.clone(),
                current,
                total,
                message,
            });
        }
        Ok(())
    }
}

#[async_trait]
pub trait JobHandler: Send + Sync {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error>;
}

#[derive(Clone)]
pub struct JobEngine {
    db: DbPools,
    events: EventBus,
    notify: Arc<Notify>,
    active_cancellations: Arc<RwLock<HashMap<JobId, CancellationToken>>>,
    pending_cancellations: Cache<JobId, ()>,
    handlers: Arc<RwLock<HashMap<String, Arc<dyn JobHandler>>>>,
}

impl JobEngine {
    pub fn new(db: DbPools, events: EventBus) -> Self {
        Self {
            db,
            events,
            notify: Arc::new(Notify::new()),
            active_cancellations: Arc::new(RwLock::new(HashMap::new())),
            pending_cancellations: Cache::builder()
                .max_capacity(1024)
                .time_to_live(StdDuration::from_secs(60))
                .build(),
            handlers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn register_handler(&self, kind: impl Into<String>, handler: Arc<dyn JobHandler>) {
        self.handlers.write().await.insert(kind.into(), handler);
    }

    pub fn register_handler_sync(&self, kind: impl Into<String>, handler: Arc<dyn JobHandler>) {
        self.handlers
            .try_write()
            .expect("JobEngine handlers lock uncontended during initialization")
            .insert(kind.into(), handler);
    }

    pub async fn enqueue(&self, req: EnqueueJobRequest) -> Result<EnqueueJobResult, CoreError> {
        let kind = req.kind.trim().to_string();
        if kind.is_empty() || kind.len() > 64 {
            return Err(CoreError::validation(
                "Job kind must be between 1 and 64 characters",
                Some("kind"),
            ));
        }

        let now = Utc::now().fixed_offset();
        let payload_json = serde_json::to_string(&req.payload)
            .map_err(|e| CoreError::Internal(e.into()))?;
        let max_attempts = req.max_attempts.max(1);
        let dedup_key = req
            .dedup_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref dk) = dedup_key
            && dk.len() > 128
        {
            return Err(CoreError::validation(
                "Job dedup_key must not exceed 128 characters",
                Some("dedup_key"),
            ));
        }

        enum InsertOutcome {
            Inserted(jobs::Model),
            Deduplicated(jobs::Model),
        }

        let outcome = {
            let mut attempt = 0u8;
            loop {
                attempt += 1;
                let insert_res = self
                    .db
                    .write_tx(|tx| {
                        let kind = kind.clone();
                        let dedup = dedup_key.clone();
                        let payload_json = payload_json.clone();
                        let created_by = req.created_by_user_id.map(|u| u.to_string());
                        Box::pin(async move {
                            jobs::ActiveModel {
                                kind: Set(kind),
                                queue_class: Set(req.queue_class.as_str().to_string()),
                                dedup_key: Set(dedup),
                                priority: Set(req.priority),
                                payload_json: Set(payload_json),
                                state: Set(JobState::Queued.as_str().to_string()),
                                progress_current: Set(0),
                                progress_total: Set(0),
                                progress_message: Set(None),
                                result_json: Set(None),
                                error_message: Set(None),
                                attempts: Set(0),
                                max_attempts: Set(max_attempts),
                                run_after: Set(now),
                                leased_until: Set(None),
                                created_by_user_id: Set(created_by),
                                created_at: Set(now),
                                started_at: Set(None),
                                finished_at: Set(None),
                                ..Default::default()
                            }
                            .insert(tx)
                            .await
                        })
                    })
                    .await;

                match insert_res {
                    Ok(row) => break InsertOutcome::Inserted(row),
                    Err(e) if is_unique_violation(&e) && dedup_key.is_some() => {
                        // Query outside the rolled-back write_tx so PostgreSQL does not return 25P02.
                        let key = dedup_key.as_deref().unwrap();
                        if let Some(existing) = jobs::Entity::find()
                            .filter(jobs::Column::DedupKey.eq(key))
                            .filter(jobs::Column::State.is_in(["queued", "running"]))
                            .one(self.db.read().conn())
                            .await?
                        {
                            break InsertOutcome::Deduplicated(existing);
                        }
                        if attempt < 2 {
                            continue;
                        }
                        return Err(CoreError::Internal(anyhow::anyhow!(
                            "dedup conflict occurred repeatedly without active job"
                        )));
                    }
                    Err(e) => return Err(CoreError::from(e)),
                }
            }
        };

        match outcome {
            InsertOutcome::Inserted(row) => {
                tracing::info!(
                    job_id = row.id,
                    kind = %row.kind,
                    queue = %row.queue_class,
                    "enqueued background job"
                );
                self.notify.notify_one();
                Ok(EnqueueJobResult {
                    job_id: JobId::new(row.id),
                    kind: row.kind,
                    state: row.state.parse()?,
                    deduplicated: false,
                })
            }
            InsertOutcome::Deduplicated(row) => {
                tracing::debug!(
                    job_id = row.id,
                    kind = %row.kind,
                    "deduplicated background job enqueue"
                );
                Ok(EnqueueJobResult {
                    job_id: JobId::new(row.id),
                    kind: row.kind,
                    state: row.state.parse()?,
                    deduplicated: true,
                })
            }
        }
    }

    pub async fn list(
        &self,
        page: PageRequest,
        state: Option<JobState>,
        kind: Option<&str>,
    ) -> Result<Paginated<JobView>, CoreError> {
        let norm = page.normalized();
        let mut q = jobs::Entity::find();
        if let Some(st) = state {
            q = q.filter(jobs::Column::State.eq(st.as_str()));
        }
        if let Some(k) = kind.map(str::trim).filter(|s| !s.is_empty()) {
            q = q.filter(jobs::Column::Kind.eq(k));
        }

        let total = q.clone().count(self.db.read().conn()).await?;
        let rows = q
            .order_by_desc(jobs::Column::CreatedAt)
            .order_by_desc(jobs::Column::Id)
            .offset(norm.offset)
            .limit(norm.page_size)
            .all(self.db.read().conn())
            .await?;

        let items = rows
            .into_iter()
            .map(row_to_view)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Paginated::new(items, norm, total))
    }

    pub async fn get(&self, id: JobId) -> Result<JobView, CoreError> {
        let Some(row) = jobs::Entity::find_by_id(id.as_i64())
            .one(self.db.read().conn())
            .await?
        else {
            return Err(CoreError::NotFound(format!("Job {} not found", id.as_i64())));
        };
        row_to_view(row)
    }

    pub async fn cancel(&self, id: JobId) -> Result<JobView, CoreError> {
        let now = Utc::now().fixed_offset();
        let updated = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let Some(row) = jobs::Entity::find_by_id(id.as_i64()).one(tx).await? else {
                        return Err(CoreError::NotFound(format!("Job {} not found", id.as_i64())));
                    };
                    if row.state == JobState::Queued.as_str() {
                        let mut active: jobs::ActiveModel = row.into();
                        active.state = Set(JobState::Cancelled.as_str().to_string());
                        active.finished_at = Set(Some(now));
                        active.leased_until = Set(None);
                        Ok(active.update(tx).await?)
                    } else {
                        Ok(row)
                    }
                })
            })
            .await?;

        if let Some(token) = self.active_cancellations.read().await.get(&id) {
            token.cancel();
        } else if updated.state == JobState::Running.as_str() {
            // Close the window between `claim_next` committing `running` and `execute_claimed_job`
            // inserting its `CancellationToken`.
            self.pending_cancellations.insert(id, ()).await;
            if let Some(token) = self.active_cancellations.read().await.get(&id) {
                token.cancel();
                self.pending_cancellations.invalidate(&id).await;
            } else {
                // Re-verify DB state so a concurrent completion does not strand `id`.
                let still_running = jobs::Entity::find_by_id(id.as_i64())
                    .one(self.db.read().conn())
                    .await?
                    .is_some_and(|r| r.state == JobState::Running.as_str());
                if !still_running {
                    self.pending_cancellations.invalidate(&id).await;
                }
            }
        }

        row_to_view(updated)
    }

    pub async fn list_schedules(&self) -> Result<Vec<JobScheduleView>, CoreError> {
        let rows = job_schedules::Entity::find()
            .order_by_asc(job_schedules::Column::TaskKey)
            .all(self.db.read().conn())
            .await?;

        Ok(rows
            .into_iter()
            .map(|r| JobScheduleView {
                task_key: r.task_key,
                enabled: r.enabled,
                interval_secs: r.interval_secs,
                last_run_at: r.last_run_at.map(|dt| dt.with_timezone(&Utc)),
                next_run_at: r.next_run_at.with_timezone(&Utc),
                last_status: r.last_status,
                last_message: r.last_message,
                last_duration_ms: r.last_duration_ms,
            })
            .collect())
    }

    pub async fn trigger_schedule_now(
        &self,
        task_key: &str,
        created_by: Option<UserId>,
    ) -> Result<EnqueueJobResult, CoreError> {
        let clean = task_key.trim();
        let Some(sched) = job_schedules::Entity::find_by_id(clean)
            .one(self.db.read().conn())
            .await?
        else {
            return Err(CoreError::NotFound(format!(
                "Schedule '{clean}' not found"
            )));
        };

        self.enqueue(EnqueueJobRequest {
            kind: sched.task_key.clone(),
            queue_class: schedule_queue_class(&sched.task_key),
            dedup_key: Some(format!("schedule:{}", sched.task_key)),
            priority: 10,
            payload: json!({ "schedule_task_key": sched.task_key }),
            max_attempts: 1,
            created_by_user_id: created_by,
        })
        .await
    }

    /// Recover any jobs left in `running` state with expired or missing leases.
    pub async fn recover_stale_leases(&self) -> Result<u64, CoreError> {
        let now = Utc::now().fixed_offset();
        let recovered_ids = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let mut q = jobs::Entity::find()
                        .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                        .filter(
                            Condition::any()
                                .add(jobs::Column::LeasedUntil.is_null())
                                .add(jobs::Column::LeasedUntil.lte(now)),
                        );
                    if tx.get_database_backend() == DatabaseBackend::Postgres {
                        q = q.lock_with_behavior(LockType::Update, LockBehavior::SkipLocked);
                    }
                    let expired = q.all(tx).await?;

                    let mut ids = Vec::new();
                    for row in expired {
                        let can_retry = row.attempts < row.max_attempts;
                        let row_id = row.id;
                        let row_attempts = row.attempts;
                        let mut upd = jobs::Entity::update_many().col_expr(
                            jobs::Column::LeasedUntil,
                            Expr::value(Option::<chrono::DateTime<chrono::FixedOffset>>::None),
                        );
                        if can_retry {
                            upd = upd
                                .col_expr(jobs::Column::State, Expr::value(JobState::Queued.as_str()))
                                .col_expr(jobs::Column::RunAfter, Expr::value(now))
                                .col_expr(
                                    jobs::Column::ErrorMessage,
                                    Expr::value(Some("Recovered after stale lease".to_string())),
                                );
                        } else {
                            upd = upd
                                .col_expr(jobs::Column::State, Expr::value(JobState::Failed.as_str()))
                                .col_expr(jobs::Column::FinishedAt, Expr::value(Some(now)))
                                .col_expr(
                                    jobs::Column::ErrorMessage,
                                    Expr::value(Some(
                                        "Interrupted by stale lease / server restart".to_string(),
                                    )),
                                );
                        }
                        let res = upd
                            .filter(jobs::Column::Id.eq(row_id))
                            .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                            .filter(jobs::Column::Attempts.eq(row_attempts))
                            .filter(
                                Condition::any()
                                    .add(jobs::Column::LeasedUntil.is_null())
                                    .add(jobs::Column::LeasedUntil.lte(now)),
                            )
                            .exec(tx)
                            .await?;
                        if res.rows_affected > 0 {
                            ids.push(JobId::new(row_id));
                        }
                    }
                    Ok::<Vec<JobId>, CoreError>(ids)
                })
            })
            .await?;

        let recovered = recovered_ids.len() as u64;
        if !recovered_ids.is_empty() {
            for jid in &recovered_ids {
                self.pending_cancellations.invalidate(jid).await;
            }
            tracing::warn!(recovered, "recovered stale running jobs");
            self.notify.notify_one();
        }
        Ok(recovered)
    }

    /// Process all currently due queued jobs across worker pools (useful in tests and tick loops).
    pub async fn dispatch_due_once(&self, runtime: &Arc<AppRuntime>) -> Result<usize, CoreError> {
        let mut dispatched = 0usize;
        for qc in [QueueClass::Fast, QueueClass::DiskIo, QueueClass::ExternalApi] {
            while let Some(job) = self.claim_next(qc).await? {
                dispatched += 1;
                let rt = runtime.clone();
                let engine = self.clone();
                runtime.tasks.spawn(async move {
                    engine.execute_claimed_job(rt, job).await;
                });
            }
        }
        Ok(dispatched)
    }

    pub fn spawn_workers(runtime: Arc<AppRuntime>) {
        let disk_sem = Arc::new(Semaphore::new(2));
        let ext_sem = Arc::new(Semaphore::new(4));
        let fast_sem = Arc::new(Semaphore::new(8));

        let worker_rt = runtime.clone();
        runtime.tasks.spawn(async move {
            let engine = worker_rt.jobs.clone();
            let mut fallback_tick = tokio::time::interval(StdDuration::from_secs(2));
            fallback_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                for (qc, sem) in [
                    (QueueClass::Fast, &fast_sem),
                    (QueueClass::DiskIo, &disk_sem),
                    (QueueClass::ExternalApi, &ext_sem),
                ] {
                    while let Ok(permit) = sem.clone().try_acquire_owned() {
                        if worker_rt.shutdown.is_cancelled() {
                            drop(permit);
                            break;
                        }
                        match engine.claim_next(qc).await {
                            Ok(Some(job)) => {
                                let rt = worker_rt.clone();
                                let eng = engine.clone();
                                worker_rt.tasks.spawn(async move {
                                    eng.execute_claimed_job(rt, job).await;
                                    drop(permit);
                                    eng.notify.notify_one();
                                });
                            }
                            Ok(None) => {
                                drop(permit);
                                break;
                            }
                            Err(err) => {
                                drop(permit);
                                tracing::warn!(error = ?err, queue = qc.as_str(), "job claim failed");
                                break;
                            }
                        }
                    }
                }

                tokio::select! {
                    _ = worker_rt.shutdown.cancelled() => break,
                    _ = engine.notify.notified() => {}
                    _ = fallback_tick.tick() => {}
                }
            }
        });

        let sched_rt = runtime.clone();
        runtime.tasks.spawn(async move {
            let mut ticker = tokio::time::interval(StdDuration::from_secs(15));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut lease_reaper = tokio::time::interval(StdDuration::from_secs(30));
            lease_reaper.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = sched_rt.shutdown.cancelled() => break,
                    _ = lease_reaper.tick() => {
                        if let Err(err) = sched_rt.jobs.recover_stale_leases().await {
                            tracing::warn!(error = ?err, "periodic stale job lease reaper failed");
                        }
                    }
                    _ = ticker.tick() => {
                        if let Err(err) = enqueue_due_schedules(&sched_rt).await {
                            tracing::warn!(error = ?err, "schedule ticker failed");
                        }
                    }
                }
            }
        });
    }

    async fn claim_next(&self, queue_class: QueueClass) -> Result<Option<jobs::Model>, CoreError> {
        let now = Utc::now();
        let now_fixed = now.fixed_offset();
        let lease_until = (now + Duration::seconds(LEASE_DURATION_SECS)).fixed_offset();

        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let mut q = jobs::Entity::find()
                        .filter(jobs::Column::State.eq(JobState::Queued.as_str()))
                        .filter(jobs::Column::QueueClass.eq(queue_class.as_str()))
                        .filter(jobs::Column::RunAfter.lte(now_fixed))
                        .order_by_desc(jobs::Column::Priority)
                        .order_by_asc(jobs::Column::Id)
                        .limit(1);
                    if tx.get_database_backend() == DatabaseBackend::Postgres {
                        q = q.lock_with_behavior(LockType::Update, LockBehavior::SkipLocked);
                    }
                    let Some(mut job) = q.one(tx).await? else {
                        return Ok(None);
                    };

                    let next_attempts = job.attempts + 1;
                    let res = jobs::Entity::update_many()
                        .col_expr(
                            jobs::Column::State,
                            Expr::value(JobState::Running.as_str()),
                        )
                        .col_expr(jobs::Column::Attempts, Expr::value(next_attempts))
                        .col_expr(jobs::Column::StartedAt, Expr::value(Some(now_fixed)))
                        .col_expr(jobs::Column::LeasedUntil, Expr::value(Some(lease_until)))
                        .filter(jobs::Column::Id.eq(job.id))
                        .filter(jobs::Column::State.eq(JobState::Queued.as_str()))
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Ok(None);
                    }

                    job.state = JobState::Running.as_str().to_string();
                    job.attempts = next_attempts;
                    job.started_at = Some(now_fixed);
                    job.leased_until = Some(lease_until);
                    Ok(Some(job))
                })
            })
            .await
    }

    async fn execute_claimed_job(&self, runtime: Arc<AppRuntime>, job: jobs::Model) {
        let job_id = JobId::new(job.id);
        let job_attempt = job.attempts;
        let max_attempts = job.max_attempts;
        let kind = job.kind.clone();
        let started = Instant::now();
        let payload: Value = serde_json::from_str(&job.payload_json).unwrap_or(Value::Null);
        let schedule_key = payload
            .get("schedule_task_key")
            .and_then(Value::as_str)
            .map(str::to_string);

        let library_id = payload
            .get("library_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .map(LibraryId::new);

        let cancel = runtime.shutdown.child_token();
        self.active_cancellations
            .write()
            .await
            .insert(job_id, cancel.clone());
        if self.pending_cancellations.remove(&job_id).await.is_some() {
            cancel.cancel();
        }

        tracing::info!(
            job_id = %job_id,
            kind = %kind,
            attempt = job_attempt,
            "starting background job"
        );
        self.events.publish(DomainEvent::JobStarted {
            job_id,
            kind: kind.clone(),
            library_id,
        });

        let heartbeat_db = self.db.clone();
        let heartbeat_cancel = cancel.clone();
        let heartbeat_handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(StdDuration::from_secs(LEASE_RENEW_INTERVAL_SECS));
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = heartbeat_cancel.cancelled() => break,
                    _ = ticker.tick() => {
                        let new_lease = (Utc::now() + Duration::seconds(LEASE_DURATION_SECS)).fixed_offset();
                        match heartbeat_db.write_tx(|tx| {
                            let id = job_id.as_i64();
                            Box::pin(async move {
                                let res = jobs::Entity::update_many()
                                    .col_expr(jobs::Column::LeasedUntil, Expr::value(Some(new_lease)))
                                    .filter(jobs::Column::Id.eq(id))
                                    .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                                    .filter(jobs::Column::Attempts.eq(job_attempt))
                                    .exec(tx)
                                    .await?;
                                Ok::<u64, sea_orm::DbErr>(res.rows_affected)
                            })
                        }).await {
                            Ok(0) => {
                                tracing::warn!(
                                    job_id = %job_id,
                                    attempt = job_attempt,
                                    "job lease lost during heartbeat; cancelling execution"
                                );
                                heartbeat_cancel.cancel();
                                break;
                            }
                            Ok(_) => {}
                            Err(err) => {
                                tracing::warn!(
                                    job_id = %job_id,
                                    attempt = job_attempt,
                                    error = ?err,
                                    "job heartbeat renewal failed"
                                );
                            }
                        }
                    }
                }
            }
        });

        let custom_handler = self.handlers.read().await.get(&kind).cloned();
        let ctx = JobContext {
            job_id,
            kind: kind.clone(),
            payload,
            cancel: cancel.clone(),
            runtime: runtime.clone(),
            attempt: job_attempt,
            last_progress_emit: Arc::new(Mutex::new(None)),
        };

        let job_span = tracing::info_span!(
            "job_run",
            job_id = %job_id,
            kind = %kind,
            attempt = job_attempt,
        );
        let exec_handle = tokio::spawn(
            async move {
                if let Some(handler) = custom_handler {
                    handler.handle(ctx).await
                } else {
                    run_builtin_job(ctx).await
                }
            }
            .instrument(job_span),
        );

        let outcome = match exec_handle.await {
            Ok(res) => res,
            Err(join_err) => Err(anyhow::anyhow!("Job task panicked: {join_err}")),
        };

        heartbeat_handle.abort();
        self.active_cancellations.write().await.remove(&job_id);
        self.pending_cancellations.invalidate(&job_id).await;

        let duration_ms = started.elapsed().as_millis() as i64;
        let finished_at = Utc::now().fixed_offset();
        let cancelled = cancel.is_cancelled();

        let (final_state, retry_run_after, result_json, error_message, sched_status, sched_message) =
            match outcome {
                Ok(val) => {
                    let msg = val
                        .as_ref()
                        .and_then(|v| v.get("message").and_then(Value::as_str))
                        .map(str::to_string);
                    let rjson = val.as_ref().and_then(|v| serde_json::to_string(v).ok());
                    (
                        JobState::Succeeded,
                        None,
                        rjson,
                        None,
                        "ok".to_string(),
                        msg,
                    )
                }
                Err(err) => {
                    let err_str = err.to_string();
                    if cancelled {
                        (
                            JobState::Cancelled,
                            None,
                            None,
                            Some(err_str.clone()),
                            "error".to_string(),
                            Some(err_str),
                        )
                    } else if job_attempt < max_attempts {
                        let exp = (job_attempt - 1).clamp(0, 6) as u32;
                        let backoff_secs = (10i64.saturating_mul(1i64 << exp)).min(600);
                        let next_run = (Utc::now() + Duration::seconds(backoff_secs)).fixed_offset();
                        (
                            JobState::Queued,
                            Some(next_run),
                            None,
                            Some(err_str.clone()),
                            "error".to_string(),
                            Some(err_str),
                        )
                    } else {
                        (
                            JobState::Failed,
                            None,
                            None,
                            Some(err_str.clone()),
                            "error".to_string(),
                            Some(err_str),
                        )
                    }
                }
            };

        let mut commit_applied = false;
        for attempt_idx in 0..2 {
            let db_res = self
                .db
                .write_tx(|tx| {
                    let schedule_key = schedule_key.clone();
                    let result_json = result_json.clone();
                    let error_message = error_message.clone();
                    let sched_status = sched_status.clone();
                    let sched_message = sched_message.clone();
                    Box::pin(async move {
                        let mut q = jobs::Entity::update_many()
                            .col_expr(
                                jobs::Column::LeasedUntil,
                                Expr::value(Option::<chrono::DateTime<chrono::FixedOffset>>::None),
                            )
                            .col_expr(jobs::Column::State, Expr::value(final_state.as_str()))
                            .col_expr(jobs::Column::ResultJson, Expr::value(result_json))
                            .col_expr(jobs::Column::ErrorMessage, Expr::value(error_message));

                        if let Some(next_run) = retry_run_after {
                            q = q
                                .col_expr(jobs::Column::RunAfter, Expr::value(next_run))
                                .col_expr(
                                    jobs::Column::FinishedAt,
                                    Expr::value(
                                        Option::<chrono::DateTime<chrono::FixedOffset>>::None,
                                    ),
                                );
                        } else {
                            q = q.col_expr(jobs::Column::FinishedAt, Expr::value(Some(finished_at)));
                        }

                        let res = q
                            .filter(jobs::Column::Id.eq(job_id.as_i64()))
                            .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                            .filter(jobs::Column::Attempts.eq(job_attempt))
                            .exec(tx)
                            .await?;

                        if res.rows_affected > 0
                            && final_state != JobState::Queued
                            && let Some(sk) = schedule_key
                            && let Some(sched) = job_schedules::Entity::find_by_id(&sk).one(tx).await?
                        {
                            let next_run =
                                (Utc::now() + Duration::seconds(i64::from(sched.interval_secs.max(15))))
                                    .fixed_offset();
                            let mut active: job_schedules::ActiveModel = sched.into();
                            active.last_run_at = Set(Some(finished_at));
                            active.next_run_at = Set(next_run);
                            active.last_duration_ms = Set(Some(duration_ms));
                            active.last_status = Set(Some(sched_status));
                            active.last_message = Set(sched_message);
                            active.update(tx).await?;
                        }

                        Ok::<bool, CoreError>(res.rows_affected > 0)
                    })
                })
                .await;

            match db_res {
                Ok(applied) => {
                    commit_applied = applied;
                    break;
                }
                Err(err) => {
                    tracing::error!(
                        job_id = %job_id,
                        kind = %kind,
                        attempt_idx,
                        error = ?err,
                        "failed committing job completion state"
                    );
                    if attempt_idx == 0 {
                        tokio::time::sleep(StdDuration::from_millis(250)).await;
                    }
                }
            }
        }

        if !commit_applied {
            return;
        }

        match final_state {
            JobState::Succeeded => {
                tracing::info!(
                    job_id = %job_id,
                    kind = %kind,
                    duration_ms,
                    message = sched_message.as_deref().unwrap_or(""),
                    "background job succeeded"
                );
                self.events.publish(DomainEvent::JobCompleted { job_id, kind });
            }
            JobState::Queued => {
                tracing::warn!(
                    job_id = %job_id,
                    kind = %kind,
                    attempt = job_attempt,
                    max_attempts,
                    error = %error_message.unwrap_or_default(),
                    "job failed; scheduled retry"
                );
                self.notify.notify_one();
            }
            JobState::Cancelled | JobState::Failed => {
                let err_msg = error_message.unwrap_or_else(|| "Job failed".to_string());
                if final_state == JobState::Failed {
                    tracing::error!(
                        job_id = %job_id,
                        kind = %kind,
                        duration_ms,
                        error = %err_msg,
                        "background job failed"
                    );
                } else {
                    tracing::info!(
                        job_id = %job_id,
                        kind = %kind,
                        duration_ms,
                        "background job cancelled"
                    );
                }
                self.events.publish(DomainEvent::JobFailed {
                    job_id,
                    kind,
                    error: err_msg,
                });
            }
            _ => {}
        }
    }
}

async fn run_builtin_job(ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
    match ctx.kind.as_str() {
        "session_cleanup" => {
            let removed = ctx.runtime.auth.cleanup_expired_sessions().await?;
            Ok(Some(json!({
                "removed": removed,
                "message": format!("Removed {removed} expired session(s)"),
            })))
        }
        "audit_log_pruning" => {
            let removed = ctx.runtime.auth.prune_audit_logs(90).await?;
            Ok(Some(json!({
                "removed": removed,
                "message": format!("Pruned {removed} audit log entry(ies) older than 90 days"),
            })))
        }
        other => anyhow::bail!("Unknown job kind '{other}' (no handler registered)"),
    }
}

async fn enqueue_due_schedules(runtime: &Arc<AppRuntime>) -> Result<(), CoreError> {
    let now = Utc::now().fixed_offset();
    let due = job_schedules::Entity::find()
        .filter(job_schedules::Column::Enabled.eq(true))
        .filter(job_schedules::Column::NextRunAt.lte(now))
        .all(runtime.db.read().conn())
        .await?;

    for sched in due {
        let _ = runtime
            .jobs
            .enqueue(EnqueueJobRequest {
                kind: sched.task_key.clone(),
                queue_class: schedule_queue_class(&sched.task_key),
                dedup_key: Some(format!("schedule:{}", sched.task_key)),
                priority: 0,
                payload: json!({ "schedule_task_key": sched.task_key }),
                max_attempts: 1,
                created_by_user_id: None,
            })
            .await;
    }
    Ok(())
}

fn schedule_queue_class(task_key: &str) -> QueueClass {
    match task_key {
        "library_rescan" | "config_backup" | "recycle_bin_cleanup" => QueueClass::DiskIo,
        "rss_sync"
        | "missing_upgrade_sweep"
        | "profile_sync"
        | "prowlarr_sync"
        | "anime_mapping_sync"
        | "metadata_refresh"
        | "collection_sync"
        | "completed_download_handling"
        | "process_delayed_grabs" => QueueClass::ExternalApi,
        _ => QueueClass::Fast,
    }
}

fn row_to_view(row: jobs::Model) -> Result<JobView, CoreError> {
    Ok(JobView {
        id: JobId::new(row.id),
        kind: row.kind,
        queue_class: row.queue_class.parse()?,
        dedup_key: row.dedup_key,
        priority: row.priority,
        payload: serde_json::from_str(&row.payload_json).unwrap_or(Value::Null),
        state: row.state.parse()?,
        progress_current: row.progress_current,
        progress_total: row.progress_total,
        progress_message: row.progress_message,
        result: row
            .result_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok()),
        error_message: row.error_message,
        attempts: row.attempts,
        max_attempts: row.max_attempts,
        created_at: row.created_at.with_timezone(&Utc),
        started_at: row.started_at.map(|dt| dt.with_timezone(&Utc)),
        finished_at: row.finished_at.map(|dt| dt.with_timezone(&Utc)),
    })
}
