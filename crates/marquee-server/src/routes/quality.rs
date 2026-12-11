use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use marquee_core::{
    CustomFormatView, DelayProfileView, EnqueueJobRequest, PreferredProtocol,
    ProfileSyncSourceView, QualityDefinitionView, QualityProfileView, ReleaseProfileView,
    SaveCustomFormatInput, SaveDelayProfileInput, SaveProfileSyncSourceInput,
    SaveQualityProfileInput, SaveReleaseProfileInput, UpdateQualityDefinitionInput,
};
use marquee_domain::quality::{
    AnimeSimplePreset, BadGroupsFeed, CANONICAL_QUALITIES, FormatCondition, ProfileOutcomeSummary,
    QualityProfile, QualityTierConfig, ReleaseEvaluation, ScoreContext, SimpleProfileConfig,
    SimulatedReleaseVerdict, anime_simple_presets, compiled::CompileWarning,
};
use marquee_domain::{
    CustomFormatId, DelayProfileId, IndexerId, ProfileMode, ProfileSyncSourceId,
    QualityDefinitionId, QualityProfileId, QueueClass, ReleaseProfileId, TagId, VirtualMediaType,
};
use marquee_integrations::quality_sync::{
    BadGroupsFeedOverrides, QualitySyncClient, fetch_bad_groups_feed_with_resilience,
};

use crate::error::{ApiError, ErrorEnvelope};
use crate::middleware::{AuthUser, ServerState};
use crate::routes::jobs::AsyncJobAcceptedResponse;

fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize, ToSchema)]
pub struct QualityDefinitionResponse {
    pub id: QualityDefinitionId,
    pub quality_name: String,
    pub title: String,
    pub min_mb_per_min: f64,
    pub max_mb_per_min: Option<f64>,
    pub preferred_mb_per_min: Option<f64>,
}

impl From<QualityDefinitionView> for QualityDefinitionResponse {
    fn from(v: QualityDefinitionView) -> Self {
        Self {
            id: v.id,
            quality_name: v.quality_name,
            title: v.title,
            min_mb_per_min: v.min_mb_per_min,
            max_mb_per_min: v.max_mb_per_min,
            preferred_mb_per_min: v.preferred_mb_per_min,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateQualityDefinitionBody {
    pub title: Option<String>,
    pub min_mb_per_min: f64,
    pub max_mb_per_min: Option<f64>,
    pub preferred_mb_per_min: Option<f64>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ApplySizePresetBody {
    /// Preset name: `trash`, `compact`, `balanced`, `remux`, or `unlimited`.
    pub preset: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct QualityProfileResponse {
    pub id: QualityProfileId,
    pub name: String,
    pub media_type: VirtualMediaType,
    pub mode: ProfileMode,
    pub upgrade_allowed: bool,
    pub cutoff_quality: String,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_increment: i32,
    pub qualities: Vec<QualityTierConfig>,
    pub format_scores: BTreeMap<String, i32>,
    pub simple_config: Option<SimpleProfileConfig>,
    pub source: String,
    pub external_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<QualityProfileView> for QualityProfileResponse {
    fn from(v: QualityProfileView) -> Self {
        Self {
            id: v.id,
            name: v.name,
            media_type: v.media_type,
            mode: v.mode,
            upgrade_allowed: v.upgrade_allowed,
            cutoff_quality: v.cutoff_quality,
            min_format_score: v.min_format_score,
            cutoff_format_score: v.cutoff_format_score,
            min_upgrade_increment: v.min_upgrade_increment,
            qualities: v.qualities,
            format_scores: v
                .format_scores
                .into_iter()
                .map(|(k, val)| (k.to_string(), val))
                .collect(),
            simple_config: v.simple_config,
            source: v.source,
            external_id: v.external_id,
            created_at: v.created_at,
            updated_at: v.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveQualityProfileBody {
    pub name: String,
    #[serde(default = "default_vmt")]
    pub media_type: VirtualMediaType,
    #[serde(default = "default_profile_mode")]
    pub mode: ProfileMode,
    #[serde(default = "default_true")]
    pub upgrade_allowed: bool,
    pub cutoff_quality: String,
    #[serde(default)]
    pub min_format_score: i32,
    #[serde(default)]
    pub cutoff_format_score: i32,
    #[serde(default = "default_one")]
    pub min_upgrade_increment: i32,
    #[serde(default)]
    pub qualities: Vec<QualityTierConfig>,
    #[serde(default)]
    pub format_scores: BTreeMap<String, i32>,
    pub simple_config: Option<SimpleProfileConfig>,
}

fn default_vmt() -> VirtualMediaType {
    VirtualMediaType::Any
}
fn default_profile_mode() -> ProfileMode {
    ProfileMode::Advanced
}
fn default_one() -> i32 {
    1
}

fn parse_format_scores(
    raw: BTreeMap<String, i32>,
) -> Result<BTreeMap<CustomFormatId, i32>, ApiError> {
    let mut out = BTreeMap::new();
    for (k, v) in raw {
        let id = k
            .parse::<CustomFormatId>()
            .map_err(|_| ApiError::BadRequest(format!("Invalid custom format ID '{k}'")))?;
        out.insert(id, v);
    }
    Ok(out)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CustomFormatResponse {
    pub id: CustomFormatId,
    pub name: String,
    pub description: Option<String>,
    pub category: String,
    pub include_when_renaming: bool,
    pub conditions: Vec<FormatCondition>,
    pub source: String,
    pub external_id: Option<String>,
    pub compile_warnings: Vec<CompileWarning>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<CustomFormatView> for CustomFormatResponse {
    fn from(v: CustomFormatView) -> Self {
        Self {
            id: v.id,
            name: v.name,
            description: v.description,
            category: v.category,
            include_when_renaming: v.include_when_renaming,
            conditions: v.conditions,
            source: v.source,
            external_id: v.external_id,
            compile_warnings: v.compile_warnings,
            created_at: v.created_at,
            updated_at: v.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveCustomFormatBody {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub include_when_renaming: bool,
    #[serde(default)]
    pub conditions: Vec<FormatCondition>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ReleaseProfileResponse {
    pub id: ReleaseProfileId,
    pub name: String,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub indexer_id: Option<IndexerId>,
    pub tag_ids: Vec<TagId>,
    pub compile_warnings: Vec<CompileWarning>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<ReleaseProfileView> for ReleaseProfileResponse {
    fn from(v: ReleaseProfileView) -> Self {
        Self {
            id: v.id,
            name: v.name,
            enabled: v.enabled,
            required: v.required,
            ignored: v.ignored,
            indexer_id: v.indexer_id,
            tag_ids: v.tag_ids,
            compile_warnings: v.compile_warnings,
            created_at: v.created_at,
            updated_at: v.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveReleaseProfileBody {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub required: Vec<String>,
    #[serde(default)]
    pub ignored: Vec<String>,
    pub indexer_id: Option<IndexerId>,
    #[serde(default)]
    pub tag_ids: Vec<TagId>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PreferredProtocolDto {
    Usenet,
    Torrent,
    None,
}

impl From<PreferredProtocol> for PreferredProtocolDto {
    fn from(p: PreferredProtocol) -> Self {
        match p {
            PreferredProtocol::Usenet => Self::Usenet,
            PreferredProtocol::Torrent => Self::Torrent,
            PreferredProtocol::None => Self::None,
        }
    }
}

impl From<PreferredProtocolDto> for PreferredProtocol {
    fn from(p: PreferredProtocolDto) -> Self {
        match p {
            PreferredProtocolDto::Usenet => Self::Usenet,
            PreferredProtocolDto::Torrent => Self::Torrent,
            PreferredProtocolDto::None => Self::None,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DelayProfileResponse {
    pub id: DelayProfileId,
    pub name: String,
    pub priority: i32,
    pub enabled: bool,
    pub is_default: bool,
    pub preferred_protocol: PreferredProtocolDto,
    pub usenet_delay_mins: i32,
    pub torrent_delay_mins: i32,
    pub fallback_protocol_delay_mins: i32,
    pub min_usenet_age_mins: i32,
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_cf_score: Option<i32>,
    pub tag_ids: Vec<TagId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<DelayProfileView> for DelayProfileResponse {
    fn from(v: DelayProfileView) -> Self {
        Self {
            id: v.id,
            name: v.name,
            priority: v.priority,
            enabled: v.enabled,
            is_default: v.is_default,
            preferred_protocol: v.preferred_protocol.into(),
            usenet_delay_mins: v.usenet_delay_mins,
            torrent_delay_mins: v.torrent_delay_mins,
            fallback_protocol_delay_mins: v.fallback_protocol_delay_mins,
            min_usenet_age_mins: v.min_usenet_age_mins,
            bypass_if_highest_quality: v.bypass_if_highest_quality,
            bypass_if_above_cf_score: v.bypass_if_above_cf_score,
            tag_ids: v.tag_ids,
            created_at: v.created_at,
            updated_at: v.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveDelayProfileBody {
    pub name: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default = "default_pref_proto")]
    pub preferred_protocol: PreferredProtocolDto,
    #[serde(default)]
    pub usenet_delay_mins: i32,
    #[serde(default)]
    pub torrent_delay_mins: i32,
    #[serde(default)]
    pub fallback_protocol_delay_mins: i32,
    #[serde(default)]
    pub min_usenet_age_mins: i32,
    #[serde(default = "default_true")]
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_cf_score: Option<i32>,
    #[serde(default)]
    pub tag_ids: Vec<TagId>,
}

fn default_pref_proto() -> PreferredProtocolDto {
    PreferredProtocolDto::Usenet
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProfileSyncSourceResponse {
    pub id: ProfileSyncSourceId,
    pub name: String,
    pub kind: String,
    pub repo_url: String,
    pub branch: String,
    pub media_type: String,
    pub enabled: bool,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<ProfileSyncSourceView> for ProfileSyncSourceResponse {
    fn from(v: ProfileSyncSourceView) -> Self {
        Self {
            id: v.id,
            name: v.name,
            kind: v.kind,
            repo_url: v.repo_url,
            branch: v.branch,
            media_type: v.media_type,
            enabled: v.enabled,
            last_synced_at: v.last_synced_at,
            last_status: v.last_status,
            last_error: v.last_error,
            created_at: v.created_at,
            updated_at: v.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveProfileSyncSourceBody {
    pub name: String,
    pub kind: String,
    pub repo_url: String,
    #[serde(default = "default_branch")]
    pub branch: String,
    #[serde(default = "default_any_mt")]
    pub media_type: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_branch() -> String {
    "master".to_string()
}
fn default_any_mt() -> String {
    "any".to_string()
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct EvaluateReleaseBody {
    pub quality_profile_id: QualityProfileId,
    pub release_title: String,
    pub size_bytes: Option<u64>,
    pub runtime_mins: Option<i32>,
    pub indexer_flags: Option<Vec<String>>,
}

#[utoipa::path(
    get,
    path = "/quality/definitions",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "List quality size definitions", body = [QualityDefinitionResponse]))
)]
async fn list_definitions(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<QualityDefinitionResponse>>, ApiError> {
    principal.require_permission("library.view")?;
    let defs = state.runtime.quality.list_quality_definitions().await?;
    Ok(Json(defs.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    patch,
    path = "/quality/definitions/{id}",
    tag = "Quality",
    params(("id" = QualityDefinitionId, Path, description = "Quality definition ID")),
    request_body = UpdateQualityDefinitionBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Quality definition updated", body = QualityDefinitionResponse))
)]
async fn update_definition(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<UpdateQualityDefinitionBody>,
) -> Result<Json<QualityDefinitionResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state
        .runtime
        .quality
        .update_quality_definition(
            QualityDefinitionId::new(id),
            UpdateQualityDefinitionInput {
                title: body.title,
                min_mb_per_min: body.min_mb_per_min,
                max_mb_per_min: body.max_mb_per_min,
                preferred_mb_per_min: body.preferred_mb_per_min,
            },
        )
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    post,
    path = "/quality/definitions/preset",
    tag = "Quality",
    request_body = ApplySizePresetBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Size preset applied", body = [QualityDefinitionResponse]))
)]
async fn apply_definition_preset(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<ApplySizePresetBody>,
) -> Result<Json<Vec<QualityDefinitionResponse>>, ApiError> {
    principal.require_permission("system.settings")?;
    let defs = state
        .runtime
        .quality
        .apply_size_limit_preset(&body.preset)
        .await?;
    Ok(Json(defs.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    get,
    path = "/quality/profiles",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "List quality profiles", body = [QualityProfileResponse]))
)]
async fn list_profiles(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<QualityProfileResponse>>, ApiError> {
    principal.require_permission("library.view")?;
    let rows = state.runtime.quality.list_profiles().await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    post,
    path = "/quality/profiles",
    tag = "Quality",
    request_body = SaveQualityProfileBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 201, description = "Quality profile created", body = QualityProfileResponse))
)]
async fn create_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<SaveQualityProfileBody>,
) -> Result<(StatusCode, Json<QualityProfileResponse>), ApiError> {
    principal.require_permission("system.settings")?;
    let format_scores = parse_format_scores(body.format_scores)?;
    let saved = state
        .runtime
        .quality
        .create_profile(SaveQualityProfileInput {
            name: body.name,
            media_type: body.media_type,
            mode: body.mode,
            upgrade_allowed: body.upgrade_allowed,
            cutoff_quality: body.cutoff_quality,
            min_format_score: body.min_format_score,
            cutoff_format_score: body.cutoff_format_score,
            min_upgrade_increment: body.min_upgrade_increment,
            qualities: body.qualities,
            format_scores,
            simple_config: body.simple_config,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(saved.into())))
}

#[utoipa::path(
    get,
    path = "/quality/profiles/{id}",
    tag = "Quality",
    params(("id" = QualityProfileId, Path, description = "Quality profile ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses(
        (status = 200, description = "Quality profile detail", body = QualityProfileResponse),
        (status = 404, description = "Not found", body = ErrorEnvelope)
    )
)]
async fn get_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<QualityProfileResponse>, ApiError> {
    principal.require_permission("library.view")?;
    let p = state
        .runtime
        .quality
        .get_profile(QualityProfileId::new(id))
        .await?;
    Ok(Json(p.into()))
}

#[utoipa::path(
    patch,
    path = "/quality/profiles/{id}",
    tag = "Quality",
    params(("id" = QualityProfileId, Path, description = "Quality profile ID")),
    request_body = SaveQualityProfileBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Quality profile updated", body = QualityProfileResponse))
)]
async fn update_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<SaveQualityProfileBody>,
) -> Result<Json<QualityProfileResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let format_scores = parse_format_scores(body.format_scores)?;
    let updated = state
        .runtime
        .quality
        .update_profile(
            QualityProfileId::new(id),
            SaveQualityProfileInput {
                name: body.name,
                media_type: body.media_type,
                mode: body.mode,
                upgrade_allowed: body.upgrade_allowed,
                cutoff_quality: body.cutoff_quality,
                min_format_score: body.min_format_score,
                cutoff_format_score: body.cutoff_format_score,
                min_upgrade_increment: body.min_upgrade_increment,
                qualities: body.qualities,
                format_scores,
                simple_config: body.simple_config,
            },
        )
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    delete,
    path = "/quality/profiles/{id}",
    tag = "Quality",
    params(("id" = QualityProfileId, Path, description = "Quality profile ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 204, description = "Quality profile deleted"))
)]
async fn delete_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    principal.require_permission("system.settings")?;
    state
        .runtime
        .quality
        .delete_profile(QualityProfileId::new(id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/quality/formats",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "List custom formats", body = [CustomFormatResponse]))
)]
async fn list_custom_formats(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<CustomFormatResponse>>, ApiError> {
    principal.require_permission("library.view")?;
    let rows = state.runtime.quality.list_custom_formats().await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    post,
    path = "/quality/formats",
    tag = "Quality",
    request_body = SaveCustomFormatBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 201, description = "Custom format created", body = CustomFormatResponse))
)]
async fn create_custom_format(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<SaveCustomFormatBody>,
) -> Result<(StatusCode, Json<CustomFormatResponse>), ApiError> {
    principal.require_permission("system.settings")?;
    let saved = state
        .runtime
        .quality
        .create_custom_format(SaveCustomFormatInput {
            name: body.name,
            description: body.description,
            include_when_renaming: body.include_when_renaming,
            conditions: body.conditions,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(saved.into())))
}

#[utoipa::path(
    get,
    path = "/quality/formats/{id}",
    tag = "Quality",
    params(("id" = CustomFormatId, Path, description = "Custom format ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Custom format detail", body = CustomFormatResponse))
)]
async fn get_custom_format(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<CustomFormatResponse>, ApiError> {
    principal.require_permission("library.view")?;
    let cf = state
        .runtime
        .quality
        .get_custom_format(CustomFormatId::new(id))
        .await?;
    Ok(Json(cf.into()))
}

#[utoipa::path(
    patch,
    path = "/quality/formats/{id}",
    tag = "Quality",
    params(("id" = CustomFormatId, Path, description = "Custom format ID")),
    request_body = SaveCustomFormatBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Custom format updated", body = CustomFormatResponse))
)]
async fn update_custom_format(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<SaveCustomFormatBody>,
) -> Result<Json<CustomFormatResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state
        .runtime
        .quality
        .update_custom_format(
            CustomFormatId::new(id),
            SaveCustomFormatInput {
                name: body.name,
                description: body.description,
                include_when_renaming: body.include_when_renaming,
                conditions: body.conditions,
            },
        )
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    delete,
    path = "/quality/formats/{id}",
    tag = "Quality",
    params(("id" = CustomFormatId, Path, description = "Custom format ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 204, description = "Custom format deleted"))
)]
async fn delete_custom_format(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    principal.require_permission("system.settings")?;
    state
        .runtime
        .quality
        .delete_custom_format(CustomFormatId::new(id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/quality/release-profiles",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "List release profiles", body = [ReleaseProfileResponse]))
)]
async fn list_release_profiles(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<ReleaseProfileResponse>>, ApiError> {
    principal.require_permission("library.view")?;
    let rows = state.runtime.quality.list_release_profiles().await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    post,
    path = "/quality/release-profiles",
    tag = "Quality",
    request_body = SaveReleaseProfileBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 201, description = "Release profile created", body = ReleaseProfileResponse))
)]
async fn create_release_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<SaveReleaseProfileBody>,
) -> Result<(StatusCode, Json<ReleaseProfileResponse>), ApiError> {
    principal.require_permission("system.settings")?;
    let saved = state
        .runtime
        .quality
        .create_release_profile(SaveReleaseProfileInput {
            name: body.name,
            enabled: body.enabled,
            required: body.required,
            ignored: body.ignored,
            indexer_id: body.indexer_id,
            tag_ids: body.tag_ids,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(saved.into())))
}

#[utoipa::path(
    get,
    path = "/quality/release-profiles/{id}",
    tag = "Quality",
    params(("id" = ReleaseProfileId, Path, description = "Release profile ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Release profile detail", body = ReleaseProfileResponse))
)]
async fn get_release_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<ReleaseProfileResponse>, ApiError> {
    principal.require_permission("library.view")?;
    let rp = state
        .runtime
        .quality
        .get_release_profile(ReleaseProfileId::new(id))
        .await?;
    Ok(Json(rp.into()))
}

#[utoipa::path(
    patch,
    path = "/quality/release-profiles/{id}",
    tag = "Quality",
    params(("id" = ReleaseProfileId, Path, description = "Release profile ID")),
    request_body = SaveReleaseProfileBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Release profile updated", body = ReleaseProfileResponse))
)]
async fn update_release_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<SaveReleaseProfileBody>,
) -> Result<Json<ReleaseProfileResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state
        .runtime
        .quality
        .update_release_profile(
            ReleaseProfileId::new(id),
            SaveReleaseProfileInput {
                name: body.name,
                enabled: body.enabled,
                required: body.required,
                ignored: body.ignored,
                indexer_id: body.indexer_id,
                tag_ids: body.tag_ids,
            },
        )
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    delete,
    path = "/quality/release-profiles/{id}",
    tag = "Quality",
    params(("id" = ReleaseProfileId, Path, description = "Release profile ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 204, description = "Release profile deleted"))
)]
async fn delete_release_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    principal.require_permission("system.settings")?;
    state
        .runtime
        .quality
        .delete_release_profile(ReleaseProfileId::new(id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/quality/delay-profiles",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "List delay profiles", body = [DelayProfileResponse]))
)]
async fn list_delay_profiles(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<DelayProfileResponse>>, ApiError> {
    principal.require_permission("library.view")?;
    let rows = state.runtime.quality.list_delay_profiles().await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    post,
    path = "/quality/delay-profiles",
    tag = "Quality",
    request_body = SaveDelayProfileBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 201, description = "Delay profile created", body = DelayProfileResponse))
)]
async fn create_delay_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<SaveDelayProfileBody>,
) -> Result<(StatusCode, Json<DelayProfileResponse>), ApiError> {
    principal.require_permission("system.settings")?;
    let saved = state
        .runtime
        .quality
        .create_delay_profile(SaveDelayProfileInput {
            name: body.name,
            priority: body.priority,
            enabled: body.enabled,
            is_default: body.is_default,
            preferred_protocol: body.preferred_protocol.into(),
            usenet_delay_mins: body.usenet_delay_mins,
            torrent_delay_mins: body.torrent_delay_mins,
            fallback_protocol_delay_mins: body.fallback_protocol_delay_mins,
            min_usenet_age_mins: body.min_usenet_age_mins,
            bypass_if_highest_quality: body.bypass_if_highest_quality,
            bypass_if_above_cf_score: body.bypass_if_above_cf_score,
            tag_ids: body.tag_ids,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(saved.into())))
}

#[utoipa::path(
    get,
    path = "/quality/delay-profiles/{id}",
    tag = "Quality",
    params(("id" = DelayProfileId, Path, description = "Delay profile ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Delay profile detail", body = DelayProfileResponse))
)]
async fn get_delay_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<Json<DelayProfileResponse>, ApiError> {
    principal.require_permission("library.view")?;
    let dp = state
        .runtime
        .quality
        .get_delay_profile(DelayProfileId::new(id))
        .await?;
    Ok(Json(dp.into()))
}

#[utoipa::path(
    patch,
    path = "/quality/delay-profiles/{id}",
    tag = "Quality",
    params(("id" = DelayProfileId, Path, description = "Delay profile ID")),
    request_body = SaveDelayProfileBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Delay profile updated", body = DelayProfileResponse))
)]
async fn update_delay_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<SaveDelayProfileBody>,
) -> Result<Json<DelayProfileResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state
        .runtime
        .quality
        .update_delay_profile(
            DelayProfileId::new(id),
            SaveDelayProfileInput {
                name: body.name,
                priority: body.priority,
                enabled: body.enabled,
                is_default: body.is_default,
                preferred_protocol: body.preferred_protocol.into(),
                usenet_delay_mins: body.usenet_delay_mins,
                torrent_delay_mins: body.torrent_delay_mins,
                fallback_protocol_delay_mins: body.fallback_protocol_delay_mins,
                min_usenet_age_mins: body.min_usenet_age_mins,
                bypass_if_highest_quality: body.bypass_if_highest_quality,
                bypass_if_above_cf_score: body.bypass_if_above_cf_score,
                tag_ids: body.tag_ids,
            },
        )
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    delete,
    path = "/quality/delay-profiles/{id}",
    tag = "Quality",
    params(("id" = DelayProfileId, Path, description = "Delay profile ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 204, description = "Delay profile deleted"))
)]
async fn delete_delay_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    principal.require_permission("system.settings")?;
    state
        .runtime
        .quality
        .delete_delay_profile(DelayProfileId::new(id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/quality/sync-sources",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "List profile sync sources", body = [ProfileSyncSourceResponse]))
)]
async fn list_sync_sources(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<ProfileSyncSourceResponse>>, ApiError> {
    principal.require_permission("library.view")?;
    let rows = state.runtime.quality.list_sync_sources().await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    post,
    path = "/quality/sync-sources",
    tag = "Quality",
    request_body = SaveProfileSyncSourceBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 201, description = "Sync source created", body = ProfileSyncSourceResponse))
)]
async fn create_sync_source(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<SaveProfileSyncSourceBody>,
) -> Result<(StatusCode, Json<ProfileSyncSourceResponse>), ApiError> {
    principal.require_permission("system.settings")?;
    let saved = state
        .runtime
        .quality
        .create_sync_source(SaveProfileSyncSourceInput {
            name: body.name,
            kind: body.kind,
            repo_url: body.repo_url,
            branch: body.branch,
            media_type: body.media_type,
            enabled: body.enabled,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(saved.into())))
}

#[utoipa::path(
    patch,
    path = "/quality/sync-sources/{id}",
    tag = "Quality",
    params(("id" = ProfileSyncSourceId, Path, description = "Profile sync source ID")),
    request_body = SaveProfileSyncSourceBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Sync source updated", body = ProfileSyncSourceResponse))
)]
async fn update_sync_source(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<SaveProfileSyncSourceBody>,
) -> Result<Json<ProfileSyncSourceResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let updated = state
        .runtime
        .quality
        .update_sync_source(
            ProfileSyncSourceId::new(id),
            SaveProfileSyncSourceInput {
                name: body.name,
                kind: body.kind,
                repo_url: body.repo_url,
                branch: body.branch,
                media_type: body.media_type,
                enabled: body.enabled,
            },
        )
        .await?;
    Ok(Json(updated.into()))
}

#[utoipa::path(
    delete,
    path = "/quality/sync-sources/{id}",
    tag = "Quality",
    params(("id" = ProfileSyncSourceId, Path, description = "Profile sync source ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 204, description = "Sync source deleted"))
)]
async fn delete_sync_source(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    principal.require_permission("system.settings")?;
    state
        .runtime
        .quality
        .delete_sync_source(ProfileSyncSourceId::new(id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/quality/sync-sources/{id}/run",
    tag = "Quality",
    params(("id" = ProfileSyncSourceId, Path, description = "Profile sync source ID")),
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 202, description = "Profile sync job queued", body = AsyncJobAcceptedResponse))
)]
async fn run_sync_source(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Path(id): Path<i64>,
) -> Result<(StatusCode, Json<AsyncJobAcceptedResponse>), ApiError> {
    principal.require_permission("system.settings")?;
    let enqueued = state
        .runtime
        .jobs
        .enqueue(EnqueueJobRequest {
            kind: "profile_sync".to_string(),
            queue_class: QueueClass::ExternalApi,
            dedup_key: Some(format!("profile_sync:{id}")),
            priority: 5,
            payload: json!({ "sync_source_id": ProfileSyncSourceId::new(id) }),
            max_attempts: 2,
            created_by_user_id: Some(principal.user_id),
        })
        .await?;
    Ok((StatusCode::ACCEPTED, Json(enqueued.into())))
}

#[utoipa::path(
    post,
    path = "/quality/evaluate",
    tag = "Quality",
    request_body = EvaluateReleaseBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Release evaluation score and matched formats", body = ReleaseEvaluation))
)]
async fn evaluate_release(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<EvaluateReleaseBody>,
) -> Result<Json<ReleaseEvaluation>, ApiError> {
    principal.require_permission("library.view")?;
    let flags = body.indexer_flags.unwrap_or_default();
    let ctx = ScoreContext {
        size_bytes: body.size_bytes,
        runtime_mins: body.runtime_mins,
        indexer_flags: &flags,
        ..Default::default()
    };
    let eval = state
        .runtime
        .quality
        .score_release_for_profile(body.quality_profile_id, &body.release_title, &ctx)
        .await?;
    Ok(Json(eval))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct DraftProfileBody {
    pub name: String,
    pub media_type: VirtualMediaType,
    #[serde(default)]
    pub mode: Option<ProfileMode>,
    #[serde(default = "default_true")]
    pub upgrade_allowed: bool,
    pub cutoff_quality: String,
    #[serde(default)]
    pub min_format_score: i32,
    #[serde(default)]
    pub cutoff_format_score: i32,
    #[serde(default)]
    pub min_upgrade_increment: i32,
    #[serde(default)]
    pub qualities: Vec<QualityTierConfig>,
    #[serde(default)]
    pub format_scores: BTreeMap<CustomFormatId, i32>,
    #[serde(default)]
    pub simple_config: Option<SimpleProfileConfig>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SimulateProfileBody {
    pub draft_profile: DraftProfileBody,
    pub custom_release_title: Option<String>,
    pub custom_size_gb: Option<f64>,
    pub runtime_mins: Option<i32>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SimulationResponse {
    pub summary: ProfileOutcomeSummary,
    pub best_pick: Option<SimulatedReleaseVerdict>,
    pub releases: Vec<SimulatedReleaseVerdict>,
    pub effective_cutoff_format_score: i32,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateBadGroupsFeedBody {
    /// `"trash"` | `"dictionarry"` | `"both"` | `"custom"`
    pub source: String,
    pub custom_url: Option<String>,
    #[serde(default = "default_true")]
    pub refresh: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct DirectImportBody {
    /// `"profilarr"` or `"trash"`
    pub kind: String,
    #[serde(default = "default_any_mt")]
    pub media_type: String,
    pub payload: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CatalogQueryBody {
    /// `"profilarr"` or `"trash"`
    pub kind: String,
    pub repo_url: String,
    pub branch: String,
    pub media_type: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CatalogProfileEntryResponse {
    pub name: String,
    pub slug: String,
    pub download_url: String,
    pub kind: String,
    pub media_type: String,
    pub already_imported: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CatalogImportBody {
    /// `"profilarr"` or `"trash"`
    pub kind: String,
    pub repo_url: String,
    pub branch: String,
    pub media_type: String,
    pub selected_urls: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CatalogImportResponse {
    pub kind: String,
    pub formats_synced: usize,
    pub profiles_synced: usize,
    pub warnings: Vec<String>,
}

#[utoipa::path(
    get,
    path = "/quality/tiers",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Canonical quality tiers ordered highest to lowest", body = [String]))
)]
async fn list_canonical_tiers(AuthUser(principal): AuthUser) -> Result<Json<Vec<String>>, ApiError> {
    principal.require_permission("library.view")?;
    Ok(Json(
        CANONICAL_QUALITIES.iter().map(|s| (*s).to_string()).collect(),
    ))
}

#[utoipa::path(
    get,
    path = "/quality/anime-presets",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Curated Anime Simple Lifecycle presets", body = [AnimeSimplePreset]))
)]
async fn list_anime_presets(
    AuthUser(principal): AuthUser,
) -> Result<Json<Vec<AnimeSimplePreset>>, ApiError> {
    principal.require_permission("library.view")?;
    Ok(Json(anime_simple_presets()))
}

#[utoipa::path(
    post,
    path = "/quality/simulate",
    tag = "Quality",
    request_body = SimulateProfileBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Live draft quality profile simulation", body = SimulationResponse))
)]
async fn simulate_profile(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<SimulateProfileBody>,
) -> Result<Json<SimulationResponse>, ApiError> {
    principal.require_permission("library.view")?;
    let dp = body.draft_profile;
    let is_simple = dp.mode == Some(ProfileMode::Simple)
        || dp.simple_config.as_ref().is_some_and(|c| c.enabled);
    let simple_config = if is_simple {
        let mut cfg = dp.simple_config.unwrap_or_default();
        cfg.enabled = true;
        Some(cfg)
    } else {
        dp.simple_config.map(|mut c| {
            c.enabled = false;
            c
        })
    };
    let domain_profile = QualityProfile {
        id: QualityProfileId::new(0),
        name: dp.name,
        media_type: dp.media_type.as_str().to_string(),
        upgrade_allowed: dp.upgrade_allowed,
        cutoff_quality: dp.cutoff_quality,
        min_format_score: dp.min_format_score,
        cutoff_format_score: dp.cutoff_format_score,
        min_upgrade_increment: dp.min_upgrade_increment.max(1),
        qualities: dp.qualities,
        format_scores: dp.format_scores,
        source: if is_simple {
            "simple".to_string()
        } else {
            "custom".to_string()
        },
        external_id: None,
        simple_config,
    };
    let effective_cutoff_format_score = domain_profile.effective_cutoff_format_score();
    let sim = state
        .runtime
        .quality
        .simulate_draft_profile(
            &domain_profile,
            body.custom_release_title.as_deref(),
            body.custom_size_gb,
            body.runtime_mins,
        )
        .await?;
    Ok(Json(SimulationResponse {
        summary: sim.summary,
        best_pick: sim.best_pick,
        releases: sim.releases,
        effective_cutoff_format_score,
    }))
}

#[utoipa::path(
    get,
    path = "/quality/bad-groups",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Community bad release groups feed", body = BadGroupsFeed))
)]
async fn get_bad_groups_feed(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<BadGroupsFeed>, ApiError> {
    principal.require_permission("library.view")?;
    let feed = state.runtime.quality.get_bad_groups_feed().await?;
    Ok(Json(feed))
}

#[utoipa::path(
    put,
    path = "/quality/bad-groups",
    tag = "Quality",
    request_body = UpdateBadGroupsFeedBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Updated community bad release groups feed", body = BadGroupsFeed))
)]
async fn update_bad_groups_feed(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<UpdateBadGroupsFeedBody>,
) -> Result<Json<BadGroupsFeed>, ApiError> {
    principal.require_permission("system.settings")?;
    let source = body.source.trim().to_ascii_lowercase();
    if !matches!(source.as_str(), "trash" | "dictionarry" | "both" | "custom") {
        return Err(ApiError::from(marquee_core::CoreError::validation(
            "source must be 'trash', 'dictionarry', 'both', or 'custom'",
            Some("source"),
        )));
    }
    let mut feed = state.runtime.quality.get_bad_groups_feed().await?;
    feed.source = source.clone();
    feed.custom_url = if source == "custom" {
        body.custom_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
    } else {
        None
    };

    if body.refresh {
        match fetch_bad_groups_feed_with_resilience(
            &state.runtime.http_factory,
            &state.runtime.http_resilience,
            &feed.source,
            feed.custom_url.as_deref(),
            BadGroupsFeedOverrides::default(),
        )
        .await
        {
            Ok(res) => {
                if !res.groups.is_empty() {
                    feed.groups = res.groups;
                }
                feed.last_synced_at = Some(Utc::now().to_rfc3339());
                feed.last_error = if res.warnings.is_empty() {
                    None
                } else {
                    Some(res.warnings.join("; "))
                };
            }
            Err(err) => {
                feed.last_error = Some(err.to_string());
            }
        }
    }
    state.runtime.quality.save_bad_groups_feed(&feed).await?;
    Ok(Json(feed))
}

#[utoipa::path(
    post,
    path = "/quality/bad-groups/refresh",
    tag = "Quality",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Refreshed community bad release groups feed", body = BadGroupsFeed))
)]
async fn refresh_bad_groups_feed(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<Json<BadGroupsFeed>, ApiError> {
    principal.require_permission("system.settings")?;
    let mut feed = state.runtime.quality.get_bad_groups_feed().await?;
    match fetch_bad_groups_feed_with_resilience(
        &state.runtime.http_factory,
        &state.runtime.http_resilience,
        &feed.source,
        feed.custom_url.as_deref(),
        BadGroupsFeedOverrides::default(),
    )
    .await
    {
        Ok(res) => {
            if !res.groups.is_empty() {
                feed.groups = res.groups;
            }
            feed.last_synced_at = Some(Utc::now().to_rfc3339());
            feed.last_error = if res.warnings.is_empty() {
                None
            } else {
                Some(res.warnings.join("; "))
            };
        }
        Err(err) => {
            feed.last_error = Some(err.to_string());
        }
    }
    state.runtime.quality.save_bad_groups_feed(&feed).await?;
    Ok(Json(feed))
}

#[utoipa::path(
    post,
    path = "/quality/import",
    tag = "Quality",
    request_body = DirectImportBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Direct paste import summary", body = CatalogImportResponse))
)]
async fn import_raw_payload(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<DirectImportBody>,
) -> Result<Json<CatalogImportResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    let summary = state
        .runtime
        .quality
        .import_raw_payload(&body.kind, &body.media_type, &body.payload)
        .await?;
    Ok(Json(CatalogImportResponse {
        kind: body.kind.trim().to_ascii_lowercase(),
        formats_synced: summary.custom_formats_upserted,
        profiles_synced: summary.profiles_upserted,
        warnings: Vec::new(),
    }))
}

#[utoipa::path(
    post,
    path = "/quality/catalog",
    tag = "Quality",
    request_body = CatalogQueryBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Available profiles from a TRaSH Guides or Profilarr repository", body = [CatalogProfileEntryResponse]))
)]
async fn list_catalog(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<CatalogQueryBody>,
) -> Result<Json<Vec<CatalogProfileEntryResponse>>, ApiError> {
    principal.require_permission("system.settings")?;
    let client = QualitySyncClient::new(state.runtime.http_factory.clone())
        .with_resilience(state.runtime.http_resilience.clone());
    let entries = client
        .list_catalog_profiles(
            &body.kind,
            body.repo_url.trim(),
            body.branch.trim(),
            body.media_type.trim(),
        )
        .await
        .map_err(|e| ApiError::from(marquee_core::CoreError::BadRequest(e.to_string())))?;

    let existing = state.runtime.quality.list_profiles().await?;
    let existing_ext: std::collections::HashSet<String> = existing
        .iter()
        .filter_map(|p| p.external_id.as_ref().map(|s| s.to_ascii_lowercase()))
        .collect();
    let existing_names: std::collections::HashSet<String> = existing
        .iter()
        .map(|p| p.name.to_ascii_lowercase())
        .collect();

    let out = entries
        .into_iter()
        .map(|e| {
            let ext_key = format!("{}:{}", e.kind, e.slug).to_ascii_lowercase();
            let already_imported = existing_ext.contains(&ext_key)
                || existing_ext.contains(&e.slug.to_ascii_lowercase())
                || existing_names.contains(&e.name.to_ascii_lowercase());
            CatalogProfileEntryResponse {
                name: e.name,
                slug: e.slug,
                download_url: e.download_url,
                kind: e.kind,
                media_type: e.media_type,
                already_imported,
            }
        })
        .collect();
    Ok(Json(out))
}

#[utoipa::path(
    post,
    path = "/quality/catalog/import",
    tag = "Quality",
    request_body = CatalogImportBody,
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses((status = 200, description = "Selective import summary for TRaSH Guides / Profilarr profiles", body = CatalogImportResponse))
)]
async fn import_catalog(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
    Json(body): Json<CatalogImportBody>,
) -> Result<Json<CatalogImportResponse>, ApiError> {
    principal.require_permission("system.settings")?;
    if body.selected_urls.is_empty() {
        return Err(ApiError::from(marquee_core::CoreError::validation(
            "Select at least one profile to import",
            Some("selected_urls"),
        )));
    }
    let client = QualitySyncClient::new(state.runtime.http_factory.clone())
        .with_resilience(state.runtime.http_resilience.clone());
    let bundle = client
        .fetch_sync_bundle(
            &body.kind,
            body.repo_url.trim(),
            body.branch.trim(),
            body.media_type.trim(),
            &body.selected_urls,
            None,
        )
        .await
        .map_err(|e| ApiError::from(marquee_core::CoreError::BadRequest(e.to_string())))?;

    let summary = state
        .runtime
        .quality
        .apply_sync_bundle(None, &bundle)
        .await?;
    Ok(Json(CatalogImportResponse {
        kind: bundle.kind,
        formats_synced: summary.custom_formats_upserted,
        profiles_synced: summary.profiles_upserted,
        warnings: bundle.warnings,
    }))
}

pub fn router() -> OpenApiRouter<Arc<ServerState>> {
    OpenApiRouter::new()
        .routes(routes!(list_canonical_tiers))
        .routes(routes!(list_anime_presets))
        .routes(routes!(list_definitions))
        .routes(routes!(apply_definition_preset))
        .routes(routes!(update_definition))
        .routes(routes!(list_profiles, create_profile))
        .routes(routes!(get_profile, update_profile, delete_profile))
        .routes(routes!(list_custom_formats, create_custom_format))
        .routes(routes!(
            get_custom_format,
            update_custom_format,
            delete_custom_format
        ))
        .routes(routes!(list_release_profiles, create_release_profile))
        .routes(routes!(
            get_release_profile,
            update_release_profile,
            delete_release_profile
        ))
        .routes(routes!(list_delay_profiles, create_delay_profile))
        .routes(routes!(
            get_delay_profile,
            update_delay_profile,
            delete_delay_profile
        ))
        .routes(routes!(list_sync_sources, create_sync_source))
        .routes(routes!(update_sync_source, delete_sync_source))
        .routes(routes!(run_sync_source))
        .routes(routes!(evaluate_release))
        .routes(routes!(simulate_profile))
        .routes(routes!(get_bad_groups_feed, update_bad_groups_feed))
        .routes(routes!(refresh_bad_groups_feed))
        .routes(routes!(list_catalog))
        .routes(routes!(import_catalog))
        .routes(routes!(import_raw_payload))
}
