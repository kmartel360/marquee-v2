use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use serde_json::{Value, json};
use url::form_urlencoded;

use marquee_core::{AppRuntime, CoreError};
use marquee_domain::LibraryId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrScope {
    Unified,
    Radarr,
    Sonarr,
    Library(LibraryId),
}

impl ArrScope {
    pub fn app_name(self) -> &'static str {
        match self {
            Self::Sonarr => "Sonarr",
            Self::Radarr | Self::Unified | Self::Library(_) => "Radarr",
        }
    }

    pub fn version(self) -> &'static str {
        match self {
            Self::Sonarr => "4.0.10.2544",
            Self::Radarr | Self::Unified | Self::Library(_) => "5.14.0.9383",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ArrVersionInfo {
    pub current: &'static str,
    pub deprecated: Vec<&'static str>,
}

/// Standard Radarr/Sonarr `/api` version discovery payload.
pub async fn api_version_info() -> Json<ArrVersionInfo> {
    Json(ArrVersionInfo {
        current: "v3",
        deprecated: Vec::new(),
    })
}

async fn arr_v3_auth_middleware(
    State(runtime): State<Arc<AppRuntime>>,
    mut req: Request,
    next: Next,
) -> Response {
    let extracted_key = if let Some(val) = req.headers().get("x-api-key") {
        val.to_str()
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else if let Some(auth_val) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| {
            s.as_bytes()
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"bearer "))
        })
    {
        let token = auth_val[7..].trim();
        (!token.is_empty()).then(|| token.to_string())
    } else {
        req.uri().query().and_then(|q| {
            form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "apikey")
                .map(|(_, v)| v.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    };

    let Some(raw_key) = extracted_key else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "message": "Unauthorized" })),
        )
            .into_response();
    };

    match runtime.auth.authenticate_api_key(&raw_key).await {
        Ok(principal) => {
            req.extensions_mut().insert(principal);
            next.run(req).await
        }
        Err(CoreError::Forbidden(msg)) => {
            (StatusCode::FORBIDDEN, Json(json!({ "message": msg }))).into_response()
        }
        Err(_) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "message": "Unauthorized" })),
        )
            .into_response(),
    }
}

async fn system_status(scope: ArrScope) -> Json<Value> {
    Json(json!({
        "appName": scope.app_name(),
        "instanceName": "Marquee",
        "version": scope.version(),
        "authentication": "external",
        "isProduction": true,
        "runtimeName": "marquee-v2",
    }))
}

async fn arr_v3_not_found() -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "message": "NotFound" })),
    )
}

pub fn router(scope: ArrScope, runtime: Arc<AppRuntime>) -> Router<Arc<AppRuntime>> {
    Router::new()
        .route(
            "/system/status",
            get(move || async move { system_status(scope).await }),
        )
        .fallback(arr_v3_not_found)
        .layer(middleware::from_fn_with_state(
            runtime,
            arr_v3_auth_middleware,
        ))
}
