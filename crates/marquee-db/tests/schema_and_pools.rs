use std::collections::BTreeSet;

use chrono::Utc;
use marquee_db::entities::{jobs, roles, tags};
use marquee_db::pools::DbPools;
use sea_orm::{ActiveModelTrait, ConnectionTrait, EntityTrait, PaginatorTrait, Set, Statement};
use tempfile::TempDir;

const EXPECTED_TABLES: &[&str] = &[
    "users",
    "roles",
    "role_permissions",
    "user_roles",
    "user_permission_overrides",
    "user_identities",
    "sessions",
    "api_keys",
    "settings",
    "audit_logs",
    "quality_definitions",
    "quality_profiles",
    "quality_profile_items",
    "custom_formats",
    "quality_profile_format_scores",
    "profile_sync_sources",
    "delay_profiles",
    "libraries",
    "root_folders",
    "virtual_libraries",
    "collections",
    "media_items",
    "collection_parts",
    "movie_details",
    "series_details",
    "media_external_ids",
    "media_aliases",
    "genres",
    "media_item_genres",
    "seasons",
    "episodes",
    "anime_id_mappings",
    "version_targets",
    "version_target_episodes",
    "media_files",
    "media_file_episodes",
    "import_exclusions",
    "tags",
    "version_target_tags",
    "library_default_tags",
    "download_clients",
    "remote_path_mappings",
    "indexers",
    "release_profiles",
    "indexer_tags",
    "download_client_tags",
    "delay_profile_tags",
    "release_profile_tags",
    "tracked_downloads",
    "tracked_download_episodes",
    "active_download_claims",
    "pending_delayed_grabs",
    "pending_delayed_grab_episodes",
    "download_blocklist",
    "activity_history",
    "media_servers",
    "notification_channels",
    "job_schedules",
    "jobs",
    "outbox_events",
    "http_metadata_cache",
];

async fn open_sqlite_temp() -> (TempDir, DbPools) {
    let dir = TempDir::new().expect("create temp dir");
    let db_path = dir.path().join("marquee_v2_test.sqlite");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let pools = DbPools::connect_and_migrate(&url)
        .await
        .expect("connect and migrate temp sqlite");
    (dir, pools)
}

async fn assert_schema_and_constraints(pools: &DbPools) {
    assert_eq!(EXPECTED_TABLES.len(), 61);
    let backend = pools.read().conn().get_database_backend();

    // 1. Verify every expected table exists.
    let list_sql = match pools.engine() {
        marquee_db::DbEngine::Sqlite => {
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name != 'seaql_migrations'"
        }
        marquee_db::DbEngine::Postgres => {
            "SELECT tablename AS name FROM pg_tables WHERE schemaname = current_schema() AND tablename != 'seaql_migrations'"
        }
    };
    let rows = pools
        .read()
        .conn()
        .query_all_raw(Statement::from_string(backend, list_sql))
        .await
        .expect("query table list");
    let actual: BTreeSet<String> = rows
        .into_iter()
        .map(|r| r.try_get_by_index::<String>(0).expect("table name string"))
        .collect();
    for expected in EXPECTED_TABLES {
        assert!(
            actual.contains(*expected),
            "missing table '{expected}' in migrated schema"
        );
    }

    // 2. Seed idempotency.
    marquee_db::seed::seed_defaults(pools)
        .await
        .expect("re-running seed_defaults must be idempotent");
    assert_eq!(roles::Entity::find().count(pools.read().conn()).await.unwrap(), 4);

    // 3. CHECK constraint rejects invalid enum values.
    let now = Utc::now().to_rfc3339();
    let bad_media_sql = format!(
        "INSERT INTO media_items (media_type, title, sort_title, status, created_at, updated_at) \
         VALUES ('bogus', 'Test', 'test', 'unknown', '{now}', '{now}')"
    );
    let check_err = pools
        .writer_conn()
        .execute_raw(Statement::from_string(backend, bad_media_sql))
        .await;
    assert!(check_err.is_err(), "CHECK constraint must reject invalid media_type");

    // 4. Foreign key constraint rejects orphan root_folders.library_id.
    let bad_fk_sql = format!(
        "INSERT INTO root_folders (library_id, path, is_default, created_at) \
         VALUES (999999, '/nonexistent', false, '{now}')"
    );
    let fk_err = pools
        .writer_conn()
        .execute_raw(Statement::from_string(backend, bad_fk_sql))
        .await;
    assert!(fk_err.is_err(), "FK constraint must reject orphan library_id");

    // 4b. ReadDb pool must enforce read-only access on both file-backed SQLite and PostgreSQL.
    let ro_write_sql = format!(
        "INSERT INTO tags (name, created_at) VALUES ('readonly-guard-check', '{now}')"
    );
    let ro_err = pools
        .read()
        .conn()
        .execute_raw(Statement::from_string(backend, ro_write_sql))
        .await;
    assert!(
        ro_err.is_err(),
        "ReadDb pool must reject accidental writes on {:?}",
        pools.engine()
    );

    // 5. Partial unique index idx_jobs_active_dedup enforces single active job per dedup_key,
    //    and allows a new job once the first job finishes.
    let now_fixed = Utc::now().fixed_offset();
    let first_job = pools
        .write_tx(|tx| {
            Box::pin(async move {
                jobs::ActiveModel {
                    kind: Set("library_scan".to_string()),
                    queue_class: Set("disk_io".to_string()),
                    dedup_key: Set(Some("scan:lib:1".to_string())),
                    priority: Set(0),
                    payload_json: Set("{}".to_string()),
                    state: Set("queued".to_string()),
                    progress_current: Set(0),
                    progress_total: Set(0),
                    progress_message: Set(None),
                    result_json: Set(None),
                    error_message: Set(None),
                    attempts: Set(0),
                    max_attempts: Set(1),
                    run_after: Set(now_fixed),
                    leased_until: Set(None),
                    created_by_user_id: Set(None),
                    created_at: Set(now_fixed),
                    started_at: Set(None),
                    finished_at: Set(None),
                    ..Default::default()
                }
                .insert(tx)
                .await
            })
        })
        .await
        .expect("insert first dedup job");

    let dup_job = pools
        .write_tx(|tx| {
            Box::pin(async move {
                jobs::ActiveModel {
                    kind: Set("library_scan".to_string()),
                    queue_class: Set("disk_io".to_string()),
                    dedup_key: Set(Some("scan:lib:1".to_string())),
                    priority: Set(0),
                    payload_json: Set("{}".to_string()),
                    state: Set("running".to_string()),
                    progress_current: Set(0),
                    progress_total: Set(0),
                    progress_message: Set(None),
                    result_json: Set(None),
                    error_message: Set(None),
                    attempts: Set(0),
                    max_attempts: Set(1),
                    run_after: Set(now_fixed),
                    leased_until: Set(None),
                    created_by_user_id: Set(None),
                    created_at: Set(now_fixed),
                    started_at: Set(None),
                    finished_at: Set(None),
                    ..Default::default()
                }
                .insert(tx)
                .await
            })
        })
        .await;
    assert!(
        dup_job.is_err(),
        "idx_jobs_active_dedup must reject concurrent active job with same dedup_key"
    );

    // Finish first job -> inserting same dedup_key must now succeed.
    pools
        .write_tx(|tx| {
            let job = first_job.clone();
            Box::pin(async move {
                let mut active: jobs::ActiveModel = job.into();
                active.state = Set("succeeded".to_string());
                active.finished_at = Set(Some(now_fixed));
                active.update(tx).await
            })
        })
        .await
        .expect("mark first job succeeded");

    let second_job = pools
        .write_tx(|tx| {
            Box::pin(async move {
                jobs::ActiveModel {
                    kind: Set("library_scan".to_string()),
                    queue_class: Set("disk_io".to_string()),
                    dedup_key: Set(Some("scan:lib:1".to_string())),
                    priority: Set(0),
                    payload_json: Set("{}".to_string()),
                    state: Set("queued".to_string()),
                    progress_current: Set(0),
                    progress_total: Set(0),
                    progress_message: Set(None),
                    result_json: Set(None),
                    error_message: Set(None),
                    attempts: Set(0),
                    max_attempts: Set(1),
                    run_after: Set(now_fixed),
                    leased_until: Set(None),
                    created_by_user_id: Set(None),
                    created_at: Set(now_fixed),
                    started_at: Set(None),
                    finished_at: Set(None),
                    ..Default::default()
                }
                .insert(tx)
                .await
            })
        })
        .await;
    assert!(
        second_job.is_ok(),
        "idx_jobs_active_dedup must allow new job once prior job succeeded"
    );

    // 6. Concurrent R/W pool stress test: 20 writers + 20 readers in parallel.
    let mut handles = Vec::new();
    for i in 0..20 {
        let p = pools.clone();
        handles.push(tokio::spawn(async move {
            p.write_tx(|tx| {
                Box::pin(async move {
                    tags::ActiveModel {
                        name: Set(format!("stress-tag-{i}")),
                        created_at: Set(Utc::now().fixed_offset()),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                })
            })
            .await
            .expect("concurrent tag write must succeed without SQLITE_BUSY");
        }));

        let p_read = pools.clone();
        handles.push(tokio::spawn(async move {
            p_read.health_check().await.expect("concurrent read succeeds");
        }));
    }
    for h in handles {
        h.await.expect("task join");
    }
    assert_eq!(tags::Entity::find().count(pools.read().conn()).await.unwrap(), 20);
}

#[tokio::test]
async fn sqlite_rw_pool_schema_constraints_and_concurrency() {
    let (_dir, pools) = open_sqlite_temp().await;
    assert_eq!(pools.engine(), marquee_db::DbEngine::Sqlite);
    assert_schema_and_constraints(&pools).await;
}

#[tokio::test]
async fn postgres_parity_when_configured() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let pools = DbPools::connect_and_migrate(&pg_url)
        .await
        .expect("connect and migrate postgres");
    assert_eq!(pools.engine(), marquee_db::DbEngine::Postgres);
    assert_schema_and_constraints(&pools).await;
}

#[tokio::test]
async fn seed_preserves_revoked_moderator_permissions_across_restart() {
    use marquee_db::entities::role_permissions;
    use sea_orm::{ColumnTrait, QueryFilter};

    let (_dir, pools) = open_sqlite_temp().await;
    let mod_role = roles::Entity::find()
        .filter(roles::Column::Name.eq("Moderator"))
        .one(pools.read().conn())
        .await
        .unwrap()
        .expect("Moderator role seeded");

    pools
        .write_tx(|tx| {
            let role_id = mod_role.id;
            Box::pin(async move {
                role_permissions::Entity::delete_many()
                    .filter(role_permissions::Column::RoleId.eq(role_id))
                    .filter(role_permissions::Column::Permission.eq("system.audit"))
                    .exec(tx)
                    .await
            })
        })
        .await
        .unwrap();

    // Re-running seed_defaults (simulating server restart) must NOT re-grant revoked perms.
    marquee_db::seed::seed_defaults(&pools).await.unwrap();

    let still_absent = role_permissions::Entity::find()
        .filter(role_permissions::Column::RoleId.eq(mod_role.id))
        .filter(role_permissions::Column::Permission.eq("system.audit"))
        .one(pools.read().conn())
        .await
        .unwrap()
        .is_none();
    assert!(still_absent, "revoked Moderator permission must stay revoked");
}
