use std::sync::Arc;

use axum::{Json, Router, http::StatusCode, routing::get};
use serde::Serialize;
use serde_json::{Value, json};

use marquee_core::AppRuntime;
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

pub fn router(scope: ArrScope) -> Router<Arc<AppRuntime>> {
    Router::new()
        .route(
            "/system/status",
            get(move || async move { system_status(scope).await }),
        )
        .fallback(arr_v3_not_found)
}
