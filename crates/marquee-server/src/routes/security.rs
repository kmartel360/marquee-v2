use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use marquee_core::ApiKeySummary;
use marquee_domain::ApiKeyId;

use crate::error::{ApiError, ErrorEnvelope};
use crate::middleware::{AuthUser, ServerState};

#[derive(Debug, Serialize, ToSchema)]
pub struct ApiKeyResponse {
    pub id: ApiKeyId,
    pub name: String,
    pub key_prefix: String,
    pub scopes: Option<Vec<String>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl From<ApiKeySummary> for ApiKeyResponse {
    fn from(s: ApiKeySummary) -> Self {
        Self {
            id: s.id,
            name: s.name,
            key_prefix: s.key_prefix,
            scopes: s.scopes,
            last_used_at: s.last_used_at,
            created_at: s.created_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateApiKeyBody {
    pub name: String,
    pub scopes: Option<Vec<String>>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CreatedApiKeyResponse {
    pub key: ApiKeyResponse,
    pub raw_key: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/security/api-keys",
    tag = "Security",
    security(("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses(
        (status = 200, description = "List current user's API keys", body = [ApiKeyResponse]),
        (status = 401, description = "Unauthorized", body = ErrorEnvelope)
    )
)]
async fn list_api_keys(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<ApiKeyResponse>>, ApiError> {
    let keys = state
        .runtime
        .auth
        .list_api_keys(principal.user_id)
        .await?;
    Ok(Json(keys.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    post,
    path = "/api/v1/security/api-keys",
    tag = "Security",
    request_body = CreateApiKeyBody,
    security(("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses(
        (status = 201, description = "API key created", body = CreatedApiKeyResponse),
        (status = 400, description = "Validation error", body = ErrorEnvelope)
    )
)]
async fn create_api_key(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<CreateApiKeyBody>,
) -> Result<(StatusCode, Json<CreatedApiKeyResponse>), ApiError> {
    let (summary, raw_key) = state
        .runtime
        .auth
        .create_api_key(principal.user_id, &body.name, body.scopes)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedApiKeyResponse {
            key: summary.into(),
            raw_key,
        }),
    ))
}

#[utoipa::path(
    delete,
    path = "/api/v1/security/api-keys/{id}",
    tag = "Security",
    params(("id" = i64, Path, description = "API key ID")),
    security(("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses(
        (status = 204, description = "API key deleted"),
        (status = 404, description = "Not found", body = ErrorEnvelope)
    )
)]
async fn delete_api_key(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .runtime
        .auth
        .delete_api_key(principal.user_id, ApiKeyId::new(id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<Arc<ServerState>> {
    OpenApiRouter::new()
        .routes(routes!(list_api_keys, create_api_key))
        .routes(routes!(delete_api_key))
}
