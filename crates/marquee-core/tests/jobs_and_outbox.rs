use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::{ActiveModelTrait, EntityTrait, Set};
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use tempfile::TempDir;

use marquee_core::{
    AppRuntime, EnqueueJobRequest, OutboxDispatcher, OutboxEventInput, OutboxHandler, SecretKey,
};
use marquee_db::{
    DbPools, PageRequest,
    entities::{jobs, outbox_events},
};
use marquee_domain::{JobState, OutboxState, QueueClass};

async fn test_runtime() -> (TempDir, Arc<AppRuntime>) {
    let dir = TempDir::new().expect("temp dir");
    let db_path = dir.path().join("core_test.sqlite");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let db = DbPools::connect_and_migrate(&url)
        .await
        .expect("connect and migrate");
    let key = Arc::new(SecretKey::ephemeral_for_tests());
    (dir, Arc::new(AppRuntime::new(db, key)))
}

struct CountingOutbox {
    calls: AtomicUsize,
    fail: bool,
}

#[async_trait]
impl OutboxHandler for CountingOutbox {
    async fn dispatch(&self, _topic: &str, _payload: &Value) -> Result<(), anyhow::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            anyhow::bail!("simulated delivery failure");
        }
        Ok(())
    }
}

#[tokio::test]
async fn job_engine_dedup_execution_events_and_lease_recovery() {
    let (_dir, rt) = test_runtime().await;
    let mut rx = rt.events.subscribe();

    // 1. Enqueue + dedup
    let first = rt
        .jobs
        .enqueue(EnqueueJobRequest {
            kind: "session_cleanup".to_string(),
            queue_class: QueueClass::Fast,
            dedup_key: Some("cleanup:sessions".to_string()),
            priority: 1,
            payload: json!({}),
            max_attempts: 1,
            created_by_user_id: None,
        })
        .await
        .unwrap();
    assert!(!first.deduplicated);

    let second = rt
        .jobs
        .enqueue(EnqueueJobRequest {
            kind: "session_cleanup".to_string(),
            queue_class: QueueClass::Fast,
            dedup_key: Some("cleanup:sessions".to_string()),
            priority: 1,
            payload: json!({}),
            max_attempts: 1,
            created_by_user_id: None,
        })
        .await
        .unwrap();
    assert!(second.deduplicated);
    assert_eq!(second.job_id, first.job_id);

    // 2. Dispatch and drain
    let count = rt.jobs.dispatch_due_once(&rt).await.unwrap();
    assert_eq!(count, 1);
    assert!(rt.shutdown_gracefully(Duration::from_secs(5)).await);

    let finished = rt.jobs.get(first.job_id).await.unwrap();
    assert_eq!(finished.state, JobState::Succeeded);

    let mut saw_completed = false;
    while let Ok(ev) = rx.try_recv() {
        if ev.event_name() == "job.completed" {
            saw_completed = true;
        }
    }
    assert!(saw_completed, "expected JobCompleted event on EventBus");

    // 3. Stale lease recovery
    let stale_time = (Utc::now() - chrono::Duration::minutes(5)).fixed_offset();
    let stale = rt
        .db
        .write_tx(|tx| {
            Box::pin(async move {
                jobs::ActiveModel {
                    kind: Set("session_cleanup".to_string()),
                    queue_class: Set("fast".to_string()),
                    dedup_key: Set(None),
                    priority: Set(0),
                    payload_json: Set("{}".to_string()),
                    state: Set(JobState::Running.as_str().to_string()),
                    progress_current: Set(0),
                    progress_total: Set(0),
                    progress_message: Set(None),
                    result_json: Set(None),
                    error_message: Set(None),
                    attempts: Set(1),
                    max_attempts: Set(2),
                    run_after: Set(stale_time),
                    leased_until: Set(Some(stale_time)),
                    created_by_user_id: Set(None),
                    created_at: Set(stale_time),
                    started_at: Set(Some(stale_time)),
                    finished_at: Set(None),
                    ..Default::default()
                }
                .insert(tx)
                .await
            })
        })
        .await
        .unwrap();

    let recovered = rt.jobs.recover_stale_leases().await.unwrap();
    assert_eq!(recovered, 1);
    let view = rt.jobs.get(marquee_domain::JobId::new(stale.id)).await.unwrap();
    assert_eq!(view.state, JobState::Queued);

    let page = rt
        .jobs
        .list(PageRequest { page: Some(1), page_size: Some(10) }, None, None)
        .await
        .unwrap();
    assert_eq!(page.total, 2);
}

#[tokio::test]
async fn outbox_coalesces_dedup_keys_and_dead_letters_after_five_failures() {
    let (_dir, rt) = test_runtime().await;

    // 1. Enqueue 3 events with same dedup_key inside one transaction
    rt.db
        .write_tx(|tx| {
            Box::pin(async move {
                for ep in [1, 2, 3] {
                    OutboxDispatcher::enqueue_in_tx(
                        tx,
                        OutboxEventInput {
                            topic: "media_server.refresh_path".to_string(),
                            dedup_key: Some("refresh:/tv/Frieren".to_string()),
                            payload: json!({ "episode": ep }),
                        },
                    )
                    .await?;
                }
                Ok::<(), sea_orm::DbErr>(())
            })
        })
        .await
        .unwrap();

    let ok_handler = CountingOutbox {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let summary = rt.outbox.process_batch(&ok_handler).await.unwrap();
    assert_eq!(summary.coalesced, 2);
    assert_eq!(summary.sent, 1);
    assert_eq!(ok_handler.calls.load(Ordering::SeqCst), 1);

    // 2. Enqueue failing event and drive to dead-letter after 5 failures
    let failing_id = rt
        .db
        .write_tx(|tx| {
            Box::pin(async move {
                OutboxDispatcher::enqueue_in_tx(
                    tx,
                    OutboxEventInput {
                        topic: "notification.dispatch".to_string(),
                        dedup_key: None,
                        payload: json!({ "msg": "hi" }),
                    },
                )
                .await
            })
        })
        .await
        .unwrap();

    let fail_handler = CountingOutbox {
        calls: AtomicUsize::new(0),
        fail: true,
    };

    for attempt in 1..=5 {
        // Reset next_attempt_at so we don't sleep for exponential backoff in tests.
        let past = (Utc::now() - chrono::Duration::seconds(10)).fixed_offset();
        rt.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let row = outbox_events::Entity::find_by_id(failing_id.as_i64())
                        .one(tx)
                        .await?
                        .unwrap();
                    let mut active: outbox_events::ActiveModel = row.into();
                    active.next_attempt_at = Set(past);
                    active.update(tx).await
                })
            })
            .await
            .unwrap();

        let s = rt.outbox.process_batch(&fail_handler).await.unwrap();
        if attempt < 5 {
            assert_eq!(s.retried, 1);
        } else {
            assert_eq!(s.dead_lettered, 1);
        }
    }

    let final_row = outbox_events::Entity::find_by_id(failing_id.as_i64())
        .one(rt.db.read().conn())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(final_row.state, OutboxState::Dead.as_str());
    assert_eq!(final_row.attempts, 5);
}

#[tokio::test]
async fn config_store_encrypts_and_caches_secrets() {
    let (_dir, rt) = test_runtime().await;
    let secret = secrecy::SecretString::from("super-secret-token");
    rt.config_store
        .set_secret("tmdb.api_key", &secret, 1)
        .await
        .unwrap();
    let loaded = rt.config_store.get_secret("tmdb.api_key").await.unwrap().unwrap();
    assert_eq!(loaded.expose_secret(), "super-secret-token");
}
