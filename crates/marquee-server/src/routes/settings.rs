use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use marquee_core::{
    AuthMethod, AuthSettings, AuthSettingsView, AutomationSettings, EnqueueJobRequest,
    ExternalAuthUsersView, ExternalLinkedUserView, ExternalServerUserView, ForwardAuthConfig,
    GeneralSettings, GrantExternalUserInput, JOB_ANIME_MAPPING_SYNC, JellyfinAuthConfig,
    MarqueeUserOptionView, MetadataSettings, MetadataSettingsView, OidcPublicConfig,
    PlexAuthConfig, TvMazeTestOutcome, UpdateAuthSettingsInput, UpdateMetadataSettingsInput,
};
use marquee_domain::{MediaServerId, QueueClass};
use marquee_integrations::{TmdbTestOutcome, TvdbTestOutcome};

use crate::error::{ApiError, ErrorEnvelope};
use crate::middleware::{AuthUser, ServerState};
use crate::routes::jobs::AsyncJobAcceptedResponse;

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GeneralSettingsDto {
    pub instance_name: String,
    pub public_url: String,
    pub timezone: String,
    pub language: String,
    pub log_level: String,
    pub analytics_enabled: bool,
}

impl From<GeneralSettings> for GeneralSettingsDto {
    fn from(s: GeneralSettings) -> Self {
        Self {
            instance_name: s.instance_name,
            public_url: s.public_url,
            timezone: s.timezone,
            language: s.language,
            log_level: s.log_level,
            analytics_enabled: s.analytics_enabled,
        }
    }
}

impl From<GeneralSettingsDto> for GeneralSettings {
    fn from(s: GeneralSettingsDto) -> Self {
        Self {
            instance_name: s.instance_name,
            public_url: s.public_url,
            timezone: s.timezone,
            language: s.language,
            log_level: s.log_level,
            analytics_enabled: s.analytics_enabled,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
pub struct OidcPublicConfigDto {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub issuer_url: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub scopes: String,
    #[serde(default)]
    pub auto_provision: bool,
    #[serde(default)]
    pub default_role: String,
    #[serde(default)]
    pub allow_insecure_tls: bool,
}

impl From<OidcPublicConfig> for OidcPublicConfigDto {
    fn from(c: OidcPublicConfig) -> Self {
        Self {
            enabled: c.enabled,
            display_name: c.display_name,
            issuer_url: c.issuer_url,
            client_id: c.client_id,
            scopes: c.scopes,
            auto_provision: c.auto_provision,
            default_role: c.default_role,
            allow_insecure_tls: c.allow_insecure_tls,
        }
    }
}

impl From<OidcPublicConfigDto> for OidcPublicConfig {
    fn from(c: OidcPublicConfigDto) -> Self {
        Self {
            enabled: c.enabled,
            display_name: c.display_name,
            issuer_url: c.issuer_url,
            client_id: c.client_id,
            scopes: c.scopes,
            auto_provision: c.auto_provision,
            default_role: c.default_role,
            allow_insecure_tls: c.allow_insecure_tls,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
pub struct PlexAuthConfigDto {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_provision: bool,
    #[serde(default)]
    pub default_role: String,
    #[serde(default)]
    pub require_server_access: bool,
    #[serde(default)]
    pub allowed_machine_ids: Vec<String>,
}

impl From<PlexAuthConfig> for PlexAuthConfigDto {
    fn from(c: PlexAuthConfig) -> Self {
        Self {
            enabled: c.enabled,
            auto_provision: c.auto_provision,
            default_role: c.default_role,
            require_server_access: c.require_server_access,
            allowed_machine_ids: c.allowed_machine_ids,
        }
    }
}

impl From<PlexAuthConfigDto> for PlexAuthConfig {
    fn from(c: PlexAuthConfigDto) -> Self {
        Self {
            enabled: c.enabled,
            auto_provision: c.auto_provision,
            default_role: c.default_role,
            require_server_access: c.require_server_access,
            allowed_machine_ids: c.allowed_machine_ids,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
pub struct JellyfinAuthConfigDto {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub auto_provision: bool,
    #[serde(default)]
    pub default_role: String,
    #[serde(default)]
    pub allow_insecure_tls: bool,
}

impl From<JellyfinAuthConfig> for JellyfinAuthConfigDto {
    fn from(c: JellyfinAuthConfig) -> Self {
        Self {
            enabled: c.enabled,
            server_url: c.server_url,
            auto_provision: c.auto_provision,
            default_role: c.default_role,
            allow_insecure_tls: c.allow_insecure_tls,
        }
    }
}

impl From<JellyfinAuthConfigDto> for JellyfinAuthConfig {
    fn from(c: JellyfinAuthConfigDto) -> Self {
        Self {
            enabled: c.enabled,
            server_url: c.server_url,
            auto_provision: c.auto_provision,
            default_role: c.default_role,
            allow_insecure_tls: c.allow_insecure_tls,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
pub struct ForwardAuthConfigDto {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub user_header: String,
    #[serde(default)]
    pub email_header: String,
    #[serde(default)]
    pub groups_header: String,
    #[serde(default)]
    pub auto_provision: bool,
    #[serde(default)]
    pub default_role: String,
}

impl From<ForwardAuthConfig> for ForwardAuthConfigDto {
    fn from(c: ForwardAuthConfig) -> Self {
        Self {
            enabled: c.enabled,
            user_header: c.user_header,
            email_header: c.email_header,
            groups_header: c.groups_header,
            auto_provision: c.auto_provision,
            default_role: c.default_role,
        }
    }
}

impl From<ForwardAuthConfigDto> for ForwardAuthConfig {
    fn from(c: ForwardAuthConfigDto) -> Self {
        Self {
            enabled: c.enabled,
            user_header: c.user_header,
            email_header: c.email_header,
            groups_header: c.groups_header,
            auto_provision: c.auto_provision,
            default_role: c.default_role,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthSettingsResponse {
    pub local_auth_enabled: bool,
    pub session_lifetime_days: i64,
    pub oidc: OidcPublicConfigDto,
    pub plex: PlexAuthConfigDto,
    pub jellyfin: JellyfinAuthConfigDto,
    pub forward_auth: ForwardAuthConfigDto,
    pub has_oidc_client_secret: bool,
}

impl From<AuthSettingsView> for AuthSettingsResponse {
    fn from(v: AuthSettingsView) -> Self {
        Self {
            local_auth_enabled: v.settings.local_auth_enabled,
            session_lifetime_days: v.settings.session_lifetime_days,
            oidc: v.settings.oidc.into(),
            plex: v.settings.plex.into(),
            jellyfin: v.settings.jellyfin.into(),
            forward_auth: v.settings.forward_auth.into(),
            has_oidc_client_secret: v.has_oidc_client_secret,
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateAuthSettingsBody {
    pub local_auth_enabled: bool,
    pub session_lifetime_days: i64,
    #[serde(default)]
    pub oidc: OidcPublicConfigDto,
    #[serde(default)]
    pub plex: PlexAuthConfigDto,
    #[serde(default)]
    pub jellyfin: JellyfinAuthConfigDto,
    #[serde(default)]
    pub forward_auth: ForwardAuthConfigDto,
    pub oidc_client_secret: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct AutomationSettingsDto {
    pub rss_sync_interval_minutes: i32,
    pub missing_upgrade_sweep_interval_minutes: i32,
    pub cdh_interval_seconds: i32,
    pub max_concurrent_downloads: i32,
    pub auto_search_on_add: bool,
    pub auto_blocklist_on_failure: bool,
    pub seadex_enabled: bool,
    pub seadex_preferred_bonus: i32,
    pub seadex_best_bonus: i32,
    pub bad_groups_enabled: bool,
}

impl From<AutomationSettings> for AutomationSettingsDto {
    fn from(s: AutomationSettings) -> Self {
        Self {
            rss_sync_interval_minutes: s.rss_sync_interval_minutes,
            missing_upgrade_sweep_interval_minutes: s.missing_upgrade_sweep_interval_minutes,
            cdh_interval_seconds: s.cdh_interval_seconds,
            max_concurrent_downloads: s.max_concurrent_downloads,
            auto_search_on_add: s.auto_search_on_add,
            auto_blocklist_on_failure: s.auto_blocklist_on_failure,
            seadex_enabled: s.seadex_enabled,
            seadex_preferred_bonus: s.seadex_preferred_bonus,
            seadex_best_bonus: s.seadex_best_bonus,
            bad_groups_enabled: s.bad_groups_enabled,
        }
    }
}

impl From<AutomationSettingsDto> for AutomationSettings {
    fn from(s: AutomationSettingsDto) -> Self {
        Self {
            rss_sync_interval_minutes: s.rss_sync_interval_minutes,
            missing_upgrade_sweep_interval_minutes: s.missing_upgrade_sweep_interval_minutes,
            cdh_interval_seconds: s.cdh_interval_seconds,
            max_concurrent_downloads: s.max_concurrent_downloads,
            auto_search_on_add: s.auto_search_on_add,
            auto_blocklist_on_failure: s.auto_blocklist_on_failure,
            seadex_enabled: s.seadex_enabled,
            seadex_preferred_bonus: s.seadex_preferred_bonus,
            seadex_best_bonus: s.seadex_best_bonus,
            bad_groups_enabled: s.bad_groups_enabled,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MetadataSettingsResponse {
    pub language: String,
    pub region: String,
    pub include_adult: bool,
    pub prefer_english_titles: bool,
    pub default_episode_ordering: String,
    pub anime_mapping_sync_enabled: bool,
    pub has_tmdb_api_key: bool,
    pub has_tvdb_api_key: bool,
    pub has_tvdb_pin: bool,
}

impl From<MetadataSettingsView> for MetadataSettingsResponse {
    fn from(v: MetadataSettingsView) -> Self {
        Self {
            language: v.settings.language,
            region: v.settings.region,
            include_adult: v.settings.include_adult,
            prefer_english_titles: v.settings.prefer_english_titles,
            default_episode_ordering: v.settings.default_episode_ordering,
            anime_mapping_sync_enabled: v.settings.anime_mapping_sync_enabled,
            has_tmdb_api_key: v.has_tmdb_api_key,
            has_tvdb_api_key: v.has_tvdb_api_key,
            has_tvdb_pin: v.has_tvdb_pin,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateMetadataSettingsBody {
    pub language: String,
    pub region: String,
    pub include_adult: bool,
    pub prefer_english_titles: bool,
    pub default_episode_ordering: String,
    pub anime_mapping_sync_enabled: bool,
    pub tmdb_api_key: Option<String>,
    pub tvdb_api_key: Option<String>,
    pub tvdb_pin: Option<String>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct TestTmdbBody {
    pub api_key: Option<String>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct TestTvdbBody {
    pub api_key: Option<String>,
    pub pin: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TvMazeTestResponse {
    pub ok: bool,
    pub latency_ms: u64,
}

impl From<TvMazeTestOutcome> for TvMazeTestResponse {
    fn from(v: TvMazeTestOutcome) -> Self {
        Self {
            ok: v.ok,
            latency_ms: v.latency_ms,
        }
    }
}

#[utoipa::path(
    get,
    path = "/settings/general",
    tag = "Settings",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "General settings", body = GeneralSettingsDto))
)]
async fn get_general(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<GeneralSettingsDto>, ApiError> {
    principal.require_permission("system.settings")?;
    let cfg = state.runtime.settings.get_general().await?;
    Ok(Json(cfg.into()))
}

#[utoipa::path(
    put,
    path = "/settings/general",
    tag = "Settings",
    request_body = GeneralSettingsDto,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "General settings updated", body = GeneralSettingsDto))
)]
async fn update_general(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<GeneralSettingsDto>,
) -> Result<Json<GeneralSettingsDto>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state.runtime.settings.update_general(body.into()).await?;
    crate::logging::apply_log_level(&updated.log_level);
    Ok(Json(updated.into()))
}

#[utoipa::path(
    get,
    path = "/settings/auth",
    tag = "Settings",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Authentication settings (secrets redacted)", body = AuthSettingsResponse))
)]
async fn get_auth(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<AuthSettingsResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let cfg = state.runtime.settings.get_auth().await?;
    Ok(Json(cfg.into()))
}

#[utoipa::path(
    put,
    path = "/settings/auth",
    tag = "Settings",
    request_body = UpdateAuthSettingsBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Authentication settings updated", body = AuthSettingsResponse))
)]
async fn update_auth(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<UpdateAuthSettingsBody>,
) -> Result<Json<AuthSettingsResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state
        .runtime
        .settings
        .update_auth(UpdateAuthSettingsInput {
            settings: AuthSettings {
                local_auth_enabled: body.local_auth_enabled,
                session_lifetime_days: body.session_lifetime_days,
                oidc: body.oidc.into(),
                plex: body.plex.into(),
                jellyfin: body.jellyfin.into(),
                forward_auth: body.forward_auth.into(),
            },
            oidc_client_secret: body.oidc_client_secret,
        })
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    get,
    path = "/settings/automation",
    tag = "Settings",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Automation settings", body = AutomationSettingsDto))
)]
async fn get_automation(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<AutomationSettingsDto>, ApiError> {
    principal.require_permission("system.settings")?;
    let cfg = state.runtime.settings.get_automation().await?;
    Ok(Json(cfg.into()))
}

#[utoipa::path(
    put,
    path = "/settings/automation",
    tag = "Settings",
    request_body = AutomationSettingsDto,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Automation settings updated", body = AutomationSettingsDto))
)]
async fn update_automation(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<AutomationSettingsDto>,
) -> Result<Json<AutomationSettingsDto>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state
        .runtime
        .settings
        .update_automation(body.into())
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    get,
    path = "/settings/metadata",
    tag = "Settings",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Metadata provider settings (keys redacted)", body = MetadataSettingsResponse))
)]
async fn get_metadata(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<MetadataSettingsResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let cfg = state.runtime.settings.get_metadata().await?;
    Ok(Json(cfg.into()))
}

#[utoipa::path(
    put,
    path = "/settings/metadata",
    tag = "Settings",
    request_body = UpdateMetadataSettingsBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Metadata provider settings updated", body = MetadataSettingsResponse))
)]
async fn update_metadata(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<UpdateMetadataSettingsBody>,
) -> Result<Json<MetadataSettingsResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state
        .runtime
        .settings
        .update_metadata(UpdateMetadataSettingsInput {
            settings: MetadataSettings {
                language: body.language,
                region: body.region,
                include_adult: body.include_adult,
                prefer_english_titles: body.prefer_english_titles,
                default_episode_ordering: body.default_episode_ordering,
                anime_mapping_sync_enabled: body.anime_mapping_sync_enabled,
            },
            tmdb_api_key: body.tmdb_api_key,
            tvdb_api_key: body.tvdb_api_key,
            tvdb_pin: body.tvdb_pin,
        })
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    post,
    path = "/settings/metadata/tmdb/test",
    tag = "Settings",
    request_body = Option<TestTmdbBody>,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses(
        (status = 200, description = "TMDB connection test succeeded", body = TmdbTestOutcome),
        (status = 503, description = "TMDB unreachable or invalid key", body = ErrorEnvelope)
    )
)]
async fn test_tmdb(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    body: Option<Json<TestTmdbBody>>,
) -> Result<Json<TmdbTestOutcome>, ApiError> {
    principal.require_permission("system.settings")?;
    let override_key = body.and_then(|Json(b)| b.api_key);
    let res = state
        .runtime
        .settings
        .test_tmdb(override_key.as_deref())
        .await?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/settings/metadata/tvdb/test",
    tag = "Settings",
    request_body = Option<TestTvdbBody>,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses(
        (status = 200, description = "TVDB connection test succeeded", body = TvdbTestOutcome),
        (status = 503, description = "TVDB unreachable or invalid key", body = ErrorEnvelope)
    )
)]
async fn test_tvdb(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    body: Option<Json<TestTvdbBody>>,
) -> Result<Json<TvdbTestOutcome>, ApiError> {
    principal.require_permission("system.settings")?;
    let (key, pin) = match body {
        Some(Json(b)) => (b.api_key, b.pin),
        None => (None, None),
    };
    let res = state
        .runtime
        .settings
        .test_tvdb(key.as_deref(), pin.as_deref())
        .await?;
    Ok(Json(res))
}

#[utoipa::path(
    post,
    path = "/settings/metadata/tvmaze/test",
    tag = "Settings",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "TVMaze connection test succeeded", body = TvMazeTestResponse))
)]
async fn test_tvmaze(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<TvMazeTestResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let res = state.runtime.settings.test_tvmaze().await?;
    Ok(Json(res.into()))
}

#[utoipa::path(
    post,
    path = "/settings/metadata/anime/sync-mappings",
    tag = "Settings",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 202, description = "Anime Fribb mapping sync job queued", body = AsyncJobAcceptedResponse))
)]
async fn trigger_anime_mapping_sync(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<(StatusCode, Json<AsyncJobAcceptedResponse>), ApiError> {
    principal.require_permission("system.settings")?;
    let enqueued = state
        .runtime
        .jobs
        .enqueue(EnqueueJobRequest {
            kind: JOB_ANIME_MAPPING_SYNC.to_string(),
            queue_class: QueueClass::ExternalApi,
            dedup_key: Some("anime_mapping_sync".to_string()),
            priority: 5,
            payload: json!({}),
            max_attempts: 2,
            created_by_user_id: Some(principal.user_id),
        })
        .await?;
    Ok((StatusCode::ACCEPTED, Json(enqueued.into())))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct PlexAuthUsersQuery {
    pub discovery_token: Option<String>,
    pub machine_id: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct JellyfinAuthUsersQuery {
    pub media_server_id: Option<MediaServerId>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ExternalServerUserResponse {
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

impl From<ExternalServerUserView> for ExternalServerUserResponse {
    fn from(v: ExternalServerUserView) -> Self {
        Self {
            external_id: v.external_id,
            username: v.username,
            email: v.email,
            thumb: v.thumb,
            is_owner: v.is_owner,
            is_admin: v.is_admin,
            disabled: v.disabled,
            linked_user_id: v.linked_user_id,
            linked_username: v.linked_username,
            linked_roles: v.linked_roles,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ExternalLinkedUserResponse {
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

impl From<ExternalLinkedUserView> for ExternalLinkedUserResponse {
    fn from(v: ExternalLinkedUserView) -> Self {
        Self {
            provider: v.provider,
            external_id: v.external_id,
            external_username: v.external_username,
            external_email: v.external_email,
            user_id: v.user_id,
            username: v.username,
            email: v.email,
            roles: v.roles,
            created_at: v.created_at,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MarqueeUserOptionResponse {
    pub id: String,
    pub username: String,
    pub email: Option<String>,
    pub roles: Vec<String>,
}

impl From<MarqueeUserOptionView> for MarqueeUserOptionResponse {
    fn from(v: MarqueeUserOptionView) -> Self {
        Self {
            id: v.id,
            username: v.username,
            email: v.email,
            roles: v.roles,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ExternalAuthUsersResponse {
    pub server_users: Vec<ExternalServerUserResponse>,
    pub linked_users: Vec<ExternalLinkedUserResponse>,
    pub marquee_users: Vec<MarqueeUserOptionResponse>,
}

impl From<ExternalAuthUsersView> for ExternalAuthUsersResponse {
    fn from(v: ExternalAuthUsersView) -> Self {
        Self {
            server_users: v.server_users.into_iter().map(Into::into).collect(),
            linked_users: v.linked_users.into_iter().map(Into::into).collect(),
            marquee_users: v.marquee_users.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GrantExternalUserBody {
    pub external_id: String,
    pub external_username: String,
    pub external_email: Option<String>,
    /// `"link"` or `"create"`
    pub mode: String,
    pub marquee_user_id: Option<String>,
    pub role: Option<String>,
}

#[utoipa::path(
    get,
    path = "/settings/auth/plex/users",
    tag = "Settings",
    params(PlexAuthUsersQuery),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Discovered Plex server users and granted Marquee accounts", body = ExternalAuthUsersResponse))
)]
async fn list_plex_auth_users(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Query(q): Query<PlexAuthUsersQuery>,
) -> Result<Json<ExternalAuthUsersResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    principal.require_permission("system.users")?;
    let res = state
        .runtime
        .external_auth
        .list_plex_auth_users(
            state.runtime.media_servers.plex_discovery(),
            &principal.user_id.to_string(),
            q.discovery_token.as_deref(),
            q.machine_id.as_deref(),
        )
        .await?;
    Ok(Json(res.into()))
}

#[utoipa::path(
    get,
    path = "/settings/auth/jellyfin/users",
    tag = "Settings",
    params(JellyfinAuthUsersQuery),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Discovered Jellyfin/Emby server users and granted Marquee accounts", body = ExternalAuthUsersResponse))
)]
async fn list_jellyfin_auth_users(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Query(q): Query<JellyfinAuthUsersQuery>,
) -> Result<Json<ExternalAuthUsersResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    principal.require_permission("system.users")?;
    let res = state
        .runtime
        .external_auth
        .list_jellyfin_auth_users(q.media_server_id, &state.runtime.secret_key)
        .await?;
    Ok(Json(res.into()))
}

#[utoipa::path(
    post,
    path = "/settings/auth/providers/{provider}/users/grant",
    tag = "Settings",
    params(("provider" = String, Path, description = "External provider ('plex', 'jellyfin', or 'emby')")),
    request_body = GrantExternalUserBody,
    security(("CookieAuth" = []), ("BearerAuth" = [])),
    responses((status = 200, description = "Granted external user identity link", body = ExternalLinkedUserResponse))
)]
async fn grant_external_auth_user(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(provider): Path<String>,
    Json(body): Json<GrantExternalUserBody>,
) -> Result<Json<ExternalLinkedUserResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    principal.require_permission("system.users")?;
    if matches!(principal.auth_method, AuthMethod::ApiKey { .. }) {
        return Err(ApiError::from(marquee_core::CoreError::Forbidden(
            "API keys cannot grant external user access".to_string(),
        )));
    }
    let linked = state
        .runtime
        .external_auth
        .grant_external_user_access(
            &provider,
            GrantExternalUserInput {
                external_id: body.external_id,
                external_username: body.external_username,
                external_email: body.external_email,
                mode: body.mode,
                marquee_user_id: body.marquee_user_id,
                role: body.role,
            },
        )
        .await?;
    Ok(Json(linked.into()))
}

#[utoipa::path(
    delete,
    path = "/settings/auth/providers/{provider}/users/{external_id}",
    tag = "Settings",
    params(
        ("provider" = String, Path, description = "External provider ('plex', 'jellyfin', or 'emby')"),
        ("external_id" = String, Path, description = "External user ID / subject")
    ),
    security(("CookieAuth" = []), ("BearerAuth" = [])),
    responses((status = 204, description = "External user access revoked"))
)]
async fn revoke_external_auth_user(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path((provider, external_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require_permission("system.settings")?;
    principal.require_permission("system.users")?;
    if matches!(principal.auth_method, AuthMethod::ApiKey { .. }) {
        return Err(ApiError::from(marquee_core::CoreError::Forbidden(
            "API keys cannot revoke external user access".to_string(),
        )));
    }
    state
        .runtime
        .external_auth
        .revoke_external_user_access(&provider, &external_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<Arc<ServerState>> {
    OpenApiRouter::new()
        .routes(routes!(get_general, update_general))
        .routes(routes!(get_auth, update_auth))
        .routes(routes!(list_plex_auth_users))
        .routes(routes!(list_jellyfin_auth_users))
        .routes(routes!(grant_external_auth_user))
        .routes(routes!(revoke_external_auth_user))
        .routes(routes!(get_automation, update_automation))
        .routes(routes!(get_metadata, update_metadata))
        .routes(routes!(test_tmdb))
        .routes(routes!(test_tvdb))
        .routes(routes!(test_tvmaze))
        .routes(routes!(trigger_anime_mapping_sync))
}
