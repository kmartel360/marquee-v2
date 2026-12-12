use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderValue},
    middleware::Next,
    response::Response,
};
use ipnet::IpNet;
use url::Url;

const MAX_USER_AGENT_LEN: usize = 512;

#[derive(Debug, Clone)]
pub struct ProxyConfig {
    pub trusted_proxies: Vec<IpNet>,
    pub public_origin: Option<String>,
    pub base_path: String,
    pub frame_ancestors: String,
    pub csp_header: HeaderValue,
    pub frame_options_header: Option<HeaderValue>,
    pub trust_cf_connecting_ip: bool,
    warned_missing_connect_info: Arc<AtomicBool>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        let frame_ancestors = "'self'".to_string();
        let (csp_header, frame_options_header) = build_csp_headers(&frame_ancestors);
        Self {
            trusted_proxies: Vec::new(),
            public_origin: None,
            base_path: String::new(),
            frame_ancestors,
            csp_header,
            frame_options_header,
            trust_cf_connecting_ip: false,
            warned_missing_connect_info: Arc::new(AtomicBool::new(false)),
        }
    }
}

fn build_csp_headers(frame_ancestors: &str) -> (HeaderValue, Option<HeaderValue>) {
    let csp = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self'; object-src 'none'; frame-ancestors {frame_ancestors}; base-uri 'self'; form-action 'self'"
    );
    let csp_header = HeaderValue::from_str(&csp).unwrap_or_else(|_| {
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self'; object-src 'none'; frame-ancestors 'self'; base-uri 'self'; form-action 'self'",
        )
    });
    let frame_options_header = match frame_ancestors.trim() {
        "'none'" => Some(HeaderValue::from_static("DENY")),
        "'self'" => Some(HeaderValue::from_static("SAMEORIGIN")),
        _ => None,
    };
    (csp_header, frame_options_header)
}

fn sanitize_frame_ancestors(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || trimmed.contains(';')
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        tracing::warn!("Invalid FRAME_ANCESTORS value ignored; defaulting to 'self'");
        return "'self'".to_string();
    }
    trimmed.to_string()
}

fn normalize_base_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "/" {
        String::new()
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    }
}

impl ProxyConfig {
    pub fn from_env() -> Self {
        let trusted_proxies: Vec<IpNet> = std::env::var("TRUSTED_PROXIES")
            .ok()
            .map(|raw| {
                raw.split(',')
                    .filter_map(|part| {
                        let t = part.trim();
                        if t.is_empty() {
                            return None;
                        }
                        if let Ok(net) = t.parse::<IpNet>() {
                            return Some(canonicalize_ip_net(net));
                        }
                        if let Ok(ip) = t.parse::<IpAddr>() {
                            return Some(IpNet::from(ip.to_canonical()));
                        }
                        tracing::warn!(entry = t, "Ignoring invalid TRUSTED_PROXIES entry");
                        None
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut public_origin = None;
        let mut base_path = String::new();
        let mut public_is_https = false;
        if let Ok(raw) = std::env::var("PUBLIC_URL") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                match Url::parse(trimmed) {
                    Ok(u) if matches!(u.scheme(), "http" | "https") => {
                        let origin = u.origin().ascii_serialization();
                        if origin != "null" {
                            public_origin = Some(origin);
                            public_is_https = u.scheme() == "https";
                        }
                        base_path = normalize_base_path(u.path());
                    }
                    _ => {
                        tracing::warn!(public_url = trimmed, "Ignoring invalid PUBLIC_URL value");
                    }
                }
            }
        }

        if public_is_https && trusted_proxies.is_empty() {
            tracing::warn!(
                "PUBLIC_URL is https:// but TRUSTED_PROXIES is empty; proxy X-Forwarded-Proto headers will be ignored and session cookies may omit Secure"
            );
        }

        let frame_ancestors = std::env::var("FRAME_ANCESTORS")
            .ok()
            .map(|s| sanitize_frame_ancestors(&s))
            .unwrap_or_else(|| "'self'".to_string());
        let (csp_header, frame_options_header) = build_csp_headers(&frame_ancestors);

        let trust_cf_connecting_ip = std::env::var("TRUST_CF_CONNECTING_IP")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));

        Self {
            trusted_proxies,
            public_origin,
            base_path,
            frame_ancestors,
            csp_header,
            frame_options_header,
            trust_cf_connecting_ip,
            warned_missing_connect_info: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_trusted_proxy(&self, ip: IpAddr) -> bool {
        let canonical = ip.to_canonical();
        self.trusted_proxies
            .iter()
            .any(|net| net.contains(&canonical))
    }

    pub fn cookie_path(&self) -> &str {
        if self.base_path.is_empty() {
            "/"
        } else {
            &self.base_path
        }
    }
}

#[derive(Debug, Clone)]
pub struct RequestContext {
    pub peer_ip: Option<IpAddr>,
    pub client_ip: Option<IpAddr>,
    pub is_trusted_proxy: bool,
    pub effective_scheme: String,
    pub effective_host: Option<String>,
    pub is_https: bool,
    pub user_agent: Option<String>,
}

impl RequestContext {
    pub fn client_ip_string(&self) -> Option<String> {
        self.client_ip.map(|ip| ip.to_string())
    }

    pub fn audit_context(&self) -> marquee_core::AuditContext {
        marquee_core::AuditContext::new(self.client_ip_string(), self.user_agent.clone())
    }

    pub fn effective_origin(&self) -> Option<String> {
        self.effective_host.as_ref().and_then(|host| {
            let candidate = format!("{}://{host}", self.effective_scheme);
            Url::parse(&candidate)
                .ok()
                .map(|u| u.origin().ascii_serialization())
                .filter(|o| o != "null")
        })
    }

    pub fn from_headers(config: &ProxyConfig, peer_ip: IpAddr, headers: &HeaderMap) -> Self {
        Self::from_headers_opt(config, Some(peer_ip), headers)
    }

    pub fn from_headers_opt(
        config: &ProxyConfig,
        peer_ip: Option<IpAddr>,
        headers: &HeaderMap,
    ) -> Self {
        let peer_ip = peer_ip.map(|ip| ip.to_canonical());
        let is_trusted_proxy = peer_ip.is_some_and(|ip| config.is_trusted_proxy(ip));

        let raw_host = last_header_comma_item(headers, "host");
        let user_agent = last_header_str(headers, "user-agent").map(|ua| {
            if ua.chars().count() > MAX_USER_AGENT_LEN {
                ua.chars().take(MAX_USER_AGENT_LEN).collect()
            } else {
                ua
            }
        });

        let client_ip = match (peer_ip, is_trusted_proxy) {
            (Some(peer), true) => Some(resolve_trusted_client_ip(config, peer, headers)),
            (Some(peer), false) => Some(peer),
            (None, _) => None,
        };

        let effective_scheme = if is_trusted_proxy {
            last_header_comma_item(headers, "x-forwarded-proto")
                .map(|s| s.to_ascii_lowercase())
                .filter(|s| s == "http" || s == "https")
                .unwrap_or_else(|| "http".to_string())
        } else {
            "http".to_string()
        };

        let effective_host = if is_trusted_proxy {
            last_header_comma_item(headers, "x-forwarded-host")
                .as_deref()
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
        .map(|ci| ci.0.ip());

    if peer_ip.is_none()
        && !proxy.trusted_proxies.is_empty()
        && !proxy.warned_missing_connect_info.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(
            "ConnectInfo<SocketAddr> missing on request while TRUSTED_PROXIES is configured; forwarding headers will not be trusted"
        );
    }

    let ctx = RequestContext::from_headers_opt(&proxy, peer_ip, req.headers());
    if let Some(ip) = ctx.client_ip {
        tracing::Span::current().record("client_ip", tracing::field::display(ip));
    }
    req.extensions_mut().insert(ctx);
    next.run(req).await
}

fn resolve_trusted_client_ip(
    config: &ProxyConfig,
    peer_ip: IpAddr,
    headers: &HeaderMap,
) -> IpAddr {
    // SECURITY NOTE: When `TRUST_CF_CONNECTING_IP=true`, any peer in `TRUSTED_PROXIES`
    // is trusted to supply `CF-Connecting-IP` ahead of `X-Forwarded-For`. Operators
    // running a mixed-traffic local reverse proxy (Cloudflare + direct LAN) must strip
    // `CF-Connecting-IP` on non-Cloudflare listeners to prevent client IP spoofing.
    if config.trust_cf_connecting_ip
        && let Some(raw_cf) = last_header_str(headers, "cf-connecting-ip")
        && let Ok(ip) = raw_cf.parse::<IpAddr>()
    {
        return ip.to_canonical();
    }

    let mut parsed_xff = Vec::new();
    for val in headers.get_all("x-forwarded-for") {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for item in raw.split(',') {
            if let Ok(ip) = item.trim().parse::<IpAddr>() {
                parsed_xff.push(ip.to_canonical());
            }
        }
    }

    if !parsed_xff.is_empty() {
        for ip in parsed_xff.iter().rev() {
            if !config.is_trusted_proxy(*ip) {
                return *ip;
            }
        }
        if let Some(first) = parsed_xff.first() {
            return *first;
        }
    }

    peer_ip
}

fn canonicalize_ip_net(net: IpNet) -> IpNet {
    match net {
        IpNet::V6(v6) => {
            if let Some(ipv4) = v6.addr().to_ipv4_mapped()
                && v6.prefix_len() >= 96
            {
                let v4_prefix = v6.prefix_len() - 96;
                if let Ok(v4_net) = ipnet::Ipv4Net::new(ipv4, v4_prefix) {
                    return IpNet::V4(v4_net);
                }
            }
            IpNet::V6(v6)
        }
        other => other,
    }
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

fn last_header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::trim)
        .rfind(|s| !s.is_empty())
        .map(str::to_string)
}

fn last_header_comma_item(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .rfind(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn cloudflare_connecting_ip_takes_precedence_over_xff_when_enabled() {
        let cfg = ProxyConfig {
            trusted_proxies: vec![canonicalize_ip_net("::ffff:127.0.0.1/128".parse().unwrap())],
            trust_cf_connecting_ip: true,
            ..Default::default()
        };

        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "172.68.10.5".parse().unwrap());
        headers.insert("cf-connecting-ip", "203.0.113.77".parse().unwrap());

        let ctx = RequestContext::from_headers(&cfg, IpAddr::V4(Ipv4Addr::LOCALHOST), &headers);
        assert!(ctx.is_trusted_proxy);
        assert_eq!(
            ctx.client_ip,
            Some("203.0.113.77".parse::<IpAddr>().unwrap())
        );

        // Ignored when peer is untrusted even if header is present.
        let untrusted = RequestContext::from_headers(
            &cfg,
            IpAddr::V4(Ipv4Addr::new(198, 51, 100, 99)),
            &headers,
        );
        assert!(!untrusted.is_trusted_proxy);
        assert_eq!(
            untrusted.client_ip,
            Some(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 99)))
        );
    }
}
