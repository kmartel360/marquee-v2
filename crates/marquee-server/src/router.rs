use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderName, HeaderValue, Request, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use tokio::sync::Semaphore;
use tower::{ServiceBuilder, limit::ConcurrencyLimitLayer};
use tower_http::{compression::CompressionLayer, timeout::TimeoutLayer, trace::TraceLayer};
use utoipa::{
    Modify, OpenApi, ToSchema,
    openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme},
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use marquee_arr_v3::ArrScope;
use marquee_core::AppRuntime;
use marquee_db::DbEngine;

use crate::error::{ApiError, ErrorEnvelope};
use crate::middleware::{
    AuthRateLimiter, MAX_SSE_CONNECTIONS, SESSION_COOKIE_NAME, ServerState, csrf_guard_middleware,
    security_headers_middleware,
};
use crate::proxy::{ProxyConfig, proxy_context_middleware};
use crate::routes;

static REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");
const MAX_REQUEST_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_CONCURRENT_REQUESTS: usize = 512;

struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "CookieAuth",
                SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new(SESSION_COOKIE_NAME))),
            );
            components.add_security_scheme(
                "BearerAuth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("API Key")
                        .build(),
                ),
            );
            components.add_security_scheme(
                "ApiKeyAuth",
                SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::new("X-Api-Key"))),
            );
        }
    }
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Marquee v2 API",
        version = env!("CARGO_PKG_VERSION"),
        description = "Self-contained media management API (v2.0)"
    ),
    modifiers(&SecurityAddon),
    tags(
        (name = "Health", description = "Health and readiness probes"),
        (name = "Auth", description = "Authentication and setup"),
        (name = "Security", description = "API keys and security management"),
        (name = "Events", description = "Real-time Server-Sent Events stream"),
        (name = "Tags", description = "First-class entity tags"),
        (name = "Libraries", description = "Libraries, root folders, and scans"),
        (name = "Jobs", description = "Persistent background jobs and schedules")
    )
)]
struct ApiDoc;

#[derive(Serialize, ToSchema)]
pub struct HealthResponse {
    pub status: &'static str,
    pub version: &'static str,
    pub database: DatabaseHealth,
}

#[derive(Serialize, ToSchema)]
pub struct DatabaseHealth {
    pub engine: DbEngine,
    pub status: &'static str,
}

#[utoipa::path(
    get,
    path = "/health",
    tag = "Health",
    responses(
        (status = 200, description = "Service and database healthy", body = HealthResponse),
        (status = 503, description = "Database unavailable", body = ErrorEnvelope)
    )
)]
async fn api_health(State(state): State<Arc<ServerState>>) -> Result<Json<HealthResponse>, ApiError> {
    match state.runtime.db.health_check().await {
        Ok(engine) => Ok(Json(HealthResponse {
            status: "ok",
            version: env!("CARGO_PKG_VERSION"),
            database: DatabaseHealth {
                engine,
                status: "ok",
            },
        })),
        Err(err) => {
            tracing::error!(error = ?err, "health check failed");
            Err(ApiError::ServiceUnavailable("Database unavailable".to_string()))
        }
    }
}

async fn healthz(state: State<Arc<ServerState>>) -> impl IntoResponse {
    api_health(state).await
}

async fn api_not_found() -> ApiError {
    ApiError::NotFound
}

fn is_valid_request_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

async fn request_id_middleware(mut req: Request<axum::body::Body>, next: Next) -> Response {
    let request_id = req
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| is_valid_request_id(s))
        .map(str::to_string)
        .unwrap_or_else(|| format!("req_{}", Uuid::new_v4().simple()));

    if let Ok(val) = HeaderValue::from_str(&request_id) {
        req.headers_mut().insert(REQUEST_ID_HEADER.clone(), val);
    }
    let mut res = next.run(req).await;
    if let Ok(val) = HeaderValue::from_str(&request_id) {
        res.headers_mut().insert(REQUEST_ID_HEADER.clone(), val);
    }
    res
}

pub fn build_router(runtime: Arc<AppRuntime>, proxy: ProxyConfig) -> Router {
    let proxy_arc = Arc::new(proxy);
    let auth_rate_limiter = Arc::new(AuthRateLimiter::new(20, 10));
    let state = Arc::new(ServerState {
        runtime: runtime.clone(),
        proxy: proxy_arc.clone(),
        sse_semaphore: Arc::new(Semaphore::new(MAX_SSE_CONNECTIONS)),
        sse_user_counts: Arc::new(Mutex::new(HashMap::new())),
        auth_rate_limiter: auth_rate_limiter.clone(),
    });

    let build_v1_timed = || {
        OpenApiRouter::new()
            .routes(routes!(api_health))
            .merge(routes::auth::router(auth_rate_limiter.clone()))
            .merge(routes::security::router())
            .merge(routes::tags::router())
            .merge(routes::libraries::router())
            .merge(routes::jobs::router())
    };
    let build_v1_sse = || OpenApiRouter::new().routes(routes!(routes::events::sse_events));

    // Generate the OpenAPI document nested under `/api/v1` so spec paths include `/api/v1/...`.
    let (_, openapi) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .nest("/api/v1", build_v1_timed().merge(build_v1_sse()))
        .split_for_parts();
    let openapi_bytes = Bytes::from(serde_json::to_vec(&openapi).unwrap_or_else(|_| b"{}".to_vec()));

    let (v1_timed_router, _) = build_v1_timed().split_for_parts();
    let (v1_sse_router, _) = build_v1_sse().split_for_parts();

    let api_v1_timed = v1_timed_router
        .route(
            "/openapi.json",
            get(move || {
                let bytes = openapi_bytes.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        bytes,
                    )
                }
            }),
        )
        .fallback(api_not_found)
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(middleware::from_fn_with_state(
            proxy_arc.clone(),
            csrf_guard_middleware,
        ));

    // Mount SSE outside the 30-second HTTP request timeout layer.
    let api_v1 = v1_sse_router.merge(api_v1_timed);

    let arr_timeout = TimeoutLayer::with_status_code(
        StatusCode::REQUEST_TIMEOUT,
        Duration::from_secs(30),
    );

    let core_app = Router::new()
        .route("/healthz", get(healthz))
        .route("/api", get(marquee_arr_v3::api_version_info))
        .route("/radarr/api", get(marquee_arr_v3::api_version_info))
        .route("/sonarr/api", get(marquee_arr_v3::api_version_info))
        .route(
            "/arr/library/{library_id}/api",
            get(marquee_arr_v3::api_version_info),
        )
        .nest("/api/v1", api_v1)
        .nest(
            "/api/v3",
            marquee_arr_v3::router(ArrScope::Unified, runtime.clone())
                .with_state(runtime.clone())
                .layer(arr_timeout),
        )
        .nest(
            "/radarr/api/v3",
            marquee_arr_v3::router(ArrScope::Radarr, runtime.clone())
                .with_state(runtime.clone())
                .layer(arr_timeout),
        )
        .nest(
            "/sonarr/api/v3",
            marquee_arr_v3::router(ArrScope::Sonarr, runtime.clone())
                .with_state(runtime.clone())
                .layer(arr_timeout),
        )
        .nest(
            "/arr/library/{library_id}/api/v3",
            marquee_arr_v3::router(ArrScope::Unified, runtime.clone())
                .with_state(runtime)
                .layer(arr_timeout),
        );

    let base_scoped = if proxy_arc.base_path.is_empty() {
        core_app
    } else {
        Router::new().nest(&proxy_arc.base_path, core_app)
    };

    let outer_layers = ServiceBuilder::new()
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(ConcurrencyLimitLayer::new(MAX_CONCURRENT_REQUESTS))
        .layer(middleware::from_fn(request_id_middleware))
        .layer(
            TraceLayer::new_for_http().make_span_with(|req: &Request<axum::body::Body>| {
                let req_id = req
                    .headers()
                    .get(&REQUEST_ID_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-");
                // Log only the path (strip query parameters such as ?apikey=...).
                tracing::info_span!(
                    "http_request",
                    method = %req.method(),
                    path = %req.uri().path(),
                    request_id = %req_id,
                )
            }),
        )
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn_with_state(
            proxy_arc.clone(),
            proxy_context_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            proxy_arc,
            security_headers_middleware,
        ));

    base_scoped.with_state(state).layer(outer_layers)
}
