use std::sync::Arc;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

use marquee_core::{AppRuntime, SecretKey};
use marquee_db::DbPools;
use marquee_server::{ProxyConfig, build_router};

async fn test_app() -> (TempDir, axum::Router) {
    let dir = TempDir::new().expect("temp dir");
    let db_path = dir.path().join("server_smoke.sqlite");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let db = DbPools::connect_and_migrate(&url)
        .await
        .expect("connect and migrate");
    let runtime = Arc::new(AppRuntime::new(db, Arc::new(SecretKey::ephemeral_for_tests())));
    (dir, build_router(runtime, ProxyConfig::default()))
}

async fn get_json(app: &axum::Router, uri: &str) -> (StatusCode, Value) {
    let res = app
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&bytes).expect("valid json body");
    (status, json)
}

#[tokio::test]
async fn health_openapi_and_arr_discovery_smoke() {
    let (_dir, app) = test_app().await;

    let (status, healthz) = get_json(&app, "/healthz").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(healthz["status"], "ok");
    assert_eq!(healthz["database"]["engine"], "sqlite");
    assert_eq!(healthz["database"]["status"], "ok");

    let (status, api_health) = get_json(&app, "/api/v1/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(api_health["status"], "ok");

    let (status, openapi) = get_json(&app, "/api/v1/openapi.json").await;
    assert_eq!(status, StatusCode::OK);
    assert!(openapi["openapi"].as_str().is_some());
    assert!(openapi["paths"]["/api/v1/health"]["get"].is_object());

    for arr_info_uri in ["/api", "/radarr/api", "/sonarr/api", "/arr/library/1/api"] {
        let (status, body) = get_json(&app, arr_info_uri).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["current"], "v3");
        assert_eq!(body["deprecated"], serde_json::json!([]));
    }

    // Arr v3 /system/status must fail closed without a valid API key across all mounts.
    for protected_uri in [
        "/api/v3/system/status",
        "/radarr/api/v3/system/status",
        "/sonarr/api/v3/system/status",
        "/arr/library/1/api/v3/system/status",
    ] {
        let (status, _) = get_json(&app, protected_uri).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
