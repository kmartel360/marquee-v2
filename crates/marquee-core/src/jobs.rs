use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration as StdDuration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, Set,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, RwLock, Semaphore};
use tokio_util::sync::CancellationToken;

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
}

impl JobContext {
    pub async fn report_progress(
        &self,
        current: i32,
        total: i32,
        message: Option<String>,
    ) -> Result<(), CoreError> {
        let msg_clone = message.clone();
        self.runtime
            .db
            .write_tx(|tx| {
                let msg = msg_clone.clone();
                let job_id = self.job_id.as_i64();
                Box::pin(async move {
                    if let Some(row) = jobs::Entity::find_by_id(job_id).one(tx).await? {
                        let mut active: jobs::ActiveModel = row.into();
                        active.progress_current = Set(current);
                        active.progress_total = Set(total);
                        active.progress_message = Set(msg);
                        active.update(tx).await?;
                    }
                    Ok::<(), CoreError>(())
                })
            })
            .await?;

        self.runtime.events.publish(DomainEvent::JobProgress {
            job_id: self.job_id,
            kind: self.kind.clone(),
            current,
            total,
            message,
        });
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
    handlers: Arc<RwLock<HashMap<String, Arc<dyn JobHandler>>>>,
}

impl JobEngine {
    pub fn new(db: DbPools, events: EventBus) -> Self {
        Self {
            db,
            events,
            notify: Arc::new(Notify::new()),
            active_cancellations: Arc::new(RwLock::new(HashMap::new())),
            handlers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn register_handler(&self, kind: impl Into<String>, handler: Arc<dyn JobHandler>) {
        self.handlers.write().await.insert(kind.into(), handler);
    }

    pub async fn enqueue(&self, req: EnqueueJobRequest) -> Result<EnqueueJobResult, CoreError> {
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

        enum InsertOutcome {
            Inserted(jobs::Model),
            Deduplicated(jobs::Model),
        }

        let outcome = self
            .db
            .write_tx(|tx| {
                let kind = req.kind.clone();
                let dedup = dedup_key.clone();
                let payload_json = payload_json.clone();
                let created_by = req.created_by_user_id.map(|u| u.to_string());
                Box::pin(async move {
                    let insert_res = jobs::ActiveModel {
                        kind: Set(kind),
                        queue_class: Set(req.queue_class.as_str().to_string()),
                        dedup_key: Set(dedup.clone()),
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
                    .await;

                    match insert_res {
                        Ok(row) => Ok(InsertOutcome::Inserted(row)),
                        Err(e) if is_unique_violation(&e) && dedup.is_some() => {
                            let key = dedup.unwrap();
                            let existing = jobs::Entity::find()
                                .filter(jobs::Column::DedupKey.eq(key))
                                .filter(jobs::Column::State.is_in(["queued", "running"]))
                                .one(tx)
                                .await?
                                .ok_or_else(|| {
                                    CoreError::Internal(anyhow::anyhow!(
                                        "dedup conflict occurred but no active job found"
                                    ))
                                })?;
                            Ok(InsertOutcome::Deduplicated(existing))
                        }
                        Err(e) => Err(CoreError::from(e)),
                    }
                })
            })
            .await?;

        match outcome {
            InsertOutcome::Inserted(row) => {
                self.notify.notify_one();
                Ok(EnqueueJobResult {
                    job_id: JobId::new(row.id),
                    kind: row.kind,
                    state: row.state.parse()?,
                    deduplicated: false,
                })
            }
            InsertOutcome::Deduplicated(row) => Ok(EnqueueJobResult {
                job_id: JobId::new(row.id),
                kind: row.kind,
                state: row.state.parse()?,
                deduplicated: true,
            }),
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

    /// On startup, recover any jobs left in `running` state with expired or missing leases.
    pub async fn recover_stale_leases(&self) -> Result<u64, CoreError> {
        let now = Utc::now().fixed_offset();
        let recovered = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let running = jobs::Entity::find()
                        .filter(jobs::Column::State.eq(JobState::Running.as_str()))
                        .all(tx)
                        .await?;

                    let mut count = 0u64;
                    for row in running {
                        let expired = row.leased_until.is_none_or(|l| l <= now);
                        if !expired {
                            continue;
                        }
                        let can_retry = row.attempts < row.max_attempts;
                        let mut active: jobs::ActiveModel = row.into();
                        active.leased_until = Set(None);
                        if can_retry {
                            active.state = Set(JobState::Queued.as_str().to_string());
                            active.run_after = Set(now);
                            active.error_message =
                                Set(Some("Recovered after stale lease".to_string()));
                        } else {
                            active.state = Set(JobState::Failed.as_str().to_string());
                            active.finished_at = Set(Some(now));
                            active.error_message =
                                Set(Some("Interrupted by server restart".to_string()));
                        }
                        active.update(tx).await?;
                        count += 1;
                    }
                    Ok::<u64, CoreError>(count)
                })
            })
            .await?;

        if recovered > 0 {
            tracing::warn!(recovered, "recovered stale running jobs on startup");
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
                                    let _permit = permit;
                                    eng.execute_claimed_job(rt, job).await;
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
            loop {
                tokio::select! {
                    _ = sched_rt.shutdown.cancelled() => break,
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
                    let candidate = jobs::Entity::find()
                        .filter(jobs::Column::State.eq(JobState::Queued.as_str()))
                        .filter(jobs::Column::QueueClass.eq(queue_class.as_str()))
                        .filter(jobs::Column::RunAfter.lte(now_fixed))
                        .order_by_desc(jobs::Column::Priority)
                        .order_by_asc(jobs::Column::Id)
                        .one(tx)
                        .await?;

                    let Some(job) = candidate else {
                        return Ok(None);
                    };

                    let attempts = job.attempts + 1;
                    let mut active: jobs::ActiveModel = job.into();
                    active.state = Set(JobState::Running.as_str().to_string());
                    active.attempts = Set(attempts);
                    active.started_at = Set(Some(now_fixed));
                    active.leased_until = Set(Some(lease_until));
                    let claimed = active.update(tx).await?;
                    Ok(Some(claimed))
                })
            })
            .await
    }

    async fn execute_claimed_job(&self, runtime: Arc<AppRuntime>, job: jobs::Model) {
        let job_id = JobId::new(job.id);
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
                        let _ = heartbeat_db.write_tx(|tx| {
                            let id = job_id.as_i64();
                            Box::pin(async move {
                                if let Some(row) = jobs::Entity::find_by_id(id).one(tx).await?
                                    && row.state == JobState::Running.as_str()
                                {
                                    let mut active: jobs::ActiveModel = row.into();
                                    active.leased_until = Set(Some(new_lease));
                                    active.update(tx).await?;
                                }
                                Ok::<(), sea_orm::DbErr>(())
                            })
                        }).await;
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
        };

        let exec_handle = tokio::spawn(async move {
            if let Some(handler) = custom_handler {
                handler.handle(ctx).await
            } else {
                run_builtin_job(ctx).await
            }
        });

        let outcome = match exec_handle.await {
            Ok(res) => res,
            Err(join_err) => Err(anyhow::anyhow!("Job task panicked: {join_err}")),
        };

        heartbeat_handle.abort();
        self.active_cancellations.write().await.remove(&job_id);

        let duration_ms = started.elapsed().as_millis() as i64;
        let finished_at = Utc::now().fixed_offset();
        let cancelled = cancel.is_cancelled();

        let (final_state, result_json, error_message, sched_status, sched_message) = match outcome {
            Ok(val) if !cancelled => {
                let msg = val
                    .as_ref()
                    .and_then(|v| v.get("message").and_then(Value::as_str))
                    .map(str::to_string);
                let rjson = val
                    .as_ref()
                    .and_then(|v| serde_json::to_string(v).ok());
                (
                    JobState::Succeeded,
                    rjson,
                    None,
                    "ok".to_string(),
                    msg,
                )
            }
            Ok(_) => (
                JobState::Cancelled,
                None,
                Some("Cancelled".to_string()),
                "error".to_string(),
                Some("Cancelled".to_string()),
            ),
            Err(err) => {
                let err_str = err.to_string();
                let state = if cancelled {
                    JobState::Cancelled
                } else {
                    JobState::Failed
                };
                (
                    state,
                    None,
                    Some(err_str.clone()),
                    "error".to_string(),
                    Some(err_str),
                )
            }
        };

        let _ = self
            .db
            .write_tx(|tx| {
                let schedule_key = schedule_key.clone();
                let result_json = result_json.clone();
                let error_message = error_message.clone();
                let sched_status = sched_status.clone();
                let sched_message = sched_message.clone();
                Box::pin(async move {
                    if let Some(row) = jobs::Entity::find_by_id(job_id.as_i64()).one(tx).await? {
                        let mut active: jobs::ActiveModel = row.into();
                        active.leased_until = Set(None);
                        active.finished_at = Set(Some(finished_at));
                        active.state = Set(final_state.as_str().to_string());
                        active.result_json = Set(result_json);
                        active.error_message = Set(error_message);
                        active.update(tx).await?;
                    }

                    if let Some(sk) = schedule_key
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

                    Ok::<(), CoreError>(())
                })
            })
            .await;

        match final_state {
            JobState::Succeeded => {
                self.events.publish(DomainEvent::JobCompleted { job_id, kind });
            }
            JobState::Cancelled | JobState::Failed => {
                let err_msg = error_message.unwrap_or_else(|| "Job failed".to_string());
                if final_state == JobState::Failed {
                    tracing::error!(job_id = %job_id, kind = %kind, error = %err_msg, "job failed");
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
        "library_scan" | "library_scan_all" => {
            ctx.report_progress(1, 1, Some("Scan completed (Phase 1B baseline)".to_string()))
                .await?;
            Ok(Some(json!({
                "message": "Library scan completed (Phase 1B baseline)",
            })))
        }
        other => Ok(Some(json!({
            "message": format!("Task '{other}' executed (Phase 1B baseline)"),
        }))),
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
        | "completed_download_handling" => QueueClass::ExternalApi,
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
