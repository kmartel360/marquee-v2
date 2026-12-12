use std::collections::HashMap;
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    extract::{FromRequestParts, Request, State},
    http::{HeaderName, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use axum_extra::extract::cookie::CookieJar;
use governor::{Quota, RateLimiter, clock::DefaultClock, state::InMemoryState, state::NotKeyed};
use moka::future::Cache;
use serde_json::json;
use tokio::sync::Semaphore;
use url::Url;

use marquee_core::{AppRuntime, AuditContext, AuthMethod, AuthPrincipal};
use marquee_domain::UserId;

use crate::error::ApiError;
use crate::proxy::{ProxyConfigHandle, RequestContext};

pub const SESSION_COOKIE_NAME: &str = "marquee_v2_session";
pub const CSRF_HEADER_NAME: &str = "x-requested-with";
pub const CSRF_HEADER_VALUE: &str = "Marquee";
pub const API_KEY_HEADER_NAME: &str = "x-api-key";
pub const MAX_SSE_CONNECTIONS: usize = 256;
pub const MAX_SSE_CONNECTIONS_PER_USER: usize = 16;

type DirectLimiter = RateLimiter<NotKeyed, InMemoryState, DefaultClock>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum IpBucketKey {
    Ip(IpAddr),
    Unknown,
}

pub struct AuthRateLimiter {
    buckets: Cache<IpBucketKey, Arc<DirectLimiter>>,
    quota: Quota,
}

impl AuthRateLimiter {
    pub fn new(per_minute: u32, burst: u32) -> Self {
        let quota = Quota::per_minute(NonZeroU32::new(per_minute.max(1)).unwrap())
            .allow_burst(NonZeroU32::new(burst.max(1)).unwrap());
        let buckets = Cache::builder()
            .max_capacity(10_000)
            .time_to_idle(Duration::from_secs(15 * 60))
            .build();
        Self { buckets, quota }
    }

    pub async fn check(&self, client_ip: Option<IpAddr>) -> bool {
        let key = client_ip.map(IpBucketKey::Ip).unwrap_or(IpBucketKey::Unknown);
        let quota = self.quota;
        let limiter = self
            .buckets
            .get_with(key, async move { Arc::new(RateLimiter::direct(quota)) })
            .await;
        limiter.check().is_ok()
    }
}

/// Bounded per-(event_type, actor/IP) rate limiter for middleware/rejection audit events
/// so error floods cannot overwhelm the audit log table or SQLite's single-writer pool.
pub struct SecurityAuditLimiter {
    buckets: Cache<(String, String), Arc<DirectLimiter>>,
    quota: Quota,
}

impl SecurityAuditLimiter {
    pub fn new(per_minute: u32, burst: u32) -> Self {
        let quota = Quota::per_minute(NonZeroU32::new(per_minute.max(1)).unwrap())
            .allow_burst(NonZeroU32::new(burst.max(1)).unwrap());
        let buckets = Cache::builder()
            .max_capacity(4_096)
            .time_to_idle(Duration::from_secs(15 * 60))
            .build();
        Self { buckets, quota }
    }

    pub async fn allow(&self, event_type: &str, key: &str) -> bool {
        let quota = self.quota;
        let limiter = self
            .buckets
            .get_with((event_type.to_string(), key.to_string()), async move {
                Arc::new(RateLimiter::direct(quota))
            })
            .await;
        limiter.check().is_ok()
    }
}

#[derive(Debug, Clone)]
pub struct AuditActor {
    pub user_id: UserId,
    pub username: String,
    pub auth_method: AuthMethod,
}

#[derive(Clone, Default)]
pub struct AuditActorSlot(Arc<Mutex<Option<AuditActor>>>);

impl AuditActorSlot {
    pub fn set(&self, actor: AuditActor) {
        if let Ok(mut guard) = self.0.lock() {
            *guard = Some(actor);
        }
    }

    pub fn get(&self) -> Option<AuditActor> {
        self.0.lock().ok().and_then(|g| g.clone())
    }
}

#[derive(Clone)]
pub struct ServerState {
    pub runtime: Arc<AppRuntime>,
    pub proxy: ProxyConfigHandle,
    pub sse_semaphore: Arc<Semaphore>,
    pub sse_user_counts: Arc<Mutex<HashMap<UserId, usize>>>,
    pub auth_rate_limiter: Arc<AuthRateLimiter>,
    pub security_audit_limiter: Arc<SecurityAuditLimiter>,
}

impl ServerState {
    /// Best-effort audit recording for mutating route handlers (never fails the HTTP response).
    pub async fn record_audit(
        &self,
        user_id: Option<UserId>,
        event_type: &str,
        provider: Option<&str>,
        ctx: &RequestContext,
        details: serde_json::Value,
    ) {
        if let Err(err) = self
            .runtime
            .auth
            .record_audit(
                user_id,
                event_type,
                provider,
                ctx.audit_context(),
                Some(details),
            )
            .await
        {
            tracing::warn!(event_type, error = %err, "failed to persist audit log entry");
        }
    }

    /// Rate-limited, best-effort audit recording for security rejections (403/429/CSRF).
    pub async fn record_security_audit(
        &self,
        user_id: Option<UserId>,
        event_type: &str,
        ip_address: Option<String>,
        user_agent: Option<String>,
        details: serde_json::Value,
    ) {
        let rate_key = user_id
            .map(|u| u.to_string())
            .or_else(|| ip_address.clone())
            .unwrap_or_else(|| "unknown".to_string());
        if !self.security_audit_limiter.allow(event_type, &rate_key).await {
            return;
        }
        if let Err(err) = self
            .runtime
            .auth
            .record_audit(
                user_id,
                event_type,
                None,
                AuditContext::new(ip_address, user_agent),
                Some(details),
            )
            .await
        {
            tracing::warn!(event_type, error = %err, "failed to persist security audit log entry");
        }
    }
}

pub async fn auth_rate_limit_middleware(
    State((limiter, state)): State<(Arc<AuthRateLimiter>, Option<Arc<ServerState>>)>,
    req: Request,
    next: Next,
) -> Response {
    let req_ctx = req.extensions().get::<RequestContext>().cloned();
    let client_ip = req_ctx.as_ref().and_then(|ctx| ctx.client_ip);

    if !limiter.check(client_ip).await {
        tracing::warn!(
            client_ip = ?client_ip,
            path = %req.uri().path(),
            "authentication rate limit exceeded"
        );
        if let Some(state) = state {
            let method = req.method().as_str().to_string();
            let path = req.uri().path().to_string();
            let ip_str = req_ctx.as_ref().and_then(RequestContext::client_ip_string);
            let ua = req_ctx.and_then(|c| c.user_agent);
            state
                .record_security_audit(
                    None,
                    "security.rate_limited",
                    ip_str,
                    ua,
                    json!({
                        "method": method,
                        "path": path,
                    }),
                )
                .await;
        }
        return ApiError::TooManyRequests(
            "Too many authentication attempts; please try again later".to_string(),
        )
        .into_response();
    }

    next.run(req).await
}

pub async fn security_audit_middleware(
    State(state): State<Arc<ServerState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let req_ctx = req.extensions().get::<RequestContext>().cloned();
    let slot = AuditActorSlot::default();
    req.extensions_mut().insert(slot.clone());

    let res = next.run(req).await;

    if res.status() == StatusCode::FORBIDDEN
        && let Some(actor) = slot.get()
    {
        let auth_method = match actor.auth_method {
            AuthMethod::Session => "session",
            AuthMethod::ApiKey { scoped: true } => "api_key_scoped",
            AuthMethod::ApiKey { scoped: false } => "api_key",
        };
        let ip_str = req_ctx.as_ref().and_then(RequestContext::client_ip_string);
        let ua = req_ctx.and_then(|c| c.user_agent);
        state
            .record_security_audit(
                Some(actor.user_id),
                "security.permission_denied",
                ip_str,
                ua,
                json!({
                    "method": method,
                    "path": path,
                    "username": actor.username,
                    "auth_method": auth_method,
                }),
            )
            .await;
    }

    res
}

pub async fn security_headers_middleware(
    State(proxy_handle): State<ProxyConfigHandle>,
    req: Request,
    next: Next,
) -> Response {
    let proxy = proxy_handle.snapshot();
    let is_https = req
        .extensions()
        .get::<RequestContext>()
        .is_some_and(|ctx| ctx.is_https);
    let is_api_v1 = req.uri().path().contains("/api/v1/");

    let mut res = next.run(req).await;
    let headers = res.headers_mut();

    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=(), usb=()"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-embedder-policy"),
        HeaderValue::from_static("credentialless"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, proxy.csp_header.clone());

    if let Some(ref xfo) = proxy.frame_options_header {
        headers.insert(header::X_FRAME_OPTIONS, xfo.clone());
    }

    if is_api_v1 && !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }

    if is_https {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }

    res
}

async fn reject_csrf(
    state: &ServerState,
    method: &str,
    path: &str,
    req_ctx: Option<RequestContext>,
    reason: &'static str,
    message: String,
) -> Response {
    let ip_str = req_ctx.as_ref().and_then(RequestContext::client_ip_string);
    let ua = req_ctx.and_then(|c| c.user_agent);
    state
        .record_security_audit(
            None,
            "security.csrf_rejected",
            ip_str,
            ua,
            json!({
                "method": method,
                "path": path,
                "reason": reason,
            }),
        )
        .await;
    tracing::warn!(path, reason, detail = %message, "CSRF guard rejected request");
    ApiError::Forbidden(message).into_response()
}

pub async fn csrf_guard_middleware(
    State(state): State<Arc<ServerState>>,
    req: Request,
    next: Next,
) -> Response {
    let proxy = state.proxy.snapshot();
    let is_mutating = matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if !is_mutating {
        return next.run(req).await;
    }

    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let req_ctx = req.extensions().get::<RequestContext>().cloned();
    let is_cookie_only_auth_endpoint = matches!(
        path.as_str(),
        "/auth/logout"
            | "/api/v1/auth/logout"
            | "/auth/login"
            | "/api/v1/auth/login"
            | "/auth/setup"
            | "/api/v1/auth/setup"
            | "/auth/jellyfin/login"
            | "/api/v1/auth/jellyfin/login"
            | "/auth/plex/start"
            | "/api/v1/auth/plex/start"
            | "/auth/plex/poll"
            | "/api/v1/auth/plex/poll"
            | "/auth/oidc/start"
            | "/api/v1/auth/oidc/start"
            | "/auth/forward"
            | "/api/v1/auth/forward"
    );

    if !is_cookie_only_auth_endpoint {
        let has_non_empty_api_key = req
            .headers()
            .get(API_KEY_HEADER_NAME)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());

        let has_non_empty_bearer = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| {
                let trimmed = raw.trim();
                trimmed
                    .get(..7)
                    .filter(|p| p.eq_ignore_ascii_case("bearer "))
                    .map(|_| trimmed[7..].trim())
            })
            .is_some_and(|s| !s.is_empty());

        if has_non_empty_api_key || has_non_empty_bearer {
            return next.run(req).await;
        }
    }

    let xrw = req
        .headers()
        .get(CSRF_HEADER_NAME)
        .and_then(|v| v.to_str().ok())
        .map(str::trim);

    if xrw != Some(CSRF_HEADER_VALUE) {
        return reject_csrf(
            &state,
            &method,
            &path,
            req_ctx,
            "missing_or_invalid_x_requested_with",
            "Missing or invalid X-Requested-With header".to_string(),
        )
        .await;
    }

    let origin_header = if let Some(origin_val) = req.headers().get(header::ORIGIN) {
        let Ok(raw) = origin_val.to_str() else {
            return reject_csrf(
                &state,
                &method,
                &path,
                req_ctx,
                "invalid_origin_header",
                "Invalid Origin header".to_string(),
            )
            .await;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return reject_csrf(
                &state,
                &method,
                &path,
                req_ctx,
                "empty_origin_header",
                "Empty Origin header".to_string(),
            )
            .await;
        }
        Some(trimmed.to_string())
    } else if let Some(referer_val) = req.headers().get(header::REFERER) {
        let Ok(raw) = referer_val.to_str() else {
            return reject_csrf(
                &state,
                &method,
                &path,
                req_ctx,
                "invalid_referer_header",
                "Invalid Referer header".to_string(),
            )
            .await;
        };
        let Ok(parsed) = Url::parse(raw.trim()) else {
            return reject_csrf(
                &state,
                &method,
                &path,
                req_ctx,
                "malformed_referer_header",
                "Malformed Referer header".to_string(),
            )
            .await;
        };
        let origin = parsed.origin().ascii_serialization();
        if origin == "null" {
            return reject_csrf(
                &state,
                &method,
                &path,
                req_ctx,
                "opaque_referer_origin",
                "Opaque Referer origin rejected".to_string(),
            )
            .await;
        }
        Some(origin)
    } else {
        None
    };

    if let Some(origin) = origin_header {
        let effective_origin = req_ctx
            .as_ref()
            .and_then(RequestContext::effective_origin);

        let matches_public = proxy
            .public_origin
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(&origin));
        let matches_effective = effective_origin
            .as_deref()
            .is_some_and(|e| e.eq_ignore_ascii_case(&origin));

        if !matches_public && !matches_effective {
            return reject_csrf(
                &state,
                &method,
                &path,
                req_ctx,
                "cross_origin_mismatch",
                format!("Cross-origin request rejected (origin: {origin})"),
            )
            .await;
        }
    }

    next.run(req).await
}

/// Authenticated principal extractor checking `X-Api-Key`, `Authorization: Bearer`,
/// and finally the `marquee_v2_session` cookie.
pub struct AuthUser(pub AuthPrincipal);

fn record_actor_slot(parts: &Parts, principal: &AuthPrincipal) {
    if let Some(slot) = parts.extensions.get::<AuditActorSlot>() {
        slot.set(AuditActor {
            user_id: principal.user_id,
            username: principal.username.clone(),
            auth_method: principal.auth_method,
        });
    }
}

impl FromRequestParts<Arc<ServerState>> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<ServerState>,
    ) -> Result<Self, Self::Rejection> {
        if let Some(val) = parts.headers.get(API_KEY_HEADER_NAME) {
            let raw = val
                .to_str()
                .ok()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    tracing::warn!(auth_source = "x-api-key", "rejected empty or invalid API key header");
                    ApiError::Unauthorized("Invalid API key".to_string())
                })?;
            let principal = state
                .runtime
                .auth
                .authenticate_api_key(raw)
                .await
                .inspect_err(|_| {
                    tracing::warn!(auth_source = "x-api-key", "API key authentication failed");
                })?;
            tracing::Span::current()
                .record("user_id", tracing::field::display(&principal.user_id));
            record_actor_slot(parts, &principal);
            return Ok(Self(principal));
        }

        if let Some(val) = parts.headers.get(header::AUTHORIZATION)
            && let Ok(trimmed) = val.to_str().map(str::trim)
            && trimmed
                .as_bytes()
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"bearer "))
        {
            let token = trimmed[7..].trim();
            if token.is_empty() {
                tracing::warn!(auth_source = "bearer", "rejected empty Bearer token");
                return Err(ApiError::Unauthorized("Invalid Bearer token".to_string()));
            }
            let principal = state
                .runtime
                .auth
                .authenticate_api_key(token)
                .await
                .inspect_err(|_| {
                    tracing::warn!(auth_source = "bearer", "Bearer token authentication failed");
                })?;
            tracing::Span::current()
                .record("user_id", tracing::field::display(&principal.user_id));
            record_actor_slot(parts, &principal);
            return Ok(Self(principal));
        }

        let jar = CookieJar::from_headers(&parts.headers);
        let Some(cookie) = jar.get(SESSION_COOKIE_NAME) else {
            return Err(ApiError::Unauthorized("Authentication required".to_string()));
        };
        let principal = state
            .runtime
            .auth
            .authenticate_session(cookie.value())
            .await
            .inspect_err(|_| {
                tracing::debug!(auth_source = "cookie", "session cookie authentication failed");
            })?;
        tracing::Span::current()
            .record("user_id", tracing::field::display(&principal.user_id));
        record_actor_slot(parts, &principal);
        Ok(Self(principal))
    }
}
