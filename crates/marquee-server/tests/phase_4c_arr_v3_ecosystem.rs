use std::sync::Arc;

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use marquee_core::{
    AppRuntime, CreateLibraryInput, ImportFileRequest, ImportMode, SecretKey, SetupRequest,
    UpsertEpisodeInput, UpsertSeasonInput,
};
use marquee_db::DbPools;
use marquee_domain::naming::MediaManagementConfig;
use marquee_domain::{MediaType, MinimumAvailability, MonitorPreset, ScanProfileMode, VersionTargetId};
use marquee_integrations::HttpClientFactory;
use marquee_server::{ProxyConfig, build_router};

async fn boot_arr_env() -> (TempDir, Arc<AppRuntime>, axum::Router, String) {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("phase4c.sqlite");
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
                email: None,
                password: "StrongPassword123!".to_string(),
            },
            None,
            None,
        )
        .await
        .expect("initial setup");
    let (_, api_key) = runtime
        .auth
        .create_api_key(admin.user_id, "Arr Ecosystem Key", None)
        .await
        .expect("create api key");

    let app = build_router(runtime.clone(), ProxyConfig::default());
    (dir, runtime, app, api_key)
}

async fn arr_req(
    app: &axum::Router,
    method: Method,
    uri: &str,
    api_key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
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
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

#[tokio::test]
async fn recyclarr_profilarr_quality_and_config_parity() {
    let (_dir, _rt, app, api_key) = boot_arr_env().await;

    // 1. System status across Radarr & Sonarr mounts (both header and ?apikey= query auth)
    let (st, radarr_status) = arr_req(
        &app,
        Method::GET,
        "/radarr/api/v3/system/status",
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(radarr_status["appName"], "Radarr");

    let (st, sonarr_status) = arr_req(
        &app,
        Method::GET,
        &format!("/sonarr/api/v3/system/status?apikey={api_key}"),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sonarr_status["appName"], "Sonarr");

    // 2. Custom Format schema + CRUD
    let (st, schema) = arr_req(
        &app,
        Method::GET,
        "/radarr/api/v3/customformat/schema",
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!schema.as_array().unwrap().is_empty());

    let (st, cf) = arr_req(
        &app,
        Method::POST,
        "/radarr/api/v3/customformat",
        Some(&api_key),
        Some(json!({
            "name": "DV HDR10",
            "includeCustomFormatWhenRenaming": true,
            "specifications": [
                {
                    "name": "Dolby Vision",
                    "implementation": "ReleaseTitleSpecification",
                    "negate": false,
                    "required": true,
                    "fields": [{ "name": "value", "value": "(?i)\\bDV\\b" }]
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cf_id = cf["id"].as_i64().unwrap();

    // 3. Quality Profile CRUD referencing the custom format
    let (st, qp) = arr_req(
        &app,
        Method::POST,
        "/radarr/api/v3/qualityprofile",
        Some(&api_key),
        Some(json!({
            "name": "TRaSH 4K Remux",
            "upgradeAllowed": true,
            "cutoff": 1,
            "minFormatScore": 0,
            "cutoffFormatScore": 1000,
            "items": [
                { "quality": { "id": 3, "name": "WEBDL-2160p" }, "allowed": true, "items": [] },
                { "quality": { "id": 1, "name": "Remux-2160p" }, "allowed": true, "items": [] }
            ],
            "formatItems": [
                { "format": cf_id, "name": "DV HDR10", "score": 500 }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let qp_id = qp["id"].as_i64().unwrap();

    let (st, qp_get) = arr_req(
        &app,
        Method::GET,
        &format!("/radarr/api/v3/qualityprofile/{qp_id}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(qp_get["name"], "TRaSH 4K Remux");
    let scored_cf = qp_get["formatItems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["format"].as_i64() == Some(cf_id))
        .unwrap();
    assert_eq!(scored_cf["score"], 500);

    // 4. Quality definitions + Tags + Delay/Release profiles + Naming/MediaManagement + Parse
    let (st, defs) = arr_req(
        &app,
        Method::GET,
        "/radarr/api/v3/qualitydefinition",
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!defs.as_array().unwrap().is_empty());

    let (st, tag) = arr_req(
        &app,
        Method::POST,
        "/radarr/api/v3/tag",
        Some(&api_key),
        Some(json!({ "label": "uhd" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tag_id = tag["id"].as_i64().unwrap();

    let (st, dp) = arr_req(
        &app,
        Method::POST,
        "/radarr/api/v3/delayprofile",
        Some(&api_key),
        Some(json!({
            "preferredProtocol": "usenet",
            "usenetDelay": 0,
            "torrentDelay": 120,
            "bypassIfHighestQuality": true,
            "tags": [tag_id]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(dp["torrentDelay"], 120);

    let (st, rp) = arr_req(
        &app,
        Method::POST,
        "/sonarr/api/v3/releaseprofile",
        Some(&api_key),
        Some(json!({
            "name": "No CAM",
            "enabled": true,
            "required": [],
            "ignored": ["CAM", "TS"],
            "tags": [tag_id]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(rp["name"], "No CAM");

    let (st, naming) = arr_req(
        &app,
        Method::PUT,
        "/radarr/api/v3/config/naming",
        Some(&api_key),
        Some(json!({ "renameMovies": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(naming["renameMovies"], true);

    let (st, parsed) = arr_req(
        &app,
        Method::GET,
        "/sonarr/api/v3/parse?title=Severance.S01E05.1080p.WEB-DL.DDP5.1.H.264-NTb",
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(parsed["parsedEpisodeInfo"]["seasonNumber"], 1);
    assert_eq!(parsed["parsedEpisodeInfo"]["episodeNumbers"], json!([5]));
}

#[tokio::test]
async fn seerr_bazarr_maintainerr_library_scoped_multi_version_and_commands() {
    let (dir, runtime, app, api_key) = boot_arr_env().await;

    let root_1080 = dir.path().join("movies_1080p");
    let root_4k = dir.path().join("movies_4k");
    let root_tv = dir.path().join("tv");
    std::fs::create_dir_all(&root_1080).unwrap();
    std::fs::create_dir_all(&root_4k).unwrap();
    std::fs::create_dir_all(&root_tv).unwrap();

    let lib_1080 = runtime
        .libraries
        .create(CreateLibraryInput {
            name: "Movies 1080p".to_string(),
            media_type: MediaType::Movie,
            default_quality_profile_id: None,
            scan_quality_profile_mode: ScanProfileMode::None,
            scan_quality_profile_id: None,
            default_monitor_preset: MonitorPreset::All,
            default_minimum_availability: MinimumAvailability::Released,
            default_use_season_folders: false,
            monitor_on_scan: true,
            enabled: true,
            root_folders: vec![root_1080.to_string_lossy().to_string()],
            default_tag_ids: vec![],
        })
        .await
        .unwrap();

    let lib_4k = runtime
        .libraries
        .create(CreateLibraryInput {
            name: "Movies 4K".to_string(),
            media_type: MediaType::Movie,
            default_quality_profile_id: None,
            scan_quality_profile_mode: ScanProfileMode::None,
            scan_quality_profile_id: None,
            default_monitor_preset: MonitorPreset::All,
            default_minimum_availability: MinimumAvailability::Released,
            default_use_season_folders: false,
            monitor_on_scan: true,
            enabled: true,
            root_folders: vec![root_4k.to_string_lossy().to_string()],
            default_tag_ids: vec![],
        })
        .await
        .unwrap();

    let lib_tv = runtime
        .libraries
        .create(CreateLibraryInput {
            name: "TV Shows".to_string(),
            media_type: MediaType::Series,
            default_quality_profile_id: None,
            scan_quality_profile_mode: ScanProfileMode::None,
            scan_quality_profile_id: None,
            default_monitor_preset: MonitorPreset::All,
            default_minimum_availability: MinimumAvailability::Released,
            default_use_season_folders: true,
            monitor_on_scan: true,
            enabled: true,
            root_folders: vec![root_tv.to_string_lossy().to_string()],
            default_tag_ids: vec![],
        })
        .await
        .unwrap();

    let base_1080 = format!("/arr/library/{}/api/v3", lib_1080.id.as_i64());
    let base_4k = format!("/arr/library/{}/api/v3", lib_4k.id.as_i64());
    let base_tv = format!("/arr/library/{}/api/v3", lib_tv.id.as_i64());

    // 1. Dynamic library-scoped appName and root folders
    let (st, st_4k) = arr_req(
        &app,
        Method::GET,
        &format!("{base_4k}/system/status"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(st_4k["appName"], "Radarr");

    let (st, st_tv) = arr_req(
        &app,
        Method::GET,
        &format!("{base_tv}/system/status"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(st_tv["appName"], "Sonarr");

    let (st, rfs_4k) = arr_req(
        &app,
        Method::GET,
        &format!("{base_4k}/rootfolder"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rfs_4k.as_array().unwrap().len(), 1);
    assert_eq!(rfs_4k[0]["path"], root_4k.to_string_lossy().as_ref());

    // 2. Add the SAME movie (Dune, tmdbId 438631) to both 1080p and 4K library-scoped endpoints
    let (st, m_1080) = arr_req(
        &app,
        Method::POST,
        &format!("{base_1080}/movie"),
        Some(&api_key),
        Some(json!({
            "title": "Dune",
            "year": 2021,
            "tmdbId": 438631,
            "monitored": true,
            "rootFolderPath": root_1080.to_string_lossy()
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let id_1080 = m_1080["id"].as_i64().unwrap();

    let (st, m_4k) = arr_req(
        &app,
        Method::POST,
        &format!("{base_4k}/movie"),
        Some(&api_key),
        Some(json!({
            "title": "Dune",
            "year": 2021,
            "tmdbId": 438631,
            "monitored": true,
            "rootFolderPath": root_4k.to_string_lossy()
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let id_4k = m_4k["id"].as_i64().unwrap();
    assert_ne!(id_1080, id_4k);

    // 3. Strict library isolation: 1080p scope sees ONLY id_1080 and gets 404 for id_4k
    let (st, list_1080) = arr_req(
        &app,
        Method::GET,
        &format!("{base_1080}/movie"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list_1080.as_array().unwrap().len(), 1);
    assert_eq!(list_1080[0]["id"], id_1080);

    let (st, _) = arr_req(
        &app,
        Method::GET,
        &format!("{base_1080}/movie/{id_4k}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 4. Import a file into 1080p target & verify /moviefile for Bazarr
    let src = dir.path().join("Dune.2021.1080p.BluRay.x264.mkv");
    std::fs::write(&src, vec![0u8; 2048]).unwrap();
    let imp = runtime
        .importer
        .import_file(ImportFileRequest {
            source_path: src,
            version_target_id: VersionTargetId::new(id_1080),
            episode_ids: vec![],
            mode: ImportMode::Copy,
            replace_existing: true,
            tracked_download_id: None,
            source_title: Some("Dune.2021.1080p.BluRay.x264".to_string()),
            protocol: None,
            indexer_name: None,
            download_client_name: None,
        })
        .await
        .expect("import movie");

    let (st, mfiles) = arr_req(
        &app,
        Method::GET,
        &format!("{base_1080}/moviefile?movieId={id_1080}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mfiles.as_array().unwrap().len(), 1);
    assert_eq!(mfiles[0]["id"], imp.media_file.id.as_i64());

    // 5. Maintainerr delete on 4K scope leaves 1080p intact
    let (st, _) = arr_req(
        &app,
        Method::DELETE,
        &format!("{base_4k}/movie/{id_4k}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, still_there) = arr_req(
        &app,
        Method::GET,
        &format!("{base_1080}/movie/{id_1080}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(still_there["hasFile"], true);

    // 6. Sonarr series + episodes + episode monitor + languages
    let (st, series) = arr_req(
        &app,
        Method::POST,
        "/sonarr/api/v3/series",
        Some(&api_key),
        Some(json!({
            "title": "Severance",
            "year": 2022,
            "tvdbId": 371980,
            "monitored": true,
            "rootFolderPath": root_tv.to_string_lossy()
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let series_id = series["id"].as_i64().unwrap();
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
                    runtime_mins: Some(55),
                }],
            }],
            Some(&runtime.quality),
        )
        .await
        .unwrap();

    let (st, eps) = arr_req(
        &app,
        Method::GET,
        &format!("/sonarr/api/v3/episode?seriesId={series_id}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(eps.as_array().unwrap().len(), 1);
    let ep_id = eps[0]["id"].as_i64().unwrap();

    let (st, _) = arr_req(
        &app,
        Method::PUT,
        "/sonarr/api/v3/episode/monitor",
        Some(&api_key),
        Some(json!({
            "seriesId": series_id,
            "episodeIds": [ep_id],
            "monitored": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, eps_after) = arr_req(
        &app,
        Method::GET,
        &format!("/sonarr/api/v3/episode?seriesId={series_id}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(eps_after[0]["monitored"], false);

    // 7. Persistent /command backed by JobEngine + queue/wanted/history/calendar/health
    let (st, cmd) = arr_req(
        &app,
        Method::POST,
        "/radarr/api/v3/command",
        Some(&api_key),
        Some(json!({ "name": "RssSync" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cmd_id = cmd["id"].as_i64().unwrap();
    assert_eq!(cmd["status"], "queued");

    let (st, cmd_get) = arr_req(
        &app,
        Method::GET,
        &format!("/radarr/api/v3/command/{cmd_id}"),
        Some(&api_key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cmd_get["name"], "RssSync");

    for endpoint in [
        "/radarr/api/v3/queue",
        "/radarr/api/v3/queue/details",
        "/radarr/api/v3/queue/status",
        "/radarr/api/v3/calendar",
        "/radarr/api/v3/history",
        "/radarr/api/v3/wanted/missing",
        "/radarr/api/v3/wanted/cutoff",
        "/radarr/api/v3/health",
        "/radarr/api/v3/diskspace",
        "/sonarr/api/v3/language",
        "/sonarr/api/v3/languageprofile",
    ] {
        let (st, _) = arr_req(&app, Method::GET, endpoint, Some(&api_key), None).await;
        assert_eq!(st, StatusCode::OK, "Expected 200 OK for GET {endpoint}");
    }
}
