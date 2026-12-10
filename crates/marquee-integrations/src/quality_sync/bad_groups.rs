use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::http::{
    HttpClientFactory, SMALL_MAX_RESPONSE_BYTES, read_limited_text, redact_url_secrets,
    reject_cloud_metadata_url,
};

pub const TRASH_LQ_URL: &str =
    "https://raw.githubusercontent.com/TRaSH-Guides/Guides/master/docs/json/radarr/cf/lq.json";
pub const TRASH_BAD_DUAL_URL: &str =
    "https://raw.githubusercontent.com/TRaSH-Guides/Guides/master/docs/json/radarr/cf/bad-dual-groups.json";
pub const DICTIONARRY_BANNED_GROUPS_URL: &str =
    "https://raw.githubusercontent.com/Dictionarry-Hub/database/main/custom_formats/Banned%20Groups.yml";

const BAD_GROUPS_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, Default)]
pub struct BadGroupsFeedOverrides<'a> {
    pub trash_urls: Option<&'a [&'a str]>,
    pub dictionarry_url: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BadGroupsFetchResult {
    pub source: String,
    pub groups: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Deserialize)]
struct TrashBadGroupsFile {
    #[serde(default)]
    specifications: Vec<TrashBadGroupSpec>,
}

#[derive(Deserialize)]
struct TrashBadGroupSpec {
    #[serde(default)]
    name: String,
    #[serde(default)]
    implementation: String,
}

#[derive(Deserialize)]
struct DictionarryYamlFile {
    #[serde(default)]
    conditions: Vec<DictionarryCondition>,
}

#[derive(Deserialize)]
struct DictionarryCondition {
    #[serde(rename = "type", default)]
    cond_type: String,
    #[serde(default)]
    name: String,
}

/// Extract clean release group names from TRaSH Guides JSON (`specifications[].name`).
pub fn extract_groups_from_trash_json(body: &str) -> Vec<String> {
    let Ok(parsed) = serde_json::from_str::<TrashBadGroupsFile>(body) else {
        return Vec::new();
    };
    let mut out = BTreeSet::new();
    for spec in parsed.specifications {
        if !spec
            .implementation
            .eq_ignore_ascii_case("ReleaseGroupSpecification")
        {
            continue;
        }
        let clean = spec.name.trim();
        if !clean.is_empty() && clean.len() <= 40 && !clean.contains(' ') {
            out.insert(clean.to_string());
        }
    }
    out.into_iter().collect()
}

/// Extract clean release group names from Dictionarry / Profilarr YAML via `serde-saphyr`.
pub fn extract_groups_from_dictionarry_yaml(body: &str) -> Vec<String> {
    let Ok(parsed) = serde_saphyr::from_str::<DictionarryYamlFile>(body) else {
        return Vec::new();
    };
    let mut out = BTreeSet::new();
    for cond in parsed.conditions {
        if !cond.cond_type.eq_ignore_ascii_case("release_group") {
            continue;
        }
        let clean = cond.name.trim();
        if !clean.is_empty() && clean.len() <= 40 && !clean.contains(' ') {
            out.insert(clean.to_string());
        }
    }
    out.into_iter().collect()
}

/// Parse custom URL body as either a JSON string array or newline/comma-separated plain text.
pub fn extract_groups_from_custom_body(body: &str) -> Vec<String> {
    if let Ok(arr) = serde_json::from_str::<Vec<String>>(body) {
        let mut out = BTreeSet::new();
        for item in arr {
            let clean = item.trim();
            if !clean.is_empty() && clean.len() <= 40 && !clean.contains(' ') {
                out.insert(clean.to_string());
            }
        }
        return out.into_iter().collect();
    }
    let mut out = BTreeSet::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        for part in trimmed.split(',') {
            let clean = part.trim();
            if !clean.is_empty() && clean.len() <= 40 && !clean.contains(' ') {
                out.insert(clean.to_string());
            }
        }
    }
    out.into_iter().collect()
}

async fn fetch_feed_text(http: &HttpClientFactory, raw_url: &str) -> Result<String> {
    let trimmed = raw_url.trim();
    reject_cloud_metadata_url(trimmed)?;
    let client = http.build(false, None)?;
    let safe_url = redact_url_secrets(trimmed);
    let res = client
        .get(trimmed)
        .timeout(BAD_GROUPS_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.without_url())
        .with_context(|| format!("Request failed for {safe_url}"))?;
    if !res.status().is_success() {
        bail!("Feed {safe_url} returned HTTP {}", res.status());
    }
    read_limited_text(res, SMALL_MAX_RESPONSE_BYTES)
        .await
        .with_context(|| format!("Failed reading feed body from {safe_url}"))
}

/// Fetch fresh community bad release groups from `"trash"`, `"dictionarry"`, `"both"`, or `"custom"`.
pub async fn fetch_bad_groups_feed(
    http: &HttpClientFactory,
    source: &str,
    custom_url: Option<&str>,
    overrides: BadGroupsFeedOverrides<'_>,
) -> Result<BadGroupsFetchResult> {
    let normalized = source.trim().to_ascii_lowercase();
    if !matches!(
        normalized.as_str(),
        "trash" | "dictionarry" | "both" | "custom"
    ) {
        bail!(
            "Unsupported bad-groups source '{source}'; expected 'trash', 'dictionarry', 'both', or 'custom'"
        );
    }

    let mut collected = BTreeSet::new();
    let mut warnings = Vec::new();

    if normalized == "trash" || normalized == "both" {
        let default_trash = [TRASH_LQ_URL, TRASH_BAD_DUAL_URL];
        let urls = overrides.trash_urls.unwrap_or(&default_trash);
        for &url in urls {
            match fetch_feed_text(http, url).await {
                Ok(text) => {
                    for group in extract_groups_from_trash_json(&text) {
                        collected.insert(group);
                    }
                }
                Err(err) => warnings.push(err.to_string()),
            }
        }
    }

    if normalized == "dictionarry" || normalized == "both" {
        let url = overrides
            .dictionarry_url
            .unwrap_or(DICTIONARRY_BANNED_GROUPS_URL);
        match fetch_feed_text(http, url).await {
            Ok(text) => {
                for group in extract_groups_from_dictionarry_yaml(&text) {
                    collected.insert(group);
                }
            }
            Err(err) => warnings.push(err.to_string()),
        }
    }

    if normalized == "custom" {
        let url = custom_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("Custom bad-groups feed URL is required when source is 'custom'")?;
        reject_cloud_metadata_url(url)?;
        let text = fetch_feed_text(http, url).await?;
        for group in extract_groups_from_custom_body(&text) {
            collected.insert(group);
        }
    }

    Ok(BadGroupsFetchResult {
        source: normalized,
        groups: collected.into_iter().collect(),
        warnings,
    })
}
