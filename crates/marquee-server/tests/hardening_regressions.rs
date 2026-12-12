use std::sync::Arc;

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use marquee_core::{
    AppRuntime, CreateLibraryInput, ExternalAuthService, GeneralSettings, ImportFileRequest,
    ImportMode, SecretKey, SetupRequest, UpdateAuthSettingsInput, UpdateUserInput,
    UpsertEpisodeInput, UpsertSeasonInput,
};
use marquee_db::DbPools;
use marquee_domain::naming::MediaManagementConfig;
use marquee_domain::{MediaType, MinimumAvailability, MonitorPreset, ScanProfileMode, VersionTargetId};
use marquee_integrations::HttpClientFactory;
use marquee_server::{ProxyConfig, build_router};

async fn boot_env() -> (TempDir, Arc<AppRuntime>, axum::Router, marquee_core::AuthPrincipal, String) {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("phase4h.sqlite");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let db = DbPools::connect_and_migrate(&url)
        .await
        .expect("connect_and_migrate");
    let key = Arc::new(SecretKey::ephemeral_for_tests());
    let runtime = Arc::new(AppRuntime::with_options(
        db,
        key.clone(),
        key.source,
        HttpClientFactory::new_default(),
        dir.path().to_path_buf(),
    ));
    let mut cfg = MediaManagementConfig::preset_trash();
    cfg.use_ffprobe = false;
    runtime
        .importer
        .update_media_management_config(cfg)
        .await
        .expect("disable ffprobe");

    let (admin, _) = runtime
        .auth
        .initial_setup(
            SetupRequest {
                username: "admin".to_string(),
                email: Some("admin@example.com".to_string()),
                password: "StrongPassword123!".to_string(),
            },
            None,
            None,
        )
        .await
        .expect("initial setup");
    let (_, api_key) = runtime
        .auth
        .create_api_key(admin.user_id, "Phase 4H Test Key", None)
        .await
        .expect("create api key");

    let mut proxy = ProxyConfig::default();
    proxy.public_origin = Some("https://marquee.example.com".to_string());
    let app = build_router(runtime.clone(), proxy);
    (dir, runtime, app, admin, api_key)
}

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    api_key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Requested-With", "Marquee");
    if let Some(k) = api_key {
        builder = builder.header("X-Api-Key", k);
    }
    let req_body = if let Some(b) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(serde_json::to_vec(&b).unwrap())
    } else {
        Body::empty()
    };
    let res = app
        .clone()
        .oneshot(builder.body(req_body).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

#[tokio::test]
async fn rev4_external_auth_and_session_security_hardening() {
    let (_dir, runtime, app, admin, _api_key) = boot_env().await;

    // 1. REV4-001: External auth with Admin's email + auto_provision=false MUST NOT link to Admin.
    let mut auth_settings = runtime.settings.get_auth().await.unwrap().settings;
    auth_settings.forward_auth.enabled = true;
    auth_settings.forward_auth.auto_provision = false;
    auth_settings.plex.enabled = true;
    auth_settings.plex.auto_provision = false;
    auth_settings.plex.require_server_access = true;
    auth_settings.plex.allowed_machine_ids = vec!["allowed-machine-1".to_string()];
    runtime
        .settings
        .update_auth(UpdateAuthSettingsInput {
            settings: auth_settings.clone(),
            oidc_client_secret: None,
        })
        .await
        .unwrap();

    let takeover_attempt = runtime
        .external_auth
        .authenticate_forward_auth("attacker_sub", Some("admin@example.com"), &[], None, None)
        .await;
    assert!(
        takeover_attempt.is_err(),
        "Unlinked external identity must NOT auto-link to Admin by email"
    );

    // 2. REV4-002: Plex server access enforcement via /api/v2/resources.
    let plex_mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/pins"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 9001,
            "code": "ABCD"
        })))
        .mount(&plex_mock)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v2/pins/9001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "authToken": "plex-secret-token"
        })))
        .mount(&plex_mock)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v2/resources"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "clientIdentifier": "unauthorized-machine-9", "provides": "server" }
        ])))
        .mount(&plex_mock)
        .await;

    let ext_auth = ExternalAuthService::new(
        runtime.db.clone(),
        runtime.auth.clone(),
        runtime.settings.clone(),
        runtime.http_factory.clone(),
    )
    .with_plex_api_base(plex_mock.uri());

    let pin = ext_auth.plex_start().await.expect("plex_start");
    let poll_err = ext_auth.plex_poll(pin.pin_id, None, None).await;
    assert!(
        matches!(poll_err, Err(marquee_core::CoreError::Forbidden(_))),
        "Plex poll must reject user without access to allowed_machine_ids, got: {poll_err:?}"
    );

    // 3. REV4-004: POST /api/v1/auth/login returns 403 when local_auth_enabled=false.
    let mut disabled_local = auth_settings.clone();
    disabled_local.local_auth_enabled = false;
    runtime
        .settings
        .update_auth(UpdateAuthSettingsInput {
            settings: disabled_local,
            oidc_client_secret: None,
        })
        .await
        .unwrap();

    let (login_status, login_err_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "username": "admin", "password": "StrongPassword123!" })),
    )
    .await;
    assert_eq!(login_status, StatusCode::FORBIDDEN);
    // REV4-028: ErrorEnvelope includes request_id on 4xx JSON responses.
    assert!(
        login_err_body["request_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "ErrorEnvelope must include request_id: {login_err_body}"
    );

    // Re-enable local auth for session revocation test.
    runtime
        .settings
        .update_auth(UpdateAuthSettingsInput {
            settings: auth_settings,
            oidc_client_secret: None,
        })
        .await
        .unwrap();

    // 4. REV4-005: OIDC Login CSRF (missing cookie) & redirect_uri origin validation.
    let (oidc_cb_status, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/auth/oidc/callback?state=fake&code=abc",
        None,
        None,
    )
    .await;
    assert_eq!(oidc_cb_status, StatusCode::UNAUTHORIZED);

    let (oidc_start_status, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/oidc/start",
        None,
        Some(json!({ "redirect_uri": "https://evil.attacker.test/callback" })),
    )
    .await;
    assert_eq!(oidc_start_status, StatusCode::BAD_REQUEST);

    // 5. REV4-009: Password change revokes persisted DB sessions (not just cache).
    let (_p, raw_tok) = runtime
        .auth
        .login_local("admin", "StrongPassword123!", None, None)
        .await
        .expect("login_local");
    assert!(runtime.auth.authenticate_session(&raw_tok).await.is_ok());

    runtime
        .iam
        .update_user(
            admin.user_id,
            UpdateUserInput {
                username: None,
                email: None,
                password: Some("NewStrongPassword456!".to_string()),
                role_ids: None,
                disabled: None,
            },
            Some(admin.user_id),
            marquee_core::AuditContext::default(),
        )
        .await
        .expect("update password");

    let post_change = runtime.auth.authenticate_session(&raw_tok).await;
    assert!(
        post_change.is_err(),
        "Old session token must be rejected from DB after password change"
    );

    // 6. REV4-008: Backup restore invalidates ConfigStore cache immediately.
    let orig_gen = GeneralSettings {
        instance_name: "Original Name".to_string(),
        ..Default::default()
    };
    runtime.settings.update_general(orig_gen).await.unwrap();
    let backup = runtime.system.create_backup(Some("pre")).await.unwrap();

    let mut changed_gen = runtime.settings.get_general().await.unwrap();
    changed_gen.instance_name = "Mutated Name".to_string();
    runtime.settings.update_general(changed_gen).await.unwrap();
    assert_eq!(
        runtime.settings.get_general().await.unwrap().instance_name,
        "Mutated Name"
    );

    runtime
        .system
        .restore_backup(&backup.filename)
        .await
        .expect("restore_backup");
    assert_eq!(
        runtime.settings.get_general().await.unwrap().instance_name,
        "Original Name",
        "ConfigStore cache must be invalidated after restore_backup"
    );
}

#[tokio::test]
async fn rev4_arr_v3_scope_isolation_and_custom_format_parity() {
    let (dir, runtime, app, _admin, api_key) = boot_env().await;

    let movies_root = dir.path().join("movies");
    let tv_root = dir.path().join("tv");
    std::fs::create_dir_all(&movies_root).unwrap();
    std::fs::create_dir_all(&tv_root).unwrap();

    let movie_lib = runtime
        .libraries
        .create(CreateLibraryInput {
            name: "Movies".to_string(),
            media_type: MediaType::Movie,
            root_folders: vec![movies_root.to_string_lossy().to_string()],
            default_quality_profile_id: None,
            scan_quality_profile_mode: ScanProfileMode::None,
            scan_quality_profile_id: None,
            default_monitor_preset: MonitorPreset::All,
            default_minimum_availability: MinimumAvailability::Released,
            default_use_season_folders: false,
            monitor_on_scan: true,
            enabled: true,
            default_tag_ids: vec![],
        })
        .await
        .unwrap();

    let tv_lib = runtime
        .libraries
        .create(CreateLibraryInput {
            name: "TV".to_string(),
            media_type: MediaType::Series,
            root_folders: vec![tv_root.to_string_lossy().to_string()],
            default_quality_profile_id: None,
            scan_quality_profile_mode: ScanProfileMode::None,
            scan_quality_profile_id: None,
            default_monitor_preset: MonitorPreset::All,
            default_minimum_availability: MinimumAvailability::Released,
            default_use_season_folders: true,
            monitor_on_scan: true,
            enabled: true,
            default_tag_ids: vec![],
        })
        .await
        .unwrap();

    // Add a movie via Radarr v3 and a series via Sonarr v3.
    let (st, movie_json) = send_json(
        &app,
        Method::POST,
        "/radarr/api/v3/movie",
        Some(&api_key),
        Some(json!({
            "title": "Arrival",
            "year": 2016,
            "tmdbId": 329865,
            "rootFolderPath": movies_root.to_string_lossy(),
            "monitored": true,
            "addOptions": { "searchForMovie": true }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let movie_id = movie_json["id"].as_i64().unwrap();

    let (st, series_json) = send_json(
        &app,
        Method::POST,
        "/sonarr/api/v3/series",
        Some(&api_key),
        Some(json!({
            "title": "Severance",
            "year": 2022,
            "tvdbId": 371980,
            "rootFolderPath": tv_root.to_string_lossy(),
            "monitored": true,
            "addOptions": { "monitor": "firstSeason", "searchForMissingEpisodes": true }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let series_id = series_json["id"].as_i64().unwrap();

    // Import an episode file into the series so we can test cross-media-type /moviefile isolation.
    let series_target = runtime
        .targets
        .get_target(VersionTargetId::new(series_id))
        .await
        .unwrap();
    runtime
        .catalog
        .sync_seasons_and_episodes(
            series_target.summary.media_item_id,
            vec![UpsertSeasonInput {
                season_number: 1,
                name: Some("Season 1".to_string()),
                overview: None,
                poster_url: None,
                air_date: Some("2022-02-18".to_string()),
                episodes: vec![UpsertEpisodeInput {
                    episode_number: 1,
                    absolute_number: Some(1),
                    scene_season_number: None,
                    scene_episode_number: None,
                    scene_absolute_number: None,
                    title: Some("Good News About Hell".to_string()),
                    overview: None,
                    air_date: Some("2022-02-18".to_string()),
                    air_timestamp: None,
                    runtime_mins: Some(57),
                }],
            }],
            Some(&runtime.quality),
        )
        .await
        .unwrap();
    let refreshed_series = runtime
        .targets
        .get_target(VersionTargetId::new(series_id))
        .await
        .unwrap();
    let ep_id = refreshed_series.episodes[0].episode_id;

    let src_ep = dir.path().join("Severance.S01E01.1080p.WEB-DL.mkv");
    std::fs::write(&src_ep, b"fake video data").unwrap();
    let imp = runtime
        .importer
        .import_file(ImportFileRequest {
            source_path: src_ep,
            version_target_id: VersionTargetId::new(series_id),
            episode_ids: vec![ep_id],
            mode: ImportMode::Copy,
            replace_existing: true,
            tracked_download_id: None,
            source_title: Some("Severance.S01E01.1080p.WEB-DL".to_string()),
            protocol: None,
            indexer_name: None,
            download_client_name: None,
        })
        .await
        .unwrap();
    let ep_file_id = imp.media_file.id.as_i64();

    // 1. REV4-015: Cross-media-type isolation on /series/{movie_id} and /moviefile/{ep_file_id}.
    let (st, _) = send_json(
        &app,
        Method::GET,
        &format!("/sonarr/api/v3/series/{movie_id}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/radarr/api/v3/moviefile/{ep_file_id}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, movie_files) = send_json(
        &app,
        Method::GET,
        "/radarr/api/v3/moviefile",
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(movie_files.as_array().unwrap().len(), 0);

    // 2. REV4-013: /radarr/api/v3/history must NOT return TV import history.
    let (st, radarr_hist) = send_json(
        &app,
        Method::GET,
        "/radarr/api/v3/history",
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(radarr_hist["totalRecords"].as_u64().unwrap(), 0);

    let (st, sonarr_hist) = send_json(
        &app,
        Method::GET,
        "/sonarr/api/v3/history",
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(sonarr_hist["totalRecords"].as_u64().unwrap() >= 1);

    // 3. REV4-014: Library-scoped /command/{id} isolation.
    let (st, cmd) = send_json(
        &app,
        Method::POST,
        &format!("/arr/library/{}/api/v3/command", movie_lib.id.as_i64()),
        Some(&api_key),
        Some(json!({ "name": "RescanMovie" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cmd_id = cmd["id"].as_i64().unwrap();

    let (st, _) = send_json(
        &app,
        Method::GET,
        &format!("/arr/library/{}/api/v3/command/{cmd_id}", tv_lib.id.as_i64()),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 4. REV4-034: PUT /sonarr/api/v3/episode/monitor returns EpisodeResource[].
    let (st, mon_res) = send_json(
        &app,
        Method::PUT,
        "/sonarr/api/v3/episode/monitor",
        Some(&api_key),
        Some(json!({ "episodeIds": [ep_id.as_i64()], "monitored": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mon_arr = mon_res.as_array().expect("must return JSON array");
    assert_eq!(mon_arr.len(), 1);
    assert_eq!(mon_arr[0]["monitored"].as_bool(), Some(false));

    // 5. REV4-018: Custom Format SizeSpecification & QualityModifierSpecification round-trip.
    let (st, cf) = send_json(
        &app,
        Method::POST,
        "/radarr/api/v3/customformat",
        Some(&api_key),
        Some(json!({
            "name": "Remux Size Guard",
            "includeCustomFormatWhenRenaming": false,
            "specifications": [
                {
                    "name": "Remux Modifier",
                    "implementation": "QualityModifierSpecification",
                    "negate": false,
                    "required": true,
                    "fields": [{ "name": "value", "value": 5 }]
                },
                {
                    "name": "Size Range",
                    "implementation": "SizeSpecification",
                    "negate": false,
                    "required": true,
                    "fields": [
                        { "name": "min", "value": 10.5 },
                        { "name": "max", "value": 80.0 }
                    ]
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let specs = cf["specifications"].as_array().unwrap();
    assert_eq!(specs[0]["implementation"], "QualityModifierSpecification");
    assert_eq!(specs[0]["fields"][0]["value"], 5);
    assert_eq!(specs[1]["implementation"], "SizeSpecification");
    assert_eq!(specs[1]["fields"][0]["name"], "min");
    assert_eq!(specs[1]["fields"][0]["value"], 10.5);
    assert_eq!(specs[1]["fields"][1]["name"], "max");
    assert_eq!(specs[1]["fields"][1]["value"], 80.0);
}

#[tokio::test]
async fn batch1_security_auth_rbac_regressions() {
    let (_dir, runtime, app, _admin, _api_key) = boot_env().await;

    // 1. AUD-B1-001: POST /api/v1/auth/plex/poll must reject requests missing or mismatching marquee_plex_pin cookie.
    let res_no_cookie = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/plex/poll")
                .header("X-Requested-With", "Marquee")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"pin_id": 12345}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_no_cookie.status(), StatusCode::UNAUTHORIZED);

    let res_wrong_cookie = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/plex/poll")
                .header("X-Requested-With", "Marquee")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, "marquee_plex_pin=99999")
                .body(Body::from(r#"{"pin_id": 12345}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_wrong_cookie.status(), StatusCode::UNAUTHORIZED);

    // 2. AUD-B1-005: POST /api/v1/auth/change-password must be protected by auth_rate_limit_middleware.
    let (_p, session_tok) = runtime
        .auth
        .login_local("admin", "StrongPassword123!", None, None)
        .await
        .expect("login admin");
    let mut saw_rate_limit = false;
    for _ in 0..30 {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/auth/change-password")
                    .header("X-Requested-With", "Marquee")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, format!("marquee_session={session_tok}"))
                    .body(Body::from(
                        r#"{"current_password":"WrongPassword1!","new_password":"AnotherPassword1!"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        if res.status() == StatusCode::TOO_MANY_REQUESTS {
            saw_rate_limit = true;
            break;
        }
    }
    assert!(
        saw_rate_limit,
        "POST /api/v1/auth/change-password must be rate-limited"
    );

    // 3. AUD-B1-009: Root /healthz remains reachable when PUBLIC_URL has a subpath.
    let mut subpath_proxy = ProxyConfig::default();
    subpath_proxy.base_path = "/marquee".to_string();
    let subpath_app = build_router(runtime.clone(), subpath_proxy);

    let root_health = subpath_app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(root_health.status(), StatusCode::OK);

    let nested_health = subpath_app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/marquee/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(nested_health.status(), StatusCode::OK);
}

#[tokio::test]
async fn audit_logging_covers_iam_settings_integrations_deletes_and_security_rejections() {
    let (_dir, runtime, app, admin, api_key) = boot_env().await;

    // 1. IAM mutation records IP and User-Agent.
    let role_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/iam/roles")
                .header("x-api-key", &api_key)
                .header(header::USER_AGENT, "AuditTestAgent/1.0")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Auditor",
                        "description": "Read-only audit role",
                        "permissions": ["system.audit"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(role_resp.status(), StatusCode::CREATED);

    let iam_logs = runtime
        .iam
        .list_audit_logs(marquee_core::AuditLogFilter {
            event_type: Some("iam.role_created".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(iam_logs.items.len(), 1);
    assert_eq!(
        iam_logs.items[0].user_agent.as_deref(),
        Some("AuditTestAgent/1.0")
    );
    assert_eq!(
        iam_logs.items[0].user_id.as_deref(),
        Some(admin.user_id.to_string().as_str())
    );

    // 2. Auth settings update records settings.auth_updated without leaking client secret.
    let mut auth_cfg = runtime.settings.get_auth().await.unwrap().settings;
    auth_cfg.forward_auth.enabled = true;
    auth_cfg.forward_auth.auto_provision = true;
    let auth_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/settings/auth")
                .header("x-api-key", &api_key)
                .header(header::USER_AGENT, "AuditTestAgent/2.0")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "local_auth_enabled": auth_cfg.local_auth_enabled,
                        "session_lifetime_days": auth_cfg.session_lifetime_days,
                        "oidc": auth_cfg.oidc,
                        "plex": auth_cfg.plex,
                        "jellyfin": auth_cfg.jellyfin,
                        "forward_auth": auth_cfg.forward_auth,
                        "oidc_client_secret": "super-secret-oidc-value-never-log"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auth_resp.status(), StatusCode::OK);

    let settings_logs = runtime
        .iam
        .list_audit_logs(marquee_core::AuditLogFilter {
            event_type: Some("settings.auth_updated".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(settings_logs.items.len(), 1);
    assert_eq!(
        settings_logs.items[0].user_agent.as_deref(),
        Some("AuditTestAgent/2.0")
    );
    let details_str = settings_logs.items[0]
        .details
        .as_ref()
        .map(Value::to_string)
        .unwrap_or_default();
    assert!(
        !details_str.contains("super-secret-oidc-value-never-log"),
        "audit log must never persist plaintext secrets"
    );
    assert!(details_str.contains("\"oidc_secret_updated\":true"));

    // 1b. Forward-Auth auto-provisioning records IP and User-Agent on auth.auto_provisioned.
    let _ = runtime
        .external_auth
        .authenticate_forward_auth(
            "auto_user",
            Some("auto@example.com"),
            &[],
            Some("198.51.100.42".to_string()),
            Some("ProxyBrowser/3.0".to_string()),
        )
        .await
        .expect("forward auth auto-provision");
    let prov_logs = runtime
        .iam
        .list_audit_logs(marquee_core::AuditLogFilter {
            event_type: Some("auth.auto_provisioned".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(prov_logs.items.len(), 1);
    assert_eq!(
        prov_logs.items[0].ip_address.as_deref(),
        Some("198.51.100.42")
    );
    assert_eq!(
        prov_logs.items[0].user_agent.as_deref(),
        Some("ProxyBrowser/3.0")
    );

    // 2b. Integration create + delete records integration.notification_* without webhook secret.
    let notif_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/notifications")
                .header("x-api-key", &api_key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Ops Discord",
                        "channel_type": "discord",
                        "enabled": true,
                        "webhook_url": "https://discord.com/api/webhooks/123/secret-token-xyz"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(notif_resp.status(), StatusCode::CREATED);
    let notif_body: Value = serde_json::from_slice(
        &notif_resp.into_body().collect().await.unwrap().to_bytes(),
    )
    .unwrap();
    let notif_id = notif_body["id"].as_str().unwrap();

    let notif_del = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/notifications/{notif_id}"))
                .header("x-api-key", &api_key)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(notif_del.status(), StatusCode::NO_CONTENT);

    let integ_logs = runtime
        .iam
        .list_audit_logs(marquee_core::AuditLogFilter {
            event_type: Some("integration.".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    let integ_types: Vec<&str> = integ_logs
        .items
        .iter()
        .map(|l| l.event_type.as_str())
        .collect();
    assert!(integ_types.contains(&"integration.notification_created"));
    assert!(integ_types.contains(&"integration.notification_deleted"));
    for ev in &integ_logs.items {
        let s = ev.details.as_ref().map(Value::to_string).unwrap_or_default();
        assert!(!s.contains("secret-token-xyz"));
    }

    // 3. Destructive library deletion records library.deleted.
    let lib = runtime
        .libraries
        .create(CreateLibraryInput {
            name: "Temp Movies".to_string(),
            media_type: MediaType::Movie,
            root_folders: vec![],
            default_quality_profile_id: None,
            scan_quality_profile_mode: ScanProfileMode::None,
            scan_quality_profile_id: None,
            default_monitor_preset: MonitorPreset::All,
            default_minimum_availability: MinimumAvailability::Released,
            default_use_season_folders: false,
            monitor_on_scan: true,
            enabled: true,
            default_tag_ids: vec![],
        })
        .await
        .unwrap();
    let lib_del = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/libraries/{}", lib.id.as_i64()))
                .header("x-api-key", &api_key)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lib_del.status(), StatusCode::NO_CONTENT);

    let lib_logs = runtime
        .iam
        .list_audit_logs(marquee_core::AuditLogFilter {
            event_type: Some("library.deleted".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(lib_logs.items.len(), 1);

    // 4a. CSRF rejection records security.csrf_rejected and is rate-limited on flood (burst 3).
    for _ in 0..8 {
        let csrf_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/auth/logout")
                    .header(header::USER_AGENT, "CsrfFlood/1.0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(csrf_resp.status(), StatusCode::FORBIDDEN);
    }
    let csrf_logs = runtime
        .iam
        .list_audit_logs(marquee_core::AuditLogFilter {
            event_type: Some("security.csrf_rejected".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        (1..=3).contains(&csrf_logs.items.len()),
        "expected 1..=3 rate-limited CSRF audit entries, got {}",
        csrf_logs.items.len()
    );

    // 4b. RBAC 403 denial records security.permission_denied with actor user_id.
    let (_summary, scoped_key) = runtime
        .auth
        .create_api_key(
            admin.user_id,
            "ReadOnly",
            Some(vec!["library.view".to_string()]),
        )
        .await
        .unwrap();
    let denied_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/v1/iam/users")
                .header("x-api-key", &scoped_key)
                .header(header::USER_AGENT, "ScopedClient/1.0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied_resp.status(), StatusCode::FORBIDDEN);

    let perm_logs = runtime
        .iam
        .list_audit_logs(marquee_core::AuditLogFilter {
            event_type: Some("security.permission_denied".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(perm_logs.items.len(), 1);
    assert_eq!(
        perm_logs.items[0].user_id.as_deref(),
        Some(admin.user_id.to_string().as_str())
    );
    assert_eq!(
        perm_logs.items[0].user_agent.as_deref(),
        Some("ScopedClient/1.0")
    );

    // 4c. Auth rate-limit trigger records security.rate_limited.
    let mut saw_429 = false;
    for _ in 0..15 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/auth/login")
                    .header("x-requested-with", "Marquee")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "username": "nobody", "password": "wrong" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            saw_429 = true;
            break;
        }
    }
    assert!(saw_429, "expected auth rate limiter to return 429");

    let rl_logs = runtime
        .iam
        .list_audit_logs(marquee_core::AuditLogFilter {
            event_type: Some("security.rate_limited".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(rl_logs.items.len(), 1);
}

#[tokio::test]
async fn proxy_live_reload_and_forward_auth_group_mapping() {
    use axum::extract::ConnectInfo;
    use std::net::SocketAddr;

    let (_dir, runtime, app, _admin, api_key) = boot_env().await;

    // 1. Obtain a cookie session for admin.
    let (_principal, raw_token) = runtime
        .auth
        .login_local("admin", "StrongPassword123!", None, None)
        .await
        .expect("login_local");

    // Before setting public_url, a cookie-authenticated mutation with Origin: https://marquee.kmartel.com
    // is rejected as cross-origin by csrf_guard_middleware.
    let mut pre_req = Request::builder()
        .method(Method::PUT)
        .uri("/api/v1/settings/general")
        .header(header::HOST, "127.0.0.1:9898")
        .header(header::ORIGIN, "https://marquee.kmartel.com")
        .header("X-Requested-With", "Marquee")
        .header(header::COOKIE, format!("marquee_v2_session={raw_token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"instance_name":"Marquee"}"#))
        .unwrap();
    pre_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 44444))));
    let pre_res = app.clone().oneshot(pre_req).await.unwrap();
    assert_eq!(pre_res.status(), StatusCode::FORBIDDEN);

    // 2. Save public_url + trusted_proxies via PUT /api/v1/settings/general (using API key).
    let (save_status, _) = send_json(
        &app,
        Method::PUT,
        "/api/v1/settings/general",
        Some(&api_key),
        Some(json!({
            "instance_name": "Marquee",
            "public_url": "https://marquee.kmartel.com",
            "trusted_proxies": ["127.0.0.1/32"],
            "frame_ancestors": "'self'",
            "timezone": "UTC",
            "language": "en",
            "log_level": "info",
            "analytics_enabled": false
        })),
    )
    .await;
    assert_eq!(save_status, StatusCode::OK);

    // 3. Without restarting, the same cookie-authenticated mutation with Origin: https://marquee.kmartel.com
    // must now succeed because ProxyConfigHandle live-reloaded immediately!
    let mut post_req = Request::builder()
        .method(Method::PUT)
        .uri("/api/v1/settings/general")
        .header(header::HOST, "127.0.0.1:9898")
        .header(header::ORIGIN, "https://marquee.kmartel.com")
        .header("X-Requested-With", "Marquee")
        .header(header::COOKIE, format!("marquee_v2_session={raw_token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "instance_name": "Marquee Live",
                "public_url": "https://marquee.kmartel.com",
                "trusted_proxies": ["127.0.0.1/32"],
                "frame_ancestors": "'self'",
                "timezone": "UTC",
                "language": "en",
                "log_level": "info",
                "analytics_enabled": false
            })
            .to_string(),
        ))
        .unwrap();
    post_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 44445))));
    let post_res = app.clone().oneshot(post_req).await.unwrap();
    assert_eq!(post_res.status(), StatusCode::OK);

    // 4. Configure Forward-Auth with Authentik preset + pipe-delimited groups_header + group_role_map.
    let (get_auth_status, mut auth_payload) = send_json(
        &app,
        Method::GET,
        "/api/v1/settings/auth",
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(get_auth_status, StatusCode::OK);
    auth_payload["forward_auth"] = json!({
        "enabled": true,
        "preset": "authentik",
        "user_header": "X-authentik-username",
        "email_header": "X-authentik-email",
        "groups_header": "X-authentik-groups",
        "group_delimiter": "|",
        "auto_provision": true,
        "default_role": "Viewer",
        "group_role_map": {
            "marquee-admins": "Admin"
        }
    });
    let (auth_save_status, auth_saved) = send_json(
        &app,
        Method::PUT,
        "/api/v1/settings/auth",
        Some(&api_key),
        Some(auth_payload),
    )
    .await;
    assert_eq!(auth_save_status, StatusCode::OK, "PUT /settings/auth failed: {auth_saved}");
    assert_eq!(auth_saved["trusted_proxies_configured"], json!(true));

    // Forward-Auth from trusted proxy IP 127.0.0.1 with X-authentik-groups: users|marquee-admins
    // must auto-provision the user with the mapped Admin role!
    let mut fa_req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/forward")
        .header("X-Requested-With", "Marquee")
        .header("X-authentik-username", "alice")
        .header("X-authentik-email", "alice@example.com")
        .header("X-authentik-groups", "users|marquee-admins")
        .body(Body::empty())
        .unwrap();
    fa_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 44446))));
    let fa_res = app.clone().oneshot(fa_req).await.unwrap();
    assert_eq!(fa_res.status(), StatusCode::OK);
    let fa_bytes = axum::body::to_bytes(fa_res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let fa_json: serde_json::Value = serde_json::from_slice(&fa_bytes).unwrap();
    assert_eq!(fa_json["username"], json!("alice"));
    assert_eq!(fa_json["roles"], json!(["Admin"]));

    // Forward-Auth from an untrusted peer IP must be rejected with 403.
    let mut untrusted_req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/forward")
        .header("X-Requested-With", "Marquee")
        .header("X-authentik-username", "mallory")
        .body(Body::empty())
        .unwrap();
    untrusted_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([198, 51, 100, 9], 44447))));
    let untrusted_res = app.clone().oneshot(untrusted_req).await.unwrap();
    assert_eq!(untrusted_res.status(), StatusCode::FORBIDDEN);

    // 5. Tailscale Serve preset over IPv6 loopback (::1) + Tailscale-User-Login.
    let (ts_gen_status, _) = send_json(
        &app,
        Method::PUT,
        "/api/v1/settings/general",
        Some(&api_key),
        Some(json!({
            "instance_name": "Marquee",
            "public_url": "https://box.tail1234.ts.net",
            "trusted_proxies": ["127.0.0.1/32", "::1/128", "172.16.0.0/12", "100.64.0.0/10"],
            "frame_ancestors": "'self'",
            "timezone": "UTC",
            "language": "en",
            "log_level": "info",
            "analytics_enabled": false
        })),
    )
    .await;
    assert_eq!(ts_gen_status, StatusCode::OK);

    let (_, mut ts_auth) = send_json(
        &app,
        Method::GET,
        "/api/v1/settings/auth",
        Some(&api_key),
        None,
    )
    .await;
    ts_auth["forward_auth"] = json!({
        "enabled": true,
        "preset": "tailscale",
        "user_header": "Tailscale-User-Login",
        "email_header": "Tailscale-User-Login",
        "groups_header": "",
        "group_delimiter": ",",
        "auto_provision": true,
        "default_role": "User",
        "group_role_map": {}
    });
    let (ts_save_status, _) = send_json(
        &app,
        Method::PUT,
        "/api/v1/settings/auth",
        Some(&api_key),
        Some(ts_auth),
    )
    .await;
    assert_eq!(ts_save_status, StatusCode::OK);

    let mut ts_req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/forward")
        .header("X-Requested-With", "Marquee")
        .header("X-Forwarded-Proto", "https")
        .header("Tailscale-User-Login", "bob@example.com")
        .body(Body::empty())
        .unwrap();
    ts_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 44448))));
    let ts_res = app.clone().oneshot(ts_req).await.unwrap();
    assert_eq!(ts_res.status(), StatusCode::OK);
    let ts_cookie = ts_res
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ts_cookie.contains("Secure"),
        "HTTPS proxy request must set Secure session cookie: {ts_cookie}"
    );
    let ts_bytes = axum::body::to_bytes(ts_res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let ts_json: serde_json::Value = serde_json::from_slice(&ts_bytes).unwrap();
    assert_eq!(ts_json["username"], json!("bob@example.com"));
    assert_eq!(ts_json["roles"], json!(["User"]));

    // 6. Cloudflare Access preset (Cf-Access-Authenticated-User-Email).
    let (_, mut cf_auth) = send_json(
        &app,
        Method::GET,
        "/api/v1/settings/auth",
        Some(&api_key),
        None,
    )
    .await;
    cf_auth["forward_auth"] = json!({
        "enabled": true,
        "preset": "cloudflare",
        "user_header": "Cf-Access-Authenticated-User-Email",
        "email_header": "Cf-Access-Authenticated-User-Email",
        "groups_header": "",
        "group_delimiter": ",",
        "auto_provision": true,
        "default_role": "Viewer",
        "group_role_map": {}
    });
    let (cf_save_status, _) = send_json(
        &app,
        Method::PUT,
        "/api/v1/settings/auth",
        Some(&api_key),
        Some(cf_auth),
    )
    .await;
    assert_eq!(cf_save_status, StatusCode::OK);

    let mut cf_req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/forward")
        .header("X-Requested-With", "Marquee")
        .header("X-Forwarded-Proto", "https")
        .header("Cf-Access-Authenticated-User-Email", "carol@example.com")
        .body(Body::empty())
        .unwrap();
    cf_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([172, 18, 0, 5], 44449))));
    let cf_res = app.clone().oneshot(cf_req).await.unwrap();
    assert_eq!(cf_res.status(), StatusCode::OK);
    let cf_bytes = axum::body::to_bytes(cf_res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let cf_json: serde_json::Value = serde_json::from_slice(&cf_bytes).unwrap();
    assert_eq!(cf_json["username"], json!("carol@example.com"));
    assert_eq!(cf_json["roles"], json!(["Viewer"]));
}

#[tokio::test]
async fn live_proxy_settings_reload_unblocks_reverse_proxy_origin_and_headers() {
    use axum::extract::ConnectInfo;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    let (_dir, runtime, app, _admin, _api_key) = boot_env().await;

    let (_principal, session_token) = runtime
        .auth
        .login_local("admin", "StrongPassword123!", None, None)
        .await
        .expect("login_local");
    let cookie_header = format!("marquee_v2_session={session_token}");
    let proxy_peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(172, 18, 0, 5)), 54321);

    // 1. Before saving reverse-proxy settings, a cookie-authenticated mutation from
    //    https://marquee.kmartel.com behind an untrusted Pangolin proxy is rejected with 403.
    let mut blocked_req = Request::builder()
        .method(Method::PUT)
        .uri("/api/v1/settings/general")
        .header("cookie", &cookie_header)
        .header("x-requested-with", "Marquee")
        .header("origin", "https://marquee.kmartel.com")
        .header("host", "marquee.kmartel.com")
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-host", "marquee.kmartel.com")
        .header("x-forwarded-for", "203.0.113.42")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "instance_name": "Marquee",
                "public_url": "https://marquee.kmartel.com",
                "trusted_proxies": ["172.16.0.0/12"],
                "frame_ancestors": "'self'",
                "timezone": "UTC",
                "language": "en",
                "log_level": "info",
                "analytics_enabled": false
            }))
            .unwrap(),
        ))
        .unwrap();
    blocked_req
        .extensions_mut()
        .insert(ConnectInfo(proxy_peer));
    let blocked_res = app.clone().oneshot(blocked_req).await.unwrap();
    assert_eq!(blocked_res.status(), StatusCode::FORBIDDEN);

    // 2. Save Public URL + Trusted Proxies + CSP frame-ancestors from LAN (same-origin http).
    let mut save_req = Request::builder()
        .method(Method::PUT)
        .uri("/api/v1/settings/general")
        .header("cookie", &cookie_header)
        .header("x-requested-with", "Marquee")
        .header("origin", "http://192.168.1.10:9898")
        .header("host", "192.168.1.10:9898")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "instance_name": "Marquee",
                "public_url": "https://marquee.kmartel.com",
                "trusted_proxies": ["127.0.0.1/32", "172.16.0.0/12"],
                "frame_ancestors": "'self' https://home.kmartel.com",
                "timezone": "UTC",
                "language": "en",
                "log_level": "info",
                "analytics_enabled": false
            }))
            .unwrap(),
        ))
        .unwrap();
    save_req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
        44444,
    )));
    let save_res = app.clone().oneshot(save_req).await.unwrap();
    assert_eq!(save_res.status(), StatusCode::OK);

    // 3. Immediately (no restart), the exact same reverse-proxied mutation succeeds,
    //    recognizes HTTPS + trusted proxy, and emits the updated CSP frame-ancestors.
    let mut allowed_req = Request::builder()
        .method(Method::PUT)
        .uri("/api/v1/settings/general")
        .header("cookie", &cookie_header)
        .header("x-requested-with", "Marquee")
        .header("origin", "https://marquee.kmartel.com")
        .header("host", "marquee.kmartel.com")
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-host", "marquee.kmartel.com")
        .header("x-forwarded-for", "203.0.113.42")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "instance_name": "Marquee Live",
                "public_url": "https://marquee.kmartel.com",
                "trusted_proxies": ["127.0.0.1/32", "172.16.0.0/12"],
                "frame_ancestors": "'self' https://home.kmartel.com",
                "timezone": "UTC",
                "language": "en",
                "log_level": "info",
                "analytics_enabled": false
            }))
            .unwrap(),
        ))
        .unwrap();
    allowed_req
        .extensions_mut()
        .insert(ConnectInfo(proxy_peer));
    let allowed_res = app.clone().oneshot(allowed_req).await.unwrap();
    assert_eq!(allowed_res.status(), StatusCode::OK);
    let csp = allowed_res
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        csp.contains("frame-ancestors 'self' https://home.kmartel.com"),
        "expected updated CSP frame-ancestors, got: {csp}"
    );

    // 4. Diagnostics immediately reflect the trusted proxy, HTTPS, client IP, and live config.
    let mut diag_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/settings/general/proxy-diagnostics")
        .header("cookie", &cookie_header)
        .header("host", "marquee.kmartel.com")
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-host", "marquee.kmartel.com")
        .header("x-forwarded-for", "203.0.113.42")
        .body(Body::empty())
        .unwrap();
    diag_req.extensions_mut().insert(ConnectInfo(proxy_peer));
    let diag_res = app.clone().oneshot(diag_req).await.unwrap();
    assert_eq!(diag_res.status(), StatusCode::OK);
    let diag_body = axum::body::to_bytes(diag_res.into_body(), 64 * 1024)
        .await
        .unwrap();
    let diag_json: Value = serde_json::from_slice(&diag_body).unwrap();
    assert_eq!(diag_json["matched_trusted_proxy"], true);
    assert_eq!(diag_json["is_https"], true);
    assert_eq!(diag_json["effective_client_ip"], "203.0.113.42");
    assert_eq!(diag_json["effective_origin"], "https://marquee.kmartel.com");
    assert_eq!(diag_json["active_public_url"], "https://marquee.kmartel.com");
    assert_eq!(diag_json["mounted_base_path"], "");
    assert_eq!(diag_json["active_base_path"], "");

    // 5. Invalid trusted proxy CIDR and wildcard frame_ancestors are rejected with 400.
    let mut bad_cidr_req = Request::builder()
        .method(Method::PUT)
        .uri("/api/v1/settings/general")
        .header("cookie", &cookie_header)
        .header("x-requested-with", "Marquee")
        .header("origin", "https://marquee.kmartel.com")
        .header("host", "marquee.kmartel.com")
        .header("x-forwarded-proto", "https")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "instance_name": "Marquee Live",
                "public_url": "https://marquee.kmartel.com",
                "trusted_proxies": ["not-a-cidr"],
                "frame_ancestors": "'self'",
                "timezone": "UTC",
                "language": "en",
                "log_level": "info",
                "analytics_enabled": false
            }))
            .unwrap(),
        ))
        .unwrap();
    bad_cidr_req
        .extensions_mut()
        .insert(ConnectInfo(proxy_peer));
    let bad_cidr_res = app.clone().oneshot(bad_cidr_req).await.unwrap();
    assert_eq!(bad_cidr_res.status(), StatusCode::BAD_REQUEST);

    let mut wildcard_csp_req = Request::builder()
        .method(Method::PUT)
        .uri("/api/v1/settings/general")
        .header("cookie", &cookie_header)
        .header("x-requested-with", "Marquee")
        .header("origin", "https://marquee.kmartel.com")
        .header("host", "marquee.kmartel.com")
        .header("x-forwarded-proto", "https")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "instance_name": "Marquee Live",
                "public_url": "https://marquee.kmartel.com",
                "trusted_proxies": ["172.16.0.0/12"],
                "frame_ancestors": "*",
                "timezone": "UTC",
                "language": "en",
                "log_level": "info",
                "analytics_enabled": false
            }))
            .unwrap(),
        ))
        .unwrap();
    wildcard_csp_req
        .extensions_mut()
        .insert(ConnectInfo(proxy_peer));
    let wildcard_csp_res = app.clone().oneshot(wildcard_csp_req).await.unwrap();
    assert_eq!(wildcard_csp_res.status(), StatusCode::BAD_REQUEST);
}


