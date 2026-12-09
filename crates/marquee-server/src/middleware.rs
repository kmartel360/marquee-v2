use std::sync::Arc;

use axum::{
    extract::{FromRequestParts, Request, State},
    http::{HeaderName, HeaderValue, Method, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use axum_extra::extract::cookie::CookieJar;
use url::Url;

use marquee_core::{AppRuntime, AuthPrincipal};

use crate::error::ApiError;
use crate::proxy::{ProxyConfig, RequestContext};

pub const SESSION_COOKIE_NAME: &str = "marquee_session";
pub const CSRF_HEADER_NAME: &str = "x-requested-with";
pub const CSRF_HEADER_VALUE: &str = "Marquee";
pub const API_KEY_HEADER_NAME: &str = "x-api-key";

#[derive(Clone)]
pub struct ServerState {
    pub runtime: Arc<AppRuntime>,
    pub proxy: Arc<ProxyConfig>,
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

    let csp = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self'; object-src 'none'; frame-ancestors {}; base-uri 'self'; form-action 'self'",
        proxy.frame_ancestors
    );
    if let Ok(val) = HeaderValue::from_str(&csp) {
        headers.insert(header::CONTENT_SECURITY_POLICY, val);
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

    let xrw = req
        .headers()
        .get(CSRF_HEADER_NAME)
        .and_then(|v| v.to_str().ok())
        .map(str::trim);

    if xrw != Some(CSRF_HEADER_VALUE) {
        return ApiError::Forbidden("Missing or invalid X-Requested-With header".to_string())
            .into_response();
    }

    let origin_header = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            req.headers()
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok())
                .and_then(|r| Url::parse(r).ok())
                .map(|u| u.origin().ascii_serialization())
                .filter(|o| o != "null")
        });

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
            return ApiError::Forbidden(format!("Cross-origin request rejected (origin: {origin})"))
                .into_response();
        }
    }

    next.run(req).await
}

/// Authenticated principal extractor checking `X-Api-Key`, `Authorization: Bearer`,
/// and finally the `marquee_session` cookie.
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
                .ok_or_else(|| ApiError::Unauthorized("Invalid API key".to_string()))?;
            let principal = state.runtime.auth.authenticate_api_key(raw).await?;
            return Ok(Self(principal));
        }

        if let Some(val) = parts.headers.get(header::AUTHORIZATION) {
            let raw = val
                .to_str()
                .ok()
                .map(str::trim)
                .and_then(|s| {
                    s.get(..7)
                        .filter(|p| p.eq_ignore_ascii_case("bearer "))
                        .map(|_| s[7..].trim())
                })
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::Unauthorized("Invalid Bearer token".to_string()))?;
            let principal = state.runtime.auth.authenticate_api_key(raw).await?;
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
            .await?;
        Ok(Self(principal))
    }
}
