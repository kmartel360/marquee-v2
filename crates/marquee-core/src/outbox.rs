use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use futures::FutureExt;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseTransaction,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    sea_query::{Expr, LockBehavior, LockType},
};
use serde_json::Value;

use marquee_db::{DbPools, entities::outbox_events};
use marquee_domain::{OutboxEventId, OutboxState};

use crate::error::CoreError;
use crate::runtime::AppRuntime;

const MAX_OUTBOX_ATTEMPTS: i32 = 5;
const OUTBOX_LEASE_SECS: i64 = 120;
const OUTBOX_BATCH_SIZE: u64 = 50;

#[derive(Debug, Clone)]
pub struct OutboxEventInput {
    pub topic: String,
    pub dedup_key: Option<String>,
    pub payload: Value,
}

#[derive(Debug, Default, Clone)]
pub struct OutboxBatchSummary {
    pub claimed: usize,
    pub coalesced: usize,
    pub sent: usize,
    pub retried: usize,
    pub dead_lettered: usize,
}

#[async_trait]
pub trait OutboxHandler: Send + Sync {
    async fn dispatch(&self, topic: &str, payload: &Value) -> Result<(), anyhow::Error>;
}

/// Default no-op handler logging outbox deliveries until IntegrationService consumers attach.
pub struct LoggingOutboxHandler;

#[async_trait]
impl OutboxHandler for LoggingOutboxHandler {
    async fn dispatch(&self, topic: &str, payload: &Value) -> Result<(), anyhow::Error> {
        tracing::debug!(topic = %topic, payload = %payload, "outbox event dispatched");
        Ok(())
    }
}

#[derive(Clone)]
pub struct OutboxDispatcher {
    db: DbPools,
}

impl OutboxDispatcher {
    pub fn new(db: DbPools) -> Self {
        Self { db }
    }

    pub async fn enqueue_in_tx(
        tx: &DatabaseTransaction,
        event: OutboxEventInput,
    ) -> Result<OutboxEventId, sea_orm::DbErr> {
        let now = Utc::now().fixed_offset();
        let payload_json = serde_json::to_string(&event.payload).unwrap_or_else(|_| "{}".to_string());
        let dedup_key = event
            .dedup_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let row = outbox_events::ActiveModel {
            topic: Set(event.topic),
            dedup_key: Set(dedup_key),
            payload_json: Set(payload_json),
            state: Set(OutboxState::Pending.as_str().to_string()),
            attempts: Set(0),
            next_attempt_at: Set(now),
            leased_until: Set(None),
            last_error: Set(None),
            created_at: Set(now),
            ..Default::default()
        }
        .insert(tx)
        .await?;
        Ok(OutboxEventId::new(row.id))
    }

    /// Recover outbox rows left stuck in `processing` with expired/missing leases
    /// (for instance after a crash, panic, or mid-batch DB error).
    pub async fn recover_stale_processing(&self) -> Result<u64, CoreError> {
        let now = Utc::now();
        let now_fixed = now.fixed_offset();
        let recovered = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let expired = outbox_events::Entity::find()
                        .filter(outbox_events::Column::State.eq(OutboxState::Processing.as_str()))
                        .filter(
                            Condition::any()
                                .add(outbox_events::Column::LeasedUntil.is_null())
                                .add(outbox_events::Column::LeasedUntil.lte(now_fixed)),
                        )
                        .all(tx)
                        .await?;

                    let mut count = 0u64;
                    for row in expired {
                        let next_attempts = row.attempts + 1;
                        let is_dead = next_attempts >= MAX_OUTBOX_ATTEMPTS;
                        let mut active: outbox_events::ActiveModel = row.into();
                        active.attempts = Set(next_attempts);
                        active.leased_until = Set(None);
                        active.last_error =
                            Set(Some("Recovered after stale processing lease".to_string()));
                        if is_dead {
                            active.state = Set(OutboxState::Dead.as_str().to_string());
                        } else {
                            active.state = Set(OutboxState::Pending.as_str().to_string());
                            active.next_attempt_at = Set(now_fixed);
                        }
                        active.update(tx).await?;
                        count += 1;
                    }
                    Ok::<u64, CoreError>(count)
                })
            })
            .await?;

        if recovered > 0 {
            tracing::warn!(recovered, "recovered stale outbox events from processing state");
        }
        Ok(recovered)
    }

    pub async fn process_batch(
        &self,
        handler: &dyn OutboxHandler,
    ) -> Result<OutboxBatchSummary, CoreError> {
        let now = Utc::now();
        let now_fixed = now.fixed_offset();
        let lease_until = (now + Duration::seconds(OUTBOX_LEASE_SECS)).fixed_offset();

        let (to_dispatch, coalesced_count) = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let mut q = outbox_events::Entity::find()
                        .filter(outbox_events::Column::State.eq(OutboxState::Pending.as_str()))
                        .filter(outbox_events::Column::NextAttemptAt.lte(now_fixed))
                        .order_by_asc(outbox_events::Column::Id)
                        .limit(OUTBOX_BATCH_SIZE);
                    if tx.get_database_backend() == DatabaseBackend::Postgres {
                        q = q.lock_with_behavior(LockType::Update, LockBehavior::SkipLocked);
                    }
                    let due = q.all(tx).await?;

                    if due.is_empty() {
                        return Ok::<(Vec<outbox_events::Model>, usize), CoreError>((
                            Vec::new(),
                            0,
                        ));
                    }

                    // Coalesce duplicate `(topic, dedup_key)` entries in the same batch so only the latest runs.
                    let mut latest_by_key: HashMap<(String, String), i64> = HashMap::new();
                    for row in &due {
                        if let Some(dk) = row.dedup_key.as_deref().filter(|s| !s.is_empty()) {
                            latest_by_key.insert((row.topic.clone(), dk.to_string()), row.id);
                        }
                    }

                    let mut dispatch_rows = Vec::new();
                    let mut coalesced = 0usize;

                    for row in due {
                        let is_superseded = row
                            .dedup_key
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .and_then(|dk| latest_by_key.get(&(row.topic.clone(), dk.to_string())))
                            .is_some_and(|latest_id| *latest_id != row.id);

                        if is_superseded {
                            let res = outbox_events::Entity::update_many()
                                .col_expr(
                                    outbox_events::Column::State,
                                    Expr::value(OutboxState::Sent.as_str()),
                                )
                                .col_expr(
                                    outbox_events::Column::LeasedUntil,
                                    Expr::value(Option::<chrono::DateTime<chrono::FixedOffset>>::None),
                                )
                                .filter(outbox_events::Column::Id.eq(row.id))
                                .filter(outbox_events::Column::State.eq(OutboxState::Pending.as_str()))
                                .exec(tx)
                                .await?;
                            if res.rows_affected > 0 {
                                coalesced += 1;
                            }
                        } else {
                            let res = outbox_events::Entity::update_many()
                                .col_expr(
                                    outbox_events::Column::State,
                                    Expr::value(OutboxState::Processing.as_str()),
                                )
                                .col_expr(
                                    outbox_events::Column::LeasedUntil,
                                    Expr::value(Some(lease_until)),
                                )
                                .filter(outbox_events::Column::Id.eq(row.id))
                                .filter(outbox_events::Column::State.eq(OutboxState::Pending.as_str()))
                                .exec(tx)
                                .await?;
                            if res.rows_affected > 0 {
                                let mut claimed = row;
                                claimed.state = OutboxState::Processing.as_str().to_string();
                                claimed.leased_until = Some(lease_until);
                                dispatch_rows.push(claimed);
                            }
                        }
                    }

                    Ok((dispatch_rows, coalesced))
                })
            })
            .await?;

        let mut summary = OutboxBatchSummary {
            claimed: to_dispatch.len(),
            coalesced: coalesced_count,
            ..Default::default()
        };

        for row in to_dispatch {
            let payload: Value = serde_json::from_str(&row.payload_json).unwrap_or(Value::Null);
            let res = match AssertUnwindSafe(handler.dispatch(&row.topic, &payload))
                .catch_unwind()
                .await
            {
                Ok(r) => r,
                Err(_) => Err(anyhow::anyhow!("outbox handler panicked")),
            };
            let row_id = row.id;
            let next_attempts = row.attempts + 1;

            match res {
                Ok(()) => {
                    let update_res = self
                        .db
                        .write_tx(|tx| {
                            Box::pin(async move {
                                outbox_events::Entity::update_many()
                                    .col_expr(
                                        outbox_events::Column::State,
                                        Expr::value(OutboxState::Sent.as_str()),
                                    )
                                    .col_expr(
                                        outbox_events::Column::Attempts,
                                        Expr::value(next_attempts),
                                    )
                                    .col_expr(
                                        outbox_events::Column::LeasedUntil,
                                        Expr::value(
                                            Option::<chrono::DateTime<chrono::FixedOffset>>::None,
                                        ),
                                    )
                                    .col_expr(
                                        outbox_events::Column::LastError,
                                        Expr::value(Option::<String>::None),
                                    )
                                    .filter(outbox_events::Column::Id.eq(row_id))
                                    .filter(
                                        outbox_events::Column::State
                                            .eq(OutboxState::Processing.as_str()),
                                    )
                                    .exec(tx)
                                    .await?;
                                Ok::<(), CoreError>(())
                            })
                        })
                        .await;
                    if let Err(db_err) = update_res {
                        tracing::error!(outbox_id = row_id, error = ?db_err, "failed to mark outbox event sent");
                    } else {
                        summary.sent += 1;
                    }
                }
                Err(err) => {
                    let is_dead = next_attempts >= MAX_OUTBOX_ATTEMPTS;
                    let err_str = err.to_string();
                    let backoff_secs = 5i64 * (1i64 << (next_attempts - 1).min(6));
                    let next_attempt_at = (Utc::now() + Duration::seconds(backoff_secs)).fixed_offset();

                    let update_res = self
                        .db
                        .write_tx(|tx| {
                            let err_msg = err_str.clone();
                            Box::pin(async move {
                                let new_state = if is_dead {
                                    OutboxState::Dead.as_str()
                                } else {
                                    OutboxState::Pending.as_str()
                                };
                                let mut q = outbox_events::Entity::update_many()
                                    .col_expr(outbox_events::Column::State, Expr::value(new_state))
                                    .col_expr(
                                        outbox_events::Column::Attempts,
                                        Expr::value(next_attempts),
                                    )
                                    .col_expr(
                                        outbox_events::Column::LeasedUntil,
                                        Expr::value(
                                            Option::<chrono::DateTime<chrono::FixedOffset>>::None,
                                        ),
                                    )
                                    .col_expr(
                                        outbox_events::Column::LastError,
                                        Expr::value(Some(err_msg)),
                                    );
                                if !is_dead {
                                    q = q.col_expr(
                                        outbox_events::Column::NextAttemptAt,
                                        Expr::value(next_attempt_at),
                                    );
                                }
                                q.filter(outbox_events::Column::Id.eq(row_id))
                                    .filter(
                                        outbox_events::Column::State
                                            .eq(OutboxState::Processing.as_str()),
                                    )
                                    .exec(tx)
                                    .await?;
                                Ok::<(), CoreError>(())
                            })
                        })
                        .await;
                    if let Err(db_err) = update_res {
                        tracing::error!(outbox_id = row_id, error = ?db_err, "failed to update failed outbox event");
                    } else if is_dead {
                        summary.dead_lettered += 1;
                    } else {
                        summary.retried += 1;
                    }
                }
            }
        }

        Ok(summary)
    }

    pub fn spawn_loop(runtime: Arc<AppRuntime>, handler: Arc<dyn OutboxHandler>) {
        let rt = runtime.clone();
        runtime.tasks.spawn(async move {
            if let Err(err) = rt.outbox.recover_stale_processing().await {
                tracing::warn!(error = ?err, "initial outbox stale-lease recovery failed");
            }
            let mut ticker = tokio::time::interval(StdDuration::from_secs(2));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut reaper_tick = tokio::time::interval(StdDuration::from_secs(60));
            reaper_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = rt.shutdown.cancelled() => break,
                    _ = reaper_tick.tick() => {
                        if let Err(err) = rt.outbox.recover_stale_processing().await {
                            tracing::warn!(error = ?err, "periodic outbox stale-lease recovery failed");
                        }
                    }
                    _ = ticker.tick() => {
                        loop {
                            if rt.shutdown.is_cancelled() {
                                break;
                            }
                            match rt.outbox.process_batch(handler.as_ref()).await {
                                Ok(summary) if summary.claimed >= OUTBOX_BATCH_SIZE as usize => {
                                    tokio::task::yield_now().await;
                                }
                                Ok(_) => break,
                                Err(err) => {
                                    tracing::warn!(error = ?err, "outbox dispatch batch failed");
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        });
    }
}
