use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Certificate, Client, Proxy};
use url::Url;

const SENSITIVE_QUERY_KEYS: &[&str] = &[
    "apikey",
    "api_key",
    "passkey",
    "torrent_pass",
    "authkey",
    "rsskey",
    "token",
    "access_token",
    "key",
    "secret",
    "password",
    "pwd",
    "auth",
];

/// Returns true if an IP address belongs to cloud instance metadata ranges or link-local ranges
/// (AWS/GCP/Azure `169.254.0.0/16`, Alibaba `100.100.100.200`, AWS IPv6 `fd00:ec2::254`, IPv6 link-local `fe80::/10`).
pub fn is_blocked_metadata_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            (o[0] == 169 && o[1] == 254) || o == [100, 100, 100, 200]
        }
        IpAddr::V6(v6) => {
            v6 == std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Custom DNS resolver that enforces cloud metadata IP blocking on resolved addresses
/// (preventing DNS-rebinding bypasses of `reject_cloud_metadata_url`).
#[derive(Debug, Default)]
struct MetadataSafeDnsResolver;

impl Resolve for MetadataSafeDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .collect();
            for addr in &addrs {
                if is_blocked_metadata_ip(addr.ip()) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "Resolved address is in a blocked cloud metadata / link-local range",
                    ))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
            }
            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

/// Rejects URLs targeting cloud instance metadata endpoints (AWS/GCP/Azure/OpenStack/Alibaba)
/// or non-HTTP(S) schemes while still allowing normal homelab LAN/Docker addresses.
pub fn reject_cloud_metadata_url(raw_url: &str) -> Result<()> {
    let parsed = Url::parse(raw_url.trim()).context("Invalid URL")?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => bail!("Unsupported URL scheme '{other}'; expected http or https"),
    }

    let host = parsed
        .host_str()
        .context("URL is missing a host")?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();

    if matches!(
        host.as_str(),
        "169.254.169.254"
            | "169.254.170.2"
            | "100.100.100.200"
            | "metadata.google.internal"
            | "metadata.goog"
            | "fd00:ec2::254"
    ) {
        bail!("Requests to cloud metadata endpoints are blocked");
    }

    if let Ok(ip) = host.parse::<IpAddr>()
        && is_blocked_metadata_ip(ip)
    {
        bail!("Requests to cloud metadata / link-local addresses are blocked");
    }

    Ok(())
}

/// Returns true iff both URLs parse cleanly and share the exact same scheme, host, and effective port.
/// Used to prevent test endpoints from sending stored encrypted secrets to an overridden destination host.
pub fn same_url_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (Url::parse(a.trim()), Url::parse(b.trim())) else {
        return false;
    };
    ua.scheme().eq_ignore_ascii_case(ub.scheme())
        && ua.host_str().map(str::to_ascii_lowercase) == ub.host_str().map(str::to_ascii_lowercase)
        && ua.port_or_known_default() == ub.port_or_known_default()
}

/// Redact sensitive key=value pairs in an `additional_params` string (e.g. `&passkey=secret&freeleech=1`).
pub fn redact_additional_params(raw: &str) -> String {
    raw.split('&')
        .filter(|part| !part.trim().is_empty())
        .map(|part| {
            if let Some((k, _)) = part.split_once('=') {
                let kl = k.trim().to_ascii_lowercase();
                if SENSITIVE_QUERY_KEYS.contains(&kl.as_str()) {
                    format!("{}=REDACTED", k.trim())
                } else {
                    part.to_string()
                }
            } else {
                part.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Redact credentials and sensitive query parameters (e.g. `apikey`, `passkey`) from a URL
/// before returning it to clients or logging it.
pub fn redact_url_secrets(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return raw.to_string();
    };
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);

    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(k, v)| {
            let lower = k.to_ascii_lowercase();
            if SENSITIVE_QUERY_KEYS.contains(&lower.as_str()) {
                (k.into_owned(), "REDACTED".to_string())
            } else {
                (k.into_owned(), v.into_owned())
            }
        })
        .collect();

    if pairs.is_empty() {
        parsed.set_query(None);
    } else {
        let mut ser = parsed.query_pairs_mut();
        ser.clear();
        for (k, v) in pairs {
            ser.append_pair(&k, &v);
        }
    }

    parsed.to_string()
}

/// Shared outbound HTTP client factory supporting:
/// - Standard `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` (including SOCKS5 for Gluetun/VPN)
/// - Automatic loading of custom CA certificates (`.pem` / `.crt`) from `$CONFIG_DIR/certs/`
/// - Per-integration TLS verification override for self-signed homelab services
#[derive(Debug, Clone)]
pub struct HttpClientFactory {
    certs_dir: PathBuf,
    custom_certs: Vec<Certificate>,
    loaded_cert_files: Vec<String>,
    cached_default: Option<Client>,
}

impl Default for HttpClientFactory {
    fn default() -> Self {
        Self::new_default()
    }
}

impl HttpClientFactory {
    /// Construct a default factory with no custom CA directory on disk (useful in tests).
    pub fn new_default() -> Self {
        let mut factory = Self {
            certs_dir: PathBuf::new(),
            custom_certs: Vec::new(),
            loaded_cert_files: Vec::new(),
            cached_default: None,
        };
        factory.cached_default = factory.build(false, None).ok();
        factory
    }

    pub fn from_config_dir(config_dir: &Path) -> Self {
        let certs_dir = config_dir.join("certs");
        let (custom_certs, loaded_cert_files) = load_custom_certs(&certs_dir);
        if !loaded_cert_files.is_empty() {
            tracing::info!(
                count = loaded_cert_files.len(),
                files = ?loaded_cert_files,
                "loaded custom CA certificates"
            );
        }
        let mut factory = Self {
            certs_dir,
            custom_certs,
            loaded_cert_files,
            cached_default: None,
        };
        factory.cached_default = factory.build(false, None).ok();
        factory
    }

    pub fn certs_dir(&self) -> &Path {
        &self.certs_dir
    }

    pub fn loaded_cert_files(&self) -> &[String] {
        &self.loaded_cert_files
    }

    pub fn build(&self, allow_insecure_tls: bool, explicit_proxy: Option<&str>) -> Result<Client> {
        self.build_with_redirect_policy(
            allow_insecure_tls,
            explicit_proxy,
            reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    return attempt.error("Too many redirects");
                }
                if let Err(err) = reject_cloud_metadata_url(attempt.url().as_str()) {
                    return attempt.error(err);
                }
                attempt.follow()
            }),
        )
    }

    /// Builds an outbound HTTP client that refuses to follow redirects.
    /// Use for credential-bearing requests (OIDC token exchange, Jellyfin/Emby
    /// password auth, etc.) so secrets are never forwarded across 3xx redirects.
    pub fn build_no_redirects(
        &self,
        allow_insecure_tls: bool,
        explicit_proxy: Option<&str>,
    ) -> Result<Client> {
        self.build_with_redirect_policy(
            allow_insecure_tls,
            explicit_proxy,
            reqwest::redirect::Policy::none(),
        )
    }

    fn build_with_redirect_policy(
        &self,
        allow_insecure_tls: bool,
        explicit_proxy: Option<&str>,
        redirect_policy: reqwest::redirect::Policy,
    ) -> Result<Client> {
        let mut builder = Client::builder()
            .user_agent(format!("Marquee/{}", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(10))
            .dns_resolver(Arc::new(MetadataSafeDnsResolver))
            .redirect(redirect_policy);

        for cert in &self.custom_certs {
            builder = builder.add_root_certificate(cert.clone());
        }

        if allow_insecure_tls {
            builder = builder.danger_accept_invalid_certs(true);
        }

        if let Some(proxy_url) = explicit_proxy.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = Proxy::all(proxy_url).context("Invalid outbound proxy URL")?;
            builder = builder.proxy(proxy);
        }

        builder.build().context("Failed to build outbound HTTP client")
    }

    pub fn default_client(&self) -> Result<Client> {
        if let Some(client) = &self.cached_default {
            return Ok(client.clone());
        }
        self.build(false, None)
    }
}

fn load_custom_certs(certs_dir: &Path) -> (Vec<Certificate>, Vec<String>) {
    let mut certs = Vec::new();
    let mut names = Vec::new();

    let Ok(entries) = std::fs::read_dir(certs_dir) else {
        return (certs, names);
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);

        if !matches!(ext.as_deref(), Some("pem" | "crt" | "cer")) {
            continue;
        }

        match std::fs::read(&path) {
            Ok(bytes) => {
                // Support both PEM bundles (multiple certs per file) and single DER/PEM certs.
                match Certificate::from_pem_bundle(&bytes) {
                    Ok(bundle) if !bundle.is_empty() => {
                        certs.extend(bundle);
                        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                            names.push(name.to_string());
                        }
                    }
                    _ => match Certificate::from_pem(&bytes)
                        .or_else(|_| Certificate::from_der(&bytes))
                    {
                        Ok(cert) => {
                            certs.push(cert);
                            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                                names.push(name.to_string());
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                path = %path.display(),
                                error = ?err,
                                "skipping invalid CA certificate file"
                            );
                        }
                    },
                }
            }
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = ?err,
                    "failed to read CA certificate file"
                );
            }
        }
    }

    (certs, names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn blocks_cloud_metadata_ips_and_allows_lan_ips() {
        assert!(is_blocked_metadata_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));
        assert!(is_blocked_metadata_ip(IpAddr::V4(Ipv4Addr::new(100, 100, 100, 200))));
        assert!(is_blocked_metadata_ip(IpAddr::V6(Ipv6Addr::new(
            0xfe80, 0, 0, 0, 0, 0, 0, 1
        ))));
        assert!(is_blocked_metadata_ip(IpAddr::V6(Ipv6Addr::new(
            0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254
        ))));

        // Standard homelab LAN / localhost remain allowed
        assert!(!is_blocked_metadata_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
        assert!(!is_blocked_metadata_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))));
        assert!(!is_blocked_metadata_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))));
    }

    #[test]
    fn rejects_metadata_urls_and_checks_origin_equality() {
        assert!(reject_cloud_metadata_url("http://169.254.169.254/latest/meta-data/").is_err());
        assert!(reject_cloud_metadata_url("http://metadata.google.internal/").is_err());
        assert!(reject_cloud_metadata_url("file:///etc/passwd").is_err());
        assert!(reject_cloud_metadata_url("http://192.168.0.19:8080/api").is_ok());

        assert!(same_url_origin(
            "HTTPS://Sonarr.local/api",
            "https://sonarr.local:443/other"
        ));
        assert!(!same_url_origin(
            "http://sonarr.local:8989",
            "http://sonarr.local:8990"
        ));
    }

    #[test]
    fn redacts_url_and_param_secrets() {
        assert_eq!(
            redact_url_secrets("https://user:secret@indexer.example/api?t=search&apikey=abc123&q=dune"),
            "https://indexer.example/api?t=search&apikey=REDACTED&q=dune"
        );
        assert_eq!(
            redact_additional_params("&passkey=supersecret&freeleech=1"),
            "passkey=REDACTED&freeleech=1"
        );
    }
}
