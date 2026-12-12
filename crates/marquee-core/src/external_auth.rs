use std::collections::HashMap;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use moka::future::Cache;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;
use url::Url;
use uuid::Uuid;

use marquee_db::{
    DbPools,
    entities::{
        media_servers, roles, sessions, settings as settings_entity, user_identities, user_roles,
        users,
    },
};
use marquee_domain::{MediaServerId, UserId};
use marquee_integrations::http::{
    DEFAULT_MAX_RESPONSE_BYTES, HttpClientFactory, read_limited_json, redact_urls_in_text,
    reject_cloud_metadata_url,
};
use marquee_integrations::media_servers::{
    PlexDiscoveryStore, plex_discovery::fetch_server_users as fetch_plex_server_users,
};

use crate::auth::{AuthPrincipal, AuthService, record_audit_tx};
use crate::crypto::{SecretKey, generate_opaque_token};
use crate::error::{CoreError, is_unique_violation};
use crate::settings::SettingsService;

const MEDIA_SERVER_TOKEN_AAD: &[u8] = b"marquee:media_server:api_token";

const DEFAULT_PLEX_API_BASE: &str = "https://plex.tv";
const PLEX_CLIENT_ID_SETTING_KEY: &str = "auth.plex_client_id";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthProvidersSummary {
    pub local_enabled: bool,
    pub oidc_enabled: bool,
    pub oidc_display_name: Option<String>,
    pub plex_enabled: bool,
    pub jellyfin_enabled: bool,
    pub forward_auth_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalServerUserView {
    pub external_id: String,
    pub username: String,
    pub email: Option<String>,
    pub thumb: Option<String>,
    pub is_owner: bool,
    pub is_admin: bool,
    pub disabled: bool,
    pub linked_user_id: Option<String>,
    pub linked_username: Option<String>,
    pub linked_roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalLinkedUserView {
    pub provider: String,
    pub external_id: String,
    pub external_username: Option<String>,
    pub external_email: Option<String>,
    pub user_id: String,
    pub username: String,
    pub email: Option<String>,
    pub roles: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarqueeUserOptionView {
    pub id: String,
    pub username: String,
    pub email: Option<String>,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalAuthUsersView {
    pub server_users: Vec<ExternalServerUserView>,
    pub linked_users: Vec<ExternalLinkedUserView>,
    pub marquee_users: Vec<MarqueeUserOptionView>,
}

#[derive(Debug, Clone)]
pub struct GrantExternalUserInput {
    pub external_id: String,
    pub external_username: String,
    pub external_email: Option<String>,
    /// `"link"` or `"create"`
    pub mode: String,
    pub marquee_user_id: Option<String>,
    pub role: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JellyfinRemoteUser {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Policy", default)]
    policy: JellyfinRemoteUserPolicy,
}

#[derive(Debug, Default, Deserialize)]
struct JellyfinRemoteUserPolicy {
    #[serde(rename = "IsAdministrator", default)]
    is_administrator: bool,
    #[serde(rename = "IsDisabled", default)]
    is_disabled: bool,
}

fn normalize_external_provider(raw: &str) -> Result<&'static str, CoreError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "plex" => Ok("plex"),
        "jellyfin" | "emby" => Ok("jellyfin"),
        other => Err(CoreError::validation(
            format!("Unsupported external auth provider '{other}'"),
            Some("provider"),
        )),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OidcStartResponse {
    pub authorize_url: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlexLoginPinResponse {
    pub pin_id: i64,
    pub code: String,
    pub auth_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlexLoginPollResponse {
    pub authorized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub principal: Option<AuthPrincipal>,
}

#[derive(Clone)]
struct PendingOidcState {
    code_verifier: String,
    nonce: String,
    redirect_uri: String,
    expected_issuer: String,
    token_endpoint: String,
    userinfo_endpoint: Option<String>,
    jwks_uri: Option<String>,
    allow_insecure_tls: bool,
}

#[derive(Clone)]
struct PendingPlexLoginPin {
    code: String,
    client_identifier: String,
    api_base_url: String,
}

#[derive(Deserialize)]
struct OidcDiscoveryDoc {
    #[serde(default)]
    issuer: Option<String>,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    userinfo_endpoint: Option<String>,
    #[serde(default)]
    jwks_uri: Option<String>,
}

#[derive(Deserialize)]
struct OidcTokenResponse {
    access_token: String,
    #[serde(default)]
    id_token: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OidcDiscoveryTestResult {
    pub issuer: String,
    pub authorization_endpoint: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct JellyfinConnectionTestResult {
    pub server_name: String,
    pub version: String,
}

#[derive(Deserialize)]
struct OidcClaims {
    sub: String,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

fn extract_claim_groups(extra: &serde_json::Map<String, Value>, claim_name: &str) -> Vec<String> {
    let key = claim_name.trim();
    if key.is_empty() {
        return Vec::new();
    }
    match extra.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::String(raw)) => raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn resolve_mapped_role<'a>(
    groups: &[String],
    group_role_map: &'a std::collections::BTreeMap<String, String>,
    default_role: &'a str,
) -> &'a str {
    if group_role_map.is_empty() || groups.is_empty() {
        return default_role;
    }
    // Prefer an exact match first, then case-insensitive match.
    for g in groups {
        if let Some(role) = group_role_map.get(g)
            && !role.trim().is_empty()
        {
            return role.trim();
        }
    }
    for g in groups {
        if let Some((_, role)) = group_role_map
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(g))
            && !role.trim().is_empty()
        {
            return role.trim();
        }
    }
    default_role
}

#[derive(Clone)]
pub struct ExternalAuthService {
    db: DbPools,
    auth: AuthService,
    settings: SettingsService,
    http: HttpClientFactory,
    oidc_states: Cache<String, PendingOidcState>,
    jwks_cache: Cache<String, JwkSet>,
    plex_pins: Cache<i64, PendingPlexLoginPin>,
    plex_client_id: std::sync::Arc<OnceCell<String>>,
    plex_api_base: String,
}

impl ExternalAuthService {
    pub fn new(
        db: DbPools,
        auth: AuthService,
        settings: SettingsService,
        http: HttpClientFactory,
    ) -> Self {
        Self {
            db,
            auth,
            settings,
            http,
            oidc_states: Cache::builder()
                .max_capacity(1000)
                .time_to_live(Duration::from_secs(600))
                .build(),
            jwks_cache: Cache::builder()
                .max_capacity(32)
                .time_to_live(Duration::from_secs(900))
                .build(),
            plex_pins: Cache::builder()
                .max_capacity(500)
                .time_to_live(Duration::from_secs(600))
                .build(),
            plex_client_id: std::sync::Arc::new(OnceCell::new()),
            plex_api_base: DEFAULT_PLEX_API_BASE.to_string(),
        }
    }

    /// Override the Plex API base URL (intended for integration tests using wiremock).
    pub fn with_plex_api_base(mut self, base_url: impl Into<String>) -> Self {
        self.plex_api_base = base_url.into().trim_end_matches('/').to_string();
        self
    }

    async fn plex_client_id(&self) -> Result<String, CoreError> {
        let id = self
            .plex_client_id
            .get_or_try_init(|| async {
                if let Some(row) = settings_entity::Entity::find_by_id(PLEX_CLIENT_ID_SETTING_KEY)
                    .one(self.db.read().conn())
                    .await?
                {
                    let trimmed = row.value_text.trim().to_string();
                    if !trimmed.is_empty() {
                        return Ok::<String, CoreError>(trimmed);
                    }
                }
                let generated = format!("marquee-auth-{}", Uuid::new_v4());
                let gen_clone = generated.clone();
                let now = Utc::now().fixed_offset();
                let stored = self
                    .db
                    .write_tx(|tx| {
                        let gen_clone = gen_clone.clone();
                        Box::pin(async move {
                            if let Some(row) =
                                settings_entity::Entity::find_by_id(PLEX_CLIENT_ID_SETTING_KEY)
                                    .one(tx)
                                    .await?
                            {
                                let trimmed = row.value_text.trim().to_string();
                                if !trimmed.is_empty() {
                                    return Ok::<String, CoreError>(trimmed);
                                }
                            }
                            settings_entity::ActiveModel {
                                key: Set(PLEX_CLIENT_ID_SETTING_KEY.to_string()),
                                schema_version: Set(1),
                                value_text: Set(gen_clone.clone()),
                                encrypted: Set(false),
                                updated_at: Set(now),
                            }
                            .insert(tx)
                            .await?;
                            Ok(gen_clone)
                        })
                    })
                    .await?;
                Ok(stored)
            })
            .await?;
        Ok(id.clone())
    }

    pub async fn list_providers(&self) -> Result<AuthProvidersSummary, CoreError> {
        let cfg = self.settings.get_auth().await?.settings;
        Ok(AuthProvidersSummary {
            local_enabled: cfg.local_auth_enabled,
            oidc_enabled: cfg.oidc.enabled
                && !cfg.oidc.issuer_url.is_empty()
                && !cfg.oidc.client_id.is_empty(),
            oidc_display_name: cfg.oidc.enabled.then(|| {
                if cfg.oidc.display_name.trim().is_empty() {
                    "SSO".to_string()
                } else {
                    cfg.oidc.display_name.clone()
                }
            }),
            plex_enabled: cfg.plex.enabled,
            jellyfin_enabled: cfg.jellyfin.enabled && !cfg.jellyfin.server_url.is_empty(),
            forward_auth_enabled: cfg.forward_auth.enabled,
        })
    }

    // -----------------------------------------------------------------------
    // OIDC (Authorization Code + PKCE S256)
    // -----------------------------------------------------------------------

    pub async fn oidc_start(&self, redirect_uri: &str) -> Result<OidcStartResponse, CoreError> {
        let cfg = self.settings.get_auth().await?.settings;
        if !cfg.oidc.enabled {
            return Err(CoreError::Forbidden("OIDC authentication is disabled".into()));
        }
        let issuer = cfg.oidc.issuer_url.trim().trim_end_matches('/');
        if issuer.is_empty() || cfg.oidc.client_id.trim().is_empty() {
            return Err(CoreError::validation(
                "OIDC issuer_url and client_id must be configured",
                Some("oidc"),
            ));
        }
        let discovery_url = format!("{issuer}/.well-known/openid-configuration");
        reject_cloud_metadata_url(&discovery_url)
            .map_err(|e| CoreError::validation(e.to_string(), Some("oidc.issuer_url")))?;

        let client = self
            .http
            .get_or_build_no_redirects(cfg.oidc.allow_insecure_tls, None)
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;

        let res = client
            .get(&discovery_url)
            .send()
            .await
            .map_err(|e| CoreError::External(format!("OIDC discovery failed: {}", e.without_url())))?;
        if !res.status().is_success() {
            return Err(CoreError::External(format!(
                "OIDC discovery returned HTTP {}",
                res.status()
            )));
        }
        let doc: OidcDiscoveryDoc = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid OIDC discovery document: {e}")))?;

        let state = generate_opaque_token();
        let nonce = generate_opaque_token();
        let code_verifier = generate_opaque_token();
        let challenge_hash = Sha256::digest(code_verifier.as_bytes());
        let code_challenge = URL_SAFE_NO_PAD.encode(challenge_hash);

        let mut auth_url = Url::parse(&doc.authorization_endpoint).map_err(|e| {
            CoreError::External(format!("Invalid OIDC authorization_endpoint: {e}"))
        })?;
        if !matches!(auth_url.scheme(), "http" | "https") {
            return Err(CoreError::External(
                "OIDC authorization_endpoint must use http or https".into(),
            ));
        }
        let expected_issuer = if let Some(ref doc_issuer) = doc.issuer {
            let trimmed_doc = doc_issuer.trim().trim_end_matches('/');
            if !trimmed_doc.is_empty() && trimmed_doc != issuer {
                return Err(CoreError::External(format!(
                    "OIDC discovery issuer '{trimmed_doc}' does not match configured issuer '{issuer}'"
                )));
            }
            doc_issuer.trim().to_string()
        } else {
            issuer.to_string()
        };
        auth_url
            .query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", cfg.oidc.client_id.trim())
            .append_pair("redirect_uri", redirect_uri.trim())
            .append_pair("scope", cfg.oidc.scopes.trim())
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256");

        self.oidc_states
            .insert(
                state.clone(),
                PendingOidcState {
                    code_verifier,
                    nonce,
                    redirect_uri: redirect_uri.trim().to_string(),
                    expected_issuer,
                    token_endpoint: doc.token_endpoint,
                    userinfo_endpoint: doc.userinfo_endpoint,
                    jwks_uri: doc.jwks_uri,
                    allow_insecure_tls: cfg.oidc.allow_insecure_tls,
                },
            )
            .await;

        Ok(OidcStartResponse {
            authorize_url: auth_url.to_string(),
            state,
        })
    }

    pub async fn oidc_callback(
        &self,
        state: &str,
        code: &str,
        ip: Option<String>,
        ua: Option<String>,
    ) -> Result<(AuthPrincipal, String), CoreError> {
        let pending = self
            .oidc_states
            .remove(state)
            .await
            .ok_or_else(|| CoreError::Unauthorized("Invalid or expired OIDC state".into()))?;

        let auth_view = self.settings.get_auth().await?;
        let cfg = auth_view.settings;
        if !cfg.oidc.enabled {
            return Err(CoreError::Forbidden("OIDC authentication is disabled".into()));
        }
        let secrets = self.settings.get_auth_secrets().await?;

        reject_cloud_metadata_url(&pending.token_endpoint)
            .map_err(|e| CoreError::External(e.to_string()))?;
        let client = self
            .http
            .get_or_build_no_redirects(pending.allow_insecure_tls, None)
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;

        let mut form: Vec<(&str, String)> = vec![
            ("grant_type", "authorization_code".to_string()),
            ("code", code.to_string()),
            ("redirect_uri", pending.redirect_uri),
            ("client_id", cfg.oidc.client_id.trim().to_string()),
            ("code_verifier", pending.code_verifier),
        ];
        if let Some(ref secret) = secrets.oidc_client_secret
            && !secret.is_empty()
        {
            form.push(("client_secret", secret.clone()));
        }

        let token_res = client
            .post(&pending.token_endpoint)
            .form(&form)
            .send()
            .await
            .map_err(|e| CoreError::External(format!("OIDC token exchange failed: {}", e.without_url())))?;
        if !token_res.status().is_success() {
            return Err(CoreError::Unauthorized(format!(
                "OIDC token endpoint rejected authorization code (HTTP {})",
                token_res.status()
            )));
        }
        let token: OidcTokenResponse = read_limited_json(token_res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid OIDC token response: {e}")))?;

        // Per OpenID Connect Core 1.0 §3.1.3.3, an id_token is required in the Authorization Code flow
        // and must be cryptographically verified (JWKS signature, iss, aud, exp, nonce).
        let id_tok = token.id_token.as_deref().ok_or_else(|| {
            CoreError::Unauthorized("OIDC provider did not return an id_token".into())
        })?;
        let jwks_uri = pending.jwks_uri.as_deref().ok_or_else(|| {
            CoreError::External(
                "OIDC discovery document missing jwks_uri required to verify id_token".into(),
            )
        })?;
        let id_claims = self
            .verify_oidc_id_token(
                &client,
                jwks_uri,
                id_tok,
                &pending.expected_issuer,
                cfg.oidc.client_id.trim(),
                &pending.nonce,
            )
            .await?;

        let claims: OidcClaims = if let Some(ref userinfo_url) = pending.userinfo_endpoint {
            reject_cloud_metadata_url(userinfo_url)
                .map_err(|e| CoreError::External(e.to_string()))?;
            let ui_res = client
                .get(userinfo_url)
                .bearer_auth(&token.access_token)
                .send()
                .await
                .map_err(|e| {
                    CoreError::External(format!("OIDC userinfo request failed: {}", e.without_url()))
                })?;
            if !ui_res.status().is_success() {
                return Err(CoreError::Unauthorized(format!(
                    "OIDC userinfo returned HTTP {}",
                    ui_res.status()
                )));
            }
            let mut ui_claims: OidcClaims = read_limited_json(ui_res, DEFAULT_MAX_RESPONSE_BYTES)
                .await
                .map_err(|e| CoreError::External(format!("Invalid OIDC userinfo JSON: {e}")))?;
            if ui_claims.sub != id_claims.sub {
                return Err(CoreError::Unauthorized(
                    "OIDC userinfo subject does not match verified id_token subject".into(),
                ));
            }
            if ui_claims.preferred_username.is_none() {
                ui_claims.preferred_username = id_claims.preferred_username;
            }
            if ui_claims.name.is_none() {
                ui_claims.name = id_claims.name;
            }
            if ui_claims.email.is_none() {
                ui_claims.email = id_claims.email;
            }
            for (k, v) in id_claims.extra {
                ui_claims.extra.entry(k).or_insert(v);
            }
            ui_claims
        } else {
            id_claims
        };

        let username = claims
            .preferred_username
            .or(claims.name)
            .or_else(|| claims.email.as_deref().and_then(|e| e.split('@').next().map(str::to_string)))
            .unwrap_or_else(|| format!("oidc_{}", claims.sub.chars().take(12).collect::<String>()));

        let oidc_groups = extract_claim_groups(&claims.extra, &cfg.oidc.group_claim);
        let resolved_role = resolve_mapped_role(
            &oidc_groups,
            &cfg.oidc.group_role_map,
            &cfg.oidc.default_role,
        );

        let user_id = self
            .resolve_or_provision_identity(
                "oidc",
                &claims.sub,
                &username,
                claims.email.as_deref(),
                cfg.oidc.auto_provision,
                resolved_role,
                ip.as_deref(),
                ua.as_deref(),
            )
            .await?;

        self.auth
            .issue_session_for_user(user_id, "oidc", ip, ua, Some(cfg.session_lifetime_days))
            .await
    }

    pub async fn test_oidc_discovery(
        &self,
        issuer_url: &str,
        allow_insecure_tls: bool,
    ) -> Result<OidcDiscoveryTestResult, CoreError> {
        let issuer = issuer_url.trim().trim_end_matches('/');
        if issuer.is_empty() {
            return Err(CoreError::validation(
                "OIDC issuer_url is required",
                Some("issuer_url"),
            ));
        }
        let validated = marquee_integrations::http::validate_base_url(issuer, "")
            .map_err(|e| CoreError::validation(e.to_string(), Some("issuer_url")))?;
        let discovery_url = format!(
            "{}/.well-known/openid-configuration",
            validated.trim_end_matches('/')
        );
        reject_cloud_metadata_url(&discovery_url)
            .map_err(|e| CoreError::validation(e.to_string(), Some("issuer_url")))?;

        let client = self
            .http
            .get_or_build_no_redirects(allow_insecure_tls, None)
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;

        let res = client
            .get(&discovery_url)
            .send()
            .await
            .map_err(|e| CoreError::External(format!("OIDC discovery failed: {}", e.without_url())))?;
        if !res.status().is_success() {
            return Err(CoreError::External(format!(
                "OIDC discovery returned HTTP {}",
                res.status()
            )));
        }
        let doc: OidcDiscoveryDoc = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid OIDC discovery document: {e}")))?;

        Ok(OidcDiscoveryTestResult {
            issuer: doc.issuer.unwrap_or_else(|| validated.clone()),
            authorization_endpoint: doc.authorization_endpoint,
        })
    }

    pub async fn test_jellyfin_connection(
        &self,
        server_url: &str,
        allow_insecure_tls: bool,
    ) -> Result<JellyfinConnectionTestResult, CoreError> {
        let base = server_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(CoreError::validation(
                "Jellyfin/Emby server_url is required",
                Some("server_url"),
            ));
        }
        let validated = marquee_integrations::http::validate_base_url(base, "")
            .map_err(|e| CoreError::validation(e.to_string(), Some("server_url")))?;
        let info_url = format!("{}/System/Info/Public", validated.trim_end_matches('/'));
        reject_cloud_metadata_url(&info_url)
            .map_err(|e| CoreError::validation(e.to_string(), Some("server_url")))?;

        let client = self
            .http
            .get_or_build_no_redirects(allow_insecure_tls, None)
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;

        let res = client
            .get(&info_url)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| {
                CoreError::External(format!(
                    "Jellyfin/Emby connection failed: {}",
                    e.without_url()
                ))
            })?;
        if !res.status().is_success() {
            return Err(CoreError::External(format!(
                "Jellyfin/Emby server returned HTTP {}",
                res.status()
            )));
        }
        let body: Value = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid Jellyfin/Emby response: {e}")))?;
        let server_name = body
            .get("ServerName")
            .and_then(Value::as_str)
            .unwrap_or("Media Server")
            .to_string();
        let version = body
            .get("Version")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        Ok(JellyfinConnectionTestResult {
            server_name,
            version,
        })
    }

    // -----------------------------------------------------------------------
    // Plex PIN Login
    // -----------------------------------------------------------------------

    pub async fn plex_start(&self) -> Result<PlexLoginPinResponse, CoreError> {
        let cfg = self.settings.get_auth().await?.settings;
        if !cfg.plex.enabled {
            return Err(CoreError::Forbidden("Plex authentication is disabled".into()));
        }
        let base = self.plex_api_base.clone();
        reject_cloud_metadata_url(&base)
            .map_err(|e| CoreError::External(e.to_string()))?;

        let client_identifier = self.plex_client_id().await?;
        let client = self
            .http
            .get_or_build_no_redirects(false, None)
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;

        let url = format!("{base}/api/v2/pins?strong=true");
        let res = client
            .post(&url)
            .header("Accept", "application/json")
            .header("X-Plex-Product", "Marquee")
            .header("X-Plex-Version", env!("CARGO_PKG_VERSION"))
            .header("X-Plex-Client-Identifier", &client_identifier)
            .send()
            .await
            .map_err(|e| CoreError::External(format!("Plex PIN request failed: {}", e.without_url())))?;
        if !res.status().is_success() {
            return Err(CoreError::External(format!(
                "Plex PIN creation failed (HTTP {})",
                res.status()
            )));
        }
        #[derive(Deserialize)]
        struct PinResp {
            id: i64,
            code: String,
        }
        let pin: PinResp = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid Plex PIN JSON: {e}")))?;

        self.plex_pins
            .insert(
                pin.id,
                PendingPlexLoginPin {
                    code: pin.code.clone(),
                    client_identifier: client_identifier.clone(),
                    api_base_url: base,
                },
            )
            .await;

        let mut qs = url::form_urlencoded::Serializer::new(String::new());
        qs.append_pair("clientID", &client_identifier)
            .append_pair("code", &pin.code)
            .append_pair("context[device][product]", "Marquee");
        let auth_url = format!("https://app.plex.tv/auth#?{}", qs.finish());

        Ok(PlexLoginPinResponse {
            pin_id: pin.id,
            code: pin.code,
            auth_url,
        })
    }

    pub async fn plex_poll(
        &self,
        pin_id: i64,
        ip: Option<String>,
        ua: Option<String>,
    ) -> Result<(PlexLoginPollResponse, Option<String>), CoreError> {
        let cfg = self.settings.get_auth().await?.settings;
        if !cfg.plex.enabled {
            return Err(CoreError::Forbidden("Plex authentication is disabled".into()));
        }
        let Some(pending) = self.plex_pins.get(&pin_id).await else {
            return Err(CoreError::Unauthorized(
                "Plex login PIN is unknown or expired".into(),
            ));
        };
        let client = self
            .http
            .get_or_build_no_redirects(false, None)
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;

        let pin_url = format!("{}/api/v2/pins/{pin_id}", pending.api_base_url);
        let res = client
            .get(&pin_url)
            .query(&[("code", pending.code.as_str())])
            .header("Accept", "application/json")
            .header("X-Plex-Product", "Marquee")
            .header("X-Plex-Client-Identifier", &pending.client_identifier)
            .send()
            .await
            .map_err(|e| CoreError::External(format!("Plex PIN poll failed: {}", e.without_url())))?;
        if !res.status().is_success() {
            return Err(CoreError::External(format!(
                "Plex PIN poll returned HTTP {}",
                res.status()
            )));
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PinPoll {
            auth_token: Option<String>,
        }
        let poll: PinPoll = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid Plex PIN poll JSON: {e}")))?;

        let Some(auth_token) = poll.auth_token.filter(|s| !s.is_empty()) else {
            return Ok((
                PlexLoginPollResponse {
                    authorized: false,
                    principal: None,
                },
                None,
            ));
        };

        self.plex_pins.invalidate(&pin_id).await;

        if cfg.plex.require_server_access || !cfg.plex.allowed_machine_ids.is_empty() {
            let resources_url = format!(
                "{}/api/v2/resources?includeHttps=1&includeRelay=1",
                pending.api_base_url
            );
            let rres = client
                .get(&resources_url)
                .header("Accept", "application/json")
                .header("X-Plex-Token", &auth_token)
                .header("X-Plex-Product", "Marquee")
                .header("X-Plex-Client-Identifier", &pending.client_identifier)
                .send()
                .await
                .map_err(|e| {
                    CoreError::External(format!(
                        "Plex resources lookup failed: {}",
                        e.without_url()
                    ))
                })?;
            if !rres.status().is_success() {
                return Err(CoreError::Forbidden(format!(
                    "Unable to verify Plex server access (HTTP {})",
                    rres.status()
                )));
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct PlexResource {
                client_identifier: String,
                #[serde(default)]
                provides: Option<String>,
            }
            let resources: Vec<PlexResource> =
                read_limited_json(rres, DEFAULT_MAX_RESPONSE_BYTES)
                    .await
                    .map_err(|e| CoreError::External(format!("Invalid Plex resources JSON: {e}")))?;
            let server_ids: Vec<&str> = resources
                .iter()
                .filter(|r| {
                    r.provides
                        .as_deref()
                        .unwrap_or("")
                        .split(',')
                        .any(|p| p.trim().eq_ignore_ascii_case("server"))
                })
                .map(|r| r.client_identifier.trim())
                .filter(|s| !s.is_empty())
                .collect();

            if !cfg.plex.allowed_machine_ids.is_empty() {
                let allowed = cfg.plex.allowed_machine_ids.iter().any(|allowed_id| {
                    let target = allowed_id.trim();
                    !target.is_empty()
                        && server_ids
                            .iter()
                            .any(|sid| sid.eq_ignore_ascii_case(target))
                });
                if !allowed {
                    return Err(CoreError::Forbidden(
                        "Plex account does not have access to an allowed Plex server".into(),
                    ));
                }
            } else if server_ids.is_empty() {
                return Err(CoreError::Forbidden(
                    "Plex account does not have access to any Plex server".into(),
                ));
            }
        }

        let user_url = format!("{}/api/v2/user", pending.api_base_url);
        let ures = client
            .get(&user_url)
            .header("Accept", "application/json")
            .header("X-Plex-Token", &auth_token)
            .header("X-Plex-Product", "Marquee")
            .header("X-Plex-Client-Identifier", &pending.client_identifier)
            .send()
            .await
            .map_err(|e| CoreError::External(format!("Plex user lookup failed: {}", e.without_url())))?;
        if !ures.status().is_success() {
            return Err(CoreError::Unauthorized(format!(
                "Plex user endpoint returned HTTP {}",
                ures.status()
            )));
        }
        #[derive(Deserialize)]
        struct PlexUser {
            id: i64,
            username: Option<String>,
            title: Option<String>,
            email: Option<String>,
        }
        let plex_user: PlexUser = read_limited_json(ures, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid Plex user JSON: {e}")))?;

        let username = plex_user
            .username
            .or(plex_user.title)
            .unwrap_or_else(|| format!("plex_{}", plex_user.id));

        let user_id = self
            .resolve_or_provision_identity(
                "plex",
                &plex_user.id.to_string(),
                &username,
                plex_user.email.as_deref(),
                cfg.plex.auto_provision,
                &cfg.plex.default_role,
                ip.as_deref(),
                ua.as_deref(),
            )
            .await?;

        let (principal, session_token) = self
            .auth
            .issue_session_for_user(user_id, "plex", ip, ua, Some(cfg.session_lifetime_days))
            .await?;

        Ok((
            PlexLoginPollResponse {
                authorized: true,
                principal: Some(principal),
            },
            Some(session_token),
        ))
    }

    // -----------------------------------------------------------------------
    // Jellyfin Login
    // -----------------------------------------------------------------------

    pub async fn jellyfin_login(
        &self,
        username: &str,
        password: &str,
        ip: Option<String>,
        ua: Option<String>,
    ) -> Result<(AuthPrincipal, String), CoreError> {
        let cfg = self.settings.get_auth().await?.settings;
        if !cfg.jellyfin.enabled {
            return Err(CoreError::Forbidden(
                "Jellyfin authentication is disabled".into(),
            ));
        }
        let server_url = cfg.jellyfin.server_url.trim().trim_end_matches('/');
        if server_url.is_empty() {
            return Err(CoreError::validation(
                "Jellyfin server_url is not configured",
                Some("jellyfin.server_url"),
            ));
        }
        reject_cloud_metadata_url(server_url)
            .map_err(|e| CoreError::External(e.to_string()))?;

        let client = self
            .http
            .get_or_build_no_redirects(cfg.jellyfin.allow_insecure_tls, None)
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;

        let device_id = self.plex_client_id().await?;
        let auth_url = format!("{server_url}/Users/AuthenticateByName");
        let res = client
            .post(&auth_url)
            .header(
                "X-Emby-Authorization",
                format!(
                    "MediaBrowser Client=\"Marquee\", Device=\"Server\", DeviceId=\"{}\", Version=\"{}\"",
                    device_id,
                    env!("CARGO_PKG_VERSION")
                ),
            )
            .json(&json!({
                "Username": username,
                "Pw": password,
            }))
            .send()
            .await
            .map_err(|e| CoreError::External(format!("Jellyfin auth failed: {}", e.without_url())))?;

        if res.status().as_u16() == 401 || res.status().as_u16() == 403 {
            return Err(CoreError::Unauthorized(
                "Invalid Jellyfin username or password".into(),
            ));
        }
        if !res.status().is_success() {
            return Err(CoreError::External(format!(
                "Jellyfin auth returned HTTP {}",
                res.status()
            )));
        }

        let body: Value = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid Jellyfin auth JSON: {e}")))?;
        let jf_user = body
            .get("User")
            .ok_or_else(|| CoreError::External("Jellyfin response missing User object".into()))?;
        let jf_id = jf_user
            .get("Id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CoreError::External("Jellyfin User missing Id".into()))?;
        let jf_name = jf_user
            .get("Name")
            .and_then(Value::as_str)
            .unwrap_or(username);

        let user_id = self
            .resolve_or_provision_identity(
                "jellyfin",
                jf_id,
                jf_name,
                None,
                cfg.jellyfin.auto_provision,
                &cfg.jellyfin.default_role,
                ip.as_deref(),
                ua.as_deref(),
            )
            .await?;

        self.auth
            .issue_session_for_user(
                user_id,
                "jellyfin",
                ip,
                ua,
                Some(cfg.session_lifetime_days),
            )
            .await
    }

    // -----------------------------------------------------------------------
    // Forward-Auth (caller MUST have verified trusted proxy!)
    // -----------------------------------------------------------------------

    pub async fn authenticate_forward_auth(
        &self,
        remote_user: &str,
        remote_email: Option<&str>,
        remote_groups: &[String],
        ip: Option<String>,
        ua: Option<String>,
    ) -> Result<(AuthPrincipal, String), CoreError> {
        let cfg = self.settings.get_auth().await?.settings;
        if !cfg.forward_auth.enabled {
            return Err(CoreError::Forbidden(
                "Forward-Auth is disabled".into(),
            ));
        }
        let subject = remote_user.trim();
        if subject.is_empty() {
            return Err(CoreError::Unauthorized(
                "Missing Forward-Auth user header".into(),
            ));
        }

        let resolved_role = resolve_mapped_role(
            remote_groups,
            &cfg.forward_auth.group_role_map,
            &cfg.forward_auth.default_role,
        );

        let user_id = self
            .resolve_or_provision_identity(
                "forward_auth",
                subject,
                subject,
                remote_email.map(str::trim).filter(|s| !s.is_empty()),
                cfg.forward_auth.auto_provision,
                resolved_role,
                ip.as_deref(),
                ua.as_deref(),
            )
            .await?;

        self.auth
            .issue_session_for_user(
                user_id,
                "forward_auth",
                ip,
                ua,
                Some(cfg.session_lifetime_days),
            )
            .await
    }

    // -----------------------------------------------------------------------
    // Admin Recovery
    // -----------------------------------------------------------------------

    pub async fn recover_admin_password(
        &self,
        username: &str,
        new_password: &str,
    ) -> Result<UserId, CoreError> {
        let pw_hash = self.auth.hash_password_for_user(new_password).await?;
        let uname = username.trim().to_string();
        let now = Utc::now().fixed_offset();

        let uid = self
            .db
            .write_tx(|tx| {
                let uname = uname.clone();
                let pw_hash = pw_hash.clone();
                Box::pin(async move {
                    let user = users::Entity::find()
                        .filter(users::Column::Username.eq(&uname))
                        .one(tx)
                        .await?
                        .ok_or_else(|| CoreError::NotFound(format!("User '{uname}' not found")))?;
                    let uid: UserId = user.id.parse().map_err(|e| {
                        CoreError::Internal(anyhow::anyhow!("Invalid user UUID: {e}"))
                    })?;
                    let mut am: users::ActiveModel = user.into();
                    am.password_hash = Set(Some(pw_hash));
                    am.disabled = Set(false);
                    am.updated_at = Set(now);
                    am.update(tx).await?;
                    // Revoke all persisted sessions for this user in the database.
                    sessions::Entity::delete_many()
                        .filter(sessions::Column::UserId.eq(uid.to_string()))
                        .exec(tx)
                        .await?;
                    record_audit_tx(
                        tx,
                        Some(&uid.to_string()),
                        "auth.admin_recovery",
                        Some("cli"),
                        None,
                        None,
                        Some(json!({ "username": uname })),
                    )
                    .await?;
                    Ok::<UserId, CoreError>(uid)
                })
            })
            .await?;

        self.auth.sessions().invalidate_user(uid).await;
        Ok(uid)
    }

    // -----------------------------------------------------------------------
    // Explicit Access Grants (Plex, Jellyfin, and Emby Server User Discovery)
    // -----------------------------------------------------------------------

    async fn load_provider_identity_context(
        &self,
        provider: &str,
    ) -> Result<
        (
            HashMap<String, users::Model>,
            HashMap<String, Vec<String>>,
            HashMap<String, user_identities::Model>,
            Vec<ExternalLinkedUserView>,
            Vec<MarqueeUserOptionView>,
        ),
        CoreError,
    > {
        let conn = self.db.read().conn();
        let all_users = users::Entity::find().all(conn).await?;
        let all_roles = roles::Entity::find().all(conn).await?;
        let all_user_roles = user_roles::Entity::find().all(conn).await?;
        let idents = user_identities::Entity::find()
            .filter(user_identities::Column::Provider.eq(provider))
            .all(conn)
            .await?;

        let role_name_by_id: HashMap<i64, String> =
            all_roles.into_iter().map(|r| (r.id, r.name)).collect();
        let mut user_roles_map: HashMap<String, Vec<String>> = HashMap::new();
        for ur in all_user_roles {
            if let Some(rname) = role_name_by_id.get(&ur.role_id) {
                user_roles_map
                    .entry(ur.user_id)
                    .or_default()
                    .push(rname.clone());
            }
        }
        let user_map: HashMap<String, users::Model> =
            all_users.iter().map(|u| (u.id.clone(), u.clone())).collect();

        let mut ident_by_subject: HashMap<String, user_identities::Model> = HashMap::new();
        let mut linked_users = Vec::new();
        for id in idents {
            if let Some(u) = user_map.get(&id.user_id) {
                let meta: Option<Value> = id
                    .metadata_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok());
                linked_users.push(ExternalLinkedUserView {
                    provider: provider.to_string(),
                    external_id: id.provider_subject.clone(),
                    external_username: meta
                        .as_ref()
                        .and_then(|v| v.get("username"))
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    external_email: meta
                        .as_ref()
                        .and_then(|v| v.get("email"))
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    user_id: u.id.clone(),
                    username: u.username.clone(),
                    email: u.email.clone(),
                    roles: user_roles_map.get(&u.id).cloned().unwrap_or_default(),
                    created_at: id.created_at.to_rfc3339(),
                });
            }
            ident_by_subject.insert(id.provider_subject.clone(), id);
        }

        let marquee_users = all_users
            .into_iter()
            .filter(|u| !u.disabled)
            .map(|u| {
                let roles = user_roles_map.get(&u.id).cloned().unwrap_or_default();
                MarqueeUserOptionView {
                    id: u.id,
                    username: u.username,
                    email: u.email,
                    roles,
                }
            })
            .collect();

        Ok((
            user_map,
            user_roles_map,
            ident_by_subject,
            linked_users,
            marquee_users,
        ))
    }

    pub async fn list_plex_auth_users(
        &self,
        plex_store: &PlexDiscoveryStore,
        caller_user_id: &str,
        discovery_token: Option<&str>,
        machine_id: Option<&str>,
    ) -> Result<ExternalAuthUsersView, CoreError> {
        let (user_map, user_roles_map, ident_by_subject, linked_users, marquee_users) =
            self.load_provider_identity_context("plex").await?;

        let mut server_users = Vec::new();
        if let (Some(dt), Some(mid)) = (
            discovery_token.map(str::trim).filter(|s| !s.is_empty()),
            machine_id.map(str::trim).filter(|s| !s.is_empty()),
        ) {
            let discovered = fetch_plex_server_users(
                &self.http,
                plex_store,
                caller_user_id,
                dt,
                mid,
            )
            .await
            .map_err(|e| CoreError::BadRequest(e.to_string()))?;

            for du in discovered {
                let linked = ident_by_subject
                    .get(&du.plex_id)
                    .and_then(|ident| user_map.get(&ident.user_id));
                server_users.push(ExternalServerUserView {
                    external_id: du.plex_id,
                    username: du.username,
                    email: du.email,
                    thumb: du.thumb,
                    is_owner: du.is_owner,
                    is_admin: du.is_owner,
                    disabled: false,
                    linked_user_id: linked.map(|u| u.id.clone()),
                    linked_username: linked.map(|u| u.username.clone()),
                    linked_roles: linked
                        .and_then(|u| user_roles_map.get(&u.id).cloned())
                        .unwrap_or_default(),
                });
            }
        }

        Ok(ExternalAuthUsersView {
            server_users,
            linked_users,
            marquee_users,
        })
    }

    /// Lists users from a configured Jellyfin or Emby media server (`GET {base_url}/Users`)
    /// joined with Marquee's `user_identities` table so admins can explicitly grant or revoke access.
    pub async fn list_jellyfin_auth_users(
        &self,
        media_server_id: Option<MediaServerId>,
        secret_key: &SecretKey,
    ) -> Result<ExternalAuthUsersView, CoreError> {
        let (user_map, user_roles_map, ident_by_subject, linked_users, marquee_users) =
            self.load_provider_identity_context("jellyfin").await?;

        let mut server_users = Vec::new();
        if let Some(ms_id) = media_server_id {
            let server = media_servers::Entity::find_by_id(ms_id.as_i64())
                .one(self.db.read().conn())
                .await?
                .ok_or_else(|| {
                    CoreError::NotFound(format!("Media server {} not found", ms_id.as_i64()))
                })?;
            if server.server_type != "jellyfin" && server.server_type != "emby" {
                return Err(CoreError::validation(
                    "Selected media server must be a Jellyfin or Emby server",
                    Some("media_server_id"),
                ));
            }
            let enc = server.api_token_enc.as_deref().ok_or_else(|| {
                CoreError::validation(
                    format!("Media server '{}' has no API token configured", server.name),
                    Some("media_server_id"),
                )
            })?;
            let row_aad = format!("media_servers:{}:api_token", server.id);
            let token = secret_key
                .decrypt_with_aad(enc, row_aad.as_bytes())
                .or_else(|_| secret_key.decrypt_with_aad(enc, MEDIA_SERVER_TOKEN_AAD))?
                .expose_secret()
                .to_string();
            let base = server.base_url.trim_end_matches('/');
            let users_url = format!("{base}/Users");
            reject_cloud_metadata_url(&users_url)
                .map_err(|e| CoreError::validation(e.to_string(), Some("base_url")))?;
            let client = self
                .http
                .get_or_build_no_redirects(server.allow_insecure_tls, None)
                .await
                .map_err(CoreError::Internal)?;
            let res = client
                .get(&users_url)
                .header("Accept", "application/json")
                .header("X-Emby-Token", &token)
                .send()
                .await
                .map_err(|e| {
                    CoreError::BadRequest(format!(
                        "Failed to fetch users from {}: {}",
                        server.name,
                        redact_urls_in_text(&e.to_string())
                    ))
                })?;
            if !res.status().is_success() {
                return Err(CoreError::BadRequest(format!(
                    "{} returned HTTP {} while listing users",
                    server.name,
                    res.status()
                )));
            }
            let remote_users: Vec<JellyfinRemoteUser> =
                read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
                    .await
                    .map_err(|e| {
                        CoreError::BadRequest(format!("Invalid user list from {}: {e}", server.name))
                    })?;

            for ru in remote_users {
                let linked = ident_by_subject
                    .get(&ru.id)
                    .and_then(|ident| user_map.get(&ident.user_id));
                server_users.push(ExternalServerUserView {
                    external_id: ru.id,
                    username: ru.name,
                    email: None,
                    thumb: None,
                    is_owner: ru.policy.is_administrator,
                    is_admin: ru.policy.is_administrator,
                    disabled: ru.policy.is_disabled,
                    linked_user_id: linked.map(|u| u.id.clone()),
                    linked_username: linked.map(|u| u.username.clone()),
                    linked_roles: linked
                        .and_then(|u| user_roles_map.get(&u.id).cloned())
                        .unwrap_or_default(),
                });
            }
        }

        Ok(ExternalAuthUsersView {
            server_users,
            linked_users,
            marquee_users,
        })
    }

    pub async fn grant_external_user_access(
        &self,
        raw_provider: &str,
        input: GrantExternalUserInput,
        actor_id: Option<UserId>,
        ip: Option<String>,
        user_agent: Option<String>,
    ) -> Result<ExternalLinkedUserView, CoreError> {
        let provider = normalize_external_provider(raw_provider)?;
        let external_id = input.external_id.trim().to_string();
        if external_id.is_empty() {
            return Err(CoreError::validation(
                "external_id is required",
                Some("external_id"),
            ));
        }
        let external_username = input.external_username.trim().to_string();
        let external_email = input
            .external_email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mode = input.mode.trim().to_ascii_lowercase();
        let now = Utc::now().fixed_offset();
        let actor_str = actor_id.map(|u| u.to_string());

        let meta_json = serde_json::to_string(&json!({
            "username": external_username,
            "email": external_email,
        }))
        .ok();

        let (user_id, username, email, role_names, reassigned_from) = self
            .db
            .write_tx(|tx| {
                let external_id = external_id.clone();
                let external_username = external_username.clone();
                let external_email = external_email.clone();
                let mode = mode.clone();
                let marquee_user_id = input.marquee_user_id.clone();
                let role_opt = input.role.clone();
                let meta_json = meta_json.clone();
                let actor_str = actor_str.clone();
                let ip = ip.clone();
                let ua = user_agent.clone();
                Box::pin(async move {
                    let target_user = if mode == "link" {
                        let uid = marquee_user_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| {
                                CoreError::validation(
                                    "marquee_user_id is required when mode is 'link'",
                                    Some("marquee_user_id"),
                                )
                            })?;
                        users::Entity::find_by_id(uid)
                            .one(tx)
                            .await?
                            .ok_or_else(|| CoreError::NotFound(format!("User {uid} not found")))?
                    } else if mode == "create" {
                        let role_name = role_opt
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Viewer");
                        let role_row = roles::Entity::find()
                            .filter(roles::Column::Name.eq(role_name))
                            .one(tx)
                            .await?
                            .ok_or_else(|| {
                                CoreError::validation(
                                    format!("Role '{role_name}' does not exist"),
                                    Some("role"),
                                )
                            })?;

                        let base: String = external_username
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(56)
                            .collect();
                        let base = if base.is_empty() {
                            format!("{provider}_user")
                        } else {
                            base
                        };
                        let mut candidate = base.clone();
                        let mut found_free = false;
                        for suffix in 1..=20 {
                            let taken = users::Entity::find()
                                .filter(users::Column::Username.eq(&candidate))
                                .one(tx)
                                .await?
                                .is_some();
                            if !taken {
                                found_free = true;
                                break;
                            }
                            candidate = format!("{base}_{suffix}");
                        }
                        if !found_free {
                            let short = &Uuid::new_v4().simple().to_string()[..8];
                            candidate = format!("{base}_{short}");
                        }
                        let new_uid = UserId::new_v7().to_string();
                        let created = users::ActiveModel {
                            id: Set(new_uid),
                            username: Set(candidate),
                            email: Set(external_email.clone()),
                            password_hash: Set(None),
                            disabled: Set(false),
                            preferences_json: Set("{}".to_string()),
                            created_at: Set(now),
                            updated_at: Set(now),
                        }
                        .insert(tx)
                        .await
                        .map_err(|e| {
                            if is_unique_violation(&e) {
                                CoreError::Conflict("Username or email already exists".into())
                            } else {
                                CoreError::from(e)
                            }
                        })?;

                        user_roles::ActiveModel {
                            user_id: Set(created.id.clone()),
                            role_id: Set(role_row.id),
                            source: Set("manual".to_string()),
                        }
                        .insert(tx)
                        .await?;

                        created
                    } else {
                        return Err(CoreError::validation(
                            "mode must be 'link' or 'create'",
                            Some("mode"),
                        ));
                    };

                    let mut reassigned_from: Option<String> = None;
                    if let Some(existing_ident) = user_identities::Entity::find()
                        .filter(user_identities::Column::Provider.eq(provider))
                        .filter(user_identities::Column::ProviderSubject.eq(&external_id))
                        .one(tx)
                        .await?
                    {
                        if existing_ident.user_id != target_user.id {
                            sessions::Entity::delete_many()
                                .filter(sessions::Column::UserId.eq(&existing_ident.user_id))
                                .exec(tx)
                                .await?;
                            reassigned_from = Some(existing_ident.user_id.clone());
                        }
                        let mut active: user_identities::ActiveModel = existing_ident.into();
                        active.user_id = Set(target_user.id.clone());
                        active.metadata_json = Set(meta_json);
                        active.updated_at = Set(now);
                        active.update(tx).await?;
                    } else {
                        user_identities::ActiveModel {
                            user_id: Set(target_user.id.clone()),
                            provider: Set(provider.to_string()),
                            provider_subject: Set(external_id.clone()),
                            metadata_json: Set(meta_json),
                            created_at: Set(now),
                            updated_at: Set(now),
                            ..Default::default()
                        }
                        .insert(tx)
                        .await?;
                    }

                    let ur_rows = user_roles::Entity::find()
                        .filter(user_roles::Column::UserId.eq(&target_user.id))
                        .all(tx)
                        .await?;
                    let mut role_names = Vec::new();
                    for ur in ur_rows {
                        if let Some(r) = roles::Entity::find_by_id(ur.role_id).one(tx).await? {
                            role_names.push(r.name);
                        }
                    }

                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        &format!("auth.{provider}_access_granted"),
                        Some(provider),
                        ip.as_deref(),
                        ua.as_deref(),
                        Some(json!({
                            "provider": provider,
                            "external_id": external_id,
                            "mode": mode,
                            "target_user_id": target_user.id,
                        })),
                    )
                    .await?;

                    Ok::<_, CoreError>((
                        target_user.id,
                        target_user.username,
                        target_user.email,
                        role_names,
                        reassigned_from,
                    ))
                })
            })
            .await?;

        if let Some(prev_uid_str) = reassigned_from
            && let Ok(prev_uid) = prev_uid_str.parse::<UserId>()
        {
            self.auth.sessions().invalidate_user(prev_uid).await;
        }

        Ok(ExternalLinkedUserView {
            provider: provider.to_string(),
            external_id,
            external_username: if external_username.is_empty() {
                None
            } else {
                Some(external_username)
            },
            external_email,
            user_id,
            username,
            email,
            roles: role_names,
            created_at: now.to_rfc3339(),
        })
    }

    pub async fn revoke_external_user_access(
        &self,
        raw_provider: &str,
        external_id: &str,
        actor_id: Option<UserId>,
        ip: Option<String>,
        user_agent: Option<String>,
    ) -> Result<(), CoreError> {
        let provider = normalize_external_provider(raw_provider)?;
        let subject = external_id.trim().to_string();
        let actor_str = actor_id.map(|u| u.to_string());
        let revoked_uid = self
            .db
            .write_tx(|tx| {
                let subject = subject.clone();
                let actor_str = actor_str.clone();
                let ip = ip.clone();
                let ua = user_agent.clone();
                Box::pin(async move {
                    let Some(existing) = user_identities::Entity::find()
                        .filter(user_identities::Column::Provider.eq(provider))
                        .filter(user_identities::Column::ProviderSubject.eq(&subject))
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Granted {provider} identity '{subject}' not found"
                        )));
                    };
                    let uid = existing.user_id.clone();
                    user_identities::Entity::delete_by_id(existing.id)
                        .exec(tx)
                        .await?;
                    sessions::Entity::delete_many()
                        .filter(sessions::Column::UserId.eq(&uid))
                        .exec(tx)
                        .await?;
                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        &format!("auth.{provider}_access_revoked"),
                        Some(provider),
                        ip.as_deref(),
                        ua.as_deref(),
                        Some(json!({
                            "provider": provider,
                            "external_id": subject,
                            "target_user_id": uid,
                        })),
                    )
                    .await?;
                    Ok::<String, CoreError>(uid)
                })
            })
            .await?;

        if let Ok(parsed_uid) = revoked_uid.parse::<UserId>() {
            self.auth.sessions().invalidate_user(parsed_uid).await;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Shared Identity Resolution & Auto-Provisioning
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    async fn resolve_or_provision_identity(
        &self,
        provider: &str,
        subject: &str,
        username_hint: &str,
        email: Option<&str>,
        auto_provision: bool,
        default_role: &str,
        ip: Option<&str>,
        ua: Option<&str>,
    ) -> Result<UserId, CoreError> {
        let provider_owned = provider.to_string();
        let subject_owned = subject.to_string();
        let uname_hint = username_hint.trim().to_string();
        let email_owned = email.map(str::to_string);
        let default_role_owned = default_role.to_string();
        let ip_owned = ip.map(str::to_string);
        let ua_owned = ua.map(str::to_string);

        self.db
            .write_tx(|tx| {
                let provider = provider_owned.clone();
                let subject = subject_owned.clone();
                let uname_hint = uname_hint.clone();
                let email = email_owned.clone();
                let default_role = default_role_owned.clone();
                let ip = ip_owned.clone();
                let ua = ua_owned.clone();
                Box::pin(async move {
                    if let Some(existing_id) = user_identities::Entity::find()
                        .filter(user_identities::Column::Provider.eq(&provider))
                        .filter(user_identities::Column::ProviderSubject.eq(&subject))
                        .one(tx)
                        .await?
                    {
                        let uid: UserId = existing_id.user_id.parse().map_err(|e| {
                            CoreError::Internal(anyhow::anyhow!("Invalid user UUID: {e}"))
                        })?;
                        return Ok::<UserId, CoreError>(uid);
                    }

                    if !auto_provision {
                        return Err(CoreError::Unauthorized(
                            "No Marquee account is linked to this identity and auto-provisioning is disabled".into(),
                        ));
                    }

                    // Ensure unique username
                    let base_name: String = uname_hint
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(56)
                        .collect();
                    let base_name = if base_name.is_empty() {
                        format!("{provider}_user")
                    } else {
                        base_name
                    };
                    let mut candidate = base_name.clone();
                    let mut found_free = false;
                    for suffix in 1..=20 {
                        let taken = users::Entity::find()
                            .filter(users::Column::Username.eq(&candidate))
                            .one(tx)
                            .await?
                            .is_some();
                        if !taken {
                            found_free = true;
                            break;
                        }
                        candidate = format!("{base_name}_{suffix}");
                    }
                    if !found_free {
                        let short = &Uuid::new_v4().simple().to_string()[..8];
                        candidate = format!("{base_name}_{short}");
                    }

                    let new_uid = UserId::new_v7();
                    let now = Utc::now().fixed_offset();
                    users::ActiveModel {
                        id: Set(new_uid.to_string()),
                        username: Set(candidate.clone()),
                        email: Set(email),
                        password_hash: Set(None),
                        disabled: Set(false),
                        preferences_json: Set("{}".to_string()),
                        created_at: Set(now),
                        updated_at: Set(now),
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("Username or email already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    user_identities::ActiveModel {
                        user_id: Set(new_uid.to_string()),
                        provider: Set(provider.clone()),
                        provider_subject: Set(subject),
                        metadata_json: Set(None),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await?;

                    if let Some(role) = roles::Entity::find()
                        .filter(roles::Column::Name.eq(&default_role))
                        .one(tx)
                        .await?
                    {
                        user_roles::ActiveModel {
                            user_id: Set(new_uid.to_string()),
                            role_id: Set(role.id),
                            source: Set(provider.clone()),
                        }
                        .insert(tx)
                        .await?;
                    }

                    record_audit_tx(
                        tx,
                        Some(&new_uid.to_string()),
                        "auth.auto_provisioned",
                        Some(&provider),
                        ip.as_deref(),
                        ua.as_deref(),
                        Some(json!({ "username": candidate, "role": default_role })),
                    )
                    .await?;

                    Ok(new_uid)
                })
            })
            .await
    }
    async fn fetch_jwks(
        &self,
        client: &reqwest::Client,
        jwks_uri: &str,
        force_refresh: bool,
    ) -> Result<JwkSet, CoreError> {
        reject_cloud_metadata_url(jwks_uri).map_err(|e| CoreError::External(e.to_string()))?;
        if !force_refresh && let Some(cached) = self.jwks_cache.get(jwks_uri).await {
            return Ok(cached);
        }
        let res = client
            .get(jwks_uri)
            .send()
            .await
            .map_err(|e| CoreError::External(format!("OIDC JWKS fetch failed: {}", e.without_url())))?;
        if !res.status().is_success() {
            return Err(CoreError::External(format!(
                "OIDC JWKS endpoint returned HTTP {}",
                res.status()
            )));
        }
        let jwks: JwkSet = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .map_err(|e| CoreError::External(format!("Invalid OIDC JWKS JSON: {e}")))?;
        self.jwks_cache
            .insert(jwks_uri.to_string(), jwks.clone())
            .await;
        Ok(jwks)
    }

    async fn verify_oidc_id_token(
        &self,
        client: &reqwest::Client,
        jwks_uri: &str,
        id_token: &str,
        expected_issuer: &str,
        expected_audience: &str,
        expected_nonce: &str,
    ) -> Result<OidcClaims, CoreError> {
        let header = decode_header(id_token)
            .map_err(|e| CoreError::Unauthorized(format!("Malformed OIDC id_token header: {e}")))?;
        if !is_allowed_asymmetric_jws_alg(header.alg) {
            return Err(CoreError::Unauthorized(format!(
                "Unsupported OIDC id_token algorithm: {:?}",
                header.alg
            )));
        }

        let mut jwks = self.fetch_jwks(client, jwks_uri, false).await?;
        let jwk = match find_matching_jwk(&jwks, header.kid.as_deref()) {
            Some(k) => k,
            None => {
                // Key rotation: force a single JWKS refresh and retry lookup.
                jwks = self.fetch_jwks(client, jwks_uri, true).await?;
                find_matching_jwk(&jwks, header.kid.as_deref()).ok_or_else(|| {
                    CoreError::Unauthorized("No matching OIDC signing key found in JWKS".into())
                })?
            }
        };

        let decoding_key = DecodingKey::from_jwk(jwk)
            .map_err(|e| CoreError::Unauthorized(format!("Invalid OIDC JWK: {e}")))?;

        let mut validation = Validation::new(header.alg);
        validation.set_issuer(&[expected_issuer]);
        validation.set_audience(&[expected_audience]);
        validation.validate_exp = true;
        validation.set_required_spec_claims(&["sub", "exp", "iss", "aud"]);

        let token_data = decode::<OidcClaims>(id_token, &decoding_key, &validation)
            .map_err(|e| CoreError::Unauthorized(format!("OIDC id_token verification failed: {e}")))?;
        if token_data.claims.nonce.as_deref() != Some(expected_nonce) {
            return Err(CoreError::Unauthorized("OIDC nonce mismatch".into()));
        }
        Ok(token_data.claims)
    }
}

fn is_allowed_asymmetric_jws_alg(alg: Algorithm) -> bool {
    matches!(
        alg,
        Algorithm::RS256
            | Algorithm::RS384
            | Algorithm::RS512
            | Algorithm::ES256
            | Algorithm::ES384
            | Algorithm::PS256
            | Algorithm::PS384
            | Algorithm::PS512
            | Algorithm::EdDSA
    )
}

fn find_matching_jwk<'a>(
    jwks: &'a JwkSet,
    kid: Option<&str>,
) -> Option<&'a jsonwebtoken::jwk::Jwk> {
    if let Some(kid) = kid {
        jwks.find(kid)
    } else if jwks.keys.len() == 1 {
        jwks.keys.first()
    } else {
        None
    }
}
