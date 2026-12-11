use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde_json::{Value, json};

use marquee_core::{
    AppRuntime, CustomFormatView, DelayProfileView, PreferredProtocol, QualityDefinitionView,
    QualityProfileView, ReleaseProfileView, SaveCustomFormatInput, SaveDelayProfileInput,
    SaveQualityProfileInput, SaveReleaseProfileInput, UpdateQualityDefinitionInput,
};
use marquee_domain::quality::{
    CANONICAL_QUALITIES, FormatCondition, QualityTierConfig, normalize_external_quality,
};
use marquee_domain::{
    CustomFormatId, DelayProfileId, IndexerId, ProfileMode, QualityDefinitionId, QualityProfileId,
    ReleaseProfileId, TagId, VirtualMediaType,
};

use crate::{ArrError, ArrId, ArrPrincipal, ArrScope, ArrScopeExt};

/// Map canonical Marquee quality tier name to a stable Radarr/Sonarr v3 integer quality ID.
/// Unknown or unmapped qualities map to `0` (matching Arr's `Unknown` quality ID).
pub fn canonical_quality_id(canonical: &str) -> i32 {
    if canonical.eq_ignore_ascii_case("unknown") || canonical.trim().is_empty() {
        return 0;
    }
    CANONICAL_QUALITIES
        .iter()
        .position(|q| q.eq_ignore_ascii_case(canonical))
        .map(|i| (i + 1) as i32)
        .unwrap_or(0)
}

pub fn quality_name_from_arr_id(id: i32) -> Option<&'static str> {
    if id >= 1 {
        CANONICAL_QUALITIES.get((id - 1) as usize).copied()
    } else {
        None
    }
}

fn quality_object_json(canonical: &str) -> Value {
    let resolution = if canonical.contains("2160p") {
        2160
    } else if canonical.contains("1080p") {
        1080
    } else if canonical.contains("720p") {
        720
    } else {
        480
    };
    let source = if canonical.starts_with("Remux") || canonical.starts_with("Bluray") {
        "bluray"
    } else if canonical.starts_with("WEBDL") {
        "web"
    } else if canonical.starts_with("WEBRip") {
        "webRip"
    } else if canonical.starts_with("HDTV") {
        "television"
    } else {
        "unknown"
    };
    json!({
        "id": canonical_quality_id(canonical),
        "name": canonical,
        "source": source,
        "resolution": resolution,
    })
}

// ---------------------------------------------------------------------------
// Custom Formats (`/customformat`)
// ---------------------------------------------------------------------------

fn arr_source_id_to_name(id: i64) -> Option<&'static str> {
    match id {
        1 => Some("cam"),
        2 => Some("telesync"),
        3 => Some("telecine"),
        4 => Some("workprint"),
        5 => Some("dvd"),
        6 => Some("tv"),
        7 => Some("webdl"),
        8 => Some("webrip"),
        9 => Some("bluray"),
        _ => None,
    }
}

fn source_name_to_arr_id(name: &str) -> Option<i64> {
    match name.trim().to_ascii_lowercase().as_str() {
        "cam" => Some(1),
        "telesync" => Some(2),
        "telecine" => Some(3),
        "workprint" => Some(4),
        "dvd" => Some(5),
        "tv" | "television" | "hdtv" => Some(6),
        "webdl" | "web-dl" | "web" => Some(7),
        "webrip" => Some(8),
        "bluray" | "blu-ray" => Some(9),
        _ => None,
    }
}

fn arr_modifier_id_to_name(id: i64) -> Option<&'static str> {
    match id {
        0 => Some("none"),
        1 => Some("regional"),
        2 => Some("screener"),
        3 => Some("rawhd"),
        4 => Some("brdisk"),
        5 => Some("remux"),
        _ => None,
    }
}

fn modifier_name_to_arr_id(name: &str) -> Option<i64> {
    match name.trim().to_ascii_lowercase().as_str() {
        "none" => Some(0),
        "regional" => Some(1),
        "screener" => Some(2),
        "rawhd" => Some(3),
        "brdisk" => Some(4),
        "remux" => Some(5),
        _ => None,
    }
}

fn arr_resolution_id_to_name(id: i64) -> Option<&'static str> {
    match id {
        360 => Some("360p"),
        480 => Some("480p"),
        576 => Some("576p"),
        720 => Some("720p"),
        1080 => Some("1080p"),
        2160 => Some("2160p"),
        _ => None,
    }
}

fn resolution_name_to_arr_id(name: &str) -> Option<i64> {
    name.trim()
        .trim_end_matches(['p', 'P'])
        .parse::<i64>()
        .ok()
        .filter(|v| matches!(v, 360 | 480 | 576 | 720 | 1080 | 2160))
}

fn extract_arr_field<'a>(spec: &'a Value, field_name: &str) -> Option<&'a Value> {
    if let Some(fields_arr) = spec.get("fields").and_then(Value::as_array) {
        fields_arr
            .iter()
            .find(|f| f.get("name").and_then(Value::as_str) == Some(field_name))
            .and_then(|f| f.get("value"))
    } else if let Some(fields_obj) = spec.get("fields").and_then(Value::as_object) {
        fields_obj.get(field_name)
    } else {
        None
    }
}

fn condition_to_arr_spec(cond: &FormatCondition) -> Value {
    let implementation = match cond.condition_type.as_str() {
        "release_title" => "ReleaseTitleSpecification",
        "release_group" => "ReleaseGroupSpecification",
        "edition" => "EditionSpecification",
        "source" => "SourceSpecification",
        "resolution" => "ResolutionSpecification",
        "quality_modifier" => "QualityModifierSpecification",
        "language" => "LanguageSpecification",
        "indexer_flag" => "IndexerFlagSpecification",
        "size" => "SizeSpecification",
        _ => "ReleaseTitleSpecification",
    };

    let fields = if cond.condition_type == "size" {
        let mut parts = cond.pattern.split("..");
        let min_val = parts
            .next()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(0.0);
        let max_val = parts
            .next()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(100.0);
        json!([
            { "name": "min", "value": min_val },
            { "name": "max", "value": max_val },
        ])
    } else {
        let field_val = match cond.condition_type.as_str() {
            "source" => source_name_to_arr_id(&cond.pattern)
                .map(Value::from)
                .unwrap_or_else(|| Value::String(cond.pattern.clone())),
            "resolution" => resolution_name_to_arr_id(&cond.pattern)
                .map(Value::from)
                .unwrap_or_else(|| Value::String(cond.pattern.clone())),
            "quality_modifier" => modifier_name_to_arr_id(&cond.pattern)
                .map(Value::from)
                .unwrap_or_else(|| Value::String(cond.pattern.clone())),
            "language" => crate::system::LANGUAGES
                .iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(cond.pattern.trim()))
                .map(|(id, _)| Value::from(*id))
                .unwrap_or_else(|| Value::String(cond.pattern.clone())),
            _ => Value::String(cond.pattern.clone()),
        };
        json!([{ "name": "value", "value": field_val }])
    };

    json!({
        "name": cond.name,
        "implementation": implementation,
        "implementationName": implementation,
        "negate": cond.negate,
        "required": cond.required,
        "fields": fields,
    })
}

fn arr_spec_to_condition(spec: &Value) -> Option<FormatCondition> {
    let name = spec
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Condition")
        .to_string();
    let impl_name = spec
        .get("implementation")
        .and_then(Value::as_str)
        .unwrap_or("ReleaseTitleSpecification");
    let field = match impl_name {
        "ReleaseTitleSpecification" => "release_title",
        "ReleaseGroupSpecification" => "release_group",
        "EditionSpecification" => "edition",
        "SourceSpecification" => "source",
        "ResolutionSpecification" => "resolution",
        "QualityModifierSpecification" => "quality_modifier",
        "LanguageSpecification" => "language",
        "IndexerFlagSpecification" => "indexer_flag",
        "SizeSpecification" => "size",
        _ => "release_title",
    }
    .to_string();
    let negate = spec.get("negate").and_then(Value::as_bool).unwrap_or(false);
    let required = spec
        .get("required")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let pattern = if field == "size" {
        let min_v = extract_arr_field(spec, "min").map(json_value_to_pattern);
        let max_v = extract_arr_field(spec, "max").map(json_value_to_pattern);
        match (min_v, max_v) {
            (Some(mn), Some(mx)) => format!("{mn}..{mx}"),
            (Some(mn), None) => format!("{mn}.."),
            (None, Some(mx)) => format!("0..{mx}"),
            (None, None) => extract_arr_field(spec, "value")
                .map(json_value_to_pattern)
                .unwrap_or_default(),
        }
    } else {
        let raw_val = extract_arr_field(spec, "value").or_else(|| {
            spec.get("fields")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|f| f.get("value"))
        });
        let raw_num = raw_val
            .and_then(Value::as_i64)
            .or_else(|| raw_val.and_then(Value::as_str).and_then(|s| s.trim().parse::<i64>().ok()));
        match (field.as_str(), raw_num) {
            ("source", Some(id)) => arr_source_id_to_name(id)
                .map(str::to_string)
                .unwrap_or_else(|| id.to_string()),
            ("resolution", Some(id)) => arr_resolution_id_to_name(id)
                .map(str::to_string)
                .unwrap_or_else(|| id.to_string()),
            ("quality_modifier", Some(id)) => arr_modifier_id_to_name(id)
                .map(str::to_string)
                .unwrap_or_else(|| id.to_string()),
            ("language", Some(id)) => i32::try_from(id)
                .ok()
                .and_then(|id32| {
                    crate::system::LANGUAGES
                        .iter()
                        .find(|(lid, _)| *lid == id32)
                        .map(|(_, lname)| (*lname).to_string())
                })
                .unwrap_or_else(|| id.to_string()),
            _ => raw_val.map(json_value_to_pattern).unwrap_or_default(),
        }
    };

    Some(FormatCondition {
        name,
        condition_type: field,
        pattern,
        negate,
        required,
    })
}

fn json_value_to_pattern(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn cf_to_arr_json(cf: &CustomFormatView) -> Value {
    let specs: Vec<Value> = cf.conditions.iter().map(condition_to_arr_spec).collect();
    json!({
        "id": cf.id.as_i64(),
        "name": cf.name,
        "includeCustomFormatWhenRenaming": cf.include_when_renaming,
        "specifications": specs,
    })
}

fn parse_cf_input(body: &Value) -> Result<SaveCustomFormatInput, ArrError> {
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ArrError::bad_request("Custom format 'name' is required"))?
        .to_string();
    let include_when_renaming = body
        .get("includeCustomFormatWhenRenaming")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let conditions: Vec<FormatCondition> = body
        .get("specifications")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(arr_spec_to_condition).collect())
        .unwrap_or_default();
    Ok(SaveCustomFormatInput {
        name,
        description: None,
        include_when_renaming,
        conditions,
    })
}

pub async fn custom_format_schema(
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    Ok(Json(json!([
        {
            "implementation": "ReleaseTitleSpecification",
            "implementationName": "Release Title",
            "fields": [{ "name": "value", "label": "Regular Expression", "type": "textbox" }]
        },
        {
            "implementation": "ReleaseGroupSpecification",
            "implementationName": "Release Group",
            "fields": [{ "name": "value", "label": "Regular Expression", "type": "textbox" }]
        },
        {
            "implementation": "EditionSpecification",
            "implementationName": "Edition",
            "fields": [{ "name": "value", "label": "Regular Expression", "type": "textbox" }]
        },
        {
            "implementation": "SourceSpecification",
            "implementationName": "Source",
            "fields": [{ "name": "value", "label": "Source", "type": "select" }]
        },
        {
            "implementation": "ResolutionSpecification",
            "implementationName": "Resolution",
            "fields": [{ "name": "value", "label": "Resolution", "type": "select" }]
        },
        {
            "implementation": "QualityModifierSpecification",
            "implementationName": "Quality Modifier",
            "fields": [{ "name": "value", "label": "Quality Modifier", "type": "select" }]
        },
        {
            "implementation": "LanguageSpecification",
            "implementationName": "Language",
            "fields": [{ "name": "value", "label": "Language", "type": "select" }]
        },
        {
            "implementation": "IndexerFlagSpecification",
            "implementationName": "Indexer Flag",
            "fields": [{ "name": "value", "label": "Flag", "type": "select" }]
        },
        {
            "implementation": "SizeSpecification",
            "implementationName": "Size",
            "fields": [{ "name": "min", "type": "number" }, { "name": "max", "type": "number" }]
        }
    ])))
}

pub async fn list_custom_formats(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let rows = runtime.quality.list_custom_formats().await?;
    Ok(Json(Value::Array(
        rows.iter().map(cf_to_arr_json).collect(),
    )))
}

pub async fn get_custom_format(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let cf = runtime
        .quality
        .get_custom_format(CustomFormatId::new(id))
        .await?;
    Ok(Json(cf_to_arr_json(&cf)))
}

pub async fn create_custom_format(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ArrError> {
    principal.require_permission("system.settings")?;
    let input = parse_cf_input(&body)?;
    let created = runtime.quality.create_custom_format(input).await?;
    Ok((StatusCode::CREATED, Json(cf_to_arr_json(&created))))
}

pub async fn update_custom_format(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("system.settings")?;
    let input = parse_cf_input(&body)?;
    let updated = runtime
        .quality
        .update_custom_format(CustomFormatId::new(id), input)
        .await?;
    Ok(Json(cf_to_arr_json(&updated)))
}

pub async fn delete_custom_format(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<StatusCode, ArrError> {
    principal.require_permission("system.settings")?;
    runtime
        .quality
        .delete_custom_format(CustomFormatId::new(id))
        .await?;
    Ok(StatusCode::OK)
}

// ---------------------------------------------------------------------------
// Quality Profiles (`/qualityprofile`)
// ---------------------------------------------------------------------------

fn profile_to_arr_json(p: &QualityProfileView, all_cfs: &[CustomFormatView]) -> Value {
    // Arr lists qualities from lowest to highest rank (reverse of Marquee's highest-first order),
    // coalescing contiguous qualities sharing the same `group` into Arr quality groups.
    let mut items: Vec<Value> = Vec::new();
    let mut next_group_id: i32 = 1000;
    let mut cutoff_id = canonical_quality_id(&p.cutoff_quality);

    let rev_qualities: Vec<&QualityTierConfig> = p.qualities.iter().rev().collect();
    let mut idx = 0;
    while idx < rev_qualities.len() {
        let q = rev_qualities[idx];
        if let Some(ref gname) = q.group {
            let gid = next_group_id;
            next_group_id += 1;
            let mut sub_items = Vec::new();
            let group_allowed = q.allowed;
            while idx < rev_qualities.len()
                && rev_qualities[idx].group.as_deref() == Some(gname.as_str())
            {
                let member = rev_qualities[idx];
                if member.name.eq_ignore_ascii_case(&p.cutoff_quality) {
                    cutoff_id = gid;
                }
                sub_items.push(json!({
                    "quality": quality_object_json(&member.name),
                    "items": [],
                    "allowed": group_allowed,
                }));
                idx += 1;
            }
            items.push(json!({
                "id": gid,
                "name": gname,
                "items": sub_items,
                "allowed": group_allowed,
            }));
        } else {
            items.push(json!({
                "quality": quality_object_json(&q.name),
                "items": [],
                "allowed": q.allowed,
            }));
            idx += 1;
        }
    }

    let format_items: Vec<Value> = all_cfs
        .iter()
        .map(|cf| {
            let score = p.format_scores.get(&cf.id).copied().unwrap_or(0);
            json!({
                "format": cf.id.as_i64(),
                "name": cf.name,
                "score": score,
            })
        })
        .collect();

    json!({
        "id": p.id.as_i64(),
        "name": p.name,
        "upgradeAllowed": p.upgrade_allowed,
        "cutoff": cutoff_id,
        "items": items,
        "minFormatScore": p.min_format_score,
        "cutoffFormatScore": p.cutoff_format_score,
        "minUpgradeFormatScore": p.min_upgrade_increment,
        "formatItems": format_items,
        "language": { "id": 1, "name": "English" },
    })
}

fn parse_quality_profile_input(
    body: &Value,
    scope: ArrScope,
) -> Result<SaveQualityProfileInput, ArrError> {
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ArrError::bad_request("Quality profile 'name' is required"))?
        .to_string();

    let upgrade_allowed = body
        .get("upgradeAllowed")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let min_format_score = body
        .get("minFormatScore")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let cutoff_format_score = body
        .get("cutoffFormatScore")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let min_upgrade_increment = body
        .get("minUpgradeFormatScore")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .clamp(1, i64::from(i32::MAX)) as i32;

    // Parse items (Arr sends lowest-first; we store highest-first).
    let mut qualities_rev: Vec<QualityTierConfig> = Vec::new();
    let mut group_id_to_first_quality: BTreeMap<i64, String> = BTreeMap::new();
    if let Some(items) = body.get("items").and_then(Value::as_array) {
        for entry in items {
            let allowed = entry
                .get("allowed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(qobj) = entry.get("quality").and_then(Value::as_object) {
                let canonical = qobj
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(normalize_external_quality)
                    .or_else(|| {
                        qobj.get("id")
                            .and_then(Value::as_i64)
                            .and_then(|id| quality_name_from_arr_id(id as i32))
                            .map(str::to_string)
                    });
                if let Some(cname) = canonical {
                    qualities_rev.push(QualityTierConfig {
                        name: cname,
                        allowed,
                        min_mb_per_min: None,
                        max_mb_per_min: None,
                        group: None,
                    });
                }
            } else if let Some(sub_items) = entry.get("items").and_then(Value::as_array) {
                let group_name = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let group_id = entry.get("id").and_then(Value::as_i64);
                for sub in sub_items {
                    if let Some(qobj) = sub.get("quality").and_then(Value::as_object) {
                        let canonical = qobj
                            .get("name")
                            .and_then(Value::as_str)
                            .and_then(normalize_external_quality)
                            .or_else(|| {
                                qobj.get("id")
                                    .and_then(Value::as_i64)
                                    .and_then(|id| quality_name_from_arr_id(id as i32))
                                    .map(str::to_string)
                            });
                        if let Some(cname) = canonical {
                            if let Some(gid) = group_id {
                                group_id_to_first_quality
                                    .entry(gid)
                                    .or_insert_with(|| cname.clone());
                            }
                            qualities_rev.push(QualityTierConfig {
                                name: cname,
                                allowed,
                                min_mb_per_min: None,
                                max_mb_per_min: None,
                                group: group_name.clone(),
                            });
                        }
                    }
                }
            }
        }
    }

    qualities_rev.reverse();
    // Deduplicate while preserving rank order
    let mut seen = std::collections::HashSet::new();
    let mut qualities: Vec<QualityTierConfig> = qualities_rev
        .into_iter()
        .filter(|q| seen.insert(q.name.clone()))
        .collect();
    if qualities.is_empty() {
        qualities = CANONICAL_QUALITIES
            .iter()
            .map(|q| QualityTierConfig {
                name: (*q).to_string(),
                allowed: true,
                min_mb_per_min: None,
                max_mb_per_min: None,
                group: None,
            })
            .collect();
    }

    let cutoff_quality = body
        .get("cutoff")
        .and_then(Value::as_i64)
        .and_then(|cid| {
            group_id_to_first_quality
                .get(&cid)
                .cloned()
                .or_else(|| quality_name_from_arr_id(cid as i32).map(str::to_string))
        })
        .or_else(|| {
            qualities
                .iter()
                .find(|q| q.allowed)
                .map(|q| q.name.clone())
        })
        .unwrap_or_else(|| qualities[0].name.clone());

    let mut format_scores: BTreeMap<CustomFormatId, i32> = BTreeMap::new();
    if let Some(fitems) = body.get("formatItems").and_then(Value::as_array) {
        for fi in fitems {
            if let (Some(fid), Some(score)) = (
                fi.get("format").and_then(Value::as_i64),
                fi.get("score").and_then(Value::as_i64),
            ) && score != 0
            {
                format_scores.insert(CustomFormatId::new(fid), score as i32);
            }
        }
    }

    let media_type = match scope {
        ArrScope::Radarr => VirtualMediaType::Movie,
        ArrScope::Sonarr => VirtualMediaType::Series,
        ArrScope::Unified | ArrScope::Library(_) => VirtualMediaType::Any,
    };

    Ok(SaveQualityProfileInput {
        name,
        media_type,
        mode: ProfileMode::Advanced,
        upgrade_allowed,
        cutoff_quality,
        min_format_score,
        cutoff_format_score,
        min_upgrade_increment,
        qualities,
        format_scores,
        simple_config: None,
    })
}

async fn profile_matches_scope(
    runtime: &AppRuntime,
    scope: ArrScope,
    profile_media_type: marquee_domain::VirtualMediaType,
) -> Result<bool, ArrError> {
    use marquee_domain::{MediaType, VirtualMediaType as Vmt};
    if profile_media_type == Vmt::Any {
        return Ok(true);
    }
    match scope {
        ArrScope::Unified => Ok(true),
        ArrScope::Radarr => Ok(profile_media_type == Vmt::Movie),
        ArrScope::Sonarr => Ok(matches!(profile_media_type, Vmt::Series | Vmt::Anime)),
        ArrScope::Library(lib_id) => {
            let lib = runtime.libraries.get(lib_id).await?;
            Ok(match lib.media_type {
                MediaType::Movie => profile_media_type == Vmt::Movie,
                MediaType::Series => profile_media_type == Vmt::Series,
                MediaType::Anime => matches!(profile_media_type, Vmt::Anime | Vmt::Series),
            })
        }
    }
}

pub async fn list_quality_profiles(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let profiles = runtime.quality.list_profiles().await?;
    let cfs = runtime.quality.list_custom_formats().await?;
    let mut out = Vec::with_capacity(profiles.len());
    for p in &profiles {
        if profile_matches_scope(&runtime, scope, p.media_type).await? {
            out.push(profile_to_arr_json(p, &cfs));
        }
    }
    Ok(Json(Value::Array(out)))
}

pub async fn quality_profile_schema(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let cfs = runtime.quality.list_custom_formats().await?;
    let items: Vec<Value> = CANONICAL_QUALITIES
        .iter()
        .rev()
        .map(|q| {
            json!({
                "quality": quality_object_json(q),
                "items": [],
                "allowed": false,
            })
        })
        .collect();
    let format_items: Vec<Value> = cfs
        .iter()
        .map(|cf| {
            json!({
                "format": cf.id.as_i64(),
                "name": cf.name,
                "score": 0,
            })
        })
        .collect();
    Ok(Json(json!({
        "name": "",
        "upgradeAllowed": true,
        "cutoff": 1,
        "items": items,
        "minFormatScore": 0,
        "cutoffFormatScore": 0,
        "minUpgradeFormatScore": 1,
        "formatItems": format_items,
        "language": { "id": 1, "name": "English" },
    })))
}

pub async fn get_quality_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let p = runtime
        .quality
        .get_profile(QualityProfileId::new(id))
        .await?;
    if !profile_matches_scope(&runtime, scope, p.media_type).await? {
        return Err(ArrError::not_found(format!(
            "Quality profile {id} not found in scope"
        )));
    }
    let cfs = runtime.quality.list_custom_formats().await?;
    Ok(Json(profile_to_arr_json(&p, &cfs)))
}

pub async fn create_quality_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ArrError> {
    principal.require_permission("system.settings")?;
    let input = parse_quality_profile_input(&body, scope)?;
    let created = runtime.quality.create_profile(input).await?;
    let cfs = runtime.quality.list_custom_formats().await?;
    Ok((StatusCode::CREATED, Json(profile_to_arr_json(&created, &cfs))))
}

pub async fn update_quality_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("system.settings")?;
    let existing = runtime
        .quality
        .get_profile(QualityProfileId::new(id))
        .await?;
    if !profile_matches_scope(&runtime, scope, existing.media_type).await? {
        return Err(ArrError::not_found(format!(
            "Quality profile {id} not found in scope"
        )));
    }
    let input = parse_quality_profile_input(&body, scope)?;
    let updated = runtime
        .quality
        .update_profile(QualityProfileId::new(id), input)
        .await?;
    let cfs = runtime.quality.list_custom_formats().await?;
    Ok(Json(profile_to_arr_json(&updated, &cfs)))
}

pub async fn delete_quality_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<StatusCode, ArrError> {
    principal.require_permission("system.settings")?;
    let existing = runtime
        .quality
        .get_profile(QualityProfileId::new(id))
        .await?;
    if !profile_matches_scope(&runtime, scope, existing.media_type).await? {
        return Err(ArrError::not_found(format!(
            "Quality profile {id} not found in scope"
        )));
    }
    runtime
        .quality
        .delete_profile(QualityProfileId::new(id))
        .await?;
    Ok(StatusCode::OK)
}

// ---------------------------------------------------------------------------
// Quality Definitions (`/qualitydefinition`)
// ---------------------------------------------------------------------------

fn qdef_to_arr_json(d: &QualityDefinitionView) -> Value {
    json!({
        "id": d.id.as_i64(),
        "quality": quality_object_json(&d.quality_name),
        "title": d.title,
        "weight": canonical_quality_id(&d.quality_name),
        "minSize": d.min_mb_per_min,
        "maxSize": d.max_mb_per_min,
        "preferredSize": d.preferred_mb_per_min,
    })
}

pub async fn list_quality_definitions(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let defs = runtime.quality.list_quality_definitions().await?;
    Ok(Json(Value::Array(
        defs.iter().map(qdef_to_arr_json).collect(),
    )))
}

pub async fn get_quality_definition(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let defs = runtime.quality.list_quality_definitions().await?;
    let def = defs
        .into_iter()
        .find(|d| d.id.as_i64() == id)
        .ok_or_else(|| ArrError::not_found(format!("Quality definition {id} not found")))?;
    Ok(Json(qdef_to_arr_json(&def)))
}

pub async fn update_quality_definition(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("system.settings")?;
    let updated = runtime
        .quality
        .update_quality_definition(
            QualityDefinitionId::new(id),
            UpdateQualityDefinitionInput {
                title: body.get("title").and_then(Value::as_str).map(str::to_string),
                min_mb_per_min: body.get("minSize").and_then(Value::as_f64).unwrap_or(0.0),
                max_mb_per_min: body.get("maxSize").and_then(Value::as_f64),
                preferred_mb_per_min: body.get("preferredSize").and_then(Value::as_f64),
            },
        )
        .await?;
    Ok(Json(qdef_to_arr_json(&updated)))
}

pub async fn bulk_update_quality_definitions(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    Json(items): Json<Vec<Value>>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("system.settings")?;
    let mut updated = Vec::new();
    for item in items {
        if let Some(id) = item.get("id").and_then(Value::as_i64) {
            let row = runtime
                .quality
                .update_quality_definition(
                    QualityDefinitionId::new(id),
                    UpdateQualityDefinitionInput {
                        title: item.get("title").and_then(Value::as_str).map(str::to_string),
                        min_mb_per_min: item.get("minSize").and_then(Value::as_f64).unwrap_or(0.0),
                        max_mb_per_min: item.get("maxSize").and_then(Value::as_f64),
                        preferred_mb_per_min: item.get("preferredSize").and_then(Value::as_f64),
                    },
                )
                .await?;
            updated.push(qdef_to_arr_json(&row));
        }
    }
    Ok(Json(Value::Array(updated)))
}

// ---------------------------------------------------------------------------
// Delay Profiles (`/delayprofile`)
// ---------------------------------------------------------------------------

fn delay_to_arr_json(dp: &DelayProfileView) -> Value {
    let pref = match dp.preferred_protocol {
        PreferredProtocol::Usenet => "usenet",
        PreferredProtocol::Torrent => "torrent",
        PreferredProtocol::None => "usenet",
    };
    json!({
        "id": dp.id.as_i64(),
        "enableUsenet": dp.enabled,
        "enableTorrent": dp.enabled,
        "preferredProtocol": pref,
        "usenetDelay": dp.usenet_delay_mins,
        "torrentDelay": dp.torrent_delay_mins,
        "bypassIfHighestQuality": dp.bypass_if_highest_quality,
        "bypassIfAboveCustomFormatScore": dp.bypass_if_above_cf_score.is_some(),
        "minimumCustomFormatScore": dp.bypass_if_above_cf_score.unwrap_or(0),
        "order": dp.priority,
        "tags": dp.tag_ids.iter().map(|t| t.as_i64()).collect::<Vec<_>>(),
    })
}

fn parse_delay_input(body: &Value) -> SaveDelayProfileInput {
    let pref = match body
        .get("preferredProtocol")
        .and_then(Value::as_str)
        .unwrap_or("usenet")
        .to_ascii_lowercase()
        .as_str()
    {
        "torrent" => PreferredProtocol::Torrent,
        "usenet" => PreferredProtocol::Usenet,
        _ => PreferredProtocol::None,
    };
    let bypass_cf = body
        .get("bypassIfAboveCustomFormatScore")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let min_cf = body
        .get("minimumCustomFormatScore")
        .and_then(Value::as_i64)
        .map(|v| v as i32);
    let tag_ids: Vec<TagId> = body
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_i64)
                .map(TagId::new)
                .collect()
        })
        .unwrap_or_default();
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("Delay Profile ({})", pref.as_str()));

    SaveDelayProfileInput {
        name,
        priority: body.get("order").and_then(Value::as_i64).unwrap_or(1) as i32,
        enabled: body
            .get("enableUsenet")
            .and_then(Value::as_bool)
            .unwrap_or(true)
            || body
                .get("enableTorrent")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        is_default: tag_ids.is_empty(),
        preferred_protocol: pref,
        usenet_delay_mins: body
            .get("usenetDelay")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32,
        torrent_delay_mins: body
            .get("torrentDelay")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32,
        fallback_protocol_delay_mins: 0,
        min_usenet_age_mins: 0,
        bypass_if_highest_quality: body
            .get("bypassIfHighestQuality")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        bypass_if_above_cf_score: if bypass_cf { min_cf } else { None },
        tag_ids,
    }
}

pub async fn list_delay_profiles(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let rows = runtime.quality.list_delay_profiles().await?;
    Ok(Json(Value::Array(
        rows.iter().map(delay_to_arr_json).collect(),
    )))
}

pub async fn get_delay_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let row = runtime
        .quality
        .get_delay_profile(DelayProfileId::new(id))
        .await?;
    Ok(Json(delay_to_arr_json(&row)))
}

pub async fn create_delay_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ArrError> {
    principal.require_permission("system.settings")?;
    let created = runtime
        .quality
        .create_delay_profile(parse_delay_input(&body))
        .await?;
    Ok((StatusCode::CREATED, Json(delay_to_arr_json(&created))))
}

pub async fn update_delay_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("system.settings")?;
    let updated = runtime
        .quality
        .update_delay_profile(DelayProfileId::new(id), parse_delay_input(&body))
        .await?;
    Ok(Json(delay_to_arr_json(&updated)))
}

pub async fn delete_delay_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<StatusCode, ArrError> {
    principal.require_permission("system.settings")?;
    runtime
        .quality
        .delete_delay_profile(DelayProfileId::new(id))
        .await?;
    Ok(StatusCode::OK)
}

// ---------------------------------------------------------------------------
// Release Profiles (`/releaseprofile`)
// ---------------------------------------------------------------------------

fn release_profile_to_arr_json(rp: &ReleaseProfileView) -> Value {
    json!({
        "id": rp.id.as_i64(),
        "name": rp.name,
        "enabled": rp.enabled,
        "required": rp.required,
        "ignored": rp.ignored,
        "indexerId": rp.indexer_id.map(|i| i.as_i64()).unwrap_or(0),
        "tags": rp.tag_ids.iter().map(|t| t.as_i64()).collect::<Vec<_>>(),
    })
}

fn parse_release_profile_input(body: &Value) -> SaveReleaseProfileInput {
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Release Profile")
        .to_string();
    let enabled = body
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let required = parse_string_or_array(body.get("required"));
    let ignored = parse_string_or_array(body.get("ignored"));
    let indexer_id = body
        .get("indexerId")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .map(IndexerId::new);
    let tag_ids: Vec<TagId> = body
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_i64)
                .map(TagId::new)
                .collect()
        })
        .unwrap_or_default();

    SaveReleaseProfileInput {
        name,
        enabled,
        required,
        ignored,
        indexer_id,
        tag_ids,
    }
}

fn parse_string_or_array(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

pub async fn list_release_profiles(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let rows = runtime.quality.list_release_profiles().await?;
    Ok(Json(Value::Array(
        rows.iter().map(release_profile_to_arr_json).collect(),
    )))
}

pub async fn get_release_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let row = runtime
        .quality
        .get_release_profile(ReleaseProfileId::new(id))
        .await?;
    Ok(Json(release_profile_to_arr_json(&row)))
}

pub async fn create_release_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ArrError> {
    principal.require_permission("system.settings")?;
    let created = runtime
        .quality
        .create_release_profile(parse_release_profile_input(&body))
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(release_profile_to_arr_json(&created)),
    ))
}

pub async fn update_release_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("system.settings")?;
    let updated = runtime
        .quality
        .update_release_profile(ReleaseProfileId::new(id), parse_release_profile_input(&body))
        .await?;
    Ok(Json(release_profile_to_arr_json(&updated)))
}

pub async fn delete_release_profile(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<StatusCode, ArrError> {
    principal.require_permission("system.settings")?;
    runtime
        .quality
        .delete_release_profile(ReleaseProfileId::new(id))
        .await?;
    Ok(StatusCode::OK)
}
