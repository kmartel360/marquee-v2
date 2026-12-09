use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::{
    extract::{ConnectInfo, Request, State},
    http::HeaderMap,
    middleware::Next,
    response::Response,
};
use ipnet::IpNet;
use url::Url;

#[derive(Debug, Clone)]
pub struct ProxyConfig {
    pub trusted_proxies: Vec<IpNet>,
    pub public_origin: Option<String>,
    pub frame_ancestors: String,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            trusted_proxies: Vec::new(),
            public_origin: None,
            frame_ancestors: "'self'".to_string(),
        }
    }
}

impl ProxyConfig {
    pub fn from_env() -> Self {
        let trusted_proxies = std::env::var("TRUSTED_PROXIES")
            .ok()
            .map(|raw| {
                raw.split(',')
                    .filter_map(|part| {
                        let t = part.trim();
                        if t.is_empty() {
                            return None;
                        }
                        t.parse::<IpNet>()
                            .or_else(|_| t.parse::<IpAddr>().map(IpNet::from))
                            .ok()
                    })
                    .collect()
            })
            .unwrap_or_default();

        let public_origin = std::env::var("PUBLIC_URL")
            .ok()
            .and_then(|raw| Url::parse(raw.trim()).ok())
            .map(|u| u.origin().ascii_serialization())
            .filter(|o| o != "null");

        let frame_ancestors = std::env::var("FRAME_ANCESTORS")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "'self'".to_string());

        Self {
            trusted_proxies,
            public_origin,
            frame_ancestors,
        }
    }

    pub fn is_trusted_proxy(&self, ip: IpAddr) -> bool {
        let canonical = ip.to_canonical();
        self.trusted_proxies
            .iter()
            .any(|net| net.contains(&canonical))
    }
}

#[derive(Debug, Clone)]
pub struct RequestContext {
    pub peer_ip: IpAddr,
    pub client_ip: IpAddr,
    pub is_trusted_proxy: bool,
    pub effective_scheme: String,
    pub effective_host: Option<String>,
    pub is_https: bool,
    pub user_agent: Option<String>,
}

impl RequestContext {
    pub fn effective_origin(&self) -> Option<String> {
        self.effective_host
            .as_ref()
            .map(|host| format!("{}://{host}", self.effective_scheme))
    }

    pub fn from_headers(config: &ProxyConfig, peer_ip: IpAddr, headers: &HeaderMap) -> Self {
        let peer_ip = peer_ip.to_canonical();
        let is_trusted_proxy = config.is_trusted_proxy(peer_ip);

        let raw_host = header_str(headers, "host");
        let xff = header_str(headers, "x-forwarded-for");
        let xfp = header_str(headers, "x-forwarded-proto");
        let xfh = header_str(headers, "x-forwarded-host");
        let cf_ip = header_str(headers, "cf-connecting-ip");
        let user_agent = header_str(headers, "user-agent");

        let client_ip = if is_trusted_proxy {
            resolve_trusted_client_ip(config, peer_ip, cf_ip.as_deref(), xff.as_deref())
        } else {
            peer_ip
        };

        let effective_scheme = if is_trusted_proxy {
            xfp.as_deref()
                .and_then(|v| v.split(',').next())
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| s == "http" || s == "https")
                .unwrap_or_else(|| "http".to_string())
        } else {
            "http".to_string()
        };

        let effective_host = if is_trusted_proxy {
            xfh.as_deref()
                .and_then(|v| v.split(',').next())
                .and_then(sanitize_host)
                .or_else(|| raw_host.as_deref().and_then(sanitize_host))
        } else {
            raw_host.as_deref().and_then(sanitize_host)
        };

        let is_https = effective_scheme == "https";

        Self {
            peer_ip,
            client_ip,
            is_trusted_proxy,
            effective_scheme,
            effective_host,
            is_https,
            user_agent,
        }
    }
}

pub async fn proxy_context_middleware(
    State(proxy): State<Arc<ProxyConfig>>,
    mut req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let peer_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));

    let ctx = RequestContext::from_headers(&proxy, peer_ip, req.headers());
    req.extensions_mut().insert(ctx);
    next.run(req).await
}

fn resolve_trusted_client_ip(
    config: &ProxyConfig,
    peer_ip: IpAddr,
    cf_ip: Option<&str>,
    xff: Option<&str>,
) -> IpAddr {
    if let Some(raw) = xff {
        let parsed: Vec<IpAddr> = raw
            .split(',')
            .filter_map(|s| s.trim().parse::<IpAddr>().ok().map(|ip| ip.to_canonical()))
            .collect();

        for ip in parsed.iter().rev() {
            if !config.is_trusted_proxy(*ip) {
                return *ip;
            }
        }
        if let Some(first) = parsed.first() {
            return *first;
        }
    }

    if let Some(raw) = cf_ip
        && let Ok(ip) = raw.trim().parse::<IpAddr>()
    {
        return ip.to_canonical();
    }

    peer_ip
}

fn sanitize_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 255
        || trimmed.chars().any(|c| {
            !c.is_ascii()
                || c.is_ascii_control()
                || c.is_ascii_whitespace()
                || matches!(c, '/' | '\\' | '@' | '?' | '#')
        })
    {
        return None;
    }
    let parsed = Url::parse(&format!("http://{trimmed}")).ok()?;
    if parsed.host_str().is_none() || parsed.path() != "/" || !parsed.username().is_empty() {
        return None;
    }
    Some(trimmed.to_string())
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}
