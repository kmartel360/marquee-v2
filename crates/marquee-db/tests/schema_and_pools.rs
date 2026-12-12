use std::collections::BTreeSet;

use chrono::Utc;
use marquee_db::entities::{
    jobs, libraries, library_routing_rules, media_items, roles, root_folders, tags, version_targets,
};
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
    "library_routing_rules",
    "library_routing_rule_tags",
    "library_routing_rule_genres",
    "library_routing_rule_profiles",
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
    assert_eq!(EXPECTED_TABLES.len(), 65);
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
        .write_tx(|tx| {
            let sql = bad_media_sql.clone();
            Box::pin(async move { tx.execute_raw(Statement::from_string(backend, sql)).await })
        })
        .await;
    assert!(check_err.is_err(), "CHECK constraint must reject invalid media_type");

    // 4. Foreign key constraint rejects orphan root_folders.library_id.
    let bad_fk_sql = format!(
        "INSERT INTO root_folders (library_id, path, is_default, created_at) \
         VALUES (999999, '/nonexistent', false, '{now}')"
    );
    let fk_err = pools
        .write_tx(|tx| {
            let sql = bad_fk_sql.clone();
            Box::pin(async move { tx.execute_raw(Statement::from_string(backend, sql)).await })
        })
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

    // 7. Routing rules constraints, ON DELETE SET NULL on version_targets.routed_by_rule_id,
    //    and ON DELETE CASCADE when deleting a library + root folder.
    let (lib_id, rf_id, item_id, rule_id, vt_id) = pools
        .write_tx(|tx| {
            Box::pin(async move {
                let lib = libraries::ActiveModel {
                    name: Set("4K Movies".to_string()),
                    media_type: Set("movie".to_string()),
                    scan_quality_profile_mode: Set("library_default".to_string()),
                    default_monitor_preset: Set("all".to_string()),
                    default_minimum_availability: Set("released".to_string()),
                    default_use_season_folders: Set(true),
                    monitor_on_scan: Set(true),
                    enabled: Set(true),
                    created_at: Set(now_fixed),
                    updated_at: Set(now_fixed),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let rf = root_folders::ActiveModel {
                    library_id: Set(lib.id),
                    path: Set("/mnt/media/4kmovies".to_string()),
                    is_default: Set(true),
                    created_at: Set(now_fixed),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let item = media_items::ActiveModel {
                    media_type: Set("movie".to_string()),
                    title: Set("Dune".to_string()),
                    sort_title: Set("dune".to_string()),
                    status: Set("released".to_string()),
                    created_at: Set(now_fixed),
                    updated_at: Set(now_fixed),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let rule = library_routing_rules::ActiveModel {
                    name: Set("Route 4K".to_string()),
                    priority: Set(10),
                    enabled: Set(true),
                    media_type: Set("movie".to_string()),
                    target_library_id: Set(lib.id),
                    target_root_folder_id: Set(rf.id),
                    default_label: Set(Some("4K".to_string())),
                    conditions_json: Set("{}".to_string()),
                    relocate_on_import: Set(true),
                    auto_move_on_retag: Set(false),
                    import_conflict_policy: Set("warn_keep_current".to_string()),
                    apply_to_unified_arr: Set(false),
                    created_at: Set(now_fixed),
                    updated_at: Set(now_fixed),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let vt = version_targets::ActiveModel {
                    media_item_id: Set(item.id),
                    library_id: Set(lib.id),
                    root_folder_id: Set(rf.id),
                    label: Set("4K".to_string()),
                    folder_path: Set("Dune (2021)".to_string()),
                    monitored: Set(true),
                    monitor_preset: Set("all".to_string()),
                    minimum_availability: Set("released".to_string()),
                    use_season_folders: Set(true),
                    source_kind: Set("manual".to_string()),
                    routing_mode: Set("auto".to_string()),
                    routed_by_rule_id: Set(Some(rule.id)),
                    created_at: Set(now_fixed),
                    updated_at: Set(now_fixed),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                Ok::<_, sea_orm::DbErr>((lib.id, rf.id, item.id, rule.id, vt.id))
            })
        })
        .await
        .expect("insert routing rule and version target");

    // Invalid routing_mode must be rejected by CHECK constraint.
    let bad_mode_sql = format!(
        "UPDATE version_targets SET routing_mode = 'invalid' WHERE id = {vt_id}"
    );
    let bad_mode = pools
        .write_tx(|tx| {
            let sql = bad_mode_sql.clone();
            Box::pin(async move { tx.execute_raw(Statement::from_string(backend, sql)).await })
        })
        .await;
    assert!(
        bad_mode.is_err(),
        "CHECK constraint must reject invalid version_targets.routing_mode"
    );

    // Invalid import_conflict_policy must be rejected by CHECK constraint.
    let bad_policy_sql = format!(
        "UPDATE library_routing_rules SET import_conflict_policy = 'bogus' WHERE id = {rule_id}"
    );
    let bad_policy = pools
        .write_tx(|tx| {
            let sql = bad_policy_sql.clone();
            Box::pin(async move { tx.execute_raw(Statement::from_string(backend, sql)).await })
        })
        .await;
    assert!(
        bad_policy.is_err(),
        "CHECK constraint must reject invalid import_conflict_policy"
    );

    // Deleting the rule must SET NULL on version_targets.routed_by_rule_id.
    pools
        .write_tx(|tx| {
            Box::pin(async move {
                library_routing_rules::Entity::delete_by_id(rule_id)
                    .exec(tx)
                    .await
            })
        })
        .await
        .expect("delete routing rule");
    let reloaded_vt = version_targets::Entity::find_by_id(vt_id)
        .one(pools.read().conn())
        .await
        .unwrap()
        .expect("version target still exists");
    assert_eq!(reloaded_vt.routed_by_rule_id, None);
    assert_eq!(reloaded_vt.routing_mode, "auto");

    // Re-create a rule, delete the version target (to clear RESTRICT on libraries),
    // then delete the library — CASCADE must cleanly delete both root_folders and library_routing_rules
    // without a CASCADE + RESTRICT diamond failure.
    pools
        .write_tx(|tx| {
            Box::pin(async move {
                library_routing_rules::ActiveModel {
                    name: Set("Route 4K Cascade".to_string()),
                    priority: Set(20),
                    enabled: Set(true),
                    media_type: Set("movie".to_string()),
                    target_library_id: Set(lib_id),
                    target_root_folder_id: Set(rf_id),
                    default_label: Set(None),
                    conditions_json: Set("{}".to_string()),
                    relocate_on_import: Set(false),
                    auto_move_on_retag: Set(false),
                    import_conflict_policy: Set("warn_keep_current".to_string()),
                    apply_to_unified_arr: Set(false),
                    created_at: Set(now_fixed),
                    updated_at: Set(now_fixed),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                version_targets::Entity::delete_by_id(vt_id).exec(tx).await?;
                media_items::Entity::delete_by_id(item_id).exec(tx).await?;
                libraries::Entity::delete_by_id(lib_id).exec(tx).await?;
                Ok::<_, sea_orm::DbErr>(())
            })
        })
        .await
        .expect("deleting library must cleanly cascade to root_folders and library_routing_rules");
    assert_eq!(
        library_routing_rules::Entity::find()
            .count(pools.read().conn())
            .await
            .unwrap(),
        0
    );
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

#[tokio::test]
async fn atomic_rollup_evaluates_movies_multi_episode_files_groups_and_upgrades() {
    use marquee_db::entities::{
        episodes, libraries, media_file_episodes, media_files, media_items, quality_profiles,
        root_folders, seasons, version_target_episodes, version_targets,
    };
    use marquee_db::rollups::recompute_target_rollups;
    use marquee_domain::quality::{QualityProfile, QualityTierConfig};
    use marquee_domain::{QualityProfileId, VersionTargetId};

    let (_dir, pools) = open_sqlite_temp().await;
    let now = Utc::now().fixed_offset();

    let mut group_profile = QualityProfile {
        id: QualityProfileId::new(1),
        name: "WEB Group 1080p".to_string(),
        media_type: "any".to_string(),
        upgrade_allowed: true,
        cutoff_quality: "WEB 1080p".to_string(),
        min_format_score: 0,
        cutoff_format_score: 100,
        min_upgrade_increment: 1,
        qualities: vec![
            QualityTierConfig {
                name: "Bluray-1080p".to_string(),
                allowed: true,
                min_mb_per_min: None,
                max_mb_per_min: None,
                group: None,
            },
            QualityTierConfig {
                name: "WEBDL-1080p".to_string(),
                allowed: true,
                min_mb_per_min: None,
                max_mb_per_min: None,
                group: Some("WEB 1080p".to_string()),
            },
            QualityTierConfig {
                name: "WEBRip-1080p".to_string(),
                allowed: true,
                min_mb_per_min: None,
                max_mb_per_min: None,
                group: Some("WEB 1080p".to_string()),
            },
            QualityTierConfig {
                name: "WEBDL-720p".to_string(),
                allowed: true,
                min_mb_per_min: None,
                max_mb_per_min: None,
                group: None,
            },
        ],
        format_scores: std::collections::BTreeMap::from([(
            marquee_domain::CustomFormatId::new(1),
            100,
        )]),
        source: "custom".to_string(),
        external_id: None,
        simple_config: None,
    };

    let (movie_target_id, series_target_id, ep1_id, ep2_id, series_file_id) = pools
        .write_tx(|tx| {
            Box::pin(async move {
                let qp = quality_profiles::ActiveModel {
                    name: Set("WEB Group 1080p".to_string()),
                    media_type: Set("any".to_string()),
                    mode: Set("advanced".to_string()),
                    upgrade_allowed: Set(true),
                    cutoff_quality: Set("WEB 1080p".to_string()),
                    min_format_score: Set(0),
                    cutoff_format_score: Set(100),
                    min_upgrade_increment: Set(1),
                    simple_config_json: Set(None),
                    source: Set("custom".to_string()),
                    external_id: Set(None),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;

                let mov_lib = libraries::ActiveModel {
                    name: Set("Movies".to_string()),
                    media_type: Set("movie".to_string()),
                    default_quality_profile_id: Set(Some(qp.id)),
                    scan_quality_profile_mode: Set("none".to_string()),
                    scan_quality_profile_id: Set(None),
                    default_monitor_preset: Set("all".to_string()),
                    default_minimum_availability: Set("released".to_string()),
                    default_use_season_folders: Set(false),
                    monitor_on_scan: Set(false),
                    enabled: Set(true),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let mov_rf = root_folders::ActiveModel {
                    library_id: Set(mov_lib.id),
                    path: Set("/media/movies".to_string()),
                    is_default: Set(true),
                    created_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;

                let ser_lib = libraries::ActiveModel {
                    name: Set("Series".to_string()),
                    media_type: Set("series".to_string()),
                    default_quality_profile_id: Set(Some(qp.id)),
                    scan_quality_profile_mode: Set("none".to_string()),
                    scan_quality_profile_id: Set(None),
                    default_monitor_preset: Set("all".to_string()),
                    default_minimum_availability: Set("released".to_string()),
                    default_use_season_folders: Set(true),
                    monitor_on_scan: Set(false),
                    enabled: Set(true),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let ser_rf = root_folders::ActiveModel {
                    library_id: Set(ser_lib.id),
                    path: Set("/media/tv".to_string()),
                    is_default: Set(true),
                    created_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;

                let movie_item = media_items::ActiveModel {
                    media_type: Set("movie".to_string()),
                    title: Set("Dune".to_string()),
                    sort_title: Set("dune".to_string()),
                    year: Set(Some(2021)),
                    overview: Set(None),
                    status: Set("released".to_string()),
                    poster_url: Set(None),
                    backdrop_url: Set(None),
                    runtime_mins: Set(Some(155)),
                    content_rating: Set(None),
                    original_language: Set(Some("en".to_string())),
                    collection_id: Set(None),
                    last_metadata_sync_at: Set(None),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let movie_vt = version_targets::ActiveModel {
                    media_item_id: Set(movie_item.id),
                    library_id: Set(mov_lib.id),
                    root_folder_id: Set(mov_rf.id),
                    label: Set("Default".to_string()),
                    folder_path: Set("/media/movies/Dune (2021)".to_string()),
                    quality_profile_id: Set(Some(qp.id)),
                    monitored: Set(true),
                    monitor_preset: Set("all".to_string()),
                    edition: Set(None),
                    minimum_availability: Set("released".to_string()),
                    use_season_folders: Set(false),
                    source_kind: Set("manual".to_string()),
                    file_count: Set(0),
                    total_size_bytes: Set(0),
                    monitored_episode_count: Set(0),
                    available_episode_count: Set(0),
                    missing_monitored_count: Set(0),
                    best_resolution: Set(None),
                    best_hdr: Set(None),
                    cutoff_met: Set(false),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;

                media_files::ActiveModel {
                    version_target_id: Set(movie_vt.id),
                    relative_path: Set("Dune.2021.720p.WEB-DL.mkv".to_string()),
                    size_bytes: Set(2_000_000_000),
                    part_number: Set(None),
                    resolution: Set(Some("720p".to_string())),
                    video_codec: Set(Some("h264".to_string())),
                    hdr_format: Set(None),
                    audio_codec: Set(Some("eac3".to_string())),
                    audio_channels: Set(Some("5.1".to_string())),
                    audio_languages: Set(Some("eng".to_string())),
                    subtitle_languages: Set(None),
                    release_group: Set(Some("GRP".to_string())),
                    quality_source: Set(Some("WEB-DL".to_string())),
                    quality_tier: Set(Some("WEBDL-720p".to_string())),
                    custom_format_score: Set(Some(50)),
                    edition: Set(None),
                    original_filename: Set(Some("Dune.2021.720p.WEB-DL.mkv".to_string())),
                    media_info_json: Set(None),
                    discovered_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;

                let series_item = media_items::ActiveModel {
                    media_type: Set("series".to_string()),
                    title: Set("Andor".to_string()),
                    sort_title: Set("andor".to_string()),
                    year: Set(Some(2022)),
                    overview: Set(None),
                    status: Set("continuing".to_string()),
                    poster_url: Set(None),
                    backdrop_url: Set(None),
                    runtime_mins: Set(Some(45)),
                    content_rating: Set(None),
                    original_language: Set(Some("en".to_string())),
                    collection_id: Set(None),
                    last_metadata_sync_at: Set(None),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let season = seasons::ActiveModel {
                    media_item_id: Set(series_item.id),
                    season_number: Set(1),
                    name: Set(Some("Season 1".to_string())),
                    overview: Set(None),
                    poster_url: Set(None),
                    air_date: Set(None),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let ep1 = episodes::ActiveModel {
                    media_item_id: Set(series_item.id),
                    season_id: Set(season.id),
                    season_number: Set(1),
                    episode_number: Set(1),
                    absolute_number: Set(None),
                    scene_season_number: Set(None),
                    scene_episode_number: Set(None),
                    scene_absolute_number: Set(None),
                    title: Set(Some("Kassa".to_string())),
                    overview: Set(None),
                    air_date: Set(Some("2022-09-21".to_string())),
                    air_timestamp: Set(None),
                    runtime_mins: Set(Some(42)),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let ep2 = episodes::ActiveModel {
                    media_item_id: Set(series_item.id),
                    season_id: Set(season.id),
                    season_number: Set(1),
                    episode_number: Set(2),
                    absolute_number: Set(None),
                    scene_season_number: Set(None),
                    scene_episode_number: Set(None),
                    scene_absolute_number: Set(None),
                    title: Set(Some("That Would Be Me".to_string())),
                    overview: Set(None),
                    air_date: Set(Some("2022-09-21".to_string())),
                    air_timestamp: Set(None),
                    runtime_mins: Set(Some(38)),
                    ..Default::default()
                }
                .insert(tx)
                .await?;

                let series_vt = version_targets::ActiveModel {
                    media_item_id: Set(series_item.id),
                    library_id: Set(ser_lib.id),
                    root_folder_id: Set(ser_rf.id),
                    label: Set("Default".to_string()),
                    folder_path: Set("/media/tv/Andor".to_string()),
                    quality_profile_id: Set(Some(qp.id)),
                    monitored: Set(true),
                    monitor_preset: Set("all".to_string()),
                    edition: Set(None),
                    minimum_availability: Set("released".to_string()),
                    use_season_folders: Set(true),
                    source_kind: Set("manual".to_string()),
                    file_count: Set(0),
                    total_size_bytes: Set(0),
                    monitored_episode_count: Set(0),
                    available_episode_count: Set(0),
                    missing_monitored_count: Set(0),
                    best_resolution: Set(None),
                    best_hdr: Set(None),
                    cutoff_met: Set(false),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;

                for eid in [ep1.id, ep2.id] {
                    version_target_episodes::ActiveModel {
                        version_target_id: Set(series_vt.id),
                        episode_id: Set(eid),
                        monitored: Set(true),
                        has_file: Set(false),
                        cutoff_met: Set(false),
                    }
                    .insert(tx)
                    .await?;
                }

                // Multi-episode WEBRip-1080p file sharing group rank "WEB 1080p" with score 50 < 100 cutoff
                let sf = media_files::ActiveModel {
                    version_target_id: Set(series_vt.id),
                    relative_path: Set("Season 01/Andor.S01E01-E02.1080p.WEBRip.DV.mkv".to_string()),
                    size_bytes: Set(3_500_000_000),
                    part_number: Set(None),
                    resolution: Set(Some("1080p".to_string())),
                    video_codec: Set(Some("hevc".to_string())),
                    hdr_format: Set(Some("DV".to_string())),
                    audio_codec: Set(Some("eac3".to_string())),
                    audio_channels: Set(Some("5.1".to_string())),
                    audio_languages: Set(Some("eng".to_string())),
                    subtitle_languages: Set(None),
                    release_group: Set(Some("GRP".to_string())),
                    quality_source: Set(Some("WEBRip".to_string())),
                    quality_tier: Set(Some("WEBRip-1080p".to_string())),
                    custom_format_score: Set(Some(50)),
                    edition: Set(None),
                    original_filename: Set(Some("Andor.S01E01-E02.1080p.WEBRip.DV.mkv".to_string())),
                    media_info_json: Set(None),
                    discovered_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                for eid in [ep1.id, ep2.id] {
                    media_file_episodes::ActiveModel {
                        media_file_id: Set(sf.id),
                        episode_id: Set(eid),
                    }
                    .insert(tx)
                    .await?;
                }

                Ok::<_, sea_orm::DbErr>((movie_vt.id, series_vt.id, ep1.id, ep2.id, sf.id))
            })
        })
        .await
        .unwrap();

    // 1. Movie below cutoff (720p < WEB 1080p), upgrade_allowed = true => cutoff_met = false
    let snap_mov = pools
        .write_tx(|tx| {
            let prof = group_profile.clone();
            Box::pin(async move {
                recompute_target_rollups(tx, VersionTargetId::new(movie_target_id), Some(&prof), None)
                    .await
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snap_mov.file_count, 1);
    assert_eq!(snap_mov.missing_monitored_count, 0);
    assert_eq!(snap_mov.best_resolution.as_deref(), Some("720p"));
    assert!(!snap_mov.cutoff_met);

    // upgrade_allowed = false => any allowed quality satisfies cutoff_met
    group_profile.upgrade_allowed = false;
    let snap_mov_no_up = pools
        .write_tx(|tx| {
            let prof = group_profile.clone();
            Box::pin(async move {
                recompute_target_rollups(tx, VersionTargetId::new(movie_target_id), Some(&prof), None)
                    .await
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert!(snap_mov_no_up.cutoff_met);
    group_profile.upgrade_allowed = true;

    // 2. Multi-episode S01E01-E02 covers both episodes, shares group rank "WEB 1080p", score 50 < 100
    let snap_ser1 = pools
        .write_tx(|tx| {
            let prof = group_profile.clone();
            Box::pin(async move {
                recompute_target_rollups(tx, VersionTargetId::new(series_target_id), Some(&prof), None)
                    .await
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snap_ser1.file_count, 1);
    assert_eq!(snap_ser1.monitored_episode_count, 2);
    assert_eq!(snap_ser1.available_episode_count, 2);
    assert_eq!(snap_ser1.missing_monitored_count, 0);
    assert_eq!(snap_ser1.best_resolution.as_deref(), Some("1080p"));
    assert_eq!(snap_ser1.best_hdr.as_deref(), Some("DV"));
    assert!(!snap_ser1.cutoff_met);

    // 3. Upgrade score to 120 >= 100 -> both version_target_episodes and target flip cutoff_met = true
    pools
        .write_tx(|tx| {
            Box::pin(async move {
                let f = media_files::Entity::find_by_id(series_file_id)
                    .one(tx)
                    .await?
                    .unwrap();
                let mut active: media_files::ActiveModel = f.into();
                active.custom_format_score = Set(Some(120));
                active.update(tx).await
            })
        })
        .await
        .unwrap();

    let snap_ser2 = pools
        .write_tx(|tx| {
            let prof = group_profile.clone();
            Box::pin(async move {
                recompute_target_rollups(tx, VersionTargetId::new(series_target_id), Some(&prof), None)
                    .await
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert!(snap_ser2.cutoff_met);

    for eid in [ep1_id, ep2_id] {
        let vte = version_target_episodes::Entity::find_by_id((series_target_id, eid))
            .one(pools.read().conn())
            .await
            .unwrap()
            .unwrap();
        assert!(vte.has_file);
        assert!(vte.cutoff_met);
    }

    // 3b. Unaired (future air_date) and TBA (null air_date) monitored episodes must NOT
    //     count as missing or force cutoff_met = false.
    pools
        .write_tx(|tx| {
            Box::pin(async move {
                let ep1_row = episodes::Entity::find_by_id(ep1_id)
                    .one(tx)
                    .await?
                    .unwrap();
                for (ep_num, air_date) in [(3, Some("2099-01-01".to_string())), (4, None)] {
                    let ep = episodes::ActiveModel {
                        media_item_id: Set(ep1_row.media_item_id),
                        season_id: Set(ep1_row.season_id),
                        season_number: Set(1),
                        episode_number: Set(ep_num),
                        title: Set(Some(format!("Upcoming Ep {ep_num}"))),
                        air_date: Set(air_date),
                        air_timestamp: Set(None),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await?;
                    version_target_episodes::ActiveModel {
                        version_target_id: Set(series_target_id),
                        episode_id: Set(ep.id),
                        monitored: Set(true),
                        has_file: Set(false),
                        cutoff_met: Set(false),
                    }
                    .insert(tx)
                    .await?;
                }
                Ok::<_, sea_orm::DbErr>(())
            })
        })
        .await
        .unwrap();

    let snap_ser3 = pools
        .write_tx(|tx| {
            let prof = group_profile.clone();
            Box::pin(async move {
                recompute_target_rollups(tx, VersionTargetId::new(series_target_id), Some(&prof), None)
                    .await
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snap_ser3.monitored_episode_count, 4);
    assert_eq!(snap_ser3.available_episode_count, 2);
    assert_eq!(snap_ser3.missing_monitored_count, 0);
    assert!(snap_ser3.cutoff_met);

    // 4. Higher tier (Bluray-1080p < WEB 1080p cutoff) MUST still satisfy cutoff_format_score,
    //    and "DV HDR10+" outranks "HDR10+".
    use sea_orm::{ColumnTrait, QueryFilter};
    let (hdr_target_id, hdr_file_id) = pools
        .write_tx(|tx| {
            Box::pin(async move {
                let qp = quality_profiles::Entity::find()
                    .filter(quality_profiles::Column::Name.eq("WEB Group 1080p"))
                    .one(tx)
                    .await?
                    .unwrap();
                let lib = libraries::Entity::find()
                    .filter(libraries::Column::Name.eq("Movies"))
                    .one(tx)
                    .await?
                    .unwrap();
                let rf = root_folders::Entity::find()
                    .filter(root_folders::Column::LibraryId.eq(lib.id))
                    .one(tx)
                    .await?
                    .unwrap();
                let item = media_items::ActiveModel {
                    media_type: Set("movie".to_string()),
                    title: Set("HDR & Higher Tier Test".to_string()),
                    sort_title: Set("hdr higher tier test".to_string()),
                    year: Set(Some(2025)),
                    status: Set("released".to_string()),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let target = version_targets::ActiveModel {
                    media_item_id: Set(item.id),
                    library_id: Set(lib.id),
                    root_folder_id: Set(rf.id),
                    label: Set("Default".to_string()),
                    folder_path: Set("/media/movies/HDR & Higher Tier Test (2025)".to_string()),
                    quality_profile_id: Set(Some(qp.id)),
                    monitored: Set(true),
                    monitor_preset: Set("all".to_string()),
                    minimum_availability: Set("released".to_string()),
                    use_season_folders: Set(false),
                    source_kind: Set("manual".to_string()),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let file_a = media_files::ActiveModel {
                    version_target_id: Set(target.id),
                    relative_path: Set("Movie.Bluray-1080p.HDR10+.mkv".to_string()),
                    size_bytes: Set(4_000_000),
                    quality_tier: Set(Some("Bluray-1080p".to_string())),
                    resolution: Set(Some("1080p".to_string())),
                    hdr_format: Set(Some("HDR10+".to_string())),
                    custom_format_score: Set(Some(0)),
                    discovered_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let _file_b = media_files::ActiveModel {
                    version_target_id: Set(target.id),
                    relative_path: Set("Movie.WEBDL-1080p.DV.HDR10+.mkv".to_string()),
                    size_bytes: Set(3_000_000),
                    quality_tier: Set(Some("WEBDL-1080p".to_string())),
                    resolution: Set(Some("1080p".to_string())),
                    hdr_format: Set(Some("DV HDR10+".to_string())),
                    custom_format_score: Set(Some(0)),
                    discovered_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                Ok::<_, sea_orm::DbErr>((target.id, file_a.id))
            })
        })
        .await
        .unwrap();

    let snap_hdr = pools
        .write_tx(|tx| {
            let prof = group_profile.clone();
            Box::pin(async move {
                recompute_target_rollups(tx, VersionTargetId::new(hdr_target_id), Some(&prof), None)
                    .await
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snap_hdr.best_hdr.as_deref(), Some("DV HDR10+"));
    assert!(
        !snap_hdr.cutoff_met,
        "Bluray-1080p with CF score 0 < cutoff_format_score 100 must NOT satisfy cutoff"
    );

    // 5. Rescoring stale media_files.custom_format_score + loading profile in tx
    let snap_rescored = pools
        .write_tx(|tx| {
            let mut prof = group_profile.clone();
            prof.qualities.iter_mut().for_each(|q| q.allowed = true);
            Box::pin(async move {
                let cf = marquee_domain::quality::CustomFormat {
                    id: marquee_domain::CustomFormatId::new(1),
                    name: "Bluray Bonus".to_string(),
                    description: None,
                    category: "Misc".to_string(),
                    include_when_renaming: false,
                    conditions: vec![marquee_domain::quality::FormatCondition {
                        name: "Bluray".to_string(),
                        condition_type: "release_title".to_string(),
                        pattern: "Bluray".to_string(),
                        negate: false,
                        required: true,
                    }],
                    source: "custom".to_string(),
                    external_id: None,
                };
                let rs = marquee_domain::quality::CompiledRuleset::from_custom_formats(&[cf]);
                marquee_db::rollups::recompute_target_rollups_with_options(
                    tx,
                    VersionTargetId::new(hdr_target_id),
                    Some(&prof),
                    Some(&rs),
                    true,
                )
                .await
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert!(snap_rescored.cutoff_met);
    let updated_file = media_files::Entity::find_by_id(hdr_file_id)
        .one(pools.read().conn())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated_file.custom_format_score, Some(100));

    // Verify seeded job_schedules contains process_delayed_grabs
    let delayed_sched = marquee_db::entities::job_schedules::Entity::find()
        .filter(marquee_db::entities::job_schedules::Column::TaskKey.eq("process_delayed_grabs"))
        .one(pools.read().conn())
        .await
        .unwrap();
    assert!(delayed_sched.is_some());
}

#[tokio::test]
async fn simple_profile_stage_groups_seeded_and_backfilled_with_rollup_recompute() {
    use marquee_db::entities::{
        libraries, media_files, media_items, quality_profile_items, quality_profiles, root_folders,
        settings, version_targets,
    };
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Set};

    let (_dir, pools) = open_sqlite_temp().await;

    // 1. Seeded Simple profile "Watch ASAP (Movies)" has WEB 1080p group on WEBDL-1080p & WEBRip-1080p.
    let watch_asap = quality_profiles::Entity::find()
        .filter(quality_profiles::Column::Name.eq("Watch ASAP (Movies)"))
        .one(pools.read().conn())
        .await
        .unwrap()
        .expect("seeded Watch ASAP profile");
    let seeded_items = quality_profile_items::Entity::find()
        .filter(quality_profile_items::Column::QualityProfileId.eq(watch_asap.id))
        .all(pools.read().conn())
        .await
        .unwrap();
    let webdl_group = seeded_items
        .iter()
        .find(|i| i.quality_name == "WEBDL-1080p")
        .and_then(|i| i.group_name.as_deref());
    let webrip_group = seeded_items
        .iter()
        .find(|i| i.quality_name == "WEBRip-1080p")
        .and_then(|i| i.group_name.as_deref());
    assert_eq!(webdl_group, Some("WEB 1080p"));
    assert_eq!(webrip_group, Some("WEB 1080p"));

    // 2. Simulate a pre-upgrade DB: clear group_name on Watch ASAP, disallow WEBRip-1080p
    //    while keeping WEBDL-1080p allowed, clear backfill sentinel, and attach a movie target
    //    with a 1080p WEBRip file carrying a stale negative custom_format_score and cutoff_met = false.
    let now = Utc::now().fixed_offset();
    let target_id = pools
        .write_tx(|tx| {
            let prof_id = watch_asap.id;
            Box::pin(async move {
                quality_profile_items::Entity::update_many()
                    .col_expr(
                        quality_profile_items::Column::GroupName,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .filter(quality_profile_items::Column::QualityProfileId.eq(prof_id))
                    .exec(tx)
                    .await?;
                quality_profile_items::Entity::update_many()
                    .col_expr(
                        quality_profile_items::Column::Allowed,
                        sea_orm::sea_query::Expr::value(false),
                    )
                    .filter(quality_profile_items::Column::QualityProfileId.eq(prof_id))
                    .filter(quality_profile_items::Column::QualityName.eq("WEBRip-1080p"))
                    .exec(tx)
                    .await?;
                settings::Entity::delete_by_id("quality.simple_stage_groups_v2_backfilled")
                    .exec(tx)
                    .await?;

                let lib = libraries::ActiveModel {
                    name: Set("Movies".to_string()),
                    media_type: Set("movie".to_string()),
                    default_quality_profile_id: Set(Some(prof_id)),
                    scan_quality_profile_mode: Set("library_default".to_string()),
                    default_monitor_preset: Set("all".to_string()),
                    default_minimum_availability: Set("released".to_string()),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let rf = root_folders::ActiveModel {
                    library_id: Set(lib.id),
                    path: Set("/media/movies".to_string()),
                    is_default: Set(true),
                    created_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let item = media_items::ActiveModel {
                    media_type: Set("movie".to_string()),
                    title: Set("WEBRip Backfill Test".to_string()),
                    sort_title: Set("webrip backfill test".to_string()),
                    year: Set(Some(2025)),
                    status: Set("released".to_string()),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                let vt = version_targets::ActiveModel {
                    media_item_id: Set(item.id),
                    library_id: Set(lib.id),
                    root_folder_id: Set(rf.id),
                    label: Set("Default".to_string()),
                    folder_path: Set("/media/movies/WEBRip Backfill Test (2025)".to_string()),
                    quality_profile_id: Set(Some(prof_id)),
                    monitored: Set(true),
                    monitor_preset: Set("all".to_string()),
                    minimum_availability: Set("released".to_string()),
                    use_season_folders: Set(false),
                    source_kind: Set("manual".to_string()),
                    cutoff_met: Set(false),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                media_files::ActiveModel {
                    version_target_id: Set(vt.id),
                    relative_path: Set("Movie.2025.1080p.WEBRip.x264-GRP.mkv".to_string()),
                    size_bytes: Set(3_000_000_000),
                    resolution: Set(Some("1080p".to_string())),
                    quality_source: Set(Some("WEBRip".to_string())),
                    quality_tier: Set(Some("WEBRip-1080p".to_string())),
                    custom_format_score: Set(Some(-10_000)),
                    discovered_at: Set(now),
                    ..Default::default()
                }
                .insert(tx)
                .await?;
                Ok::<_, sea_orm::DbErr>(vt.id)
            })
        })
        .await
        .unwrap();

    // 3. Running seed_defaults backfills stage groups and flips target cutoff_met -> true.
    marquee_db::seed::seed_defaults(&pools).await.unwrap();

    let vt_after = version_targets::Entity::find_by_id(target_id)
        .one(pools.read().conn())
        .await
        .unwrap()
        .unwrap();
    assert!(
        vt_after.cutoff_met,
        "1080p WEBRip target must meet 1080p WEB Simple cutoff after stage group backfill"
    );
}

