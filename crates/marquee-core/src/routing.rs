use std::collections::{BTreeSet, HashMap};
use std::str::FromStr;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use marquee_db::DbPools;
use marquee_db::entities::{
    genres, libraries, library_routing_rule_genres, library_routing_rule_profiles,
    library_routing_rule_tags, library_routing_rules, media_item_genres, media_items,
    quality_profiles, root_folders, tags, version_target_tags, version_targets,
};
use marquee_domain::{
    CollisionAssessment, CollisionLevel, GenreId, HdrMatchMode, ImportConflictPolicy, LibraryId,
    MediaItemId, MediaType, QualityProfileId, RootFolderId, RoutingConditions, RoutingEvalContext,
    RoutingEvaluationResult, RoutingMode, RoutingRuleId, RoutingRuleSpec, RoutingStage,
    SiblingTargetInfo, TagId, VersionFolderLayout, VersionTargetId, assess_target_collision,
    compile_edition_regex, evaluate_routing_rules, profile_strict_resolutions,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder, Set,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config_store::ConfigStore;
use crate::error::{CoreError, is_unique_violation};
use crate::jobs::{JobContext, JobHandler};
use crate::quality::QualityService;
use crate::targets::{MoveCollisionAction, MoveTargetRequest};

pub const CONFIG_KEY_VERSIONS_SETTINGS: &str = "versions.settings";
pub const JOB_ROUTING_RECONCILE_APPLY: &str = "routing_reconcile_apply";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VersionsSettings {
    #[serde(default = "default_folder_layout")]
    pub folder_layout: VersionFolderLayout,
    #[serde(default = "default_true")]
    pub default_label_from_library: bool,
}

fn default_folder_layout() -> VersionFolderLayout {
    VersionFolderLayout::SharedFolder
}

fn default_true() -> bool {
    true
}

impl Default for VersionsSettings {
    fn default() -> Self {
        Self {
            folder_layout: VersionFolderLayout::SharedFolder,
            default_label_from_library: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ScalarConditionsJson {
    #[serde(default)]
    resolutions: Vec<String>,
    #[serde(default = "default_hdr_mode")]
    hdr_mode: HdrMatchMode,
    #[serde(default)]
    hdr_formats: Vec<String>,
    #[serde(default)]
    content_ratings: Vec<String>,
    #[serde(default)]
    original_languages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    edition_regex: Option<String>,
}

fn default_hdr_mode() -> HdrMatchMode {
    HdrMatchMode::Any
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingRuleView {
    pub id: RoutingRuleId,
    pub name: String,
    pub priority: i32,
    pub enabled: bool,
    pub media_type: MediaType,
    pub target_library_id: LibraryId,
    pub target_library_name: String,
    pub target_root_folder_id: RootFolderId,
    pub target_root_folder_path: String,
    pub default_label: Option<String>,
    pub conditions: RoutingConditions,
    pub relocate_on_import: bool,
    pub auto_move_on_retag: bool,
    pub import_conflict_policy: ImportConflictPolicy,
    pub apply_to_unified_arr: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl RoutingRuleView {
    pub fn to_spec(&self) -> RoutingRuleSpec {
        RoutingRuleSpec {
            id: self.id,
            name: self.name.clone(),
            priority: self.priority,
            enabled: self.enabled,
            media_type: self.media_type,
            target_library_id: self.target_library_id,
            target_root_folder_id: self.target_root_folder_id,
            default_label: self.default_label.clone(),
            conditions: self.conditions.clone(),
            relocate_on_import: self.relocate_on_import,
            auto_move_on_retag: self.auto_move_on_retag,
            import_conflict_policy: self.import_conflict_policy,
            apply_to_unified_arr: self.apply_to_unified_arr,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CreateRoutingRuleInput {
    pub name: String,
    pub priority: Option<i32>,
    pub enabled: bool,
    pub media_type: MediaType,
    pub target_library_id: LibraryId,
    pub target_root_folder_id: RootFolderId,
    pub default_label: Option<String>,
    pub conditions: RoutingConditions,
    pub relocate_on_import: bool,
    pub auto_move_on_retag: bool,
    pub import_conflict_policy: ImportConflictPolicy,
    pub apply_to_unified_arr: bool,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateRoutingRuleInput {
    pub name: Option<String>,
    pub priority: Option<i32>,
    pub enabled: Option<bool>,
    pub media_type: Option<MediaType>,
    pub target_library_id: Option<LibraryId>,
    pub target_root_folder_id: Option<RootFolderId>,
    pub default_label: Option<Option<String>>,
    pub conditions: Option<RoutingConditions>,
    pub relocate_on_import: Option<bool>,
    pub auto_move_on_retag: Option<bool>,
    pub import_conflict_policy: Option<ImportConflictPolicy>,
    pub apply_to_unified_arr: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct EvaluateRoutingInput {
    pub stage: RoutingStage,
    pub media_type: MediaType,
    pub media_item_id: Option<MediaItemId>,
    pub moving_target_id: Option<VersionTargetId>,
    pub tag_ids: Vec<TagId>,
    pub genre_ids: Vec<GenreId>,
    pub quality_profile_id: Option<QualityProfileId>,
    pub has_file: bool,
    pub file_resolution: Option<String>,
    pub file_hdr_format: Option<String>,
    pub content_rating: Option<String>,
    pub original_language: Option<String>,
    pub edition: Option<String>,
    pub proposed_folder_path: Option<String>,
    pub proposed_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluateRoutingOutput {
    pub evaluation: RoutingEvaluationResult,
    pub target_library_name: Option<String>,
    pub target_root_folder_path: Option<String>,
    pub resolved_label: Option<String>,
    pub folder_layout: VersionFolderLayout,
    pub existing_siblings: Vec<SiblingTargetInfo>,
    pub collision: Option<CollisionAssessment>,
}

#[derive(Debug, Clone, Default)]
pub struct ReconcilePreviewFilter {
    pub library_id: Option<LibraryId>,
    pub media_type: Option<MediaType>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReconcileItemPreview {
    pub version_target_id: VersionTargetId,
    pub media_item_id: MediaItemId,
    pub title: String,
    pub year: Option<i32>,
    pub media_type: MediaType,
    pub current_library_id: LibraryId,
    pub current_library_name: String,
    pub current_root_folder_id: RootFolderId,
    pub current_root_folder_path: String,
    pub current_folder_path: String,
    pub current_label: String,
    pub matched_rule_id: RoutingRuleId,
    pub matched_rule_name: String,
    pub dest_library_id: LibraryId,
    pub dest_library_name: String,
    pub dest_root_folder_id: RootFolderId,
    pub dest_root_folder_path: String,
    pub suggested_label: Option<String>,
    pub suggested_folder_path: Option<String>,
    pub file_count: i32,
    pub total_size_bytes: i64,
    pub best_resolution: Option<String>,
    pub best_hdr: Option<String>,
    pub collision: CollisionAssessment,
    pub existing_siblings: Vec<SiblingTargetInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReconcileApplyItem {
    pub version_target_id: VersionTargetId,
    pub dest_library_id: LibraryId,
    pub dest_root_folder_id: RootFolderId,
    #[serde(default)]
    pub dest_folder_path: Option<String>,
    #[serde(default)]
    pub new_label: Option<String>,
    #[serde(default)]
    pub new_edition: Option<Option<String>>,
    #[serde(default)]
    pub new_tag_ids: Option<Vec<TagId>>,
    #[serde(default)]
    pub routed_by_rule_id: Option<RoutingRuleId>,
    #[serde(default)]
    pub collision_action: MoveCollisionAction,
    #[serde(default = "default_true")]
    pub move_files: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReconcileItemError {
    pub version_target_id: VersionTargetId,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ReconcileApplyReport {
    pub moved: usize,
    pub replaced: usize,
    pub skipped: usize,
    pub errors: Vec<ReconcileItemError>,
}

#[derive(Clone)]
pub struct RoutingService {
    db: DbPools,
    config_store: ConfigStore,
    quality: QualityService,
}

impl RoutingService {
    pub fn new(db: DbPools, config_store: ConfigStore, quality: QualityService) -> Self {
        Self {
            db,
            config_store,
            quality,
        }
    }

    pub async fn get_settings(&self) -> Result<VersionsSettings, CoreError> {
        Ok(self
            .config_store
            .get_json::<VersionsSettings>(CONFIG_KEY_VERSIONS_SETTINGS)
            .await?
            .map(|(_, v)| v)
            .unwrap_or_default())
    }

    pub async fn update_settings(
        &self,
        settings: VersionsSettings,
    ) -> Result<VersionsSettings, CoreError> {
        self.config_store
            .set_json(CONFIG_KEY_VERSIONS_SETTINGS, &settings, 1)
            .await?;
        Ok(settings)
    }

    pub async fn list_rules(&self) -> Result<Vec<RoutingRuleView>, CoreError> {
        let conn = self.db.read().conn();
        let rows = library_routing_rules::Entity::find()
            .order_by_asc(library_routing_rules::Column::Priority)
            .order_by_asc(library_routing_rules::Column::Id)
            .all(conn)
            .await?;
        hydrate_rules(conn, rows).await
    }

    pub async fn get_rule(&self, id: RoutingRuleId) -> Result<RoutingRuleView, CoreError> {
        let conn = self.db.read().conn();
        let row = library_routing_rules::Entity::find_by_id(id.as_i64())
            .one(conn)
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Routing rule {} not found", id.as_i64()))
            })?;
        let mut hydrated = hydrate_rules(conn, vec![row]).await?;
        hydrated.pop().ok_or_else(|| {
            CoreError::NotFound(format!("Routing rule {} not found", id.as_i64()))
        })
    }

    pub async fn create_rule(
        &self,
        input: CreateRoutingRuleInput,
    ) -> Result<RoutingRuleView, CoreError> {
        let clean_name = validate_rule_name(&input.name)?;
        let clean_label = validate_optional_label(input.default_label.as_deref())?;
        let clean_conditions = normalize_and_validate_conditions(input.conditions)?;
        let scalar_json = serialize_scalar_conditions(&clean_conditions)?;

        let now = Utc::now().fixed_offset();
        let inserted_id = self
            .db
            .write_tx(|tx| {
                let name = clean_name.clone();
                let default_label = clean_label.clone();
                let conditions = clean_conditions.clone();
                let conditions_json = scalar_json.clone();
                Box::pin(async move {
                    validate_rule_references_tx(
                        tx,
                        input.media_type,
                        input.target_library_id,
                        input.target_root_folder_id,
                        &conditions,
                    )
                    .await?;

                    let priority = match input.priority {
                        Some(p) => p,
                        None => {
                            let existing_count =
                                library_routing_rules::Entity::find().count(tx).await?;
                            ((existing_count as i32) + 1) * 10
                        }
                    };

                    let row = library_routing_rules::ActiveModel {
                        name: Set(name.clone()),
                        priority: Set(priority),
                        enabled: Set(input.enabled),
                        media_type: Set(input.media_type.as_str().to_string()),
                        target_library_id: Set(input.target_library_id.as_i64()),
                        target_root_folder_id: Set(input.target_root_folder_id.as_i64()),
                        default_label: Set(default_label),
                        conditions_json: Set(conditions_json),
                        relocate_on_import: Set(input.relocate_on_import),
                        auto_move_on_retag: Set(input.auto_move_on_retag),
                        import_conflict_policy: Set(input
                            .import_conflict_policy
                            .as_str()
                            .to_string()),
                        apply_to_unified_arr: Set(input.apply_to_unified_arr),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!("Routing rule '{name}' already exists"))
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    replace_rule_joins_tx(tx, row.id, &conditions).await?;
                    Ok::<_, CoreError>(RoutingRuleId::new(row.id))
                })
            })
            .await?;

        self.get_rule(inserted_id).await
    }

    pub async fn update_rule(
        &self,
        id: RoutingRuleId,
        input: UpdateRoutingRuleInput,
    ) -> Result<RoutingRuleView, CoreError> {
        let clean_name = input
            .name
            .as_deref()
            .map(validate_rule_name)
            .transpose()?;
        let clean_label = match input.default_label {
            Some(opt) => Some(validate_optional_label(opt.as_deref())?),
            None => None,
        };
        let clean_conditions = input
            .conditions
            .map(normalize_and_validate_conditions)
            .transpose()?;
        let scalar_json = clean_conditions
            .as_ref()
            .map(serialize_scalar_conditions)
            .transpose()?;

        let now = Utc::now().fixed_offset();
        self.db
            .write_tx(|tx| {
                let name = clean_name.clone();
                let default_label = clean_label.clone();
                let conditions = clean_conditions.clone();
                let conditions_json = scalar_json.clone();
                Box::pin(async move {
                    let Some(existing) =
                        library_routing_rules::Entity::find_by_id(id.as_i64())
                            .one(tx)
                            .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Routing rule {} not found",
                            id.as_i64()
                        )));
                    };

                    let effective_media_type = match input.media_type {
                        Some(mt) => mt,
                        None => MediaType::from_str(&existing.media_type)
                            .unwrap_or(MediaType::Movie),
                    };
                    let effective_lib_id = input
                        .target_library_id
                        .unwrap_or_else(|| LibraryId::new(existing.target_library_id));
                    let effective_rf_id = input
                        .target_root_folder_id
                        .unwrap_or_else(|| RootFolderId::new(existing.target_root_folder_id));

                    let empty_cond = RoutingConditions::default();
                    validate_rule_references_tx(
                        tx,
                        effective_media_type,
                        effective_lib_id,
                        effective_rf_id,
                        conditions.as_ref().unwrap_or(&empty_cond),
                    )
                    .await?;

                    let mut active: library_routing_rules::ActiveModel = existing.into();
                    let err_name = name.clone();
                    if let Some(n) = name {
                        active.name = Set(n);
                    }
                    if let Some(p) = input.priority {
                        active.priority = Set(p);
                    }
                    if let Some(en) = input.enabled {
                        active.enabled = Set(en);
                    }
                    if let Some(mt) = input.media_type {
                        active.media_type = Set(mt.as_str().to_string());
                    }
                    if let Some(lid) = input.target_library_id {
                        active.target_library_id = Set(lid.as_i64());
                    }
                    if let Some(rfid) = input.target_root_folder_id {
                        active.target_root_folder_id = Set(rfid.as_i64());
                    }
                    if let Some(lbl) = default_label {
                        active.default_label = Set(lbl);
                    }
                    if let Some(cj) = conditions_json {
                        active.conditions_json = Set(cj);
                    }
                    if let Some(rel) = input.relocate_on_import {
                        active.relocate_on_import = Set(rel);
                    }
                    if let Some(retag) = input.auto_move_on_retag {
                        active.auto_move_on_retag = Set(retag);
                    }
                    if let Some(pol) = input.import_conflict_policy {
                        active.import_conflict_policy = Set(pol.as_str().to_string());
                    }
                    if let Some(arr) = input.apply_to_unified_arr {
                        active.apply_to_unified_arr = Set(arr);
                    }
                    active.updated_at = Set(now);

                    active.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!(
                                "Routing rule '{}' already exists",
                                err_name.unwrap_or_default()
                            ))
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    if let Some(ref cond) = conditions {
                        replace_rule_joins_tx(tx, id.as_i64(), cond).await?;
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await?;

        self.get_rule(id).await
    }

    pub async fn delete_rule(&self, id: RoutingRuleId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = library_routing_rules::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Routing rule {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    pub async fn reorder_rules(
        &self,
        ordered_ids: Vec<RoutingRuleId>,
    ) -> Result<Vec<RoutingRuleView>, CoreError> {
        let now = Utc::now().fixed_offset();
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let existing = library_routing_rules::Entity::find().all(tx).await?;
                    let existing_map: HashMap<i64, library_routing_rules::Model> =
                        existing.into_iter().map(|r| (r.id, r)).collect();

                    let mut seen = BTreeSet::new();
                    let mut next_priority: i32 = 10;
                    for rid in ordered_ids {
                        let raw = rid.as_i64();
                        if !seen.insert(raw) {
                            continue;
                        }
                        let Some(row) = existing_map.get(&raw).cloned() else {
                            return Err(CoreError::NotFound(format!(
                                "Routing rule {raw} not found"
                            )));
                        };
                        let mut active: library_routing_rules::ActiveModel = row.into();
                        active.priority = Set(next_priority);
                        active.updated_at = Set(now);
                        active.update(tx).await?;
                        next_priority += 10;
                    }

                    // Push any rules omitted from the list after the explicitly ordered ones.
                    let mut remaining: Vec<library_routing_rules::Model> = existing_map
                        .into_values()
                        .filter(|r| !seen.contains(&r.id))
                        .collect();
                    remaining.sort_by_key(|r| (r.priority, r.id));
                    for row in remaining {
                        let mut active: library_routing_rules::ActiveModel = row.into();
                        active.priority = Set(next_priority);
                        active.updated_at = Set(now);
                        active.update(tx).await?;
                        next_priority += 10;
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await?;

        self.list_rules().await
    }

    /// Pure read-only evaluation (`ReadDb`) used by Add modal, Version modal, Live Simulator,
    /// `ImportService`, `TargetService::update_target`, and `marquee-arr-v3`.
    pub async fn evaluate_for_context(
        &self,
        input: EvaluateRoutingInput,
    ) -> Result<EvaluateRoutingOutput, CoreError> {
        let settings = self.get_settings().await?;
        let rules = self.list_rules().await?;
        let specs: Vec<RoutingRuleSpec> = rules.iter().map(RoutingRuleView::to_spec).collect();

        let profile_strict_res = match input.quality_profile_id {
            Some(pid) => match self.quality.get_domain_profile(pid).await {
                Ok(prof) => profile_strict_resolutions(&prof),
                Err(_) => Vec::new(),
            },
            None => Vec::new(),
        };

        let conn = self.db.read().conn();
        let mut genre_ids = input.genre_ids;
        let mut content_rating = input.content_rating;
        let mut original_language = input.original_language;
        let mut default_folder_from_item: Option<String> = None;

        if let Some(mid) = input.media_item_id {
            if let Some(item) = media_items::Entity::find_by_id(mid.as_i64())
                .one(conn)
                .await?
            {
                if content_rating.is_none() {
                    content_rating = item.content_rating.clone();
                }
                if original_language.is_none() {
                    original_language = item.original_language.clone();
                }
                default_folder_from_item = Some(match item.year {
                    Some(y) => format!("{} ({})", item.title, y),
                    None => item.title.clone(),
                });
            }
            if genre_ids.is_empty() {
                let g_rows = media_item_genres::Entity::find()
                    .filter(media_item_genres::Column::MediaItemId.eq(mid.as_i64()))
                    .all(conn)
                    .await?;
                genre_ids = g_rows.into_iter().map(|g| GenreId::new(g.genre_id)).collect();
            }
        }

        let eval_ctx = RoutingEvalContext {
            stage: input.stage,
            media_type: input.media_type,
            tag_ids: &input.tag_ids,
            genre_ids: &genre_ids,
            quality_profile_id: input.quality_profile_id,
            profile_strict_resolutions: &profile_strict_res,
            has_file: input.has_file,
            file_resolution: input.file_resolution.as_deref(),
            file_hdr_format: input.file_hdr_format.as_deref(),
            content_rating: content_rating.as_deref(),
            original_language: original_language.as_deref(),
            edition: input.edition.as_deref(),
        };

        let evaluation = evaluate_routing_rules(&specs, &eval_ctx);

        let matched_rule = evaluation
            .matched_rule_id
            .and_then(|rid| rules.iter().find(|r| r.id == rid));
        let target_library_name = matched_rule.map(|r| r.target_library_name.clone());
        let target_root_folder_path = matched_rule.map(|r| r.target_root_folder_path.clone());

        let resolved_label = evaluation
            .default_label
            .clone()
            .or_else(|| {
                if settings.default_label_from_library {
                    target_library_name.clone()
                } else {
                    None
                }
            });

        let (existing_siblings, collision) =
            if let (Some(mid), Some(dest_lib_id), Some(dest_rf_id)) = (
                input.media_item_id,
                evaluation.target_library_id,
                evaluation.target_root_folder_id,
            ) {
                let siblings = load_library_siblings(conn, mid, dest_lib_id).await?;
                let folder_path = input
                    .proposed_folder_path
                    .as_deref()
                    .or(default_folder_from_item.as_deref())
                    .unwrap_or("");
                let label = input
                    .proposed_label
                    .as_deref()
                    .or(resolved_label.as_deref())
                    .unwrap_or("Default");
                let assessment = assess_target_collision(
                    &siblings,
                    input.moving_target_id,
                    dest_rf_id,
                    folder_path,
                    label,
                    input.edition.as_deref(),
                    settings.folder_layout,
                );
                (siblings, Some(assessment))
            } else {
                (Vec::new(), None)
            };

        Ok(EvaluateRoutingOutput {
            evaluation,
            target_library_name,
            target_root_folder_path,
            resolved_label,
            folder_layout: settings.folder_layout,
            existing_siblings,
            collision,
        })
    }

    /// Read-only dry-run diff (`ReadDb`) of all `routing_mode = 'auto'` targets whose matched
    /// rule recommends a different `(library_id, root_folder_id)` than their current placement.
    pub async fn preview_reconcile(
        &self,
        filter: ReconcilePreviewFilter,
    ) -> Result<Vec<ReconcileItemPreview>, CoreError> {
        let settings = self.get_settings().await?;
        let rules = self.list_rules().await?;
        if rules.iter().all(|r| !r.enabled) {
            return Ok(Vec::new());
        }
        let specs: Vec<RoutingRuleSpec> = rules.iter().map(RoutingRuleView::to_spec).collect();
        let rules_by_id: HashMap<RoutingRuleId, &RoutingRuleView> =
            rules.iter().map(|r| (r.id, r)).collect();

        let conn = self.db.read().conn();
        let mut cond = Condition::all().add(version_targets::Column::RoutingMode.eq("auto"));
        if let Some(lid) = filter.library_id {
            cond = cond.add(version_targets::Column::LibraryId.eq(lid.as_i64()));
        }
        let targets = version_targets::Entity::find()
            .filter(cond)
            .order_by_asc(version_targets::Column::Id)
            .all(conn)
            .await?;
        if targets.is_empty() {
            return Ok(Vec::new());
        }

        let item_ids: Vec<i64> = targets
            .iter()
            .map(|t| t.media_item_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let items: HashMap<i64, media_items::Model> = media_items::Entity::find()
            .filter(media_items::Column::Id.is_in(item_ids.clone()))
            .all(conn)
            .await?
            .into_iter()
            .map(|m| (m.id, m))
            .collect();

        let libs_map: HashMap<i64, String> = libraries::Entity::find()
            .all(conn)
            .await?
            .into_iter()
            .map(|l| (l.id, l.name))
            .collect();
        let rfs_map: HashMap<i64, String> = root_folders::Entity::find()
            .all(conn)
            .await?
            .into_iter()
            .map(|rf| (rf.id, rf.path))
            .collect();

        // Batch-load target tags, item genres, and all targets for those items (for sibling checks).
        let target_ids: Vec<i64> = targets.iter().map(|t| t.id).collect();
        let mut tags_by_target: HashMap<i64, Vec<TagId>> = HashMap::new();
        for row in version_target_tags::Entity::find()
            .filter(version_target_tags::Column::VersionTargetId.is_in(target_ids))
            .all(conn)
            .await?
        {
            tags_by_target
                .entry(row.version_target_id)
                .or_default()
                .push(TagId::new(row.tag_id));
        }

        let mut genres_by_item: HashMap<i64, Vec<GenreId>> = HashMap::new();
        for row in media_item_genres::Entity::find()
            .filter(media_item_genres::Column::MediaItemId.is_in(item_ids.clone()))
            .all(conn)
            .await?
        {
            genres_by_item
                .entry(row.media_item_id)
                .or_default()
                .push(GenreId::new(row.genre_id));
        }

        let mut all_siblings_by_item_lib: HashMap<(i64, i64), Vec<SiblingTargetInfo>> =
            HashMap::new();
        for row in version_targets::Entity::find()
            .filter(version_targets::Column::MediaItemId.is_in(item_ids))
            .all(conn)
            .await?
        {
            all_siblings_by_item_lib
                .entry((row.media_item_id, row.library_id))
                .or_default()
                .push(SiblingTargetInfo {
                    version_target_id: VersionTargetId::new(row.id),
                    root_folder_id: RootFolderId::new(row.root_folder_id),
                    folder_path: row.folder_path,
                    label: row.label,
                    edition: row.edition,
                });
        }

        // Cache profile strict resolutions for referenced quality profiles.
        let mut prof_res_cache: HashMap<i64, Vec<String>> = HashMap::new();
        for pid in targets
            .iter()
            .filter_map(|t| t.quality_profile_id)
            .collect::<BTreeSet<_>>()
        {
            if let Ok(prof) = self
                .quality
                .get_domain_profile(QualityProfileId::new(pid))
                .await
            {
                prof_res_cache.insert(pid, profile_strict_resolutions(&prof));
            }
        }

        let mut previews = Vec::new();
        for target in targets {
            let Some(item) = items.get(&target.media_item_id) else {
                continue;
            };
            let Ok(media_type) = MediaType::from_str(&item.media_type) else {
                continue;
            };
            if let Some(filter_mt) = filter.media_type
                && filter_mt != media_type
            {
                continue;
            }

            let tag_ids = tags_by_target.get(&target.id).map(Vec::as_slice).unwrap_or(&[]);
            let genre_ids = genres_by_item
                .get(&target.media_item_id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let prof_res = target
                .quality_profile_id
                .and_then(|pid| prof_res_cache.get(&pid))
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            let eval_ctx = RoutingEvalContext {
                stage: RoutingStage::Reconcile,
                media_type,
                tag_ids,
                genre_ids,
                quality_profile_id: target.quality_profile_id.map(QualityProfileId::new),
                profile_strict_resolutions: prof_res,
                has_file: target.file_count > 0,
                file_resolution: target.best_resolution.as_deref(),
                file_hdr_format: target.best_hdr.as_deref(),
                content_rating: item.content_rating.as_deref(),
                original_language: item.original_language.as_deref(),
                edition: target.edition.as_deref(),
            };

            let eval = evaluate_routing_rules(&specs, &eval_ctx);
            let (Some(rule_id), Some(dest_lib_id), Some(dest_rf_id)) = (
                eval.matched_rule_id,
                eval.target_library_id,
                eval.target_root_folder_id,
            ) else {
                continue;
            };

            // Only include targets whose destination differs from current placement.
            if dest_lib_id.as_i64() == target.library_id
                && dest_rf_id.as_i64() == target.root_folder_id
            {
                continue;
            }

            let Some(rule_view) = rules_by_id.get(&rule_id) else {
                continue;
            };

            let existing_siblings = all_siblings_by_item_lib
                .get(&(target.media_item_id, dest_lib_id.as_i64()))
                .cloned()
                .unwrap_or_default();

            let proposed_label = eval
                .default_label
                .clone()
                .or_else(|| {
                    if settings.default_label_from_library
                        && target.label.eq_ignore_ascii_case("default")
                    {
                        Some(rule_view.target_library_name.clone())
                    } else {
                        Some(target.label.clone())
                    }
                })
                .unwrap_or_else(|| target.label.clone());

            let collision = assess_target_collision(
                &existing_siblings,
                Some(VersionTargetId::new(target.id)),
                dest_rf_id,
                &target.folder_path,
                &proposed_label,
                target.edition.as_deref(),
                settings.folder_layout,
            );

            let suggested_label = collision.suggested_label.clone().or_else(|| {
                if proposed_label != target.label {
                    Some(proposed_label)
                } else {
                    None
                }
            });
            let suggested_folder_path = collision.suggested_folder_path.clone();

            previews.push(ReconcileItemPreview {
                version_target_id: VersionTargetId::new(target.id),
                media_item_id: MediaItemId::new(target.media_item_id),
                title: item.title.clone(),
                year: item.year,
                media_type,
                current_library_id: LibraryId::new(target.library_id),
                current_library_name: libs_map
                    .get(&target.library_id)
                    .cloned()
                    .unwrap_or_default(),
                current_root_folder_id: RootFolderId::new(target.root_folder_id),
                current_root_folder_path: rfs_map
                    .get(&target.root_folder_id)
                    .cloned()
                    .unwrap_or_default(),
                current_folder_path: target.folder_path,
                current_label: target.label,
                matched_rule_id: rule_id,
                matched_rule_name: rule_view.name.clone(),
                dest_library_id: dest_lib_id,
                dest_library_name: rule_view.target_library_name.clone(),
                dest_root_folder_id: dest_rf_id,
                dest_root_folder_path: rule_view.target_root_folder_path.clone(),
                suggested_label,
                suggested_folder_path,
                file_count: target.file_count,
                total_size_bytes: target.total_size_bytes,
                best_resolution: target.best_resolution,
                best_hdr: target.best_hdr,
                collision,
                existing_siblings,
            });
        }

        Ok(previews)
    }

    pub async fn load_library_siblings(
        &self,
        media_item_id: MediaItemId,
        library_id: LibraryId,
    ) -> Result<Vec<SiblingTargetInfo>, CoreError> {
        load_library_siblings(self.db.read().conn(), media_item_id, library_id).await
    }
}

/// Async job handler for `routing_reconcile_apply` (`QueueClass::DiskIo`).
pub struct RoutingReconcileApplyJobHandler;

#[async_trait]
impl JobHandler for RoutingReconcileApplyJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let items: Vec<ReconcileApplyItem> = ctx
            .payload
            .get("items")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();

        let total = items.len() as i32;
        let _ = ctx
            .report_progress(0, total, Some("Starting routing reconciliation".to_string()))
            .await;

        let mut report = ReconcileApplyReport::default();
        for (idx, item) in items.into_iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                report.skipped += (total as usize).saturating_sub(idx);
                break;
            }
            let _ = ctx
                .report_progress(
                    idx as i32,
                    total,
                    Some(format!(
                        "Relocating target {} ({}/{})",
                        item.version_target_id,
                        idx + 1,
                        total
                    )),
                )
                .await;

            let is_replace = matches!(
                item.collision_action,
                MoveCollisionAction::ReplaceExisting { .. }
            );
            let req = MoveTargetRequest {
                version_target_id: item.version_target_id,
                dest_library_id: item.dest_library_id,
                dest_root_folder_id: item.dest_root_folder_id,
                dest_folder_path: item.dest_folder_path,
                new_label: item.new_label,
                new_edition: item.new_edition,
                new_tag_ids: item.new_tag_ids,
                routing_mode: Some(RoutingMode::Auto),
                routed_by_rule_id: Some(item.routed_by_rule_id),
                collision_action: item.collision_action,
                move_files: item.move_files,
            };

            match ctx
                .runtime
                .targets
                .move_target(req, ctx.cancel.clone())
                .await
            {
                Ok(_) => {
                    report.moved += 1;
                    if is_replace {
                        report.replaced += 1;
                    }
                }
                Err(err) => {
                    report.errors.push(ReconcileItemError {
                        version_target_id: item.version_target_id,
                        error: err.to_string(),
                    });
                }
            }
        }

        let _ = ctx
            .report_progress(
                total,
                total,
                Some(format!(
                    "Reconcile complete: {} moved, {} errors",
                    report.moved,
                    report.errors.len()
                )),
            )
            .await;

        Ok(Some(json!(report)))
    }
}

async fn load_library_siblings<C: ConnectionTrait>(
    conn: &C,
    media_item_id: MediaItemId,
    library_id: LibraryId,
) -> Result<Vec<SiblingTargetInfo>, CoreError> {
    let rows = version_targets::Entity::find()
        .filter(version_targets::Column::MediaItemId.eq(media_item_id.as_i64()))
        .filter(version_targets::Column::LibraryId.eq(library_id.as_i64()))
        .order_by_asc(version_targets::Column::Id)
        .all(conn)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| SiblingTargetInfo {
            version_target_id: VersionTargetId::new(r.id),
            root_folder_id: RootFolderId::new(r.root_folder_id),
            folder_path: r.folder_path,
            label: r.label,
            edition: r.edition,
        })
        .collect())
}

fn validate_rule_name(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(CoreError::validation(
            "Routing rule name must be 1..128 characters",
            Some("name"),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_optional_label(raw: Option<&str>) -> Result<Option<String>, CoreError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.len() > 64 {
        return Err(CoreError::validation(
            "Default label must be at most 64 characters",
            Some("default_label"),
        ));
    }
    Ok(Some(s.to_string()))
}

fn normalize_and_validate_conditions(
    mut cond: RoutingConditions,
) -> Result<RoutingConditions, CoreError> {
    cond.tag_ids = dedup_preserve_order(cond.tag_ids);
    cond.genre_ids = dedup_preserve_order(cond.genre_ids);
    cond.quality_profile_ids = dedup_preserve_order(cond.quality_profile_ids);
    cond.resolutions = cond
        .resolutions
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    cond.hdr_formats = cond
        .hdr_formats
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    cond.content_ratings = cond
        .content_ratings
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    cond.original_languages = cond
        .original_languages
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    cond.edition_regex = cond
        .edition_regex
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if let Some(ref pat) = cond.edition_regex {
        compile_edition_regex(pat)
            .map_err(|msg| CoreError::validation(msg, Some("conditions.edition_regex")))?;
    }

    if cond.is_empty() {
        return Err(CoreError::validation(
            "Routing rule must specify at least one condition",
            Some("conditions"),
        ));
    }

    Ok(cond)
}

fn dedup_preserve_order<T: Ord + Copy>(items: Vec<T>) -> Vec<T> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item) {
            out.push(item);
        }
    }
    out
}

fn serialize_scalar_conditions(cond: &RoutingConditions) -> Result<String, CoreError> {
    let scalar = ScalarConditionsJson {
        resolutions: cond.resolutions.clone(),
        hdr_mode: cond.hdr_mode,
        hdr_formats: cond.hdr_formats.clone(),
        content_ratings: cond.content_ratings.clone(),
        original_languages: cond.original_languages.clone(),
        edition_regex: cond.edition_regex.clone(),
    };
    serde_json::to_string(&scalar)
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("Failed to serialize conditions: {e}")))
}

async fn validate_rule_references_tx<C: ConnectionTrait>(
    tx: &C,
    media_type: MediaType,
    target_library_id: LibraryId,
    target_root_folder_id: RootFolderId,
    conditions: &RoutingConditions,
) -> Result<(), CoreError> {
    let Some(lib) = libraries::Entity::find_by_id(target_library_id.as_i64())
        .one(tx)
        .await?
    else {
        return Err(CoreError::NotFound(format!(
            "Library {} not found",
            target_library_id.as_i64()
        )));
    };
    if lib.media_type != media_type.as_str() {
        return Err(CoreError::validation(
            format!(
                "Target library '{}' has media_type '{}', which does not match rule media_type '{}'",
                lib.name,
                lib.media_type,
                media_type.as_str()
            ),
            Some("target_library_id"),
        ));
    }

    let Some(rf) = root_folders::Entity::find_by_id(target_root_folder_id.as_i64())
        .one(tx)
        .await?
    else {
        return Err(CoreError::NotFound(format!(
            "Root folder {} not found",
            target_root_folder_id.as_i64()
        )));
    };
    if rf.library_id != lib.id {
        return Err(CoreError::validation(
            "Target root folder does not belong to the target library",
            Some("target_root_folder_id"),
        ));
    }

    if !conditions.tag_ids.is_empty() {
        let raw: Vec<i64> = conditions.tag_ids.iter().map(|id| id.as_i64()).collect();
        let found = tags::Entity::find()
            .filter(tags::Column::Id.is_in(raw.clone()))
            .count(tx)
            .await?;
        if found as usize != raw.len() {
            return Err(CoreError::validation(
                "One or more referenced tags do not exist",
                Some("conditions.tag_ids"),
            ));
        }
    }

    if !conditions.genre_ids.is_empty() {
        let raw: Vec<i64> = conditions.genre_ids.iter().map(|id| id.as_i64()).collect();
        let found = genres::Entity::find()
            .filter(genres::Column::Id.is_in(raw.clone()))
            .count(tx)
            .await?;
        if found as usize != raw.len() {
            return Err(CoreError::validation(
                "One or more referenced genres do not exist",
                Some("conditions.genre_ids"),
            ));
        }
    }

    if !conditions.quality_profile_ids.is_empty() {
        let raw: Vec<i64> = conditions
            .quality_profile_ids
            .iter()
            .map(|id| id.as_i64())
            .collect();
        let found = quality_profiles::Entity::find()
            .filter(quality_profiles::Column::Id.is_in(raw.clone()))
            .count(tx)
            .await?;
        if found as usize != raw.len() {
            return Err(CoreError::validation(
                "One or more referenced quality profiles do not exist",
                Some("conditions.quality_profile_ids"),
            ));
        }
    }

    Ok(())
}

async fn replace_rule_joins_tx<C: ConnectionTrait>(
    tx: &C,
    rule_id: i64,
    conditions: &RoutingConditions,
) -> Result<(), CoreError> {
    library_routing_rule_tags::Entity::delete_many()
        .filter(library_routing_rule_tags::Column::RuleId.eq(rule_id))
        .exec(tx)
        .await?;
    for tid in &conditions.tag_ids {
        library_routing_rule_tags::ActiveModel {
            rule_id: Set(rule_id),
            tag_id: Set(tid.as_i64()),
        }
        .insert(tx)
        .await?;
    }

    library_routing_rule_genres::Entity::delete_many()
        .filter(library_routing_rule_genres::Column::RuleId.eq(rule_id))
        .exec(tx)
        .await?;
    for gid in &conditions.genre_ids {
        library_routing_rule_genres::ActiveModel {
            rule_id: Set(rule_id),
            genre_id: Set(gid.as_i64()),
        }
        .insert(tx)
        .await?;
    }

    library_routing_rule_profiles::Entity::delete_many()
        .filter(library_routing_rule_profiles::Column::RuleId.eq(rule_id))
        .exec(tx)
        .await?;
    for pid in &conditions.quality_profile_ids {
        library_routing_rule_profiles::ActiveModel {
            rule_id: Set(rule_id),
            quality_profile_id: Set(pid.as_i64()),
        }
        .insert(tx)
        .await?;
    }

    Ok(())
}

async fn hydrate_rules<C: ConnectionTrait>(
    conn: &C,
    rows: Vec<library_routing_rules::Model>,
) -> Result<Vec<RoutingRuleView>, CoreError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let rule_ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let lib_ids: Vec<i64> = rows
        .iter()
        .map(|r| r.target_library_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let rf_ids: Vec<i64> = rows
        .iter()
        .map(|r| r.target_root_folder_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let libs: HashMap<i64, String> = libraries::Entity::find()
        .filter(libraries::Column::Id.is_in(lib_ids))
        .all(conn)
        .await?
        .into_iter()
        .map(|l| (l.id, l.name))
        .collect();
    let rfs: HashMap<i64, String> = root_folders::Entity::find()
        .filter(root_folders::Column::Id.is_in(rf_ids))
        .all(conn)
        .await?
        .into_iter()
        .map(|rf| (rf.id, rf.path))
        .collect();

    let mut tags_map: HashMap<i64, Vec<TagId>> = HashMap::new();
    for j in library_routing_rule_tags::Entity::find()
        .filter(library_routing_rule_tags::Column::RuleId.is_in(rule_ids.clone()))
        .order_by_asc(library_routing_rule_tags::Column::TagId)
        .all(conn)
        .await?
    {
        tags_map
            .entry(j.rule_id)
            .or_default()
            .push(TagId::new(j.tag_id));
    }

    let mut genres_map: HashMap<i64, Vec<GenreId>> = HashMap::new();
    for j in library_routing_rule_genres::Entity::find()
        .filter(library_routing_rule_genres::Column::RuleId.is_in(rule_ids.clone()))
        .order_by_asc(library_routing_rule_genres::Column::GenreId)
        .all(conn)
        .await?
    {
        genres_map
            .entry(j.rule_id)
            .or_default()
            .push(GenreId::new(j.genre_id));
    }

    let mut profiles_map: HashMap<i64, Vec<QualityProfileId>> = HashMap::new();
    for j in library_routing_rule_profiles::Entity::find()
        .filter(library_routing_rule_profiles::Column::RuleId.is_in(rule_ids))
        .order_by_asc(library_routing_rule_profiles::Column::QualityProfileId)
        .all(conn)
        .await?
    {
        profiles_map
            .entry(j.rule_id)
            .or_default()
            .push(QualityProfileId::new(j.quality_profile_id));
    }

    Ok(rows
        .into_iter()
        .map(|r| {
            let scalar: ScalarConditionsJson =
                serde_json::from_str(&r.conditions_json).unwrap_or_default();
            let conditions = RoutingConditions {
                tag_ids: tags_map.remove(&r.id).unwrap_or_default(),
                genre_ids: genres_map.remove(&r.id).unwrap_or_default(),
                quality_profile_ids: profiles_map.remove(&r.id).unwrap_or_default(),
                resolutions: scalar.resolutions,
                hdr_mode: scalar.hdr_mode,
                hdr_formats: scalar.hdr_formats,
                content_ratings: scalar.content_ratings,
                original_languages: scalar.original_languages,
                edition_regex: scalar.edition_regex,
            };
            RoutingRuleView {
                id: RoutingRuleId::new(r.id),
                name: r.name,
                priority: r.priority,
                enabled: r.enabled,
                media_type: MediaType::from_str(&r.media_type).unwrap_or(MediaType::Movie),
                target_library_id: LibraryId::new(r.target_library_id),
                target_library_name: libs
                    .get(&r.target_library_id)
                    .cloned()
                    .unwrap_or_default(),
                target_root_folder_id: RootFolderId::new(r.target_root_folder_id),
                target_root_folder_path: rfs
                    .get(&r.target_root_folder_id)
                    .cloned()
                    .unwrap_or_default(),
                default_label: r.default_label,
                conditions,
                relocate_on_import: r.relocate_on_import,
                auto_move_on_retag: r.auto_move_on_retag,
                import_conflict_policy: ImportConflictPolicy::from_str(&r.import_conflict_policy)
                    .unwrap_or(ImportConflictPolicy::WarnKeepCurrent),
                apply_to_unified_arr: r.apply_to_unified_arr,
                created_at: r.created_at.with_timezone(&Utc),
                updated_at: r.updated_at.with_timezone(&Utc),
            }
        })
        .collect())
}

/// Optional suggestion returned when a target's tags/profile/edition change and a routing rule
/// now recommends a different library/root folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingSuggestion {
    pub matched_rule_id: RoutingRuleId,
    pub matched_rule_name: String,
    pub dest_library_id: LibraryId,
    pub dest_library_name: String,
    pub dest_root_folder_id: RootFolderId,
    pub dest_root_folder_path: String,
    pub suggested_label: Option<String>,
    pub suggested_folder_path: Option<String>,
    pub collision_level: CollisionLevel,
    pub auto_move_job_id: Option<marquee_domain::JobId>,
}
