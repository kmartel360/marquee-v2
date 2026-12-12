use std::collections::BTreeMap;

use async_trait::async_trait;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroize;

use marquee_integrations::http::{
    HttpClientFactory, redact_urls_in_text, same_url_origin, validate_base_url,
};
use marquee_integrations::metadata::{
    AnimeClient, DEFAULT_TMDB_BASE_URL, DEFAULT_TVDB_BASE_URL, TmdbClient, TmdbPreferences,
    TmdbTestOutcome, TvMazeClient, TvdbClient, TvdbTestOutcome,
};

use crate::config_store::ConfigStore;
use crate::error::CoreError;
use crate::jobs::{JobContext, JobHandler};
use crate::media_fs::OUTBOX_TOPIC_CROSS_SEED_WEBHOOK;
use crate::outbox::OutboxHandler;

pub const CONFIG_KEY_GENERAL: &str = "settings.general";
pub const CONFIG_KEY_AUTH: &str = "settings.auth";
pub const CONFIG_KEY_AUTH_SECRETS: &str = "settings.auth.secrets";
pub const CONFIG_KEY_AUTOMATION: &str = "settings.automation";
pub const CONFIG_KEY_AUTOMATION_SECRETS: &str = "settings.automation.secrets";
pub const CONFIG_KEY_METADATA: &str = "settings.metadata";
pub const CONFIG_KEY_METADATA_SECRETS: &str = "settings.metadata.secrets";

pub const JOB_ANIME_MAPPING_SYNC: &str = "anime_mapping_sync";

const SCHEMA_VERSION: i32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeneralSettings {
    #[serde(default = "default_instance_name")]
    pub instance_name: String,
    #[serde(default)]
    pub public_url: String,
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
    #[serde(default = "default_frame_ancestors")]
    pub frame_ancestors: String,
    #[serde(default = "default_timezone")]
    pub timezone: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default)]
    pub analytics_enabled: bool,
}

fn default_instance_name() -> String {
    "Marquee".to_string()
}
fn default_frame_ancestors() -> String {
    "'self'".to_string()
}
fn default_timezone() -> String {
    "UTC".to_string()
}
fn default_language() -> String {
    "en".to_string()
}
fn default_log_level() -> String {
    "info".to_string()
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            instance_name: default_instance_name(),
            public_url: String::new(),
            trusted_proxies: Vec::new(),
            frame_ancestors: default_frame_ancestors(),
            timezone: default_timezone(),
            language: default_language(),
            log_level: default_log_level(),
            analytics_enabled: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OidcPublicConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub issuer_url: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default = "default_oidc_scopes")]
    pub scopes: String,
    #[serde(default = "default_group_claim")]
    pub group_claim: String,
    #[serde(default)]
    pub group_role_map: BTreeMap<String, String>,
    #[serde(default)]
    pub auto_provision: bool,
    #[serde(default = "default_auto_role")]
    pub default_role: String,
    #[serde(default)]
    pub allow_insecure_tls: bool,
}

fn default_oidc_scopes() -> String {
    "openid profile email".to_string()
}
fn default_group_claim() -> String {
    "groups".to_string()
}
fn default_auto_role() -> String {
    "User".to_string()
}

impl Default for OidcPublicConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            display_name: "SSO".to_string(),
            issuer_url: String::new(),
            client_id: String::new(),
            scopes: default_oidc_scopes(),
            group_claim: default_group_claim(),
            group_role_map: BTreeMap::new(),
            auto_provision: false,
            default_role: default_auto_role(),
            allow_insecure_tls: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlexAuthConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_provision: bool,
    #[serde(default = "default_auto_role")]
    pub default_role: String,
    #[serde(default)]
    pub require_server_access: bool,
    #[serde(default)]
    pub allowed_machine_ids: Vec<String>,
}

impl Default for PlexAuthConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_provision: false,
            default_role: default_auto_role(),
            require_server_access: true,
            allowed_machine_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JellyfinAuthConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_jellyfin_server_type")]
    pub server_type: String,
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub auto_provision: bool,
    #[serde(default = "default_auto_role")]
    pub default_role: String,
    #[serde(default)]
    pub allow_insecure_tls: bool,
}

fn default_jellyfin_server_type() -> String {
    "jellyfin".to_string()
}

impl Default for JellyfinAuthConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_type: default_jellyfin_server_type(),
            server_url: String::new(),
            auto_provision: false,
            default_role: default_auto_role(),
            allow_insecure_tls: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForwardAuthConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_forward_auth_preset")]
    pub preset: String,
    #[serde(default = "default_user_header")]
    pub user_header: String,
    #[serde(default = "default_email_header")]
    pub email_header: String,
    #[serde(default = "default_groups_header")]
    pub groups_header: String,
    #[serde(default = "default_group_delimiter")]
    pub group_delimiter: String,
    #[serde(default)]
    pub group_role_map: BTreeMap<String, String>,
    #[serde(default)]
    pub auto_provision: bool,
    #[serde(default = "default_auto_role")]
    pub default_role: String,
}

fn default_forward_auth_preset() -> String {
    "custom".to_string()
}
fn default_user_header() -> String {
    "Remote-User".to_string()
}
fn default_email_header() -> String {
    "Remote-Email".to_string()
}
fn default_groups_header() -> String {
    "Remote-Groups".to_string()
}
fn default_group_delimiter() -> String {
    ",".to_string()
}

impl ForwardAuthConfig {
    /// Returns `(user_header, email_header, groups_header, group_delimiter)` honoring
    /// well-known proxy presets when `preset != "custom"`.
    pub fn effective_headers(&self) -> (&str, &str, &str, &str) {
        match self.preset.trim().to_ascii_lowercase().as_str() {
            "authelia" | "pangolin" => ("Remote-User", "Remote-Email", "Remote-Groups", ","),
            "authentik" => (
                "X-authentik-username",
                "X-authentik-email",
                "X-authentik-groups",
                "|",
            ),
            "tailscale" => ("Tailscale-User-Login", "Tailscale-User-Login", "", ","),
            "cloudflare" => (
                "Cf-Access-Authenticated-User-Email",
                "Cf-Access-Authenticated-User-Email",
                "",
                ",",
            ),
            _ => (
                self.user_header.as_str(),
                self.email_header.as_str(),
                self.groups_header.as_str(),
                if self.group_delimiter.is_empty() {
                    ","
                } else {
                    self.group_delimiter.as_str()
                },
            ),
        }
    }
}

impl Default for ForwardAuthConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: default_forward_auth_preset(),
            user_header: default_user_header(),
            email_header: default_email_header(),
            groups_header: default_groups_header(),
            group_delimiter: default_group_delimiter(),
            group_role_map: BTreeMap::new(),
            auto_provision: false,
            default_role: default_auto_role(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthSettings {
    #[serde(default = "default_true")]
    pub local_auth_enabled: bool,
    #[serde(default = "default_session_days")]
    pub session_lifetime_days: i64,
    #[serde(default)]
    pub oidc: OidcPublicConfig,
    #[serde(default)]
    pub plex: PlexAuthConfig,
    #[serde(default)]
    pub jellyfin: JellyfinAuthConfig,
    #[serde(default)]
    pub forward_auth: ForwardAuthConfig,
}

fn default_true() -> bool {
    true
}
fn default_session_days() -> i64 {
    30
}

impl Default for AuthSettings {
    fn default() -> Self {
        Self {
            local_auth_enabled: true,
            session_lifetime_days: default_session_days(),
            oidc: OidcPublicConfig::default(),
            plex: PlexAuthConfig::default(),
            jellyfin: JellyfinAuthConfig::default(),
            forward_auth: ForwardAuthConfig::default(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Zeroize)]
#[zeroize(drop)]
pub struct AuthSecrets {
    #[serde(default)]
    pub oidc_client_secret: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthSettingsView {
    #[serde(flatten)]
    pub settings: AuthSettings,
    pub has_oidc_client_secret: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateAuthSettingsInput {
    #[serde(flatten)]
    pub settings: AuthSettings,
    /// `None` preserves existing secret; `Some("")` clears it.
    pub oidc_client_secret: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AutomationSettings {
    #[serde(default = "default_rss_mins")]
    pub rss_sync_interval_minutes: i32,
    #[serde(default = "default_sweep_mins")]
    pub missing_upgrade_sweep_interval_minutes: i32,
    #[serde(default = "default_cdh_secs")]
    pub cdh_interval_seconds: i32,
    #[serde(default = "default_max_downloads")]
    pub max_concurrent_downloads: i32,
    #[serde(default = "default_true")]
    pub auto_search_on_add: bool,
    #[serde(default = "default_true")]
    pub auto_blocklist_on_failure: bool,
    #[serde(default = "default_true")]
    pub seadex_enabled: bool,
    #[serde(default = "default_seadex_preferred")]
    pub seadex_preferred_bonus: i32,
    #[serde(default = "default_seadex_best")]
    pub seadex_best_bonus: i32,
    #[serde(default = "default_true")]
    pub bad_groups_enabled: bool,
    #[serde(default)]
    pub stalled_cleanup_enabled: bool,
    #[serde(default = "default_max_stalled_mins")]
    pub max_stalled_mins: i32,
    #[serde(default = "default_max_metadata_mins")]
    pub max_metadata_mins: i32,
    #[serde(default = "default_sweep_batch_size")]
    pub sweep_batch_size: i32,
    #[serde(default = "default_sweep_cooldown_hours")]
    pub sweep_cooldown_hours: i32,
    #[serde(default = "default_max_auto_grabs_per_hour")]
    pub max_auto_grabs_per_hour: i32,
    #[serde(default)]
    pub default_seed_ratio_limit: Option<f64>,
    #[serde(default)]
    pub default_seed_time_limit_mins: Option<i32>,
    #[serde(default = "default_protocol_preference")]
    pub protocol_preference: String,
    #[serde(default = "default_true")]
    pub broadcast_pre_air_guard_enabled: bool,
    #[serde(default = "default_true")]
    pub warn_on_copy_fallback: bool,
    #[serde(default)]
    pub cross_seed_webhook_url: Option<String>,
}

fn default_rss_mins() -> i32 {
    15
}
fn default_sweep_mins() -> i32 {
    60
}
fn default_cdh_secs() -> i32 {
    60
}
fn default_max_downloads() -> i32 {
    5
}
fn default_seadex_preferred() -> i32 {
    1000
}
fn default_seadex_best() -> i32 {
    2000
}
fn default_max_stalled_mins() -> i32 {
    180
}
fn default_max_metadata_mins() -> i32 {
    60
}
fn default_sweep_batch_size() -> i32 {
    25
}
fn default_sweep_cooldown_hours() -> i32 {
    24
}
fn default_max_auto_grabs_per_hour() -> i32 {
    10
}
fn default_protocol_preference() -> String {
    "none".to_string()
}

impl Default for AutomationSettings {
    fn default() -> Self {
        Self {
            rss_sync_interval_minutes: default_rss_mins(),
            missing_upgrade_sweep_interval_minutes: default_sweep_mins(),
            cdh_interval_seconds: default_cdh_secs(),
            max_concurrent_downloads: default_max_downloads(),
            auto_search_on_add: true,
            auto_blocklist_on_failure: true,
            seadex_enabled: true,
            seadex_preferred_bonus: default_seadex_preferred(),
            seadex_best_bonus: default_seadex_best(),
            bad_groups_enabled: true,
            stalled_cleanup_enabled: false,
            max_stalled_mins: default_max_stalled_mins(),
            max_metadata_mins: default_max_metadata_mins(),
            sweep_batch_size: default_sweep_batch_size(),
            sweep_cooldown_hours: default_sweep_cooldown_hours(),
            max_auto_grabs_per_hour: default_max_auto_grabs_per_hour(),
            default_seed_ratio_limit: None,
            default_seed_time_limit_mins: None,
            protocol_preference: default_protocol_preference(),
            broadcast_pre_air_guard_enabled: true,
            warn_on_copy_fallback: true,
            cross_seed_webhook_url: None,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Zeroize)]
#[zeroize(drop)]
pub struct AutomationSecrets {
    #[serde(default)]
    pub cross_seed_api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationSettingsView {
    #[serde(flatten)]
    pub settings: AutomationSettings,
    pub has_cross_seed_api_key: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateAutomationSettingsInput {
    #[serde(flatten)]
    pub settings: AutomationSettings,
    /// `None` preserves existing secret; `Some("")` clears it.
    pub cross_seed_api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataSettings {
    #[serde(default = "default_meta_lang")]
    pub language: String,
    #[serde(default = "default_meta_region")]
    pub region: String,
    #[serde(default)]
    pub include_adult: bool,
    #[serde(default = "default_true")]
    pub prefer_english_titles: bool,
    #[serde(default = "default_episode_ordering")]
    pub default_episode_ordering: String,
    #[serde(default = "default_true")]
    pub anime_mapping_sync_enabled: bool,
    #[serde(default = "default_true")]
    pub tvmaze_enabled: bool,
    #[serde(default)]
    pub tmdb_base_url: String,
    #[serde(default)]
    pub tvdb_base_url: String,
}

fn default_meta_lang() -> String {
    "en-US".to_string()
}
fn default_meta_region() -> String {
    "US".to_string()
}
fn default_episode_ordering() -> String {
    "tmdb_aired".to_string()
}

impl Default for MetadataSettings {
    fn default() -> Self {
        Self {
            language: default_meta_lang(),
            region: default_meta_region(),
            include_adult: false,
            prefer_english_titles: true,
            default_episode_ordering: default_episode_ordering(),
            anime_mapping_sync_enabled: true,
            tvmaze_enabled: true,
            tmdb_base_url: String::new(),
            tvdb_base_url: String::new(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Zeroize)]
#[zeroize(drop)]
pub struct MetadataSecrets {
    #[serde(default)]
    pub tmdb_api_key: Option<String>,
    #[serde(default)]
    pub tvdb_api_key: Option<String>,
    #[serde(default)]
    pub tvdb_pin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetadataSettingsView {
    #[serde(flatten)]
    pub settings: MetadataSettings,
    pub has_tmdb_api_key: bool,
    pub has_tvdb_api_key: bool,
    pub has_tvdb_pin: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateMetadataSettingsInput {
    #[serde(flatten)]
    pub settings: MetadataSettings,
    /// `None` preserves existing key; `Some("")` clears it.
    pub tmdb_api_key: Option<String>,
    pub tvdb_api_key: Option<String>,
    pub tvdb_pin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TvMazeTestOutcome {
    pub ok: bool,
    pub latency_ms: u64,
}

#[derive(Clone)]
pub struct SettingsService {
    config: ConfigStore,
    http: HttpClientFactory,
}

impl SettingsService {
    pub fn new(config: ConfigStore, http: HttpClientFactory) -> Self {
        Self { config, http }
    }

    pub async fn get_general_saved(&self) -> Result<Option<GeneralSettings>, CoreError> {
        Ok(self
            .config
            .get_json::<GeneralSettings>(CONFIG_KEY_GENERAL)
            .await?
            .map(|(_, v)| v))
    }

    pub async fn get_general(&self) -> Result<GeneralSettings, CoreError> {
        Ok(self.get_general_saved().await?.unwrap_or_default())
    }

    pub async fn update_general(
        &self,
        mut input: GeneralSettings,
    ) -> Result<GeneralSettings, CoreError> {
        input.instance_name = input.instance_name.trim().to_string();
        if input.instance_name.is_empty() || input.instance_name.len() > 128 {
            return Err(CoreError::validation(
                "Instance name must be between 1 and 128 characters",
                Some("instance_name"),
            ));
        }
        input.public_url = input.public_url.trim().trim_end_matches('/').to_string();
        if !input.public_url.is_empty() {
            input.public_url = validate_base_url(&input.public_url, "")
                .map_err(|e| CoreError::validation(e.to_string(), Some("public_url")))?;
        }
        input.log_level = match input.log_level.trim().to_ascii_lowercase().as_str() {
            "trace" => "trace".to_string(),
            "debug" => "debug".to_string(),
            "info" | "" => "info".to_string(),
            "warn" | "warning" => "warn".to_string(),
            "error" => "error".to_string(),
            other => {
                return Err(CoreError::validation(
                    format!(
                        "Invalid log level '{other}'; expected one of trace, debug, info, warn, error"
                    ),
                    Some("log_level"),
                ));
            }
        };
        self.config
            .set_json(CONFIG_KEY_GENERAL, &input, SCHEMA_VERSION)
            .await?;
        Ok(input)
    }

    pub async fn get_auth_secrets(&self) -> Result<AuthSecrets, CoreError> {
        Ok(self
            .config
            .get_json::<AuthSecrets>(CONFIG_KEY_AUTH_SECRETS)
            .await?
            .map(|(_, v)| v)
            .unwrap_or_default())
    }

    pub async fn get_auth(&self) -> Result<AuthSettingsView, CoreError> {
        let settings = self
            .config
            .get_json::<AuthSettings>(CONFIG_KEY_AUTH)
            .await?
            .map(|(_, v)| v)
            .unwrap_or_default();
        let secrets = self.get_auth_secrets().await?;
        Ok(AuthSettingsView {
            settings,
            has_oidc_client_secret: secrets
                .oidc_client_secret
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
        })
    }

    pub async fn update_auth(
        &self,
        mut input: UpdateAuthSettingsInput,
    ) -> Result<AuthSettingsView, CoreError> {
        if input.settings.session_lifetime_days < 1 || input.settings.session_lifetime_days > 365 {
            return Err(CoreError::validation(
                "session_lifetime_days must be between 1 and 365",
                Some("session_lifetime_days"),
            ));
        }
        if !input.settings.oidc.issuer_url.trim().is_empty() {
            input.settings.oidc.issuer_url =
                validate_base_url(input.settings.oidc.issuer_url.trim(), "")
                    .map_err(|e| CoreError::validation(e.to_string(), Some("oidc.issuer_url")))?;
        }
        if !input.settings.jellyfin.server_url.trim().is_empty() {
            input.settings.jellyfin.server_url =
                validate_base_url(input.settings.jellyfin.server_url.trim(), "")
                    .map_err(|e| CoreError::validation(e.to_string(), Some("jellyfin.server_url")))?;
        }

        // Prevent administrative lockout: cannot disable local auth unless at least one external
        // provider is enabled and minimally configured.
        let has_external = (input.settings.oidc.enabled
            && !input.settings.oidc.issuer_url.trim().is_empty()
            && !input.settings.oidc.client_id.trim().is_empty())
            || input.settings.plex.enabled
            || (input.settings.jellyfin.enabled
                && !input.settings.jellyfin.server_url.trim().is_empty())
            || input.settings.forward_auth.enabled;
        if !input.settings.local_auth_enabled && !has_external {
            return Err(CoreError::validation(
                "Cannot disable local authentication when no external authentication provider is enabled",
                Some("local_auth_enabled"),
            ));
        }

        input.settings.jellyfin.server_type = input
            .settings
            .jellyfin
            .server_type
            .trim()
            .to_ascii_lowercase();
        if input.settings.jellyfin.server_type.is_empty() {
            input.settings.jellyfin.server_type = "jellyfin".to_string();
        }
        if !matches!(input.settings.jellyfin.server_type.as_str(), "jellyfin" | "emby") {
            return Err(CoreError::validation(
                "jellyfin.server_type must be 'jellyfin' or 'emby'",
                Some("jellyfin.server_type"),
            ));
        }

        input.settings.forward_auth.preset = input
            .settings
            .forward_auth
            .preset
            .trim()
            .to_ascii_lowercase();
        if input.settings.forward_auth.preset.is_empty() {
            input.settings.forward_auth.preset = "custom".to_string();
        }
        if !matches!(
            input.settings.forward_auth.preset.as_str(),
            "authelia" | "authentik" | "pangolin" | "tailscale" | "cloudflare" | "custom"
        ) {
            return Err(CoreError::validation(
                "forward_auth.preset must be one of authelia, authentik, pangolin, tailscale, cloudflare, or custom",
                Some("forward_auth.preset"),
            ));
        }

        // Validate that every configured default_role and group_role_map target exists in the roles table.
        {
            use marquee_db::entities::roles;
            use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

            let mut role_checks: Vec<(&'static str, String)> = vec![
                (
                    "oidc.default_role",
                    input.settings.oidc.default_role.trim().to_string(),
                ),
                (
                    "plex.default_role",
                    input.settings.plex.default_role.trim().to_string(),
                ),
                (
                    "jellyfin.default_role",
                    input.settings.jellyfin.default_role.trim().to_string(),
                ),
                (
                    "forward_auth.default_role",
                    input.settings.forward_auth.default_role.trim().to_string(),
                ),
            ];
            for role_name in input.settings.oidc.group_role_map.values() {
                role_checks.push(("oidc.group_role_map", role_name.trim().to_string()));
            }
            for role_name in input.settings.forward_auth.group_role_map.values() {
                role_checks.push(("forward_auth.group_role_map", role_name.trim().to_string()));
            }
            for (field, role_name) in role_checks {
                if role_name.is_empty() {
                    return Err(CoreError::validation(
                        "Role name must not be empty",
                        Some(field),
                    ));
                }
                let exists = roles::Entity::find()
                    .filter(roles::Column::Name.eq(&role_name))
                    .one(self.config.db().read().conn())
                    .await?
                    .is_some();
                if !exists {
                    return Err(CoreError::validation(
                        format!("Role '{role_name}' does not exist"),
                        Some(field),
                    ));
                }
            }
        }

        let mut secrets = self.get_auth_secrets().await?;
        if let Some(raw) = input.oidc_client_secret {
            let trimmed = raw.trim().to_string();
            secrets.oidc_client_secret = (!trimmed.is_empty()).then_some(trimmed);
            self.config
                .set_json_and_secret_json(
                    CONFIG_KEY_AUTH,
                    &input.settings,
                    CONFIG_KEY_AUTH_SECRETS,
                    &secrets,
                    SCHEMA_VERSION,
                )
                .await?;
        } else {
            self.config
                .set_json(CONFIG_KEY_AUTH, &input.settings, SCHEMA_VERSION)
                .await?;
        }

        Ok(AuthSettingsView {
            settings: input.settings,
            has_oidc_client_secret: secrets
                .oidc_client_secret
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
        })
    }

    pub async fn get_automation(&self) -> Result<AutomationSettings, CoreError> {
        Ok(self
            .config
            .get_json::<AutomationSettings>(CONFIG_KEY_AUTOMATION)
            .await?
            .map(|(_, v)| v)
            .unwrap_or_default())
    }

    fn validate_automation(input: &AutomationSettings) -> Result<(), CoreError> {
        if input.rss_sync_interval_minutes < 5 || input.rss_sync_interval_minutes > 1440 {
            return Err(CoreError::validation(
                "rss_sync_interval_minutes must be between 5 and 1440",
                Some("rss_sync_interval_minutes"),
            ));
        }
        if input.missing_upgrade_sweep_interval_minutes < 15
            || input.missing_upgrade_sweep_interval_minutes > 10_080
        {
            return Err(CoreError::validation(
                "missing_upgrade_sweep_interval_minutes must be between 15 and 10080",
                Some("missing_upgrade_sweep_interval_minutes"),
            ));
        }
        if input.cdh_interval_seconds < 15 || input.cdh_interval_seconds > 3600 {
            return Err(CoreError::validation(
                "cdh_interval_seconds must be between 15 and 3600",
                Some("cdh_interval_seconds"),
            ));
        }
        if input.max_concurrent_downloads < 1 || input.max_concurrent_downloads > 100 {
            return Err(CoreError::validation(
                "max_concurrent_downloads must be between 1 and 100",
                Some("max_concurrent_downloads"),
            ));
        }
        Ok(())
    }

    pub async fn update_automation(
        &self,
        input: AutomationSettings,
    ) -> Result<AutomationSettings, CoreError> {
        Self::validate_automation(&input)?;
        self.config
            .set_json(CONFIG_KEY_AUTOMATION, &input, SCHEMA_VERSION)
            .await?;
        Ok(input)
    }

    pub async fn get_automation_secrets(&self) -> Result<AutomationSecrets, CoreError> {
        Ok(self
            .config
            .get_json::<AutomationSecrets>(CONFIG_KEY_AUTOMATION_SECRETS)
            .await?
            .map(|(_, v)| v)
            .unwrap_or_default())
    }

    pub async fn get_automation_view(&self) -> Result<AutomationSettingsView, CoreError> {
        let settings = self.get_automation().await?;
        let secrets = self.get_automation_secrets().await?;
        Ok(AutomationSettingsView {
            settings,
            has_cross_seed_api_key: secrets
                .cross_seed_api_key
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
        })
    }

    pub async fn update_automation_with_secrets(
        &self,
        mut input: UpdateAutomationSettingsInput,
    ) -> Result<AutomationSettingsView, CoreError> {
        Self::validate_automation(&input.settings)?;
        if let Some(ref url) = input.settings.cross_seed_webhook_url {
            let trimmed = url.trim().to_string();
            if trimmed.is_empty() {
                input.settings.cross_seed_webhook_url = None;
            } else {
                input.settings.cross_seed_webhook_url = Some(
                    validate_base_url(&trimmed, "").map_err(|e| {
                        CoreError::validation(e.to_string(), Some("cross_seed_webhook_url"))
                    })?,
                );
            }
        }
        let mut secrets = self.get_automation_secrets().await?;
        if let Some(raw) = input.cross_seed_api_key {
            let trimmed = raw.trim().to_string();
            secrets.cross_seed_api_key = (!trimmed.is_empty()).then_some(trimmed);
            self.config
                .set_json_and_secret_json(
                    CONFIG_KEY_AUTOMATION,
                    &input.settings,
                    CONFIG_KEY_AUTOMATION_SECRETS,
                    &secrets,
                    SCHEMA_VERSION,
                )
                .await?;
        } else {
            self.config
                .set_json(CONFIG_KEY_AUTOMATION, &input.settings, SCHEMA_VERSION)
                .await?;
        }
        Ok(AutomationSettingsView {
            settings: input.settings,
            has_cross_seed_api_key: secrets
                .cross_seed_api_key
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
        })
    }

    pub async fn get_metadata_secrets(&self) -> Result<MetadataSecrets, CoreError> {
        Ok(self
            .config
            .get_json::<MetadataSecrets>(CONFIG_KEY_METADATA_SECRETS)
            .await?
            .map(|(_, v)| v)
            .unwrap_or_default())
    }

    pub async fn get_metadata(&self) -> Result<MetadataSettingsView, CoreError> {
        let settings = self
            .config
            .get_json::<MetadataSettings>(CONFIG_KEY_METADATA)
            .await?
            .map(|(_, v)| v)
            .unwrap_or_default();
        let secrets = self.get_metadata_secrets().await?;
        Ok(MetadataSettingsView {
            settings,
            has_tmdb_api_key: secrets
                .tmdb_api_key
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_tvdb_api_key: secrets
                .tvdb_api_key
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_tvdb_pin: secrets
                .tvdb_pin
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
        })
    }

    pub async fn update_metadata(
        &self,
        mut input: UpdateMetadataSettingsInput,
    ) -> Result<MetadataSettingsView, CoreError> {
        input.settings.tmdb_base_url = input.settings.tmdb_base_url.trim().to_string();
        if !input.settings.tmdb_base_url.is_empty() {
            input.settings.tmdb_base_url = validate_base_url(&input.settings.tmdb_base_url, "")
                .map_err(|e| CoreError::validation(e.to_string(), Some("tmdb_base_url")))?;
        }
        input.settings.tvdb_base_url = input.settings.tvdb_base_url.trim().to_string();
        if !input.settings.tvdb_base_url.is_empty() {
            input.settings.tvdb_base_url = validate_base_url(&input.settings.tvdb_base_url, "")
                .map_err(|e| CoreError::validation(e.to_string(), Some("tvdb_base_url")))?;
        }

        let mut secrets = self.get_metadata_secrets().await?;
        let mut secrets_changed = false;
        if let Some(raw) = input.tmdb_api_key {
            let trimmed = raw.trim().to_string();
            secrets.tmdb_api_key = (!trimmed.is_empty()).then_some(trimmed);
            secrets_changed = true;
        }
        if let Some(raw) = input.tvdb_api_key {
            let trimmed = raw.trim().to_string();
            secrets.tvdb_api_key = (!trimmed.is_empty()).then_some(trimmed);
            secrets_changed = true;
        }
        if let Some(raw) = input.tvdb_pin {
            let trimmed = raw.trim().to_string();
            secrets.tvdb_pin = (!trimmed.is_empty()).then_some(trimmed);
            secrets_changed = true;
        }
        if secrets_changed {
            self.config
                .set_json_and_secret_json(
                    CONFIG_KEY_METADATA,
                    &input.settings,
                    CONFIG_KEY_METADATA_SECRETS,
                    &secrets,
                    SCHEMA_VERSION,
                )
                .await?;
        } else {
            self.config
                .set_json(CONFIG_KEY_METADATA, &input.settings, SCHEMA_VERSION)
                .await?;
        }

        Ok(MetadataSettingsView {
            settings: input.settings,
            has_tmdb_api_key: secrets
                .tmdb_api_key
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_tvdb_api_key: secrets
                .tvdb_api_key
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_tvdb_pin: secrets
                .tvdb_pin
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
        })
    }

    pub async fn tmdb_client(&self) -> Result<TmdbClient, CoreError> {
        let meta = self.get_metadata().await?;
        let secrets = self.get_metadata_secrets().await?;
        let key = secrets.tmdb_api_key.clone().ok_or_else(|| {
            CoreError::validation("TMDB API key is not configured", Some("tmdb_api_key"))
        })?;
        let prefs = TmdbPreferences {
            language: meta.settings.language,
            region: meta.settings.region,
            include_adult: meta.settings.include_adult,
        };
        TmdbClient::new(
            self.http.clone(),
            meta.settings.tmdb_base_url.trim(),
            SecretString::from(key),
            prefs,
        )
        .map_err(|e| CoreError::validation(e.to_string(), Some("tmdb_api_key")))
    }

    pub async fn test_tmdb(
        &self,
        override_api_key: Option<&str>,
    ) -> Result<TmdbTestOutcome, CoreError> {
        self.test_tmdb_with_url(override_api_key, None).await
    }

    pub async fn test_tmdb_with_url(
        &self,
        override_api_key: Option<&str>,
        override_base_url: Option<&str>,
    ) -> Result<TmdbTestOutcome, CoreError> {
        let meta = self.get_metadata().await?;
        let secrets = self.get_metadata_secrets().await?;
        let explicit_key = override_api_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let using_saved_secret = explicit_key.is_none();
        let key = explicit_key
            .or(secrets.tmdb_api_key.clone())
            .ok_or_else(|| {
                CoreError::validation("TMDB API key is not configured", Some("tmdb_api_key"))
            })?;
        let override_url = override_base_url.map(str::trim).filter(|s| !s.is_empty());
        if using_saved_secret && let Some(candidate_url) = override_url {
            let saved_effective = if meta.settings.tmdb_base_url.trim().is_empty() {
                DEFAULT_TMDB_BASE_URL
            } else {
                meta.settings.tmdb_base_url.trim()
            };
            if !same_url_origin(candidate_url, saved_effective) {
                return Err(CoreError::validation(
                    "Refusing to send stored TMDB API key to a different base URL origin; provide api_key explicitly",
                    Some("tmdb_base_url"),
                ));
            }
        }
        let base_url = override_url.unwrap_or(meta.settings.tmdb_base_url.trim());
        let prefs = TmdbPreferences {
            language: meta.settings.language,
            region: meta.settings.region,
            include_adult: meta.settings.include_adult,
        };
        let client = TmdbClient::new(self.http.clone(), base_url, SecretString::from(key), prefs)
            .map_err(|e| CoreError::validation(e.to_string(), Some("tmdb_api_key")))?;
        client
            .test_connection()
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))
    }

    pub async fn test_tvdb(
        &self,
        override_api_key: Option<&str>,
        override_pin: Option<&str>,
    ) -> Result<TvdbTestOutcome, CoreError> {
        self.test_tvdb_with_url(override_api_key, override_pin, None)
            .await
    }

    pub async fn test_tvdb_with_url(
        &self,
        override_api_key: Option<&str>,
        override_pin: Option<&str>,
        override_base_url: Option<&str>,
    ) -> Result<TvdbTestOutcome, CoreError> {
        let meta = self.get_metadata().await?;
        let secrets = self.get_metadata_secrets().await?;
        let explicit_key = override_api_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let explicit_pin = override_pin
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let using_saved_secret = explicit_key.is_none()
            || (explicit_pin.is_none()
                && secrets
                    .tvdb_pin
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty()));
        let key = explicit_key
            .or(secrets.tvdb_api_key.clone())
            .ok_or_else(|| {
                CoreError::validation("TVDB API key is not configured", Some("tvdb_api_key"))
            })?;
        let pin = explicit_pin.or(secrets.tvdb_pin.clone());
        let override_url = override_base_url.map(str::trim).filter(|s| !s.is_empty());
        if using_saved_secret && let Some(candidate_url) = override_url {
            let saved_effective = if meta.settings.tvdb_base_url.trim().is_empty() {
                DEFAULT_TVDB_BASE_URL
            } else {
                meta.settings.tvdb_base_url.trim()
            };
            if !same_url_origin(candidate_url, saved_effective) {
                return Err(CoreError::validation(
                    "Refusing to send stored TVDB credentials to a different base URL origin; provide api_key explicitly",
                    Some("tvdb_base_url"),
                ));
            }
        }
        let base_url = override_url.unwrap_or(meta.settings.tvdb_base_url.trim());
        let client = TvdbClient::new(
            self.http.clone(),
            base_url,
            SecretString::from(key),
            pin.map(SecretString::from),
        )
        .map_err(|e| CoreError::validation(e.to_string(), Some("tvdb_api_key")))?;
        client
            .test_connection()
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))
    }

    pub async fn test_tvmaze(&self) -> Result<TvMazeTestOutcome, CoreError> {
        let client = TvMazeClient::new(self.http.clone(), "")
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;
        let latency_ms = client
            .test_connection()
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))?;
        Ok(TvMazeTestOutcome {
            ok: true,
            latency_ms,
        })
    }
}

/// Scheduled/on-demand job handler for syncing Fribb anime ID mappings into `anime_id_mappings`.
pub struct AnimeMappingSyncJobHandler;

#[async_trait]
impl JobHandler for AnimeMappingSyncJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let anime_client = AnimeClient::new(ctx.runtime.http_factory.clone(), "", "", "")?;
        let sync_res = anime_client.sync_fribb_index(None).await?;
        match sync_res {
            marquee_integrations::metadata::FribbSyncResult::Updated {
                etag,
                total_parsed,
                skipped_malformed,
                indexed,
                index,
            } => {
                let count = ctx
                    .runtime
                    .catalog
                    .replace_fribb_mappings(index.entries())
                    .await?;
                Ok(Some(json!({
                    "status": "updated",
                    "total_parsed": total_parsed,
                    "skipped_malformed": skipped_malformed,
                    "indexed": indexed,
                    "upserted": count,
                    "etag": etag,
                })))
            }
            marquee_integrations::metadata::FribbSyncResult::SkippedNotModified => Ok(Some(json!({
                "status": "not_modified",
                "upserted": 0,
            }))),
        }
    }
}

/// Outbox consumer for `OUTBOX_TOPIC_CROSS_SEED_WEBHOOK`.
///
/// Reads the configured `cross_seed_webhook_url` and encrypted `cross_seed_api_key`
/// from `SettingsService`, validates SSRF rules, and POSTs `{ "path": ... }` to Cross-Seed.
pub struct CrossSeedOutboxHandler {
    settings: SettingsService,
    http: HttpClientFactory,
}

impl CrossSeedOutboxHandler {
    pub fn new(settings: SettingsService, http: HttpClientFactory) -> Self {
        Self { settings, http }
    }
}

#[async_trait]
impl OutboxHandler for CrossSeedOutboxHandler {
    async fn dispatch(&self, topic: &str, payload: &Value) -> Result<(), anyhow::Error> {
        if topic != OUTBOX_TOPIC_CROSS_SEED_WEBHOOK {
            return Ok(());
        }
        let automation = self.settings.get_automation().await?;
        let Some(webhook_url) = automation
            .cross_seed_webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(());
        };
        let validated_url = validate_base_url(webhook_url, "")
            .map_err(|e| anyhow::anyhow!("Cross-Seed webhook URL blocked by SSRF policy: {e}"))?;
        let secrets = self.settings.get_automation_secrets().await?;
        let path = payload
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let info_hash = payload
            .get("info_hash")
            .and_then(Value::as_str)
            .unwrap_or_default();

        let client = self.http.build_no_redirects(false, None)?;
        let mut req = client
            .post(&validated_url)
            .timeout(std::time::Duration::from_secs(10))
            .json(&json!({
                "infoHash": info_hash,
                "path": path,
            }));
        if let Some(key) = secrets
            .cross_seed_api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            req = req.header("X-Api-Key", key);
        }

        let res = req
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("Cross-Seed webhook request failed: {}", redact_urls_in_text(&e.to_string())))?;
        if !res.status().is_success() {
            anyhow::bail!("Cross-Seed webhook returned HTTP {}", res.status());
        }
        tracing::info!(path, "dispatched Cross-Seed webhook");
        Ok(())
    }
}
