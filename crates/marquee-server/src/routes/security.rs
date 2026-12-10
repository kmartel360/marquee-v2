use std::sync::Arc;

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use marquee_core::{ApiKeySummary, AuthMethod};
use marquee_domain::ApiKeyId;

use crate::error::{ApiError, ErrorEnvelope};
use crate::middleware::{AuthUser, ServerState};
use crate::proxy::RequestContext;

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

fn require_session_auth(method: AuthMethod) -> Result<(), ApiError> {
    if method == AuthMethod::Session {
        Ok(())
    } else {
        Err(ApiError::Forbidden(
            "API key management requires an interactive session login".to_string(),
        ))
    }
}

#[utoipa::path(
    get,
    path = "/security/api-keys",
    tag = "Security",
    security(("CookieAuth" = [])),
    responses(
        (status = 200, description = "List current user's API keys", body = [ApiKeyResponse]),
        (status = 401, description = "Unauthorized", body = ErrorEnvelope),
        (status = 403, description = "Session authentication required", body = ErrorEnvelope)
    )
)]
async fn list_api_keys(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<ApiKeyResponse>>, ApiError> {
    require_session_auth(principal.auth_method)?;
    let keys = state
        .runtime
        .auth
        .list_api_keys(principal.user_id)
        .await?;
    Ok(Json(keys.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    post,
    path = "/security/api-keys",
    tag = "Security",
    request_body = CreateApiKeyBody,
    security(("CookieAuth" = [])),
    responses(
        (status = 201, description = "API key created", body = CreatedApiKeyResponse),
        (status = 400, description = "Validation error", body = ErrorEnvelope),
        (status = 401, description = "Unauthorized", body = ErrorEnvelope),
        (status = 403, description = "Session authentication required", body = ErrorEnvelope)
    )
)]
async fn create_api_key(
    State(state): State<Arc<ServerState>>,
    Extension(ctx): Extension<RequestContext>,
    AuthUser(principal): AuthUser,
    Json(body): Json<CreateApiKeyBody>,
) -> Result<(StatusCode, Json<CreatedApiKeyResponse>), ApiError> {
    require_session_auth(principal.auth_method)?;
    let client_ip = ctx.client_ip_string();
    let (summary, raw_key) = state
        .runtime
        .auth
        .create_api_key_with_audit(
            principal.user_id,
            &body.name,
            body.scopes,
            client_ip.as_deref(),
            ctx.user_agent.as_deref(),
        )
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
    path = "/security/api-keys/{id}",
    tag = "Security",
    params(("id" = ApiKeyId, Path, description = "API key ID")),
    security(("CookieAuth" = [])),
    responses(
        (status = 204, description = "API key deleted"),
        (status = 401, description = "Unauthorized", body = ErrorEnvelope),
        (status = 403, description = "Session authentication required", body = ErrorEnvelope),
        (status = 404, description = "Not found", body = ErrorEnvelope)
    )
)]
async fn delete_api_key(
    State(state): State<Arc<ServerState>>,
    Extension(ctx): Extension<RequestContext>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    require_session_auth(principal.auth_method)?;
    let client_ip = ctx.client_ip_string();
    state
        .runtime
        .auth
        .delete_api_key_with_audit(
            principal.user_id,
            ApiKeyId::new(id),
            client_ip.as_deref(),
            ctx.user_agent.as_deref(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<Arc<ServerState>> {
    OpenApiRouter::new()
        .routes(routes!(list_api_keys, create_api_key))
        .routes(routes!(delete_api_key))
}
