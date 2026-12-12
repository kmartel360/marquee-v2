use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, Utc};
use marquee_db::entities::{
    custom_formats, profile_sync_sources, quality_profile_format_scores, quality_profiles,
};
use marquee_domain::{
    CustomFormatId, ProfileMode, ProfileSyncSourceId, QualityProfileId, VirtualMediaType,
};
use marquee_integrations::quality_sync::{
    ParsedRawPayload, QualitySyncClient, QualitySyncResult, SyncedCustomFormat,
    SyncedQualityProfile,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, Set,
};
use serde_json::json;

use super::QualityService;
use super::profiles::replace_profile_children;
use super::types::{ProfileSyncSourceView, SaveProfileSyncSourceInput, SyncApplySummary};
use super::validation::{sanitize_tiers, validate_sync_source_input};
use crate::error::CoreError;
use crate::jobs::{JobContext, JobHandler};

impl QualityService {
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
                    let (cf_upserted, touched_cf_ids, ext_id_to_cf_id) =
                        upsert_synced_custom_formats_in_tx(tx, bundle.custom_formats, now).await?;
                    let profile_ids =
                        upsert_synced_profiles_in_tx(tx, bundle.profiles, &ext_id_to_cf_id, now)
                            .await?;
                    let recompute_ids =
                        collect_recompute_profile_ids_in_tx(tx, &profile_ids, &touched_cf_ids)
                            .await?;
                    if let Some(src_id) = source_id {
                        record_sync_source_outcome_in_tx(tx, src_id, &bundle.warnings, now).await?;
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
}

async fn upsert_synced_custom_formats_in_tx(
    tx: &DatabaseTransaction,
    incoming: Vec<SyncedCustomFormat>,
    now: DateTime<FixedOffset>,
) -> Result<(usize, Vec<i64>, HashMap<String, i64>), CoreError> {
    let mut ext_id_to_cf_id: HashMap<String, i64> = HashMap::new();
    let existing_cfs = custom_formats::Entity::find().all(tx).await?;
    let mut cf_by_source_ext: HashMap<(String, String), custom_formats::Model> = HashMap::new();
    let mut cf_by_source_name: HashMap<(String, String), custom_formats::Model> = HashMap::new();
    let mut cf_names_in_use: HashSet<String> = HashSet::new();
    for row in existing_cfs {
        cf_names_in_use.insert(row.name.clone());
        if let Some(ref ext) = row.external_id {
            ext_id_to_cf_id.insert(format!("{}:{}", row.source, ext), row.id);
            ext_id_to_cf_id.entry(ext.clone()).or_insert(row.id);
            cf_by_source_ext.insert((row.source.clone(), ext.clone()), row.clone());
        }
        cf_by_source_name.insert((row.source.clone(), row.name.clone()), row);
    }

    let mut cf_upserted = 0usize;
    let mut touched_cf_ids: Vec<i64> = Vec::new();
    for cf in incoming {
        let raw_name = cf.name.trim();
        if raw_name.is_empty() {
            continue;
        }
        let name = truncate_chars(raw_name, 128);
        let source = normalize_sync_source_col(&cf.source);
        let cond_json =
            serde_json::to_string(&cf.conditions).map_err(|e| CoreError::Internal(e.into()))?;
        let ext_opt = (!cf.external_id.trim().is_empty())
            .then(|| truncate_chars(cf.external_id.trim(), 128));

        let matched = ext_opt
            .as_ref()
            .and_then(|ext| cf_by_source_ext.get(&(source.clone(), ext.clone())).cloned())
            .or_else(|| cf_by_source_name.get(&(source.clone(), name.clone())).cloned());

        let (cf_id, saved_model) = if let Some(existing) = matched {
            let mut effective_name = name.clone();
            if effective_name != existing.name && cf_names_in_use.contains(&effective_name) {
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
                let candidate = disambiguate_sync_name(&name, &source, 128);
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

        cf_by_source_name.insert((source.clone(), saved_model.name.clone()), saved_model.clone());
        if let Some(ext) = ext_opt {
            ext_id_to_cf_id.insert(format!("{source}:{ext}"), cf_id);
            ext_id_to_cf_id.insert(ext.clone(), cf_id);
            cf_by_source_ext.insert((source, ext), saved_model);
        }
        touched_cf_ids.push(cf_id);
        cf_upserted += 1;
    }

    Ok((cf_upserted, touched_cf_ids, ext_id_to_cf_id))
}

async fn upsert_synced_profiles_in_tx(
    tx: &DatabaseTransaction,
    incoming: Vec<SyncedQualityProfile>,
    ext_id_to_cf_id: &HashMap<String, i64>,
    now: DateTime<FixedOffset>,
) -> Result<Vec<QualityProfileId>, CoreError> {
    let existing_profiles = quality_profiles::Entity::find().all(tx).await?;
    let mut prof_by_source_ext: HashMap<(String, String), quality_profiles::Model> = HashMap::new();
    let mut prof_by_source_name: HashMap<(String, String), quality_profiles::Model> =
        HashMap::new();
    let mut prof_names_in_use: HashSet<String> = HashSet::new();
    for row in existing_profiles {
        prof_names_in_use.insert(row.name.clone());
        if let Some(ref ext) = row.external_id {
            prof_by_source_ext.insert((row.source.clone(), ext.clone()), row.clone());
        }
        prof_by_source_name.insert((row.source.clone(), row.name.clone()), row);
    }

    let mut profile_ids = Vec::with_capacity(incoming.len());
    for prof in incoming {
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
            .and_then(|ext| prof_by_source_ext.get(&(source.clone(), ext.clone())).cloned())
            .or_else(|| prof_by_source_name.get(&(source.clone(), name.clone())).cloned());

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
            if effective_name != existing.name && prof_names_in_use.contains(&effective_name) {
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
                let candidate = disambiguate_sync_name(&name, &source, 128);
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

        prof_by_source_name.insert((source.clone(), saved_prof.name.clone()), saved_prof.clone());
        if let Some(ext) = ext_opt {
            prof_by_source_ext.insert((source, ext), saved_prof);
        }

        replace_profile_children(tx, profile_id, &clean_qualities, &clean_scores).await?;
        profile_ids.push(QualityProfileId::new(profile_id));
    }

    Ok(profile_ids)
}

async fn collect_recompute_profile_ids_in_tx(
    tx: &DatabaseTransaction,
    profile_ids: &[QualityProfileId],
    touched_cf_ids: &[i64],
) -> Result<Vec<QualityProfileId>, CoreError> {
    let mut recompute_set: BTreeSet<i64> = profile_ids.iter().map(|p| p.as_i64()).collect();
    if !touched_cf_ids.is_empty() {
        let ref_rows = quality_profile_format_scores::Entity::find()
            .filter(
                quality_profile_format_scores::Column::CustomFormatId
                    .is_in(touched_cf_ids.iter().copied()),
            )
            .all(tx)
            .await?;
        for row in ref_rows {
            recompute_set.insert(row.quality_profile_id);
        }
    }
    Ok(recompute_set
        .into_iter()
        .map(QualityProfileId::new)
        .collect())
}

async fn record_sync_source_outcome_in_tx(
    tx: &DatabaseTransaction,
    src_id: ProfileSyncSourceId,
    warnings: &[String],
    now: DateTime<FixedOffset>,
) -> Result<(), CoreError> {
    if let Some(src) = profile_sync_sources::Entity::find_by_id(src_id.as_i64())
        .one(tx)
        .await?
    {
        let mut active: profile_sync_sources::ActiveModel = src.into();
        active.last_synced_at = Set(Some(now));
        active.last_status = Set(Some(
            if warnings.is_empty() { "ok" } else { "warning" }.to_string(),
        ));
        active.last_error = Set(if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("; "))
        });
        active.updated_at = Set(now);
        active.update(tx).await?;
    }
    Ok(())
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
                .report_progress(
                    cur,
                    total,
                    Some(format!("Syncing profile source '{}'", src.name)),
                )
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
