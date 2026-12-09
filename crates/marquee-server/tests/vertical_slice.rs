use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use marquee_core::{AppRuntime, SecretKey};
use marquee_db::DbPools;
use marquee_server::{ProxyConfig, build_router};

async fn test_env() -> (TempDir, Arc<AppRuntime>, axum::Router) {
    let dir = TempDir::new().expect("temp dir");
    let db_path = dir.path().join("vertical_slice.sqlite");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let db = DbPools::connect_and_migrate(&url)
        .await
        .expect("connect and migrate");
    let runtime = Arc::new(AppRuntime::new(db, Arc::new(SecretKey::ephemeral_for_tests())));
    let app = build_router(runtime.clone(), ProxyConfig::default());
    (dir, runtime, app)
}

async fn send(
    app: &axum::Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let req_body = if let Some(b) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(serde_json::to_vec(&b).unwrap())
    } else {
        Body::empty()
    };

    let res = app.clone().oneshot(builder.body(req_body).unwrap()).await.unwrap();
    let status = res.status();
    let set_cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).to_string());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, set_cookie, json)
}

#[tokio::test]
async fn vertical_slice_auth_csrf_tags_libraries_and_jobs() {
    let (_dir, runtime, app) = test_env().await;

    // 1. Unauthenticated checks
    let (status, _, auth_status) =
        send(&app, Method::GET, "/api/v1/auth/status", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(auth_status["initialized"], false);

    let (status, _, _) = send(&app, Method::GET, "/api/v1/libraries", &[], None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 2. CSRF guard rejects POST without X-Requested-With: Marquee
    let (status, _, _) = send(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        &[],
        Some(json!({ "username": "admin", "password": "password123" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. Initial setup succeeds + sets HttpOnly session cookie; second setup conflicts
    let (status, cookie, setup_body) = send(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        &[("X-Requested-With", "Marquee")],
        Some(json!({ "username": "admin", "password": "password123" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(setup_body["username"], "admin");
    let cookie = cookie.expect("session cookie returned");

    let (status, _, _) = send(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        &[("X-Requested-With", "Marquee")],
        Some(json!({ "username": "admin2", "password": "password123" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 4. Cookie-authenticated /me and API key creation (API key bypasses CSRF header)
    let (status, _, me_body) = send(
        &app,
        Method::GET,
        "/api/v1/auth/me",
        &[("Cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me_body["username"], "admin");

    let (status, _, key_body) = send(
        &app,
        Method::POST,
        "/api/v1/security/api-keys",
        &[("Cookie", &cookie), ("X-Requested-With", "Marquee")],
        Some(json!({ "name": "ci-key" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let raw_key = key_body["raw_key"].as_str().unwrap().to_string();

    // 5. Create tag -> attach to library -> 1-row rename -> verify library reflects new tag
    let (status, _, tag_body) = send(
        &app,
        Method::POST,
        "/api/v1/tags",
        &[("X-Api-Key", &raw_key)],
        Some(json!({ "name": "Anime-4K" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let tag_id = tag_body["id"].as_str().unwrap().to_string();
    assert_eq!(tag_body["name"], "anime-4k");

    let (status, _, lib_body) = send(
        &app,
        Method::POST,
        "/api/v1/libraries",
        &[("X-Api-Key", &raw_key)],
        Some(json!({
            "name": "4K Movies",
            "media_type": "movie",
            "root_folders": ["/media/movies-4k"],
            "default_tag_ids": [tag_id],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let lib_id = lib_body["id"].as_str().unwrap().to_string();
    assert_eq!(lib_body["default_tags"][0]["name"], "anime-4k");

    // Rename tag in 1 row -> library reads renamed tag immediately
    let (status, _, _) = send(
        &app,
        Method::PATCH,
        &format!("/api/v1/tags/{tag_id}"),
        &[("X-Api-Key", &raw_key)],
        Some(json!({ "name": "uhd" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, lib_after_rename) = send(
        &app,
        Method::GET,
        &format!("/api/v1/libraries/{lib_id}"),
        &[("X-Api-Key", &raw_key)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(lib_after_rename["default_tags"][0]["name"], "uhd");

    // Delete tag -> cascades cleanly from library
    let (status, _, _) = send(
        &app,
        Method::DELETE,
        &format!("/api/v1/tags/{tag_id}"),
        &[("X-Api-Key", &raw_key)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // 6. Trigger library scan (202 Accepted) + verify deduplication
    let (status, _, scan1) = send(
        &app,
        Method::POST,
        &format!("/api/v1/libraries/{lib_id}/scan"),
        &[("X-Api-Key", &raw_key)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(scan1["deduplicated"], false);

    let (status, _, scan2) = send(
        &app,
        Method::POST,
        &format!("/api/v1/libraries/{lib_id}/scan"),
        &[("X-Api-Key", &raw_key)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(scan2["deduplicated"], true);
    assert_eq!(scan2["job_id"], scan1["job_id"]);

    // 7. Trigger schedule & dispatch workers -> verify completion
    let (status, _, scheds) = send(
        &app,
        Method::GET,
        "/api/v1/schedules",
        &[("X-Api-Key", &raw_key)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(scheds.as_array().unwrap().len(), 13);

    let (status, _, sched_job) = send(
        &app,
        Method::POST,
        "/api/v1/schedules/session_cleanup/run",
        &[("X-Api-Key", &raw_key)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let sched_job_id = sched_job["job_id"].as_str().unwrap().to_string();

    runtime.jobs.dispatch_due_once(&runtime).await.unwrap();
    assert!(runtime.shutdown_gracefully(Duration::from_secs(5)).await);

    let (status, _, job_detail) = send(
        &app,
        Method::GET,
        &format!("/api/v1/jobs/{sched_job_id}"),
        &[("X-Api-Key", &raw_key)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(job_detail["state"], "succeeded");

    // 8. OpenAPI spec contains all Phase 1B endpoints + SSE + CookieAuth
    let (status, _, openapi) = send(&app, Method::GET, "/api/v1/openapi.json", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    for path in [
        "/api/v1/auth/status",
        "/api/v1/auth/setup",
        "/api/v1/auth/login",
        "/api/v1/auth/me",
        "/api/v1/events",
        "/api/v1/security/api-keys",
        "/api/v1/tags",
        "/api/v1/libraries",
        "/api/v1/libraries/{id}/scan",
        "/api/v1/jobs",
        "/api/v1/schedules",
    ] {
        assert!(
            openapi["paths"].get(path).is_some(),
            "OpenAPI spec missing path '{path}'"
        );
    }
    assert!(
        openapi["components"]["securitySchemes"]["CookieAuth"].is_object(),
        "OpenAPI spec must declare CookieAuth"
    );

    // 9. API keys (scoped or unrestricted) cannot manage API keys (session auth required)
    let (status, _, scoped_key_body) = send(
        &app,
        Method::POST,
        "/api/v1/security/api-keys",
        &[("Cookie", &cookie), ("X-Requested-With", "Marquee")],
        Some(json!({ "name": "readonly", "scopes": ["library.view"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let scoped_key = scoped_key_body["raw_key"].as_str().unwrap().to_string();

    let (status, _, _) = send(
        &app,
        Method::POST,
        "/api/v1/security/api-keys",
        &[("X-Api-Key", &scoped_key)],
        Some(json!({ "name": "escalated", "scopes": null })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, _) = send(
        &app,
        Method::GET,
        "/api/v1/security/api-keys",
        &[("X-Api-Key", &raw_key)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 10. Unknown POST outside /api/v1 returns 404 (not 403 from leaked CSRF fallback)
    let (status, _, _) = send(&app, Method::POST, "/nonexistent-route", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn server_rate_limit_proxy_headers_sse_shutdown_and_double_option() {
    use axum::http::HeaderMap;
    use marquee_server::proxy::RequestContext;
    use std::net::{IpAddr, Ipv4Addr};

    let (_dir, runtime, app) = test_env().await;

    // 1. Setup + verify login rate limiting trips 429 after burst
    let (status, cookie, _) = send(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        &[("X-Requested-With", "Marquee")],
        Some(json!({ "username": "admin", "password": "password123" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let cookie = cookie.unwrap();

    let mut saw_429 = false;
    for _ in 0..15 {
        let (st, _, _) = send(
            &app,
            Method::POST,
            "/api/v1/auth/login",
            &[("X-Requested-With", "Marquee")],
            Some(json!({ "username": "admin", "password": "wrong-password" })),
        )
        .await;
        if st == StatusCode::TOO_MANY_REQUESTS {
            saw_429 = true;
            break;
        }
    }
    assert!(saw_429, "login endpoint must enforce 429 rate limiting");

    // 2. Reverse-proxy multi-XFF + missing ConnectInfo safety
    let mut cfg = ProxyConfig::default();
    cfg.trusted_proxies = vec!["127.0.0.1/32".parse().unwrap()];
    let mut headers = HeaderMap::new();
    headers.append("x-forwarded-for", "1.2.3.4".parse().unwrap());
    headers.append("x-forwarded-for", "198.51.100.42".parse().unwrap());
    headers.append("x-forwarded-proto", "http, https".parse().unwrap());
    let ctx_trusted = RequestContext::from_headers_opt(
        &cfg,
        Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        &headers,
    );
    assert_eq!(
        ctx_trusted.client_ip,
        Some("198.51.100.42".parse::<IpAddr>().unwrap())
    );
    assert!(ctx_trusted.is_https);

    let ctx_missing_peer = RequestContext::from_headers_opt(&cfg, None, &headers);
    assert!(!ctx_missing_peer.is_trusted_proxy);
    assert!(!ctx_missing_peer.is_https);
    assert_eq!(ctx_missing_peer.client_ip, None);

    // 3. SSE connects with Cookie + X-Accel-Buffering: no, and terminates cleanly on shutdown
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/events")
        .header("Cookie", &cookie)
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()
            .get("x-accel-buffering")
            .and_then(|v| v.to_str().ok()),
        Some("no")
    );
    runtime.shutdown.cancel();
    let drained = tokio::time::timeout(Duration::from_secs(2), res.into_body().collect())
        .await
        .expect("SSE stream must close immediately on shutdown cancellation");
    assert!(drained.is_ok());

    // 4. Double-option PATCH deserializes explicit null vs omitted field cleanly
    use marquee_server::routes::libraries::UpdateLibraryBody;
    let body_with_null: UpdateLibraryBody =
        serde_json::from_str(r#"{"default_quality_profile_id": null}"#).unwrap();
    assert_eq!(body_with_null.default_quality_profile_id, Some(None));
    assert_eq!(body_with_null.scan_quality_profile_id, None);
}
