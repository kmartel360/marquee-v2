use std::time::Duration;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use moka::future::Cache;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

use marquee_db::{
    DbPools,
    entities::{roles, user_identities, user_roles, users},
};
use marquee_domain::UserId;
use marquee_integrations::http::{
    DEFAULT_MAX_RESPONSE_BYTES, HttpClientFactory, read_limited_json, redact_urls_in_text,
    reject_cloud_metadata_url,
};

use crate::auth::{AuthPrincipal, AuthService, record_audit_tx};
use crate::crypto::generate_opaque_token;
use crate::error::CoreError;
use crate::settings::SettingsService;

const DEFAULT_PLEX_API_BASE: &str = "https://plex.tv";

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
    token_endpoint: String,
    userinfo_endpoint: Option<String>,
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
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    userinfo_endpoint: Option<String>,
}

#[derive(Deserialize)]
struct OidcTokenResponse {
    access_token: String,
    #[serde(default)]
    id_token: Option<String>,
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
}

#[derive(Clone)]
pub struct ExternalAuthService {
    db: DbPools,
    auth: AuthService,
    settings: SettingsService,
    http: HttpClientFactory,
    oidc_states: Cache<String, PendingOidcState>,
    plex_pins: Cache<i64, PendingPlexLoginPin>,
    plex_client_id: String,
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
            plex_pins: Cache::builder()
                .max_capacity(500)
                .time_to_live(Duration::from_secs(600))
                .build(),
            plex_client_id: format!("marquee-auth-{}", Uuid::new_v4()),
        }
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
                    token_endpoint: doc.token_endpoint,
                    userinfo_endpoint: doc.userinfo_endpoint,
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

        // Prefer UserInfo endpoint (authenticated over TLS with access_token) so we don't rely on
        // unverified JWT payload decoding; fall back to ID token payload check only if userinfo is absent.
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
            read_limited_json(ui_res, DEFAULT_MAX_RESPONSE_BYTES)
                .await
                .map_err(|e| CoreError::External(format!("Invalid OIDC userinfo JSON: {e}")))?
        } else if let Some(ref id_tok) = token.id_token {
            let parsed = decode_jwt_payload_claims(id_tok)?;
            if parsed.nonce.as_deref() != Some(pending.nonce.as_str()) {
                return Err(CoreError::Unauthorized("OIDC nonce mismatch".into()));
            }
            parsed
        } else {
            return Err(CoreError::External(
                "OIDC provider returned neither userinfo_endpoint nor id_token".into(),
            ));
        };

        let username = claims
            .preferred_username
            .or(claims.name)
            .or_else(|| claims.email.as_deref().and_then(|e| e.split('@').next().map(str::to_string)))
            .unwrap_or_else(|| format!("oidc_{}", claims.sub.chars().take(12).collect::<String>()));

        let user_id = self
            .resolve_or_provision_identity(
                "oidc",
                &claims.sub,
                &username,
                claims.email.as_deref(),
                cfg.oidc.auto_provision,
                &cfg.oidc.default_role,
            )
            .await?;

        self.auth
            .issue_session_for_user(user_id, "oidc", ip, ua, Some(cfg.session_lifetime_days))
            .await
    }

    // -----------------------------------------------------------------------
    // Plex PIN Login
    // -----------------------------------------------------------------------

    pub async fn plex_start(
        &self,
        api_base_url: Option<&str>,
    ) -> Result<PlexLoginPinResponse, CoreError> {
        let cfg = self.settings.get_auth().await?.settings;
        if !cfg.plex.enabled {
            return Err(CoreError::Forbidden("Plex authentication is disabled".into()));
        }
        let base = api_base_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_PLEX_API_BASE)
            .trim_end_matches('/')
            .to_string();
        reject_cloud_metadata_url(&base)
            .map_err(|e| CoreError::validation(e.to_string(), Some("api_base_url")))?;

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
            .header("X-Plex-Client-Identifier", &self.plex_client_id)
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
                    client_identifier: self.plex_client_id.clone(),
                    api_base_url: base,
                },
            )
            .await;

        let mut qs = url::form_urlencoded::Serializer::new(String::new());
        qs.append_pair("clientID", &self.plex_client_id)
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

        let auth_url = format!("{server_url}/Users/AuthenticateByName");
        let res = client
            .post(&auth_url)
            .header(
                "X-Emby-Authorization",
                format!(
                    "MediaBrowser Client=\"Marquee\", Device=\"Server\", DeviceId=\"{}\", Version=\"{}\"",
                    self.plex_client_id,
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

        let user_id = self
            .resolve_or_provision_identity(
                "forward_auth",
                subject,
                subject,
                remote_email.map(str::trim).filter(|s| !s.is_empty()),
                cfg.forward_auth.auto_provision,
                &cfg.forward_auth.default_role,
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
    // Shared Identity Resolution & Auto-Provisioning
    // -----------------------------------------------------------------------

    async fn resolve_or_provision_identity(
        &self,
        provider: &str,
        subject: &str,
        username_hint: &str,
        email: Option<&str>,
        auto_provision: bool,
        default_role: &str,
    ) -> Result<UserId, CoreError> {
        let provider_owned = provider.to_string();
        let subject_owned = subject.to_string();
        let uname_hint = username_hint.trim().to_string();
        let email_owned = email.map(str::to_string);
        let default_role_owned = default_role.to_string();

        self.db
            .write_tx(|tx| {
                let provider = provider_owned.clone();
                let subject = subject_owned.clone();
                let uname_hint = uname_hint.clone();
                let email = email_owned.clone();
                let default_role = default_role_owned.clone();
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

                    // Link by matching email if an account already exists with that email
                    if let Some(ref em) = email
                        && let Some(existing_user) = users::Entity::find()
                            .filter(users::Column::Email.eq(em))
                            .one(tx)
                            .await?
                    {
                        let now = Utc::now().fixed_offset();
                        user_identities::ActiveModel {
                            user_id: Set(existing_user.id.clone()),
                            provider: Set(provider),
                            provider_subject: Set(subject),
                            metadata_json: Set(None),
                            created_at: Set(now),
                            updated_at: Set(now),
                            ..Default::default()
                        }
                        .insert(tx)
                        .await?;
                        let uid: UserId = existing_user.id.parse().map_err(|e| {
                            CoreError::Internal(anyhow::anyhow!("Invalid user UUID: {e}"))
                        })?;
                        return Ok(uid);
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
                    for suffix in 1..=20 {
                        let taken = users::Entity::find()
                            .filter(users::Column::Username.eq(&candidate))
                            .one(tx)
                            .await?
                            .is_some();
                        if !taken {
                            break;
                        }
                        candidate = format!("{base_name}_{suffix}");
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
                    .await?;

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
                        None,
                        None,
                        Some(json!({ "username": candidate, "role": default_role })),
                    )
                    .await?;

                    Ok(new_uid)
                })
            })
            .await
    }
}

fn decode_jwt_payload_claims(jwt: &str) -> Result<OidcClaims, CoreError> {
    let mut parts = jwt.split('.');
    let _header = parts
        .next()
        .ok_or_else(|| CoreError::Unauthorized("Malformed OIDC id_token".into()))?;
    let payload_b64 = parts
        .next()
        .ok_or_else(|| CoreError::Unauthorized("Malformed OIDC id_token".into()))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|e| CoreError::Unauthorized(format!("Invalid OIDC id_token encoding: {e}")))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| CoreError::Unauthorized(format!("Invalid OIDC id_token claims: {e}")))
}
