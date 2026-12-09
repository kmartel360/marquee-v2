use std::fmt;
use std::sync::Arc;

use axum::{
    Extension, Json,
    extract::State,
    http::StatusCode,
    middleware,
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use marquee_core::{AuthPrincipal, SetupRequest};
use marquee_domain::UserId;

use crate::error::{ApiError, ErrorEnvelope};
use crate::middleware::{
    AuthRateLimiter, AuthUser, SESSION_COOKIE_NAME, ServerState, auth_rate_limit_middleware,
};
use crate::proxy::RequestContext;

const SESSION_COOKIE_MAX_AGE_DAYS: i64 = 30;
const MAX_EMAIL_LEN: usize = 254;

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthStatusResponse {
    pub initialized: bool,
}

#[derive(Deserialize, ToSchema)]
pub struct SetupBody {
    pub username: String,
    pub email: Option<String>,
    #[schema(value_type = String)]
    pub password: SecretString,
}

impl fmt::Debug for SetupBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetupBody")
            .field("username", &self.username)
            .field("email", &self.email)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

#[derive(Deserialize, ToSchema)]
pub struct LoginBody {
    pub username: String,
    #[schema(value_type = String)]
    pub password: SecretString,
}

impl fmt::Debug for LoginBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginBody")
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PrincipalResponse {
    pub user_id: UserId,
    pub username: String,
    pub email: Option<String>,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

impl From<AuthPrincipal> for PrincipalResponse {
    fn from(p: AuthPrincipal) -> Self {
        Self {
            user_id: p.user_id,
            username: p.username,
            email: p.email,
            roles: p.roles,
            permissions: p.permissions.into_iter().collect(),
        }
    }
}

fn build_session_cookie(token: String, cookie_path: &str, is_https: bool) -> Cookie<'static> {
    Cookie::build((SESSION_COOKIE_NAME, token))
        .path(cookie_path.to_string())
        .max_age(time::Duration::days(SESSION_COOKIE_MAX_AGE_DAYS))
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(is_https)
        .into()
}

fn clear_session_cookie(cookie_path: &str, is_https: bool) -> Cookie<'static> {
    let mut c = Cookie::build((SESSION_COOKIE_NAME, ""))
        .path(cookie_path.to_string())
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(is_https)
        .build();
    c.make_removal();
    c
}

#[utoipa::path(
    get,
    path = "/auth/status",
    tag = "Auth",
    responses(
        (status = 200, description = "Initialization status", body = AuthStatusResponse)
    )
)]
async fn auth_status(
    State(state): State<Arc<ServerState>>,
) -> Result<Json<AuthStatusResponse>, ApiError> {
    let initialized = state.runtime.auth.is_initialized().await?;
    Ok(Json(AuthStatusResponse { initialized }))
}

#[utoipa::path(
    post,
    path = "/auth/setup",
    tag = "Auth",
    request_body = SetupBody,
    responses(
        (status = 201, description = "First admin created and signed in", body = PrincipalResponse),
        (status = 400, description = "Validation error", body = ErrorEnvelope),
        (status = 409, description = "Already initialized", body = ErrorEnvelope),
        (status = 429, description = "Rate limited", body = ErrorEnvelope)
    )
)]
async fn setup(
    State(state): State<Arc<ServerState>>,
    Extension(ctx): Extension<RequestContext>,
    jar: CookieJar,
    Json(body): Json<SetupBody>,
) -> Result<(StatusCode, CookieJar, Json<PrincipalResponse>), ApiError> {
    if let Some(ref email) = body.email
        && email.trim().len() > MAX_EMAIL_LEN
    {
        return Err(ApiError::BadRequest(format!(
            "Email must not exceed {MAX_EMAIL_LEN} characters"
        )));
    }

    let (principal, raw_token) = state
        .runtime
        .auth
        .initial_setup(
            SetupRequest {
                username: body.username,
                email: body.email,
                password: body.password.expose_secret().to_string(),
            },
            ctx.client_ip_string(),
            ctx.user_agent,
        )
        .await?;

    let jar = jar.add(build_session_cookie(
        raw_token,
        state.proxy.cookie_path(),
        ctx.is_https,
    ));
    Ok((StatusCode::CREATED, jar, Json(principal.into())))
}

#[utoipa::path(
    post,
    path = "/auth/login",
    tag = "Auth",
    request_body = LoginBody,
    responses(
        (status = 200, description = "Authenticated session created", body = PrincipalResponse),
        (status = 401, description = "Invalid credentials", body = ErrorEnvelope),
        (status = 429, description = "Rate limited", body = ErrorEnvelope)
    )
)]
async fn login(
    State(state): State<Arc<ServerState>>,
    Extension(ctx): Extension<RequestContext>,
    jar: CookieJar,
    Json(body): Json<LoginBody>,
) -> Result<(CookieJar, Json<PrincipalResponse>), ApiError> {
    let (principal, raw_token) = state
        .runtime
        .auth
        .login_local(
            &body.username,
            body.password.expose_secret(),
            ctx.client_ip_string(),
            ctx.user_agent,
        )
        .await?;

    let jar = jar.add(build_session_cookie(
        raw_token,
        state.proxy.cookie_path(),
        ctx.is_https,
    ));
    Ok((jar, Json(principal.into())))
}

#[utoipa::path(
    post,
    path = "/auth/logout",
    tag = "Auth",
    responses(
        (status = 204, description = "Logged out")
    )
)]
async fn logout(
    State(state): State<Arc<ServerState>>,
    Extension(ctx): Extension<RequestContext>,
    jar: CookieJar,
) -> Result<(StatusCode, CookieJar), ApiError> {
    if let Some(cookie) = jar.get(SESSION_COOKIE_NAME) {
        state.runtime.auth.logout(cookie.value()).await?;
    }
    Ok((
        StatusCode::NO_CONTENT,
        jar.add(clear_session_cookie(state.proxy.cookie_path(), ctx.is_https)),
    ))
}

#[utoipa::path(
    get,
    path = "/auth/me",
    tag = "Auth",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses(
        (status = 200, description = "Current authenticated principal", body = PrincipalResponse),
        (status = 401, description = "Unauthorized", body = ErrorEnvelope)
    )
)]
async fn me(AuthUser(principal): AuthUser) -> Json<PrincipalResponse> {
    Json(principal.into())
}

pub fn router(rate_limiter: Arc<AuthRateLimiter>) -> OpenApiRouter<Arc<ServerState>> {
    let limited = OpenApiRouter::new()
        .routes(routes!(setup))
        .routes(routes!(login))
        .route_layer(middleware::from_fn_with_state(
            rate_limiter,
            auth_rate_limit_middleware,
        ));

    OpenApiRouter::new()
        .routes(routes!(auth_status))
        .routes(routes!(logout))
        .routes(routes!(me))
        .merge(limited)
}
