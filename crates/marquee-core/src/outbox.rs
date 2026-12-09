use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Set,
};
use serde_json::Value;

use marquee_db::{DbPools, entities::outbox_events};
use marquee_domain::{OutboxEventId, OutboxState};

use crate::error::CoreError;
use crate::runtime::AppRuntime;

const MAX_OUTBOX_ATTEMPTS: i32 = 5;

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
        let row = outbox_events::ActiveModel {
            topic: Set(event.topic),
            dedup_key: Set(event.dedup_key),
            payload_json: Set(payload_json),
            state: Set(OutboxState::Pending.as_str().to_string()),
            attempts: Set(0),
            next_attempt_at: Set(now),
            last_error: Set(None),
            created_at: Set(now),
            ..Default::default()
        }
        .insert(tx)
        .await?;
        Ok(OutboxEventId::new(row.id))
    }

    pub async fn process_batch(
        &self,
        handler: &dyn OutboxHandler,
    ) -> Result<OutboxBatchSummary, CoreError> {
        let now = Utc::now();
        let now_fixed = now.fixed_offset();

        let (to_dispatch, coalesced_count) = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let due = outbox_events::Entity::find()
                        .filter(outbox_events::Column::State.eq(OutboxState::Pending.as_str()))
                        .filter(outbox_events::Column::NextAttemptAt.lte(now_fixed))
                        .order_by_asc(outbox_events::Column::Id)
                        .limit(50)
                        .all(tx)
                        .await?;

                    if due.is_empty() {
                        return Ok::<(Vec<outbox_events::Model>, usize), CoreError>((
                            Vec::new(),
                            0,
                        ));
                    }

                    // Coalesce duplicate `dedup_key` entries in the same batch so only the latest runs.
                    let mut latest_by_key: HashMap<String, i64> = HashMap::new();
                    for row in &due {
                        if let Some(ref dk) = row.dedup_key {
                            latest_by_key.insert(dk.clone(), row.id);
                        }
                    }

                    let mut dispatch_rows = Vec::new();
                    let mut coalesced = 0usize;

                    for row in due {
                        let is_superseded = row
                            .dedup_key
                            .as_deref()
                            .and_then(|dk| latest_by_key.get(dk))
                            .is_some_and(|latest_id| *latest_id != row.id);

                        if is_superseded {
                            let mut active: outbox_events::ActiveModel = row.into();
                            active.state = Set(OutboxState::Sent.as_str().to_string());
                            active.update(tx).await?;
                            coalesced += 1;
                        } else {
                            let mut active: outbox_events::ActiveModel = row.into();
                            active.state = Set(OutboxState::Processing.as_str().to_string());
                            let claimed = active.update(tx).await?;
                            dispatch_rows.push(claimed);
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
            let res = handler.dispatch(&row.topic, &payload).await;
            let row_id = row.id;
            let next_attempts = row.attempts + 1;

            match res {
                Ok(()) => {
                    summary.sent += 1;
                    self.db
                        .write_tx(|tx| {
                            Box::pin(async move {
                                if let Some(current) =
                                    outbox_events::Entity::find_by_id(row_id).one(tx).await?
                                {
                                    let mut active: outbox_events::ActiveModel = current.into();
                                    active.state = Set(OutboxState::Sent.as_str().to_string());
                                    active.attempts = Set(next_attempts);
                                    active.last_error = Set(None);
                                    active.update(tx).await?;
                                }
                                Ok::<(), CoreError>(())
                            })
                        })
                        .await?;
                }
                Err(err) => {
                    let is_dead = next_attempts >= MAX_OUTBOX_ATTEMPTS;
                    if is_dead {
                        summary.dead_lettered += 1;
                    } else {
                        summary.retried += 1;
                    }
                    let err_str = err.to_string();
                    let backoff_secs = 5i64 * (1i64 << (next_attempts - 1).min(6));
                    let next_attempt_at = (Utc::now() + Duration::seconds(backoff_secs)).fixed_offset();

                    self.db
                        .write_tx(|tx| {
                            let err_msg = err_str.clone();
                            Box::pin(async move {
                                if let Some(current) =
                                    outbox_events::Entity::find_by_id(row_id).one(tx).await?
                                {
                                    let mut active: outbox_events::ActiveModel = current.into();
                                    active.attempts = Set(next_attempts);
                                    active.last_error = Set(Some(err_msg));
                                    if is_dead {
                                        active.state = Set(OutboxState::Dead.as_str().to_string());
                                    } else {
                                        active.state =
                                            Set(OutboxState::Pending.as_str().to_string());
                                        active.next_attempt_at = Set(next_attempt_at);
                                    }
                                    active.update(tx).await?;
                                }
                                Ok::<(), CoreError>(())
                            })
                        })
                        .await?;
                }
            }
        }

        Ok(summary)
    }

    pub fn spawn_loop(runtime: Arc<AppRuntime>, handler: Arc<dyn OutboxHandler>) {
        let rt = runtime.clone();
        runtime.tasks.spawn(async move {
            let mut ticker = tokio::time::interval(StdDuration::from_secs(2));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = rt.shutdown.cancelled() => break,
                    _ = ticker.tick() => {
                        if let Err(err) = rt.outbox.process_batch(handler.as_ref()).await {
                            tracing::warn!(error = ?err, "outbox dispatch batch failed");
                        }
                    }
                }
            }
        });
    }
}
