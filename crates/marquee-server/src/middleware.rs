use std::collections::HashMap;
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    extract::{FromRequestParts, Request, State},
    http::{HeaderName, HeaderValue, Method, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use axum_extra::extract::cookie::CookieJar;
use governor::{Quota, RateLimiter, clock::DefaultClock, state::InMemoryState, state::NotKeyed};
use moka::future::Cache;
use tokio::sync::Semaphore;
use url::Url;

use marquee_core::{AppRuntime, AuthPrincipal};
use marquee_domain::UserId;

use crate::error::ApiError;
use crate::proxy::{ProxyConfig, RequestContext};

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

#[derive(Clone)]
pub struct ServerState {
    pub runtime: Arc<AppRuntime>,
    pub proxy: Arc<ProxyConfig>,
    pub sse_semaphore: Arc<Semaphore>,
    pub sse_user_counts: Arc<Mutex<HashMap<UserId, usize>>>,
    pub auth_rate_limiter: Arc<AuthRateLimiter>,
}

pub async fn auth_rate_limit_middleware(
    State(limiter): State<Arc<AuthRateLimiter>>,
    req: Request,
    next: Next,
) -> Response {
    let client_ip = req
        .extensions()
        .get::<RequestContext>()
        .and_then(|ctx| ctx.client_ip);

    if !limiter.check(client_ip).await {
        tracing::warn!(
            client_ip = ?client_ip,
            path = %req.uri().path(),
            "authentication rate limit exceeded"
        );
        return ApiError::TooManyRequests(
            "Too many authentication attempts; please try again later".to_string(),
        )
        .into_response();
    }

    next.run(req).await
}

pub async fn security_headers_middleware(
    State(proxy): State<Arc<ProxyConfig>>,
    req: Request,
    next: Next,
) -> Response {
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

pub async fn csrf_guard_middleware(
    State(proxy): State<Arc<ProxyConfig>>,
    req: Request,
    next: Next,
) -> Response {
    let is_mutating = matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if !is_mutating {
        return next.run(req).await;
    }

    let path = req.uri().path();
    let is_cookie_only_auth_endpoint = matches!(
        path,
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
        tracing::warn!(path, "CSRF guard rejected request: missing or invalid X-Requested-With header");
        return ApiError::Forbidden("Missing or invalid X-Requested-With header".to_string())
            .into_response();
    }

    let origin_header = if let Some(origin_val) = req.headers().get(header::ORIGIN) {
        let Ok(raw) = origin_val.to_str() else {
            tracing::warn!(path, "CSRF guard rejected request: invalid Origin header");
            return ApiError::Forbidden("Invalid Origin header".to_string()).into_response();
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            tracing::warn!(path, "CSRF guard rejected request: empty Origin header");
            return ApiError::Forbidden("Empty Origin header".to_string()).into_response();
        }
        Some(trimmed.to_string())
    } else if let Some(referer_val) = req.headers().get(header::REFERER) {
        let Ok(raw) = referer_val.to_str() else {
            tracing::warn!(path, "CSRF guard rejected request: invalid Referer header");
            return ApiError::Forbidden("Invalid Referer header".to_string()).into_response();
        };
        let Ok(parsed) = Url::parse(raw.trim()) else {
            tracing::warn!(path, "CSRF guard rejected request: malformed Referer header");
            return ApiError::Forbidden("Malformed Referer header".to_string()).into_response();
        };
        let origin = parsed.origin().ascii_serialization();
        if origin == "null" {
            tracing::warn!(path, "CSRF guard rejected request: opaque Referer origin");
            return ApiError::Forbidden("Opaque Referer origin rejected".to_string())
                .into_response();
        }
        Some(origin)
    } else {
        None
    };

    if let Some(origin) = origin_header {
        let effective_origin = req
            .extensions()
            .get::<RequestContext>()
            .and_then(RequestContext::effective_origin);

        let matches_public = proxy
            .public_origin
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(&origin));
        let matches_effective = effective_origin
            .as_deref()
            .is_some_and(|e| e.eq_ignore_ascii_case(&origin));

        if !matches_public && !matches_effective {
            tracing::warn!(
                path,
                origin = %origin,
                "CSRF guard rejected cross-origin request"
            );
            return ApiError::Forbidden(format!("Cross-origin request rejected (origin: {origin})"))
                .into_response();
        }
    }

    next.run(req).await
}

/// Authenticated principal extractor checking `X-Api-Key`, `Authorization: Bearer`,
/// and finally the `marquee_v2_session` cookie.
pub struct AuthUser(pub AuthPrincipal);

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
        Ok(Self(principal))
    }
}
