use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderName, HeaderValue, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use tower::ServiceBuilder;
use tower_http::{compression::CompressionLayer, timeout::TimeoutLayer, trace::TraceLayer};
use utoipa::{OpenApi, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use marquee_arr_v3::ArrScope;
use marquee_core::AppRuntime;
use marquee_db::DbEngine;

use crate::error::{ApiError, ErrorEnvelope};

static REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Marquee v2 API",
        version = env!("CARGO_PKG_VERSION"),
        description = "Self-contained media management API (v2.0)"
    ),
    tags(
        (name = "Health", description = "Health and readiness probes")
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
    path = "/api/v1/health",
    tag = "Health",
    responses(
        (status = 200, description = "Service and database healthy", body = HealthResponse),
        (status = 503, description = "Database unavailable", body = ErrorEnvelope)
    )
)]
async fn api_health(State(runtime): State<Arc<AppRuntime>>) -> Result<Json<HealthResponse>, ApiError> {
    match runtime.db.health_check().await {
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

async fn healthz(state: State<Arc<AppRuntime>>) -> impl IntoResponse {
    api_health(state).await
}

async fn api_not_found() -> ApiError {
    ApiError::NotFound
}

async fn request_id_middleware(mut req: Request<axum::body::Body>, next: Next) -> Response {
    let request_id = req
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64)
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

pub fn build_router(runtime: Arc<AppRuntime>) -> Router {
    let (v1_router, openapi) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(routes!(api_health))
        .split_for_parts();

    let openapi_arc = Arc::new(openapi);
    let openapi_for_route = openapi_arc.clone();

    let api_v1 = v1_router
        .route(
            "/api/v1/openapi.json",
            get(move || {
                let spec = openapi_for_route.clone();
                async move { Json((*spec).clone()) }
            }),
        )
        .fallback(api_not_found)
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ));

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
        .merge(api_v1)
        .nest(
            "/api/v3",
            marquee_arr_v3::router(ArrScope::Unified).layer(arr_timeout),
        )
        .nest(
            "/radarr/api/v3",
            marquee_arr_v3::router(ArrScope::Radarr).layer(arr_timeout),
        )
        .nest(
            "/sonarr/api/v3",
            marquee_arr_v3::router(ArrScope::Sonarr).layer(arr_timeout),
        )
        .nest(
            "/arr/library/{library_id}/api/v3",
            marquee_arr_v3::router(ArrScope::Unified).layer(arr_timeout),
        );

    let outer_layers = ServiceBuilder::new()
        .layer(TraceLayer::new_for_http())
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn(request_id_middleware));

    core_app.with_state(runtime).layer(outer_layers)
}
