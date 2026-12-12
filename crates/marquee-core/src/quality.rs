use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use marquee_domain::quality::{
    BadGroupsFeed, CompiledRuleset, CustomFormat, FALLBACK_BAD_GROUPS, FormatCondition,
    GlobalSizeLimits, QualityProfile, QualityTierConfig, ReleaseEvaluation, ReleaseProfileRule,
    ScoreContext, SimpleProfileConfig, SimulationResponse as DomainSimulationResponse,
    TierSizeLimit, apply_simple_stage_groups, categorize_custom_format, compiled::CompileWarning,
    effective_quality_rank, preset_size_limits, release_profiles as rp_domain,
    score_release_with_context, simulate_profile_with_bad_groups,
};
use marquee_domain::{
    CustomFormatId, DelayProfileId, IndexerId, JobId, ProfileMode, ProfileSyncSourceId,
    QualityDefinitionId, QualityProfileId, QueueClass, ReleaseProfileId, TagId, VersionTargetId,
    VirtualMediaType,
};
use marquee_integrations::http::validate_base_url;
use marquee_integrations::quality_sync::{
    CatalogKind, ParsedRawPayload, QualitySyncClient, QualitySyncResult,
};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    EntityTrait, QueryFilter, QueryOrder, Set, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use marquee_db::DbPools;
use marquee_db::entities::{
    custom_formats, delay_profile_tags, delay_profiles, profile_sync_sources, quality_definitions,
    quality_profile_format_scores, quality_profile_items, quality_profiles, release_profile_tags,
    release_profiles, tags, version_targets,
};
use marquee_db::rollups::recompute_target_rollups;

use crate::config_store::ConfigStore;
use crate::error::{CoreError, is_foreign_key_violation, is_unique_violation};
use crate::jobs::{EnqueueJobRequest, JobContext, JobEngine, JobHandler};

pub const JOB_RECOMPUTE_PROFILE_CUTOFFS: &str = "recompute_profile_cutoffs";
pub const JOB_PROFILE_SYNC: &str = "profile_sync";
const CONFIG_KEY_BAD_GROUPS_FEED: &str = "quality.bad_groups_feed";
const BAD_GROUPS_SCHEMA_VERSION: i32 = 1;

const MAX_DELAY_MINS: i32 = 525_600; // 1 year cap for safety

#[derive(Debug, Clone, Serialize)]
pub struct QualityDefinitionView {
    pub id: QualityDefinitionId,
    pub quality_name: String,
    pub title: String,
    pub min_mb_per_min: f64,
    pub max_mb_per_min: Option<f64>,
    pub preferred_mb_per_min: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct UpdateQualityDefinitionInput {
    pub title: Option<String>,
    pub min_mb_per_min: f64,
    pub max_mb_per_min: Option<f64>,
    pub preferred_mb_per_min: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QualityProfileView {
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
    pub format_scores: BTreeMap<CustomFormatId, i32>,
    pub simple_config: Option<SimpleProfileConfig>,
    pub source: String,
    pub external_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct SaveQualityProfileInput {
    pub name: String,
    pub media_type: VirtualMediaType,
    pub mode: ProfileMode,
    pub upgrade_allowed: bool,
    pub cutoff_quality: String,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_increment: i32,
    pub qualities: Vec<QualityTierConfig>,
    pub format_scores: BTreeMap<CustomFormatId, i32>,
    pub simple_config: Option<SimpleProfileConfig>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomFormatView {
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

#[derive(Debug, Clone)]
pub struct SaveCustomFormatInput {
    pub name: String,
    pub description: Option<String>,
    pub include_when_renaming: bool,
    pub conditions: Vec<FormatCondition>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseProfileView {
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

#[derive(Debug, Clone)]
pub struct SaveReleaseProfileInput {
    pub name: String,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub indexer_id: Option<IndexerId>,
    pub tag_ids: Vec<TagId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreferredProtocol {
    Usenet,
    Torrent,
    None,
}

impl PreferredProtocol {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Usenet => "usenet",
            Self::Torrent => "torrent",
            Self::None => "none",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "usenet" => Ok(Self::Usenet),
            "torrent" => Ok(Self::Torrent),
            "none" => Ok(Self::None),
            _ => Err(CoreError::validation(
                "preferred_protocol must be 'usenet', 'torrent', or 'none'",
                Some("preferred_protocol"),
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DelayProfileView {
    pub id: DelayProfileId,
    pub name: String,
    pub priority: i32,
    pub enabled: bool,
    pub is_default: bool,
    pub preferred_protocol: PreferredProtocol,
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

#[derive(Debug, Clone)]
pub struct SaveDelayProfileInput {
    pub name: String,
    pub priority: i32,
    pub enabled: bool,
    pub is_default: bool,
    pub preferred_protocol: PreferredProtocol,
    pub usenet_delay_mins: i32,
    pub torrent_delay_mins: i32,
    pub fallback_protocol_delay_mins: i32,
    pub min_usenet_age_mins: i32,
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_cf_score: Option<i32>,
    pub tag_ids: Vec<TagId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfileSyncSourceView {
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

#[derive(Debug, Clone)]
pub struct SaveProfileSyncSourceInput {
    pub name: String,
    pub kind: String,
    pub repo_url: String,
    pub branch: String,
    pub media_type: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncApplySummary {
    pub custom_formats_upserted: usize,
    pub profiles_upserted: usize,
    pub recompute_job_ids: Vec<JobId>,
}

type RulesetCacheSlot = Arc<RwLock<Option<(u64, Arc<CompiledRuleset>)>>>;

#[derive(Clone)]
pub struct QualityService {
    db: DbPools,
    jobs: Option<JobEngine>,
    config_store: Option<ConfigStore>,
    ruleset_cache: RulesetCacheSlot,
    ruleset_epoch: Arc<AtomicU64>,
}

impl QualityService {
    pub fn new(db: DbPools) -> Self {
        Self {
            db,
            jobs: None,
            config_store: None,
            ruleset_cache: Arc::new(RwLock::new(None)),
            ruleset_epoch: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn with_jobs(mut self, jobs: JobEngine) -> Self {
        self.jobs = Some(jobs);
        self
    }

    pub fn with_config_store(mut self, config_store: ConfigStore) -> Self {
        self.config_store = Some(config_store);
        self
    }

    pub fn invalidate_ruleset(&self) {
        self.ruleset_epoch.fetch_add(1, Ordering::AcqRel);
        let mut guard = self
            .ruleset_cache
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }

    pub async fn compiled_ruleset(&self) -> Result<Arc<CompiledRuleset>, CoreError> {
        {
            let guard = self.ruleset_cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some((_, cached)) = guard.as_ref() {
                return Ok(Arc::clone(cached));
            }
        }

        let epoch = self.ruleset_epoch.load(Ordering::Acquire);
        let rtx = self.db.read().conn().begin().await?;
        let compiled = Arc::new(load_compiled_ruleset_from_db(&rtx).await?);
        rtx.commit().await?;
        if self.ruleset_epoch.load(Ordering::Acquire) == epoch {
            let mut guard = self
                .ruleset_cache
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if self.ruleset_epoch.load(Ordering::Acquire) == epoch {
                *guard = Some((epoch, Arc::clone(&compiled)));
            }
        }
        Ok(compiled)
    }

    pub async fn list_quality_definitions(&self) -> Result<Vec<QualityDefinitionView>, CoreError> {
        let rows = quality_definitions::Entity::find()
            .order_by_asc(quality_definitions::Column::Id)
            .all(self.db.read().conn())
            .await?;
        Ok(rows.into_iter().map(model_to_definition_view).collect())
    }

    pub async fn update_quality_definition(
        &self,
        id: QualityDefinitionId,
        input: UpdateQualityDefinitionInput,
    ) -> Result<QualityDefinitionView, CoreError> {
        if !input.min_mb_per_min.is_finite() || input.min_mb_per_min < 0.0 {
            return Err(CoreError::validation(
                "min_mb_per_min must be a finite non-negative number",
                Some("min_mb_per_min"),
            ));
        }
        if let Some(max) = input.max_mb_per_min
            && (!max.is_finite() || max < 0.0 || max < input.min_mb_per_min)
        {
            return Err(CoreError::validation(
                "max_mb_per_min must be finite and >= min_mb_per_min",
                Some("max_mb_per_min"),
            ));
        }
        if let Some(pref) = input.preferred_mb_per_min {
            if !pref.is_finite() || pref < input.min_mb_per_min {
                return Err(CoreError::validation(
                    "preferred_mb_per_min must be finite and >= min_mb_per_min",
                    Some("preferred_mb_per_min"),
                ));
            }
            if let Some(max) = input.max_mb_per_min
                && pref > max
            {
                return Err(CoreError::validation(
                    "preferred_mb_per_min must not exceed max_mb_per_min",
                    Some("preferred_mb_per_min"),
                ));
            }
        }

        let clean_title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.len() > 64 {
                    Err(CoreError::validation(
                        "Quality definition title must not exceed 64 characters",
                        Some("title"),
                    ))
                } else {
                    Ok(s.to_string())
                }
            })
            .transpose()?;

        let updated = self
            .db
            .write_tx(|tx| {
                let clean_title = clean_title.clone();
                Box::pin(async move {
                    let Some(existing) = quality_definitions::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Quality definition {} not found",
                            id.as_i64()
                        )));
                    };
                    let mut active: quality_definitions::ActiveModel = existing.into();
                    if let Some(title) = clean_title {
                        active.title = Set(title);
                    }
                    active.min_mb_per_min = Set(input.min_mb_per_min);
                    active.max_mb_per_min = Set(input.max_mb_per_min);
                    active.preferred_mb_per_min = Set(input.preferred_mb_per_min);
                    let saved = active.update(tx).await?;
                    Ok::<_, CoreError>(saved)
                })
            })
            .await?;

        Ok(model_to_definition_view(updated))
    }

    pub async fn apply_size_limit_preset(
        &self,
        preset: &str,
    ) -> Result<Vec<QualityDefinitionView>, CoreError> {
        let normalized_preset = match preset.trim().to_ascii_lowercase().as_str() {
            "balanced" => "balanced",
            "compact" | "space_saver" => "compact",
            "relaxed" | "dictionarry" | "permissive" => "relaxed",
            "trash" => "trash",
            _ => {
                return Err(CoreError::validation(
                    "size limit preset must be 'balanced', 'compact', 'relaxed', or 'trash'",
                    Some("preset"),
                ));
            }
        };
        let limits = preset_size_limits(normalized_preset);
        self.db
            .write_tx(|tx| {
                let tiers = limits.tiers.clone();
                Box::pin(async move {
                    for tier in tiers {
                        if let Some(existing) = quality_definitions::Entity::find()
                            .filter(quality_definitions::Column::QualityName.eq(&tier.name))
                            .one(tx)
                            .await?
                        {
                            let clamped_pref = existing
                                .preferred_mb_per_min
                                .filter(|v| v.is_finite())
                                .map(|v| {
                                    let lower_clamped = v.max(tier.min_mb_per_min);
                                    tier.max_mb_per_min
                                        .map_or(lower_clamped, |max| lower_clamped.min(max))
                                });
                            let mut active: quality_definitions::ActiveModel = existing.into();
                            active.min_mb_per_min = Set(tier.min_mb_per_min);
                            active.max_mb_per_min = Set(tier.max_mb_per_min);
                            active.preferred_mb_per_min = Set(clamped_pref);
                            active.update(tx).await?;
                        } else {
                            quality_definitions::ActiveModel {
                                quality_name: Set(tier.name.clone()),
                                title: Set(tier.name),
                                min_mb_per_min: Set(tier.min_mb_per_min),
                                max_mb_per_min: Set(tier.max_mb_per_min),
                                preferred_mb_per_min: Set(None),
                                ..Default::default()
                            }
                            .insert(tx)
                            .await?;
                        }
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await?;

        self.list_quality_definitions().await
    }

    pub async fn list_profiles(&self) -> Result<Vec<QualityProfileView>, CoreError> {
        let conn = self.db.read().conn();
        let rows = quality_profiles::Entity::find()
            .order_by_asc(quality_profiles::Column::Name)
            .all(conn)
            .await?;
        hydrate_profiles(conn, rows).await
    }

    pub async fn get_profile(
        &self,
        id: QualityProfileId,
    ) -> Result<QualityProfileView, CoreError> {
        let conn = self.db.read().conn();
        let Some(row) = quality_profiles::Entity::find_by_id(id.as_i64())
            .one(conn)
            .await?
        else {
            return Err(CoreError::NotFound(format!(
                "Quality profile {} not found",
                id.as_i64()
            )));
        };
        let mut views = hydrate_profiles(conn, vec![row]).await?;
        Ok(views.remove(0))
    }

    pub async fn get_domain_profile(
        &self,
        id: QualityProfileId,
    ) -> Result<QualityProfile, CoreError> {
        let view = self.get_profile(id).await?;
        Ok(profile_view_to_domain(&view))
    }

    pub async fn list_simple_domain_profiles_for_media_type(
        &self,
        media_type: marquee_domain::MediaType,
    ) -> Result<Vec<QualityProfile>, CoreError> {
        let conn = self.db.read().conn();
        let rows = quality_profiles::Entity::find()
            .filter(quality_profiles::Column::MediaType.eq(media_type.as_str()))
            .filter(quality_profiles::Column::Mode.eq(ProfileMode::Simple.as_str()))
            .order_by_asc(quality_profiles::Column::Id)
            .all(conn)
            .await?;
        let views = hydrate_profiles(conn, rows).await?;
        Ok(views.iter().map(profile_view_to_domain).collect())
    }

    pub async fn create_profile(
        &self,
        input: SaveQualityProfileInput,
    ) -> Result<QualityProfileView, CoreError> {
        let clean = validate_profile_input(input)?;
        let now = Utc::now().fixed_offset();

        let id = self
            .db
            .write_tx(|tx| {
                let clean = clean.clone();
                Box::pin(async move {
                    verify_custom_formats_exist(tx, &clean.format_scores).await?;
                    let simple_json = serialize_simple_config(clean.simple_config.as_ref())?;
                    let inserted = quality_profiles::ActiveModel {
                        name: Set(clean.name.clone()),
                        media_type: Set(clean.media_type.as_str().to_string()),
                        mode: Set(clean.mode.as_str().to_string()),
                        upgrade_allowed: Set(clean.upgrade_allowed),
                        cutoff_quality: Set(clean.cutoff_quality),
                        min_format_score: Set(clean.min_format_score),
                        cutoff_format_score: Set(clean.cutoff_format_score),
                        min_upgrade_increment: Set(clean.min_upgrade_increment),
                        simple_config_json: Set(simple_json),
                        source: Set("custom".to_string()),
                        external_id: Set(None),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!(
                                "Quality profile '{}' already exists",
                                clean.name
                            ))
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    replace_profile_children(tx, inserted.id, &clean.qualities, &clean.format_scores)
                        .await?;
                    Ok::<_, CoreError>(QualityProfileId::new(inserted.id))
                })
            })
            .await?;

        self.get_profile(id).await
    }

    pub async fn update_profile(
        &self,
        id: QualityProfileId,
        input: SaveQualityProfileInput,
    ) -> Result<QualityProfileView, CoreError> {
        let clean = validate_profile_input(input)?;
        let now = Utc::now().fixed_offset();

        self.db
            .write_tx(|tx| {
                let clean = clean.clone();
                Box::pin(async move {
                    let Some(existing) = quality_profiles::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Quality profile {} not found",
                            id.as_i64()
                        )));
                    };
                    verify_custom_formats_exist(tx, &clean.format_scores).await?;
                    let simple_json = serialize_simple_config(clean.simple_config.as_ref())?;

                    let mut active: quality_profiles::ActiveModel = existing.into();
                    active.name = Set(clean.name.clone());
                    active.media_type = Set(clean.media_type.as_str().to_string());
                    active.mode = Set(clean.mode.as_str().to_string());
                    active.upgrade_allowed = Set(clean.upgrade_allowed);
                    active.cutoff_quality = Set(clean.cutoff_quality);
                    active.min_format_score = Set(clean.min_format_score);
                    active.cutoff_format_score = Set(clean.cutoff_format_score);
                    active.min_upgrade_increment = Set(clean.min_upgrade_increment);
                    active.simple_config_json = Set(simple_json);
                    active.updated_at = Set(now);
                    active.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!(
                                "Quality profile '{}' already exists",
                                clean.name
                            ))
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    replace_profile_children(tx, id.as_i64(), &clean.qualities, &clean.format_scores)
                        .await?;
                    Ok::<_, CoreError>(())
                })
            })
            .await?;

        self.invalidate_ruleset();
        let _ = self.enqueue_profile_cutoff_recompute(id).await;
        self.get_profile(id).await
    }

    pub async fn delete_profile(&self, id: QualityProfileId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let referencing_targets = version_targets::Entity::find()
                        .filter(version_targets::Column::QualityProfileId.eq(id.as_i64()))
                        .all(tx)
                        .await?;
                    let res = quality_profiles::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Quality profile {} not found",
                            id.as_i64()
                        )));
                    }
                    for target in referencing_targets {
                        recompute_target_rollups(
                            tx,
                            VersionTargetId::new(target.id),
                            None,
                            None,
                        )
                        .await?;
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await?;
        self.invalidate_ruleset();
        Ok(())
    }

    pub async fn list_custom_formats(&self) -> Result<Vec<CustomFormatView>, CoreError> {
        let rows = custom_formats::Entity::find()
            .order_by_asc(custom_formats::Column::Name)
            .all(self.db.read().conn())
            .await?;
        Ok(rows.into_iter().map(model_to_custom_format_view).collect())
    }

    pub async fn get_custom_format(
        &self,
        id: CustomFormatId,
    ) -> Result<CustomFormatView, CoreError> {
        let Some(row) = custom_formats::Entity::find_by_id(id.as_i64())
            .one(self.db.read().conn())
            .await?
        else {
            return Err(CoreError::NotFound(format!(
                "Custom format {} not found",
                id.as_i64()
            )));
        };
        Ok(model_to_custom_format_view(row))
    }

    pub async fn create_custom_format(
        &self,
        input: SaveCustomFormatInput,
    ) -> Result<CustomFormatView, CoreError> {
        let clean = validate_custom_format_input(input)?;
        let cond_json =
            serde_json::to_string(&clean.conditions).map_err(|e| CoreError::Internal(e.into()))?;
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let clean = clean.clone();
                let cond_json = cond_json.clone();
                Box::pin(async move {
                    custom_formats::ActiveModel {
                        name: Set(clean.name.clone()),
                        description: Set(clean.description),
                        include_when_renaming: Set(clean.include_when_renaming),
                        conditions_json: Set(cond_json),
                        source: Set("custom".to_string()),
                        external_id: Set(None),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!(
                                "Custom format '{}' already exists",
                                clean.name
                            ))
                        } else {
                            CoreError::from(e)
                        }
                    })
                })
            })
            .await?;

        self.invalidate_ruleset();
        Ok(model_to_custom_format_view(saved))
    }

    pub async fn update_custom_format(
        &self,
        id: CustomFormatId,
        input: SaveCustomFormatInput,
    ) -> Result<CustomFormatView, CoreError> {
        let clean = validate_custom_format_input(input)?;
        let cond_json =
            serde_json::to_string(&clean.conditions).map_err(|e| CoreError::Internal(e.into()))?;
        let now = Utc::now().fixed_offset();

        let (saved, affected_profiles) = self
            .db
            .write_tx(|tx| {
                let clean = clean.clone();
                let cond_json = cond_json.clone();
                Box::pin(async move {
                    let Some(existing) = custom_formats::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Custom format {} not found",
                            id.as_i64()
                        )));
                    };

                    let affected = profiles_using_custom_format(tx, id.as_i64()).await?;

                    let mut active: custom_formats::ActiveModel = existing.into();
                    active.name = Set(clean.name.clone());
                    active.description = Set(clean.description);
                    active.include_when_renaming = Set(clean.include_when_renaming);
                    active.conditions_json = Set(cond_json);
                    active.updated_at = Set(now);
                    let saved = active.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!(
                                "Custom format '{}' already exists",
                                clean.name
                            ))
                        } else {
                            CoreError::from(e)
                        }
                    })?;
                    Ok::<_, CoreError>((saved, affected))
                })
            })
            .await?;

        self.invalidate_ruleset();
        for profile_id in affected_profiles {
            let _ = self.enqueue_profile_cutoff_recompute(profile_id).await;
        }
        Ok(model_to_custom_format_view(saved))
    }

    pub async fn delete_custom_format(&self, id: CustomFormatId) -> Result<(), CoreError> {
        let affected_profiles = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let affected = profiles_using_custom_format(tx, id.as_i64()).await?;
                    let res = custom_formats::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Custom format {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(affected)
                })
            })
            .await?;

        self.invalidate_ruleset();
        for profile_id in affected_profiles {
            let _ = self.enqueue_profile_cutoff_recompute(profile_id).await;
        }
        Ok(())
    }

    pub async fn list_release_profiles(&self) -> Result<Vec<ReleaseProfileView>, CoreError> {
        let conn = self.db.read().conn();
        let rows = release_profiles::Entity::find()
            .order_by_asc(release_profiles::Column::Name)
            .all(conn)
            .await?;
        hydrate_release_profiles(conn, rows).await
    }

    pub async fn get_release_profile(
        &self,
        id: ReleaseProfileId,
    ) -> Result<ReleaseProfileView, CoreError> {
        let conn = self.db.read().conn();
        let Some(row) = release_profiles::Entity::find_by_id(id.as_i64())
            .one(conn)
            .await?
        else {
            return Err(CoreError::NotFound(format!(
                "Release profile {} not found",
                id.as_i64()
            )));
        };
        let mut views = hydrate_release_profiles(conn, vec![row]).await?;
        Ok(views.remove(0))
    }

    pub async fn create_release_profile(
        &self,
        input: SaveReleaseProfileInput,
    ) -> Result<ReleaseProfileView, CoreError> {
        let clean = validate_release_profile_input(input)?;
        let req_json =
            serde_json::to_string(&clean.required).map_err(|e| CoreError::Internal(e.into()))?;
        let ign_json =
            serde_json::to_string(&clean.ignored).map_err(|e| CoreError::Internal(e.into()))?;
        let now = Utc::now().fixed_offset();

        let id = self
            .db
            .write_tx(|tx| {
                let clean = clean.clone();
                let req_json = req_json.clone();
                let ign_json = ign_json.clone();
                Box::pin(async move {
                    verify_tags_exist(tx, &clean.tag_ids).await?;
                    let saved = release_profiles::ActiveModel {
                        name: Set(clean.name),
                        enabled: Set(clean.enabled),
                        required_json: Set(req_json),
                        ignored_json: Set(ign_json),
                        indexer_id: Set(clean.indexer_id.map(IndexerId::as_i64)),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_foreign_key_violation(&e) {
                            CoreError::validation(
                                "Referenced indexer does not exist",
                                Some("indexer_id"),
                            )
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    for tid in clean.tag_ids {
                        release_profile_tags::ActiveModel {
                            release_profile_id: Set(saved.id),
                            tag_id: Set(tid.as_i64()),
                        }
                        .insert(tx)
                        .await?;
                    }
                    Ok::<_, CoreError>(ReleaseProfileId::new(saved.id))
                })
            })
            .await?;

        self.invalidate_ruleset();
        self.get_release_profile(id).await
    }

    pub async fn update_release_profile(
        &self,
        id: ReleaseProfileId,
        input: SaveReleaseProfileInput,
    ) -> Result<ReleaseProfileView, CoreError> {
        let clean = validate_release_profile_input(input)?;
        let req_json =
            serde_json::to_string(&clean.required).map_err(|e| CoreError::Internal(e.into()))?;
        let ign_json =
            serde_json::to_string(&clean.ignored).map_err(|e| CoreError::Internal(e.into()))?;
        let now = Utc::now().fixed_offset();

        self.db
            .write_tx(|tx| {
                let clean = clean.clone();
                let req_json = req_json.clone();
                let ign_json = ign_json.clone();
                Box::pin(async move {
                    let Some(existing) = release_profiles::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Release profile {} not found",
                            id.as_i64()
                        )));
                    };
                    verify_tags_exist(tx, &clean.tag_ids).await?;

                    let mut active: release_profiles::ActiveModel = existing.into();
                    active.name = Set(clean.name);
                    active.enabled = Set(clean.enabled);
                    active.required_json = Set(req_json);
                    active.ignored_json = Set(ign_json);
                    active.indexer_id = Set(clean.indexer_id.map(IndexerId::as_i64));
                    active.updated_at = Set(now);
                    active.update(tx).await.map_err(|e| {
                        if is_foreign_key_violation(&e) {
                            CoreError::validation(
                                "Referenced indexer does not exist",
                                Some("indexer_id"),
                            )
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    release_profile_tags::Entity::delete_many()
                        .filter(release_profile_tags::Column::ReleaseProfileId.eq(id.as_i64()))
                        .exec(tx)
                        .await?;
                    for tid in clean.tag_ids {
                        release_profile_tags::ActiveModel {
                            release_profile_id: Set(id.as_i64()),
                            tag_id: Set(tid.as_i64()),
                        }
                        .insert(tx)
                        .await?;
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await?;

        self.invalidate_ruleset();
        self.get_release_profile(id).await
    }

    pub async fn delete_release_profile(&self, id: ReleaseProfileId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = release_profiles::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Release profile {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await?;
        self.invalidate_ruleset();
        Ok(())
    }

    pub async fn list_delay_profiles(&self) -> Result<Vec<DelayProfileView>, CoreError> {
        let conn = self.db.read().conn();
        let rows = delay_profiles::Entity::find()
            .order_by_asc(delay_profiles::Column::Priority)
            .order_by_asc(delay_profiles::Column::Id)
            .all(conn)
            .await?;
        hydrate_delay_profiles(conn, rows).await
    }

    pub async fn get_delay_profile(
        &self,
        id: DelayProfileId,
    ) -> Result<DelayProfileView, CoreError> {
        let conn = self.db.read().conn();
        let Some(row) = delay_profiles::Entity::find_by_id(id.as_i64())
            .one(conn)
            .await?
        else {
            return Err(CoreError::NotFound(format!(
                "Delay profile {} not found",
                id.as_i64()
            )));
        };
        let mut views = hydrate_delay_profiles(conn, vec![row]).await?;
        Ok(views.remove(0))
    }

    pub async fn create_delay_profile(
        &self,
        input: SaveDelayProfileInput,
    ) -> Result<DelayProfileView, CoreError> {
        let clean = validate_delay_profile_input(input)?;
        let now = Utc::now().fixed_offset();

        let id = self
            .db
            .write_tx(|tx| {
                let clean = clean.clone();
                Box::pin(async move {
                    verify_tags_exist(tx, &clean.tag_ids).await?;
                    if clean.is_default {
                        clear_default_delay_profile(tx, None).await?;
                    }
                    let saved = delay_profiles::ActiveModel {
                        name: Set(clean.name.clone()),
                        priority: Set(clean.priority),
                        enabled: Set(clean.enabled),
                        is_default: Set(clean.is_default),
                        preferred_protocol: Set(clean.preferred_protocol.as_str().to_string()),
                        usenet_delay_mins: Set(clean.usenet_delay_mins),
                        torrent_delay_mins: Set(clean.torrent_delay_mins),
                        fallback_protocol_delay_mins: Set(clean.fallback_protocol_delay_mins),
                        min_usenet_age_mins: Set(clean.min_usenet_age_mins),
                        bypass_if_highest_quality: Set(clean.bypass_if_highest_quality),
                        bypass_if_above_cf_score: Set(clean.bypass_if_above_cf_score),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!(
                                "Delay profile '{}' already exists",
                                clean.name
                            ))
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    for tid in clean.tag_ids {
                        delay_profile_tags::ActiveModel {
                            delay_profile_id: Set(saved.id),
                            tag_id: Set(tid.as_i64()),
                        }
                        .insert(tx)
                        .await?;
                    }
                    Ok::<_, CoreError>(DelayProfileId::new(saved.id))
                })
            })
            .await?;

        self.get_delay_profile(id).await
    }

    pub async fn update_delay_profile(
        &self,
        id: DelayProfileId,
        input: SaveDelayProfileInput,
    ) -> Result<DelayProfileView, CoreError> {
        let clean = validate_delay_profile_input(input)?;
        let now = Utc::now().fixed_offset();

        self.db
            .write_tx(|tx| {
                let clean = clean.clone();
                Box::pin(async move {
                    let Some(existing) = delay_profiles::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Delay profile {} not found",
                            id.as_i64()
                        )));
                    };
                    if existing.is_default && !clean.is_default {
                        return Err(CoreError::validation(
                            "Cannot unset is_default on the active default delay profile; promote another profile instead",
                            Some("is_default"),
                        ));
                    }
                    verify_tags_exist(tx, &clean.tag_ids).await?;
                    if clean.is_default && !existing.is_default {
                        clear_default_delay_profile(tx, Some(id.as_i64())).await?;
                    }

                    let mut active: delay_profiles::ActiveModel = existing.into();
                    active.name = Set(clean.name.clone());
                    active.priority = Set(clean.priority);
                    active.enabled = Set(clean.enabled);
                    active.is_default = Set(clean.is_default);
                    active.preferred_protocol = Set(clean.preferred_protocol.as_str().to_string());
                    active.usenet_delay_mins = Set(clean.usenet_delay_mins);
                    active.torrent_delay_mins = Set(clean.torrent_delay_mins);
                    active.fallback_protocol_delay_mins = Set(clean.fallback_protocol_delay_mins);
                    active.min_usenet_age_mins = Set(clean.min_usenet_age_mins);
                    active.bypass_if_highest_quality = Set(clean.bypass_if_highest_quality);
                    active.bypass_if_above_cf_score = Set(clean.bypass_if_above_cf_score);
                    active.updated_at = Set(now);
                    active.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!(
                                "Delay profile '{}' already exists",
                                clean.name
                            ))
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    delay_profile_tags::Entity::delete_many()
                        .filter(delay_profile_tags::Column::DelayProfileId.eq(id.as_i64()))
                        .exec(tx)
                        .await?;
                    for tid in clean.tag_ids {
                        delay_profile_tags::ActiveModel {
                            delay_profile_id: Set(id.as_i64()),
                            tag_id: Set(tid.as_i64()),
                        }
                        .insert(tx)
                        .await?;
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await?;

        self.get_delay_profile(id).await
    }

    pub async fn delete_delay_profile(&self, id: DelayProfileId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let Some(existing) = delay_profiles::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Delay profile {} not found",
                            id.as_i64()
                        )));
                    };
                    if existing.is_default {
                        return Err(CoreError::validation(
                            "Cannot delete the default delay profile",
                            Some("is_default"),
                        ));
                    }
                    delay_profiles::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    pub async fn list_sync_sources(&self) -> Result<Vec<ProfileSyncSourceView>, CoreError> {
        let rows = profile_sync_sources::Entity::find()
            .order_by_asc(profile_sync_sources::Column::Name)
            .all(self.db.read().conn())
            .await?;
        Ok(rows.into_iter().map(model_to_sync_source_view).collect())
    }

    pub async fn create_sync_source(
        &self,
        input: SaveProfileSyncSourceInput,
    ) -> Result<ProfileSyncSourceView, CoreError> {
        let clean = validate_sync_source_input(input)?;
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let clean = clean.clone();
                Box::pin(async move {
                    profile_sync_sources::ActiveModel {
                        name: Set(clean.name),
                        kind: Set(clean.kind),
                        repo_url: Set(clean.repo_url),
                        branch: Set(clean.branch),
                        media_type: Set(clean.media_type),
                        enabled: Set(clean.enabled),
                        last_synced_at: Set(None),
                        last_status: Set(None),
                        last_error: Set(None),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(CoreError::from)
                })
            })
            .await?;

        Ok(model_to_sync_source_view(saved))
    }

    pub async fn update_sync_source(
        &self,
        id: ProfileSyncSourceId,
        input: SaveProfileSyncSourceInput,
    ) -> Result<ProfileSyncSourceView, CoreError> {
        let clean = validate_sync_source_input(input)?;
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let clean = clean.clone();
                Box::pin(async move {
                    let Some(existing) = profile_sync_sources::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Profile sync source {} not found",
                            id.as_i64()
                        )));
                    };
                    let mut active: profile_sync_sources::ActiveModel = existing.into();
                    active.name = Set(clean.name);
                    active.kind = Set(clean.kind);
                    active.repo_url = Set(clean.repo_url);
                    active.branch = Set(clean.branch);
                    active.media_type = Set(clean.media_type);
                    active.enabled = Set(clean.enabled);
                    active.updated_at = Set(now);
                    active.update(tx).await.map_err(CoreError::from)
                })
            })
            .await?;

        Ok(model_to_sync_source_view(saved))
    }

    pub async fn delete_sync_source(&self, id: ProfileSyncSourceId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = profile_sync_sources::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Profile sync source {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    /// Persist a fetched TRaSH/Profilarr sync bundle transactionally (custom formats, profiles,
    /// tier items, format score mappings, and optional sync source status), invalidating the
    /// compiled ruleset cache and scheduling cutoff recomputation jobs for updated profiles.
    pub async fn apply_sync_bundle(
        &self,
        source_id: Option<ProfileSyncSourceId>,
        bundle: &QualitySyncResult,
    ) -> Result<SyncApplySummary, CoreError> {
        let now = Utc::now().fixed_offset();
        let (cf_count, profile_ids, recompute_ids) = self
            .db
            .write_tx(|tx| {
                let bundle = bundle.clone();
                Box::pin(async move {
                    let mut ext_id_to_cf_id: HashMap<String, i64> = HashMap::new();
                    let existing_cfs = custom_formats::Entity::find().all(tx).await?;
                    let mut cf_by_source_ext: HashMap<(String, String), custom_formats::Model> =
                        HashMap::new();
                    let mut cf_by_source_name: HashMap<(String, String), custom_formats::Model> =
                        HashMap::new();
                    let mut cf_names_in_use: HashSet<String> = HashSet::new();
                    for row in existing_cfs {
                        cf_names_in_use.insert(row.name.clone());
                        if let Some(ref ext) = row.external_id {
                            ext_id_to_cf_id.insert(format!("{}:{}", row.source, ext), row.id);
                            ext_id_to_cf_id.entry(ext.clone()).or_insert(row.id);
                            cf_by_source_ext
                                .insert((row.source.clone(), ext.clone()), row.clone());
                        }
                        cf_by_source_name.insert((row.source.clone(), row.name.clone()), row);
                    }

                    let mut cf_upserted = 0usize;
                    let mut touched_cf_ids: Vec<i64> = Vec::new();
                    for cf in bundle.custom_formats {
                        let raw_name = cf.name.trim();
                        if raw_name.is_empty() {
                            continue;
                        }
                        let name = truncate_chars(raw_name, 128);
                        let source = normalize_sync_source_col(&cf.source);
                        let cond_json = serde_json::to_string(&cf.conditions)
                            .map_err(|e| CoreError::Internal(e.into()))?;
                        let ext_opt = (!cf.external_id.trim().is_empty())
                            .then(|| truncate_chars(cf.external_id.trim(), 128));

                        let matched = ext_opt
                            .as_ref()
                            .and_then(|ext| {
                                cf_by_source_ext
                                    .get(&(source.clone(), ext.clone()))
                                    .cloned()
                            })
                            .or_else(|| {
                                cf_by_source_name
                                    .get(&(source.clone(), name.clone()))
                                    .cloned()
                            });

                        let (cf_id, saved_model) = if let Some(existing) = matched {
                            let mut effective_name = name.clone();
                            if effective_name != existing.name
                                && cf_names_in_use.contains(&effective_name)
                            {
                                effective_name = existing.name.clone();
                            }
                            if effective_name != existing.name {
                                cf_names_in_use.remove(&existing.name);
                                cf_names_in_use.insert(effective_name.clone());
                            }
                            let mut active: custom_formats::ActiveModel = existing.into();
                            active.name = Set(effective_name);
                            active.description = Set(cf.description.clone());
                            active.include_when_renaming = Set(cf.include_when_renaming);
                            active.conditions_json = Set(cond_json);
                            active.source = Set(source.clone());
                            active.external_id = Set(ext_opt.clone());
                            active.updated_at = Set(now);
                            let saved = active.update(tx).await?;
                            (saved.id, saved)
                        } else {
                            let effective_name = if cf_names_in_use.contains(&name) {
                                let candidate =
                                    disambiguate_sync_name(&name, &source, 128);
                                if cf_names_in_use.contains(&candidate) {
                                    continue;
                                }
                                candidate
                            } else {
                                name.clone()
                            };
                            cf_names_in_use.insert(effective_name.clone());
                            let saved = custom_formats::ActiveModel {
                                name: Set(effective_name),
                                description: Set(cf.description.clone()),
                                include_when_renaming: Set(cf.include_when_renaming),
                                conditions_json: Set(cond_json),
                                source: Set(source.clone()),
                                external_id: Set(ext_opt.clone()),
                                created_at: Set(now),
                                updated_at: Set(now),
                                ..Default::default()
                            }
                            .insert(tx)
                            .await?;
                            (saved.id, saved)
                        };

                        cf_by_source_name.insert(
                            (source.clone(), saved_model.name.clone()),
                            saved_model.clone(),
                        );
                        if let Some(ext) = ext_opt {
                            ext_id_to_cf_id.insert(format!("{source}:{ext}"), cf_id);
                            ext_id_to_cf_id.insert(ext.clone(), cf_id);
                            cf_by_source_ext.insert((source, ext), saved_model);
                        }
                        touched_cf_ids.push(cf_id);
                        cf_upserted += 1;
                    }

                    let existing_profiles = quality_profiles::Entity::find().all(tx).await?;
                    let mut prof_by_source_ext: HashMap<(String, String), quality_profiles::Model> =
                        HashMap::new();
                    let mut prof_by_source_name: HashMap<(String, String), quality_profiles::Model> =
                        HashMap::new();
                    let mut prof_names_in_use: HashSet<String> = HashSet::new();
                    for row in existing_profiles {
                        prof_names_in_use.insert(row.name.clone());
                        if let Some(ref ext) = row.external_id {
                            prof_by_source_ext
                                .insert((row.source.clone(), ext.clone()), row.clone());
                        }
                        prof_by_source_name.insert((row.source.clone(), row.name.clone()), row);
                    }

                    let mut profile_ids = Vec::with_capacity(bundle.profiles.len());
                    for prof in bundle.profiles {
                        let raw_name = prof.name.trim();
                        if raw_name.is_empty() {
                            continue;
                        }
                        let name = truncate_chars(raw_name, 128);
                        let source = normalize_sync_source_col(&prof.source);
                        let norm_media = normalize_profile_media_type(&prof.media_type);
                        let ext_opt = (!prof.external_id.trim().is_empty())
                            .then(|| truncate_chars(prof.external_id.trim(), 128));

                        let matched = ext_opt
                            .as_ref()
                            .and_then(|ext| {
                                prof_by_source_ext
                                    .get(&(source.clone(), ext.clone()))
                                    .cloned()
                            })
                            .or_else(|| {
                                prof_by_source_name
                                    .get(&(source.clone(), name.clone()))
                                    .cloned()
                            });

                        let mut clean_scores: BTreeMap<CustomFormatId, i32> = BTreeMap::new();
                        for (ext_key, score) in &prof.format_scores {
                            let resolved = ext_id_to_cf_id
                                .get(&format!("{source}:{ext_key}"))
                                .or_else(|| ext_id_to_cf_id.get(ext_key))
                                .copied();
                            if let Some(cf_id) = resolved {
                                clean_scores.insert(CustomFormatId::new(cf_id), *score);
                            }
                        }

                        let clean_qualities = sanitize_tiers(prof.qualities);
                        let cutoff_quality = if prof.cutoff_quality.trim().is_empty() {
                            "Bluray-1080p".to_string()
                        } else {
                            truncate_chars(prof.cutoff_quality.trim(), 64)
                        };

                        let (profile_id, saved_prof) = if let Some(existing) = matched {
                            let mut effective_name = name.clone();
                            if effective_name != existing.name
                                && prof_names_in_use.contains(&effective_name)
                            {
                                effective_name = existing.name.clone();
                            }
                            if effective_name != existing.name {
                                prof_names_in_use.remove(&existing.name);
                                prof_names_in_use.insert(effective_name.clone());
                            }
                            let mut active: quality_profiles::ActiveModel = existing.into();
                            active.name = Set(effective_name);
                            active.media_type = Set(norm_media.as_str().to_string());
                            active.mode = Set(ProfileMode::Advanced.as_str().to_string());
                            active.upgrade_allowed = Set(prof.upgrade_allowed);
                            active.cutoff_quality = Set(cutoff_quality);
                            active.min_format_score = Set(prof.min_format_score);
                            active.cutoff_format_score = Set(prof.cutoff_format_score);
                            active.min_upgrade_increment = Set(prof.min_upgrade_increment.max(1));
                            active.simple_config_json = Set(None);
                            active.source = Set(source.clone());
                            active.external_id = Set(ext_opt.clone());
                            active.updated_at = Set(now);
                            let saved = active.update(tx).await?;
                            (saved.id, saved)
                        } else {
                            let effective_name = if prof_names_in_use.contains(&name) {
                                let candidate =
                                    disambiguate_sync_name(&name, &source, 128);
                                if prof_names_in_use.contains(&candidate) {
                                    continue;
                                }
                                candidate
                            } else {
                                name.clone()
                            };
                            prof_names_in_use.insert(effective_name.clone());
                            let saved = quality_profiles::ActiveModel {
                                name: Set(effective_name),
                                media_type: Set(norm_media.as_str().to_string()),
                                mode: Set(ProfileMode::Advanced.as_str().to_string()),
                                upgrade_allowed: Set(prof.upgrade_allowed),
                                cutoff_quality: Set(cutoff_quality),
                                min_format_score: Set(prof.min_format_score),
                                cutoff_format_score: Set(prof.cutoff_format_score),
                                min_upgrade_increment: Set(prof.min_upgrade_increment.max(1)),
                                simple_config_json: Set(None),
                                source: Set(source.clone()),
                                external_id: Set(ext_opt.clone()),
                                created_at: Set(now),
                                updated_at: Set(now),
                                ..Default::default()
                            }
                            .insert(tx)
                            .await?;
                            (saved.id, saved)
                        };

                        prof_by_source_name.insert(
                            (source.clone(), saved_prof.name.clone()),
                            saved_prof.clone(),
                        );
                        if let Some(ext) = ext_opt {
                            prof_by_source_ext.insert((source, ext), saved_prof);
                        }

                        replace_profile_children(tx, profile_id, &clean_qualities, &clean_scores)
                            .await?;
                        profile_ids.push(QualityProfileId::new(profile_id));
                    }

                    let mut recompute_set: BTreeSet<i64> =
                        profile_ids.iter().map(|p| p.as_i64()).collect();
                    if !touched_cf_ids.is_empty() {
                        let ref_rows = quality_profile_format_scores::Entity::find()
                            .filter(
                                quality_profile_format_scores::Column::CustomFormatId
                                    .is_in(touched_cf_ids),
                            )
                            .all(tx)
                            .await?;
                        for row in ref_rows {
                            recompute_set.insert(row.quality_profile_id);
                        }
                    }
                    let recompute_ids: Vec<QualityProfileId> = recompute_set
                        .into_iter()
                        .map(QualityProfileId::new)
                        .collect();

                    if let Some(src_id) = source_id
                        && let Some(src) = profile_sync_sources::Entity::find_by_id(src_id.as_i64())
                            .one(tx)
                            .await?
                    {
                        let mut active: profile_sync_sources::ActiveModel = src.into();
                        active.last_synced_at = Set(Some(now));
                        active.last_status = Set(Some(
                            if bundle.warnings.is_empty() {
                                "ok"
                            } else {
                                "warning"
                            }
                            .to_string(),
                        ));
                        active.last_error = Set(if bundle.warnings.is_empty() {
                            None
                        } else {
                            Some(bundle.warnings.join("; "))
                        });
                        active.updated_at = Set(now);
                        active.update(tx).await?;
                    }

                    Ok::<_, CoreError>((cf_upserted, profile_ids, recompute_ids))
                })
            })
            .await?;

        self.invalidate_ruleset();
        let mut recompute_job_ids = Vec::new();
        for pid in &recompute_ids {
            if let Ok(Some(jid)) = self.enqueue_profile_cutoff_recompute(*pid).await {
                recompute_job_ids.push(jid);
            }
        }

        Ok(SyncApplySummary {
            custom_formats_upserted: cf_count,
            profiles_upserted: profile_ids.len(),
            recompute_job_ids,
        })
    }

    pub async fn score_release_for_profile(
        &self,
        profile_id: QualityProfileId,
        raw_title: &str,
        ctx: &ScoreContext<'_>,
    ) -> Result<ReleaseEvaluation, CoreError> {
        let profile = self.get_domain_profile(profile_id).await?;
        let ruleset = self.compiled_ruleset().await?;
        Ok(score_release_with_context(raw_title, &profile, &ruleset, ctx))
    }

    /// Load the persisted Community Bad Release Groups feed (falling back to the built-in seed).
    pub async fn get_bad_groups_feed(&self) -> Result<BadGroupsFeed, CoreError> {
        let Some(ref store) = self.config_store else {
            return Ok(BadGroupsFeed::default());
        };
        let feed = store
            .get_json::<BadGroupsFeed>(CONFIG_KEY_BAD_GROUPS_FEED)
            .await?
            .map(|(_, f)| f)
            .unwrap_or_default();
        if feed.groups.is_empty() {
            Ok(BadGroupsFeed {
                groups: FALLBACK_BAD_GROUPS.iter().map(|s| (*s).to_string()).collect(),
                ..feed
            })
        } else {
            Ok(feed)
        }
    }

    /// Persist the Community Bad Release Groups feed.
    pub async fn save_bad_groups_feed(&self, feed: &BadGroupsFeed) -> Result<(), CoreError> {
        let Some(ref store) = self.config_store else {
            return Ok(());
        };
        store
            .set_json(CONFIG_KEY_BAD_GROUPS_FEED, feed, BAD_GROUPS_SCHEMA_VERSION)
            .await
    }

    /// Returns the active community bad release group names for live release scoring.
    pub async fn active_bad_groups(&self) -> Vec<String> {
        match self.get_bad_groups_feed().await {
            Ok(feed) if !feed.groups.is_empty() => feed.groups,
            _ => FALLBACK_BAD_GROUPS.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    /// Build `GlobalSizeLimits` from the persisted `quality_definitions` table.
    pub async fn global_size_limits(&self) -> Result<GlobalSizeLimits, CoreError> {
        let defs = self.list_quality_definitions().await?;
        Ok(GlobalSizeLimits {
            preset: "custom".to_string(),
            tiers: defs
                .into_iter()
                .map(|d| TierSizeLimit {
                    name: d.quality_name,
                    min_mb_per_min: d.min_mb_per_min,
                    max_mb_per_min: d.max_mb_per_min,
                })
                .collect(),
        })
    }

    /// Parse and import a directly pasted Profilarr YAML or TRaSH JSON payload.
    pub async fn import_raw_payload(
        &self,
        kind: &str,
        media_type: &str,
        payload: &str,
    ) -> Result<SyncApplySummary, CoreError> {
        if payload.trim().is_empty() {
            return Err(CoreError::validation(
                "Paste a Profilarr YAML or TRaSH JSON payload to import",
                Some("payload"),
            ));
        }
        let parsed = QualitySyncClient::parse_raw_payload(kind, media_type, payload)
            .map_err(|e| CoreError::BadRequest(e.to_string()))?;
        let bundle = match parsed {
            ParsedRawPayload::CustomFormat(cf) => QualitySyncResult {
                kind: kind.trim().to_ascii_lowercase(),
                skipped_not_modified: false,
                etag: None,
                custom_formats: vec![cf],
                profiles: Vec::new(),
                warnings: Vec::new(),
            },
            ParsedRawPayload::QualityProfile(profile) => QualitySyncResult {
                kind: kind.trim().to_ascii_lowercase(),
                skipped_not_modified: false,
                etag: None,
                custom_formats: Vec::new(),
                profiles: vec![profile],
                warnings: Vec::new(),
            },
        };
        self.apply_sync_bundle(None, &bundle).await
    }

    /// Evaluate an unsaved draft `QualityProfile` against curated sample releases plus an optional
    /// custom release title so the Quality UI can display live scoring feedback and plain-English
    /// outcome summaries before saving.
    pub async fn simulate_draft_profile(
        &self,
        draft: &QualityProfile,
        custom_release_title: Option<&str>,
        custom_size_gb: Option<f64>,
        runtime_mins: Option<i32>,
    ) -> Result<DomainSimulationResponse, CoreError> {
        let cf_views = self.list_custom_formats().await?;
        let formats: Vec<CustomFormat> = cf_views
            .into_iter()
            .map(|cf| CustomFormat {
                id: cf.id,
                name: cf.name,
                description: cf.description,
                category: cf.category,
                include_when_renaming: cf.include_when_renaming,
                conditions: cf.conditions,
                source: cf.source,
                external_id: cf.external_id,
            })
            .collect();
        let global_limits = self.global_size_limits().await?;
        let bad_groups = self.active_bad_groups().await;
        let is_tv = matches!(
            draft.media_type.to_ascii_lowercase().as_str(),
            "series" | "tv" | "anime"
        );
        let runtime = runtime_mins.unwrap_or(if is_tv { 50 } else { 120 });

        let mut normalized_draft = draft.clone();
        if normalized_draft
            .simple_config
            .as_ref()
            .is_some_and(|c| c.enabled)
        {
            apply_simple_stage_groups(
                &normalized_draft.media_type,
                &mut normalized_draft.qualities,
            );
        }

        Ok(simulate_profile_with_bad_groups(
            &normalized_draft,
            &formats,
            &global_limits,
            custom_release_title,
            custom_size_gb,
            runtime,
            &bad_groups,
        ))
    }

    async fn enqueue_profile_cutoff_recompute(
        &self,
        profile_id: QualityProfileId,
    ) -> Result<Option<JobId>, CoreError> {
        let Some(ref jobs) = self.jobs else {
            return Ok(None);
        };
        let res = jobs
            .enqueue(EnqueueJobRequest {
                kind: JOB_RECOMPUTE_PROFILE_CUTOFFS.to_string(),
                queue_class: QueueClass::Fast,
                dedup_key: Some(format!("recompute_profile_cutoffs:{}", profile_id.as_i64())),
                priority: 0,
                payload: json!({ "quality_profile_id": profile_id.as_i64() }),
                max_attempts: 1,
                created_by_user_id: None,
            })
            .await?;
        Ok(Some(res.job_id))
    }
}

pub(crate) async fn load_compiled_ruleset_from_db<C: ConnectionTrait>(
    conn: &C,
) -> Result<CompiledRuleset, sea_orm::DbErr> {
    let cfs = custom_formats::Entity::find()
        .order_by_asc(custom_formats::Column::Id)
        .all(conn)
        .await?;
    let rps = release_profiles::Entity::find()
        .order_by_asc(release_profiles::Column::Id)
        .all(conn)
        .await?;
    let rp_tags = release_profile_tags::Entity::find().all(conn).await?;

    let mut rp_tag_map: HashMap<i64, Vec<TagId>> = HashMap::new();
    for join in rp_tags {
        rp_tag_map
            .entry(join.release_profile_id)
            .or_default()
            .push(TagId::new(join.tag_id));
    }

    let domain_cfs: Vec<CustomFormat> = cfs
        .into_iter()
        .map(model_to_domain_custom_format)
        .collect();
    let domain_rps: Vec<ReleaseProfileRule> = rps
        .into_iter()
        .map(|m| {
            let tag_ids = rp_tag_map.remove(&m.id).unwrap_or_default();
            model_to_domain_release_profile(m, tag_ids)
        })
        .collect();

    Ok(CompiledRuleset::compile(&domain_cfs, &domain_rps))
}

pub fn profile_view_to_domain(view: &QualityProfileView) -> QualityProfile {
    QualityProfile {
        id: view.id,
        name: view.name.clone(),
        media_type: view.media_type.as_str().to_string(),
        upgrade_allowed: view.upgrade_allowed,
        cutoff_quality: view.cutoff_quality.clone(),
        min_format_score: view.min_format_score,
        cutoff_format_score: view.cutoff_format_score,
        min_upgrade_increment: view.min_upgrade_increment,
        qualities: view.qualities.clone(),
        format_scores: view.format_scores.clone(),
        source: view.source.clone(),
        external_id: view.external_id.clone(),
        simple_config: if view.mode == ProfileMode::Simple {
            Some(view.simple_config.clone().unwrap_or_default())
        } else {
            None
        },
    }
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    raw.chars().take(max_chars).collect()
}

fn normalize_sync_source_col(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "trash".to_string()
    } else {
        truncate_chars(trimmed, 32)
    }
}

fn disambiguate_sync_name(name: &str, source: &str, max_chars: usize) -> String {
    let suffix = format!(" ({})", truncate_chars(source, 20));
    let prefix_cap = max_chars.saturating_sub(suffix.chars().count());
    format!("{}{}", truncate_chars(name, prefix_cap), suffix)
}

fn normalize_profile_media_type(raw: &str) -> VirtualMediaType {
    match raw.trim().to_ascii_lowercase().as_str() {
        "movie" | "movies" => VirtualMediaType::Movie,
        "series" | "tv" => VirtualMediaType::Series,
        "anime" => VirtualMediaType::Anime,
        _ => VirtualMediaType::Any,
    }
}

fn model_to_definition_view(m: quality_definitions::Model) -> QualityDefinitionView {
    QualityDefinitionView {
        id: QualityDefinitionId::new(m.id),
        quality_name: m.quality_name,
        title: m.title,
        min_mb_per_min: m.min_mb_per_min,
        max_mb_per_min: m.max_mb_per_min,
        preferred_mb_per_min: m.preferred_mb_per_min,
    }
}

fn parse_conditions_json(raw: &str) -> Vec<FormatCondition> {
    serde_json::from_str::<Vec<FormatCondition>>(raw).unwrap_or_default()
}

fn model_to_domain_custom_format(m: custom_formats::Model) -> CustomFormat {
    let conditions = parse_conditions_json(&m.conditions_json);
    let category = categorize_custom_format(&m.name, m.description.as_deref(), &conditions).to_string();
    CustomFormat {
        id: CustomFormatId::new(m.id),
        name: m.name,
        description: m.description,
        category,
        include_when_renaming: m.include_when_renaming,
        conditions,
        source: m.source,
        external_id: m.external_id,
    }
}

fn model_to_custom_format_view(m: custom_formats::Model) -> CustomFormatView {
    let created_at = m.created_at.with_timezone(&Utc);
    let updated_at = m.updated_at.with_timezone(&Utc);
    let domain_cf = model_to_domain_custom_format(m);
    let compiled = CompiledRuleset::from_custom_formats(std::slice::from_ref(&domain_cf));
    CustomFormatView {
        id: domain_cf.id,
        name: domain_cf.name,
        description: domain_cf.description,
        category: domain_cf.category,
        include_when_renaming: domain_cf.include_when_renaming,
        conditions: domain_cf.conditions,
        source: domain_cf.source,
        external_id: domain_cf.external_id,
        compile_warnings: compiled.warnings,
        created_at,
        updated_at,
    }
}

fn parse_string_vec_json(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn model_to_domain_release_profile(
    m: release_profiles::Model,
    tag_ids: Vec<TagId>,
) -> ReleaseProfileRule {
    ReleaseProfileRule {
        id: ReleaseProfileId::new(m.id),
        name: m.name,
        enabled: m.enabled,
        required: parse_string_vec_json(&m.required_json),
        ignored: parse_string_vec_json(&m.ignored_json),
        indexer_id: m.indexer_id.map(IndexerId::new),
        tag_ids,
    }
}

fn model_to_sync_source_view(m: profile_sync_sources::Model) -> ProfileSyncSourceView {
    ProfileSyncSourceView {
        id: ProfileSyncSourceId::new(m.id),
        name: m.name,
        kind: m.kind,
        repo_url: m.repo_url,
        branch: m.branch,
        media_type: m.media_type,
        enabled: m.enabled,
        last_synced_at: m.last_synced_at.map(|ts| ts.with_timezone(&Utc)),
        last_status: m.last_status,
        last_error: m.last_error,
        created_at: m.created_at.with_timezone(&Utc),
        updated_at: m.updated_at.with_timezone(&Utc),
    }
}

async fn hydrate_profiles(
    conn: &DatabaseConnection,
    rows: Vec<quality_profiles::Model>,
) -> Result<Vec<QualityProfileView>, CoreError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let item_rows = quality_profile_items::Entity::find()
        .filter(quality_profile_items::Column::QualityProfileId.is_in(ids.clone()))
        .order_by_asc(quality_profile_items::Column::QualityProfileId)
        .order_by_asc(quality_profile_items::Column::Position)
        .all(conn)
        .await?;
    let score_rows = quality_profile_format_scores::Entity::find()
        .filter(quality_profile_format_scores::Column::QualityProfileId.is_in(ids))
        .all(conn)
        .await?;

    let mut items_map: HashMap<i64, Vec<QualityTierConfig>> = HashMap::new();
    for item in item_rows {
        items_map
            .entry(item.quality_profile_id)
            .or_default()
            .push(QualityTierConfig {
                name: item.quality_name,
                allowed: item.allowed,
                min_mb_per_min: item.min_mb_per_min,
                max_mb_per_min: item.max_mb_per_min,
                group: item.group_name,
            });
    }

    let mut scores_map: HashMap<i64, BTreeMap<CustomFormatId, i32>> = HashMap::new();
    for score in score_rows {
        scores_map
            .entry(score.quality_profile_id)
            .or_default()
            .insert(CustomFormatId::new(score.custom_format_id), score.score);
    }

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let qualities = items_map.remove(&row.id).unwrap_or_default();
        let format_scores = scores_map.remove(&row.id).unwrap_or_default();
        let media_type = row
            .media_type
            .parse::<VirtualMediaType>()
            .unwrap_or(VirtualMediaType::Any);
        let mode = row
            .mode
            .parse::<ProfileMode>()
            .unwrap_or(ProfileMode::Advanced);
        let simple_config = if mode == ProfileMode::Simple {
            row.simple_config_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<SimpleProfileConfig>(s).ok())
        } else {
            None
        };
        out.push(QualityProfileView {
            id: QualityProfileId::new(row.id),
            name: row.name,
            media_type,
            mode,
            upgrade_allowed: row.upgrade_allowed,
            cutoff_quality: row.cutoff_quality,
            min_format_score: row.min_format_score,
            cutoff_format_score: row.cutoff_format_score,
            min_upgrade_increment: row.min_upgrade_increment,
            qualities,
            format_scores,
            simple_config,
            source: row.source,
            external_id: row.external_id,
            created_at: row.created_at.with_timezone(&Utc),
            updated_at: row.updated_at.with_timezone(&Utc),
        });
    }
    Ok(out)
}

async fn hydrate_release_profiles(
    conn: &DatabaseConnection,
    rows: Vec<release_profiles::Model>,
) -> Result<Vec<ReleaseProfileView>, CoreError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let tag_rows = release_profile_tags::Entity::find()
        .filter(release_profile_tags::Column::ReleaseProfileId.is_in(ids))
        .all(conn)
        .await?;
    let mut tag_map: HashMap<i64, Vec<TagId>> = HashMap::new();
    for tr in tag_rows {
        tag_map
            .entry(tr.release_profile_id)
            .or_default()
            .push(TagId::new(tr.tag_id));
    }

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut tag_ids = tag_map.remove(&row.id).unwrap_or_default();
        tag_ids.sort_by_key(|t| t.as_i64());
        let created_at = row.created_at.with_timezone(&Utc);
        let updated_at = row.updated_at.with_timezone(&Utc);
        let domain_rule = model_to_domain_release_profile(row, tag_ids);
        let compiled = CompiledRuleset::from_release_profiles(std::slice::from_ref(&domain_rule));
        out.push(ReleaseProfileView {
            id: domain_rule.id,
            name: domain_rule.name,
            enabled: domain_rule.enabled,
            required: domain_rule.required,
            ignored: domain_rule.ignored,
            indexer_id: domain_rule.indexer_id,
            tag_ids: domain_rule.tag_ids,
            compile_warnings: compiled.warnings,
            created_at,
            updated_at,
        });
    }
    Ok(out)
}

async fn hydrate_delay_profiles(
    conn: &DatabaseConnection,
    rows: Vec<delay_profiles::Model>,
) -> Result<Vec<DelayProfileView>, CoreError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let tag_rows = delay_profile_tags::Entity::find()
        .filter(delay_profile_tags::Column::DelayProfileId.is_in(ids))
        .all(conn)
        .await?;
    let mut tag_map: HashMap<i64, Vec<TagId>> = HashMap::new();
    for tr in tag_rows {
        tag_map
            .entry(tr.delay_profile_id)
            .or_default()
            .push(TagId::new(tr.tag_id));
    }

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut tag_ids = tag_map.remove(&row.id).unwrap_or_default();
        tag_ids.sort_by_key(|t| t.as_i64());
        let preferred_protocol =
            PreferredProtocol::parse(&row.preferred_protocol).unwrap_or(PreferredProtocol::Usenet);
        out.push(DelayProfileView {
            id: DelayProfileId::new(row.id),
            name: row.name,
            priority: row.priority,
            enabled: row.enabled,
            is_default: row.is_default,
            preferred_protocol,
            usenet_delay_mins: row.usenet_delay_mins,
            torrent_delay_mins: row.torrent_delay_mins,
            fallback_protocol_delay_mins: row.fallback_protocol_delay_mins,
            min_usenet_age_mins: row.min_usenet_age_mins,
            bypass_if_highest_quality: row.bypass_if_highest_quality,
            bypass_if_above_cf_score: row.bypass_if_above_cf_score,
            tag_ids,
            created_at: row.created_at.with_timezone(&Utc),
            updated_at: row.updated_at.with_timezone(&Utc),
        });
    }
    Ok(out)
}

fn validate_profile_input(
    mut input: SaveQualityProfileInput,
) -> Result<SaveQualityProfileInput, CoreError> {
    input.name = input.name.trim().to_string();
    if input.name.is_empty() || input.name.len() > 128 {
        return Err(CoreError::validation(
            "Quality profile name must be between 1 and 128 characters",
            Some("name"),
        ));
    }
    input.cutoff_quality = input.cutoff_quality.trim().to_string();
    if input.cutoff_quality.is_empty() || input.cutoff_quality.len() > 64 {
        return Err(CoreError::validation(
            "cutoff_quality must be between 1 and 64 characters",
            Some("cutoff_quality"),
        ));
    }
    if input.min_upgrade_increment < 1 {
        return Err(CoreError::validation(
            "min_upgrade_increment must be at least 1",
            Some("min_upgrade_increment"),
        ));
    }

    let mut seen_tiers = BTreeSet::new();
    let mut clean_qualities = Vec::with_capacity(input.qualities.len());
    for mut tier in input.qualities {
        tier.name = tier.name.trim().to_string();
        if tier.name.is_empty() || tier.name.len() > 64 {
            return Err(CoreError::validation(
                "Quality tier name must be between 1 and 64 characters",
                Some("qualities"),
            ));
        }
        if !seen_tiers.insert(tier.name.to_ascii_lowercase()) {
            return Err(CoreError::validation(
                format!("Duplicate quality tier '{}'", tier.name),
                Some("qualities"),
            ));
        }
        if let Some(min) = tier.min_mb_per_min
            && (!min.is_finite() || min < 0.0)
        {
            return Err(CoreError::validation(
                "Quality tier min_mb_per_min must be finite and >= 0",
                Some("qualities"),
            ));
        }
        if let Some(max) = tier.max_mb_per_min {
            if !max.is_finite() || max < 0.0 {
                return Err(CoreError::validation(
                    "Quality tier max_mb_per_min must be finite and >= 0",
                    Some("qualities"),
                ));
            }
            if let Some(min) = tier.min_mb_per_min
                && max < min
            {
                return Err(CoreError::validation(
                    "Quality tier max_mb_per_min must be >= min_mb_per_min",
                    Some("qualities"),
                ));
            }
        }
        tier.group = tier
            .group
            .as_deref()
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .map(|g| {
                if g.len() > 64 {
                    Err(CoreError::validation(
                        "Quality group name must not exceed 64 characters",
                        Some("qualities"),
                    ))
                } else {
                    Ok(g.to_string())
                }
            })
            .transpose()?;
        clean_qualities.push(tier);
    }
    input.qualities = clean_qualities;

    if effective_quality_rank(&input.qualities, &input.cutoff_quality).is_none() {
        return Err(CoreError::validation(
            "cutoff_quality must match one of the configured quality tiers or groups",
            Some("cutoff_quality"),
        ));
    }

    if input.mode == ProfileMode::Simple {
        apply_simple_stage_groups(input.media_type.as_str(), &mut input.qualities);
        let cfg = input.simple_config.get_or_insert_with(SimpleProfileConfig::default);
        cfg.enabled = true;
        validate_simple_config(cfg)?;
    } else {
        input.simple_config = None;
    }

    Ok(input)
}

fn validate_simple_config(cfg: &SimpleProfileConfig) -> Result<(), CoreError> {
    if !matches!(
        cfg.codec.trim().to_ascii_lowercase().as_str(),
        "any" | "h264" | "h265" | "h264_only"
    ) {
        return Err(CoreError::validation(
            "simple_config.codec must be 'any', 'h264', 'h265', or 'h264_only'",
            Some("simple_config.codec"),
        ));
    }
    if !matches!(
        cfg.language.trim().to_ascii_lowercase().as_str(),
        "english_prefer" | "english_only" | "original" | "any"
    ) {
        return Err(CoreError::validation(
            "simple_config.language must be 'english_prefer', 'english_only', 'original', or 'any'",
            Some("simple_config.language"),
        ));
    }
    if let Some(ref preset) = cfg.anime_preset
        && !preset.trim().is_empty()
        && !matches!(
            preset.trim().to_ascii_lowercase().as_str(),
            "subbed_fast" | "dual_audio" | "archival_bd"
        )
    {
        return Err(CoreError::validation(
            "simple_config.anime_preset must be 'subbed_fast', 'dual_audio', or 'archival_bd'",
            Some("simple_config.anime_preset"),
        ));
    }
    Ok(())
}

fn serialize_simple_config(
    cfg: Option<&SimpleProfileConfig>,
) -> Result<Option<String>, CoreError> {
    cfg.map(serde_json::to_string)
        .transpose()
        .map_err(|e| CoreError::Internal(e.into()))
}

fn sanitize_tiers(raw: Vec<QualityTierConfig>) -> Vec<QualityTierConfig> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for mut tier in raw {
        tier.name = tier.name.trim().to_string();
        if tier.name.is_empty() || !seen.insert(tier.name.to_ascii_lowercase()) {
            continue;
        }
        tier.min_mb_per_min = tier.min_mb_per_min.filter(|v| v.is_finite() && *v >= 0.0);
        tier.max_mb_per_min = tier.max_mb_per_min.filter(|v| v.is_finite() && *v >= 0.0);
        if let (Some(mn), Some(mx)) = (tier.min_mb_per_min, tier.max_mb_per_min)
            && mx < mn
        {
            tier.max_mb_per_min = None;
        }
        tier.group = tier
            .group
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect());
        out.push(tier);
    }
    out
}

fn validate_custom_format_input(
    mut input: SaveCustomFormatInput,
) -> Result<SaveCustomFormatInput, CoreError> {
    input.name = input.name.trim().to_string();
    if input.name.is_empty() || input.name.len() > 128 {
        return Err(CoreError::validation(
            "Custom format name must be between 1 and 128 characters",
            Some("name"),
        ));
    }
    input.description = input
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    for cond in &mut input.conditions {
        cond.name = cond.name.trim().to_string();
        cond.condition_type = cond.condition_type.trim().to_string();
        cond.pattern = cond.pattern.trim().to_string();
        if cond.condition_type.is_empty() {
            return Err(CoreError::validation(
                "Custom format condition_type cannot be empty",
                Some("conditions"),
            ));
        }
        if cond.pattern.is_empty() {
            return Err(CoreError::validation(
                "Custom format condition pattern cannot be empty",
                Some("conditions"),
            ));
        }
    }
    Ok(input)
}

fn validate_release_profile_input(
    mut input: SaveReleaseProfileInput,
) -> Result<SaveReleaseProfileInput, CoreError> {
    input.name = input.name.trim().to_string();
    if input.name.is_empty() || input.name.len() > 128 {
        return Err(CoreError::validation(
            "Release profile name must be between 1 and 128 characters",
            Some("name"),
        ));
    }
    input.required = rp_domain::normalize_terms(&input.required);
    input.ignored = rp_domain::normalize_terms(&input.ignored);
    for term in input.required.iter().chain(input.ignored.iter()) {
        rp_domain::validate_term(term)
            .map_err(|msg| CoreError::validation(msg, Some("required")))?;
    }
    input.tag_ids = dedup_tag_ids(input.tag_ids);
    Ok(input)
}

fn validate_delay_profile_input(
    mut input: SaveDelayProfileInput,
) -> Result<SaveDelayProfileInput, CoreError> {
    input.name = input.name.trim().to_string();
    if input.name.is_empty() || input.name.len() > 128 {
        return Err(CoreError::validation(
            "Delay profile name must be between 1 and 128 characters",
            Some("name"),
        ));
    }
    for (val, field) in [
        (input.usenet_delay_mins, "usenet_delay_mins"),
        (input.torrent_delay_mins, "torrent_delay_mins"),
        (input.fallback_protocol_delay_mins, "fallback_protocol_delay_mins"),
        (input.min_usenet_age_mins, "min_usenet_age_mins"),
    ] {
        if !(0..=MAX_DELAY_MINS).contains(&val) {
            return Err(CoreError::validation(
                format!("{field} must be between 0 and {MAX_DELAY_MINS} minutes"),
                Some(field),
            ));
        }
    }
    input.tag_ids = dedup_tag_ids(input.tag_ids);
    Ok(input)
}

fn validate_sync_source_input(
    mut input: SaveProfileSyncSourceInput,
) -> Result<SaveProfileSyncSourceInput, CoreError> {
    input.name = input.name.trim().to_string();
    if input.name.is_empty() || input.name.len() > 128 {
        return Err(CoreError::validation(
            "Sync source name must be between 1 and 128 characters",
            Some("name"),
        ));
    }
    let kind = CatalogKind::parse(&input.kind)
        .map_err(|e| CoreError::validation(e.to_string(), Some("kind")))?;
    input.kind = kind.as_str().to_string();

    let trimmed_url = input.repo_url.trim();
    if trimmed_url.is_empty() || trimmed_url.len() > 512 {
        return Err(CoreError::validation(
            "repo_url must be between 1 and 512 characters",
            Some("repo_url"),
        ));
    }
    input.repo_url = validate_base_url(trimmed_url, trimmed_url)
        .map_err(|e| CoreError::validation(e.to_string(), Some("repo_url")))?;
    if input.repo_url.len() > 512 {
        return Err(CoreError::validation(
            "Normalized repo_url exceeds 512 characters",
            Some("repo_url"),
        ));
    }

    input.branch = input.branch.trim().to_string();
    if input.branch.is_empty() || input.branch.len() > 64 {
        return Err(CoreError::validation(
            "branch must be between 1 and 64 characters",
            Some("branch"),
        ));
    }

    let media = match input.media_type.trim().to_ascii_lowercase().as_str() {
        "movie" | "movies" => "movie",
        "series" | "tv" => "series",
        "anime" => "anime",
        _ => {
            return Err(CoreError::validation(
                "media_type must be 'movie', 'series', or 'anime'",
                Some("media_type"),
            ));
        }
    };
    input.media_type = media.to_string();
    Ok(input)
}

fn dedup_tag_ids(raw: Vec<TagId>) -> Vec<TagId> {
    raw.into_iter()
        .map(TagId::as_i64)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(TagId::new)
        .collect()
}

async fn verify_tags_exist(tx: &DatabaseTransaction, tag_ids: &[TagId]) -> Result<(), CoreError> {
    if tag_ids.is_empty() {
        return Ok(());
    }
    let raw: Vec<i64> = tag_ids.iter().map(|t| t.as_i64()).collect();
    let count = tags::Entity::find()
        .filter(tags::Column::Id.is_in(raw.clone()))
        .all(tx)
        .await?
        .len();
    if count != raw.len() {
        return Err(CoreError::validation(
            "One or more referenced tag IDs do not exist",
            Some("tag_ids"),
        ));
    }
    Ok(())
}

async fn verify_custom_formats_exist(
    tx: &DatabaseTransaction,
    scores: &BTreeMap<CustomFormatId, i32>,
) -> Result<(), CoreError> {
    if scores.is_empty() {
        return Ok(());
    }
    let raw: Vec<i64> = scores.keys().map(|id| id.as_i64()).collect();
    let found = custom_formats::Entity::find()
        .filter(custom_formats::Column::Id.is_in(raw.clone()))
        .all(tx)
        .await?
        .len();
    if found != raw.len() {
        return Err(CoreError::validation(
            "One or more referenced custom_format_id entries do not exist",
            Some("format_scores"),
        ));
    }
    Ok(())
}

async fn replace_profile_children(
    tx: &DatabaseTransaction,
    profile_id: i64,
    qualities: &[QualityTierConfig],
    scores: &BTreeMap<CustomFormatId, i32>,
) -> Result<(), CoreError> {
    quality_profile_items::Entity::delete_many()
        .filter(quality_profile_items::Column::QualityProfileId.eq(profile_id))
        .exec(tx)
        .await?;
    for (idx, q) in qualities.iter().enumerate() {
        quality_profile_items::ActiveModel {
            quality_profile_id: Set(profile_id),
            position: Set(i32::try_from(idx).unwrap_or(i32::MAX)),
            quality_name: Set(q.name.clone()),
            group_name: Set(q.group.clone()),
            allowed: Set(q.allowed),
            min_mb_per_min: Set(q.min_mb_per_min),
            max_mb_per_min: Set(q.max_mb_per_min),
            ..Default::default()
        }
        .insert(tx)
        .await?;
    }

    quality_profile_format_scores::Entity::delete_many()
        .filter(quality_profile_format_scores::Column::QualityProfileId.eq(profile_id))
        .exec(tx)
        .await?;
    for (cf_id, score) in scores {
        quality_profile_format_scores::ActiveModel {
            quality_profile_id: Set(profile_id),
            custom_format_id: Set(cf_id.as_i64()),
            score: Set(*score),
        }
        .insert(tx)
        .await?;
    }
    Ok(())
}

async fn profiles_using_custom_format(
    tx: &DatabaseTransaction,
    cf_id: i64,
) -> Result<Vec<QualityProfileId>, CoreError> {
    let rows = quality_profile_format_scores::Entity::find()
        .filter(quality_profile_format_scores::Column::CustomFormatId.eq(cf_id))
        .all(tx)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| QualityProfileId::new(r.quality_profile_id))
        .collect())
}

async fn clear_default_delay_profile(
    tx: &DatabaseTransaction,
    except_id: Option<i64>,
) -> Result<(), CoreError> {
    let mut query = delay_profiles::Entity::update_many()
        .col_expr(delay_profiles::Column::IsDefault, Expr::value(false))
        .filter(delay_profiles::Column::IsDefault.eq(true));
    if let Some(eid) = except_id {
        query = query.filter(delay_profiles::Column::Id.ne(eid));
    }
    query.exec(tx).await?;
    Ok(())
}

// Re-export TransactionTrait usage check cleanly if needed; suppress unused if not directly called.
#[allow(dead_code)]
fn _assert_tx_trait<T: TransactionTrait>(_t: &T) {}

/// Scheduled and on-demand job handler for `profile_sync` (TRaSH Guides / Profilarr).
pub struct ProfileSyncJobHandler;

#[async_trait]
impl JobHandler for ProfileSyncJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<serde_json::Value>, anyhow::Error> {
        let single_id = ctx
            .payload
            .get("sync_source_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok()));

        let all_sources = ctx.runtime.quality.list_sync_sources().await?;
        let targets: Vec<ProfileSyncSourceView> = if let Some(id) = single_id {
            all_sources
                .into_iter()
                .filter(|s| s.id.as_i64() == id)
                .collect()
        } else {
            all_sources.into_iter().filter(|s| s.enabled).collect()
        };

        if targets.is_empty() {
            return Ok(Some(json!({
                "sources_synced": 0,
                "message": "No enabled profile sync sources to sync",
            })));
        }

        let client = QualitySyncClient::new(ctx.runtime.http_factory.clone())
            .with_resilience(ctx.runtime.http_resilience.clone());
        let total = i32::try_from(targets.len()).unwrap_or(i32::MAX);
        let mut synced = 0usize;
        let mut formats_total = 0usize;
        let mut profiles_total = 0usize;
        let mut errors: Vec<String> = Vec::new();

        for (idx, src) in targets.into_iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                anyhow::bail!("Profile sync cancelled");
            }
            let cur = i32::try_from(idx).unwrap_or(i32::MAX);
            let _ = ctx
                .report_progress(cur, total, Some(format!("Syncing profile source '{}'", src.name)))
                .await;

            // Fetch all catalog entries for this source, then fetch and apply the sync bundle.
            let entries_res = client
                .list_catalog_profiles(&src.kind, &src.repo_url, &src.branch, &src.media_type)
                .await;
            match entries_res {
                Ok(entries) => {
                    let urls: Vec<String> = entries.into_iter().map(|e| e.download_url).collect();
                    match client
                        .fetch_sync_bundle(
                            &src.kind,
                            &src.repo_url,
                            &src.branch,
                            &src.media_type,
                            &urls,
                            None,
                        )
                        .await
                    {
                        Ok(bundle) => match ctx
                            .runtime
                            .quality
                            .apply_sync_bundle(Some(src.id), &bundle)
                            .await
                        {
                            Ok(summary) => {
                                synced += 1;
                                formats_total += summary.custom_formats_upserted;
                                profiles_total += summary.profiles_upserted;
                                tracing::info!(
                                    source_id = %src.id,
                                    source = %src.name,
                                    formats = summary.custom_formats_upserted,
                                    profiles = summary.profiles_upserted,
                                    "synced profile source"
                                );
                            }
                            Err(err) => {
                                tracing::warn!(source = %src.name, error = %err, "failed applying sync bundle");
                                errors.push(format!("{}: {err}", src.name));
                            }
                        },
                        Err(err) => {
                            tracing::warn!(source = %src.name, error = %err, "failed fetching sync bundle");
                            errors.push(format!("{}: {err}", src.name));
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(source = %src.name, error = %err, "failed listing sync source catalog");
                    errors.push(format!("{}: {err}", src.name));
                }
            }
        }

        let _ = ctx
            .report_progress(
                total,
                total,
                Some(format!(
                    "Profile sync finished ({synced} source(s), {formats_total} format(s), {profiles_total} profile(s))"
                )),
            )
            .await;

        if synced == 0 && !errors.is_empty() {
            anyhow::bail!("Profile sync failed: {}", errors.join("; "));
        }

        Ok(Some(json!({
            "sources_synced": synced,
            "custom_formats_upserted": formats_total,
            "profiles_upserted": profiles_total,
            "errors": errors,
            "message": format!("Synced {synced} profile source(s)"),
        })))
    }
}
