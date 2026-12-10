use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::stream::{self, StreamExt};
use reqwest::StatusCode;
use reqwest::header::IF_NONE_MATCH;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use url::Url;

use marquee_domain::quality::{
    CANONICAL_QUALITIES, FormatCondition, QualityTierConfig, normalize_external_quality,
};

use crate::http::{
    HttpClientFactory, SMALL_MAX_RESPONSE_BYTES, read_limited_bytes, read_limited_text,
    redact_url_secrets, reject_cloud_metadata_url, same_url_origin,
};
use crate::metadata::deserialize_null_default;
use crate::resilience::HttpResilience;

const SYNC_TIMEOUT: Duration = Duration::from_secs(15);
const FETCH_CONCURRENCY: usize = 8;
const MAX_CUSTOM_FORMAT_URLS: usize = 500;
const MAX_PROFILE_URLS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogKind {
    Trash,
    Profilarr,
}

impl CatalogKind {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "trash" => Ok(Self::Trash),
            "profilarr" => Ok(Self::Profilarr),
            other => bail!("Unsupported catalog kind '{other}'; expected 'trash' or 'profilarr'"),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trash => "trash",
            Self::Profilarr => "profilarr",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogProfileEntry {
    pub name: String,
    pub slug: String,
    pub download_url: String,
    pub kind: String,
    pub media_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncedCustomFormat {
    pub external_id: String,
    pub name: String,
    pub description: Option<String>,
    pub include_when_renaming: bool,
    pub conditions: Vec<FormatCondition>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SyncedQualityProfile {
    pub external_id: String,
    pub name: String,
    pub media_type: String,
    pub upgrade_allowed: bool,
    pub cutoff_quality: String,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_increment: i32,
    pub qualities: Vec<QualityTierConfig>,
    /// Maps `SyncedCustomFormat.external_id -> score` (decoupled from DB primary keys).
    pub format_scores: BTreeMap<String, i32>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QualitySyncResult {
    pub kind: String,
    pub skipped_not_modified: bool,
    pub etag: Option<String>,
    pub custom_formats: Vec<SyncedCustomFormat>,
    pub profiles: Vec<SyncedQualityProfile>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedRawPayload {
    CustomFormat(SyncedCustomFormat),
    QualityProfile(SyncedQualityProfile),
}

#[derive(Deserialize)]
struct ManifestIndex {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    custom_formats: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    profiles: Vec<String>,
}

#[derive(Deserialize)]
struct GitHubContentEntry {
    name: String,
    download_url: Option<String>,
    #[serde(rename = "type")]
    entry_type: String,
}

// ============================================================================
// Profilarr / Dictionarry YAML Models (deserialized via serde-saphyr)
// ============================================================================

#[derive(Debug, Deserialize)]
struct ProfilarrCustomFormat {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    include_when_renaming: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    conditions: Vec<ProfilarrCondition>,
}

#[derive(Debug, Deserialize)]
struct ProfilarrCondition {
    #[serde(default)]
    name: String,
    #[serde(rename = "type", default = "default_release_title")]
    cond_type: String,
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default)]
    regex: Option<String>,
    #[serde(default)]
    negate: bool,
    #[serde(default = "default_true")]
    required: bool,
}

fn default_release_title() -> String {
    "release_title".to_string()
}

fn default_true() -> bool {
    true
}

fn default_one() -> i32 {
    1
}

#[derive(Debug, Deserialize)]
struct ProfilarrQualityProfile {
    name: String,
    #[serde(alias = "upgradesAllowed", default = "default_true")]
    upgrade_allowed: bool,
    #[serde(alias = "cutoff", default)]
    cutoff_quality: Option<String>,
    #[serde(alias = "minCustomFormatScore", default)]
    min_format_score: i32,
    #[serde(alias = "upgradeUntilScore", default)]
    cutoff_format_score: i32,
    #[serde(alias = "minScoreIncrement", default = "default_one")]
    min_upgrade_increment: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    qualities: Vec<ProfilarrQualityEntry>,
    #[serde(
        alias = "customFormats",
        default,
        deserialize_with = "deserialize_null_default"
    )]
    custom_formats: Vec<ProfilarrFormatScoreEntry>,
}

#[derive(Debug, Deserialize)]
struct ProfilarrQualityEntry {
    name: String,
    #[serde(default = "default_true")]
    allowed: bool,
    #[serde(default)]
    min_mb_per_min: Option<f64>,
    #[serde(default)]
    max_mb_per_min: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    qualities: Vec<ProfilarrQualityEntry>,
}

#[derive(Debug, Deserialize)]
struct ProfilarrFormatScoreEntry {
    name: String,
    score: i32,
}

// ============================================================================
// TRaSH Guides JSON Models
// ============================================================================

#[derive(Debug, Deserialize)]
struct TrashCustomFormat {
    trash_id: String,
    name: String,
    #[serde(rename = "includeCustomFormatWhenRenaming", default)]
    include_when_renaming: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    specifications: Vec<TrashSpecification>,
}

#[derive(Debug, Deserialize)]
struct TrashSpecification {
    name: String,
    implementation: String,
    #[serde(default)]
    negate: bool,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    fields: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct TrashQualityProfile {
    trash_id: String,
    name: String,
    #[serde(rename = "upgradeAllowed", default = "default_true")]
    upgrade_allowed: bool,
    #[serde(default)]
    cutoff: Option<String>,
    #[serde(rename = "minFormatScore", default)]
    min_format_score: i32,
    #[serde(rename = "cutoffFormatScore", default)]
    cutoff_format_score: i32,
    #[serde(rename = "minUpgradeFormatScore", default = "default_one")]
    min_upgrade_increment: i32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    items: Vec<TrashQualityItem>,
    #[serde(rename = "formatItems", default)]
    format_items: BTreeMap<String, String>,
    #[serde(rename = "formatScores", default)]
    format_scores: BTreeMap<String, i32>,
}

#[derive(Debug, Deserialize)]
struct TrashQualityItem {
    name: String,
    #[serde(default)]
    allowed: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    items: Vec<String>,
}

enum SourceListing {
    NotModified,
    Files {
        etag: Option<String>,
        cf_urls: Vec<String>,
        profile_urls: Vec<String>,
    },
}

/// Hardened TRaSH Guides (JSON) & Profilarr/Dictionarry (YAML via `serde-saphyr`) sync client.
/// Completely decoupled from DB persistence and secret-safe across custom mirrors.
#[derive(Clone)]
pub struct QualitySyncClient {
    http: HttpClientFactory,
    resilience: HttpResilience,
    github_token: Option<SecretString>,
}

impl std::fmt::Debug for QualitySyncClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QualitySyncClient")
            .field("has_github_token", &self.github_token.is_some())
            .finish()
    }
}

impl QualitySyncClient {
    pub fn new(http: HttpClientFactory) -> Self {
        Self {
            http,
            resilience: HttpResilience::new(),
            github_token: None,
        }
    }

    pub fn with_resilience(mut self, resilience: HttpResilience) -> Self {
        self.resilience = resilience;
        self
    }

    pub fn with_github_token(mut self, token: Option<SecretString>) -> Self {
        self.github_token = token.filter(|t| !t.expose_secret().trim().is_empty());
        self
    }

    fn apply_github_auth(&self, req: reqwest::RequestBuilder, target_url: &str) -> reqwest::RequestBuilder {
        if is_github_host(target_url)
            && let Some(token) = &self.github_token
        {
            return req.bearer_auth(token.expose_secret().trim());
        }
        req
    }

    async fn fetch_text(&self, url: &str) -> Result<String> {
        reject_cloud_metadata_url(url)?;
        let client = self.http.build(false, None)?;
        let safe_url = redact_url_secrets(url);
        let req = self.apply_github_auth(client.get(url).timeout(SYNC_TIMEOUT), url);
        let res = req
            .send()
            .await
            .map_err(|e| e.without_url())
            .with_context(|| format!("Failed to fetch {safe_url}"))?;
        if !res.status().is_success() {
            bail!("HTTP {} fetching {safe_url}", res.status());
        }
        read_limited_text(res, SMALL_MAX_RESPONSE_BYTES)
            .await
            .with_context(|| format!("Failed reading response body from {safe_url}"))
    }

    async fn list_github_dir(
        &self,
        owner: &str,
        repo: &str,
        dir: &str,
        branch: &str,
        extensions: &[&str],
    ) -> Result<Vec<String>> {
        let valid_seg = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        };
        if !valid_seg(owner) || !valid_seg(repo) {
            bail!("Invalid GitHub owner or repository name");
        }
        let client = self.http.build(false, None)?;
        let url = format!("https://api.github.com/repos/{owner}/{repo}/contents/{dir}");
        let req = self
            .apply_github_auth(
                client
                    .get(&url)
                    .timeout(SYNC_TIMEOUT)
                    .query(&[("ref", branch)])
                    .header("Accept", "application/vnd.github+json"),
                &url,
            );
        let res = req
            .send()
            .await
            .map_err(|e| e.without_url())
            .with_context(|| format!("GitHub API request failed for {owner}/{repo}/{dir}"))?;

        if res.status() == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !res.status().is_success() {
            bail!(
                "GitHub API {} returned HTTP {}",
                redact_url_secrets(&url),
                res.status()
            );
        }

        let bytes = read_limited_bytes(res, SMALL_MAX_RESPONSE_BYTES).await?;
        let entries: Vec<GitHubContentEntry> =
            serde_json::from_slice(&bytes).context("Invalid GitHub listing JSON")?;

        let mut urls = Vec::new();
        for entry in entries {
            if entry.entry_type != "file"
                || !extensions
                    .iter()
                    .any(|ext| entry.name.to_ascii_lowercase().ends_with(ext))
            {
                continue;
            }
            if let Some(dl) = entry.download_url {
                reject_cloud_metadata_url(&dl)?;
                urls.push(dl);
            }
        }
        Ok(urls)
    }

    async fn resolve_source_files(
        &self,
        repo_url: &str,
        branch: &str,
        cf_dir: &str,
        profiles_dir: &str,
        extensions: &[&str],
        if_none_match: Option<&str>,
    ) -> Result<SourceListing> {
        let base = repo_url.trim().trim_end_matches('/');
        reject_cloud_metadata_url(base)?;

        // GitHub repo URL -> GitHub Contents API
        if let Some(gh_path) = base
            .strip_prefix("https://github.com/")
            .or_else(|| base.strip_prefix("http://github.com/"))
        {
            let parts: Vec<&str> = gh_path.trim_end_matches(".git").split('/').collect();
            if parts.len() >= 2 {
                let owner = parts[0];
                let repo = parts[1];
                let cf_urls = self
                    .list_github_dir(owner, repo, cf_dir, branch, extensions)
                    .await?;
                let profile_urls = self
                    .list_github_dir(owner, repo, profiles_dir, branch, extensions)
                    .await?;
                return Ok(SourceListing::Files {
                    etag: None,
                    cf_urls,
                    profile_urls,
                });
            }
        }

        // Custom HTTP mirror / local test server: fetch `{base}/manifest.json`
        let manifest_url = format!("{base}/manifest.json");
        reject_cloud_metadata_url(&manifest_url)?;
        let safe_manifest_url = redact_url_secrets(&manifest_url);

        let client = self.http.build(false, None)?;
        let mut req = self.apply_github_auth(
            client.get(&manifest_url).timeout(SYNC_TIMEOUT),
            &manifest_url,
        );
        if let Some(etag) = if_none_match.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.header(IF_NONE_MATCH, etag);
        }

        let res = req
            .send()
            .await
            .map_err(|e| e.without_url())
            .with_context(|| format!("Failed to fetch manifest from {safe_manifest_url}"))?;

        if res.status() == StatusCode::NOT_MODIFIED {
            return Ok(SourceListing::NotModified);
        }
        if !res.status().is_success() {
            bail!(
                "Manifest endpoint {safe_manifest_url} returned HTTP {}",
                res.status()
            );
        }

        let new_etag = res
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let bytes = read_limited_bytes(res, SMALL_MAX_RESPONSE_BYTES).await?;
        let manifest: ManifestIndex =
            serde_json::from_slice(&bytes).context("Invalid manifest.json payload")?;

        let resolve_entries = |entries: Vec<String>| -> Result<Vec<String>> {
            let mut out = Vec::with_capacity(entries.len());
            for entry in entries {
                let trimmed = entry.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let resolved = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                    reject_cloud_metadata_url(trimmed)?;
                    if !same_url_origin(trimmed, base) && !is_raw_githubusercontent(trimmed) {
                        bail!(
                            "Manifest entry URL '{}' violates same-origin policy for '{safe_manifest_url}'",
                            redact_url_secrets(trimmed)
                        );
                    }
                    trimmed.to_string()
                } else {
                    let combined = format!("{base}/{}", trimmed.trim_start_matches('/'));
                    reject_cloud_metadata_url(&combined)?;
                    combined
                };
                out.push(resolved);
            }
            Ok(out)
        };

        Ok(SourceListing::Files {
            etag: new_etag,
            cf_urls: resolve_entries(manifest.custom_formats)?,
            profile_urls: resolve_entries(manifest.profiles)?,
        })
    }

    pub async fn list_catalog_profiles(
        &self,
        kind: &str,
        repo_url: &str,
        branch: &str,
        media_type: &str,
    ) -> Result<Vec<CatalogProfileEntry>> {
        let catalog_kind = CatalogKind::parse(kind)?;
        let (cf_dir, profiles_dir, extensions): (String, String, &[&str]) = match catalog_kind {
            CatalogKind::Profilarr => (
                "custom_formats".to_string(),
                "profiles".to_string(),
                &[".yml", ".yaml"],
            ),
            CatalogKind::Trash => {
                let section = if is_sonarr_media_type(media_type) {
                    "sonarr"
                } else {
                    "radarr"
                };
                (
                    format!("docs/json/{section}/cf"),
                    format!("docs/json/{section}/quality-profiles"),
                    &[".json"],
                )
            }
        };

        let SourceListing::Files { mut profile_urls, .. } = self
            .resolve_source_files(repo_url, branch, &cf_dir, &profiles_dir, extensions, None)
            .await?
        else {
            return Ok(Vec::new());
        };
        profile_urls.truncate(MAX_PROFILE_URLS);

        let mut entries = Vec::with_capacity(profile_urls.len());
        for url in profile_urls {
            let decoded = url_filename_stem(&url);
            let display_name = decoded
                .replace(['-', '_'], " ")
                .split_whitespace()
                .map(|w| {
                    let mut chars = w.chars();
                    match chars.next() {
                        Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            let slug = slugify(&decoded);
            entries.push(CatalogProfileEntry {
                name: display_name,
                slug,
                download_url: url,
                kind: catalog_kind.as_str().to_string(),
                media_type: media_type.to_string(),
            });
        }
        entries.sort_by_key(|a| a.name.to_ascii_lowercase());
        Ok(entries)
    }

    pub async fn fetch_sync_bundle(
        &self,
        kind: &str,
        repo_url: &str,
        branch: &str,
        media_type: &str,
        selected_profile_urls: &[String],
        if_none_match: Option<&str>,
    ) -> Result<QualitySyncResult> {
        let catalog_kind = CatalogKind::parse(kind)?;
        let is_sonarr = is_sonarr_media_type(media_type);
        let (cf_dir, profiles_dir, extensions): (String, String, &[&str]) = match catalog_kind {
            CatalogKind::Profilarr => (
                "custom_formats".to_string(),
                "profiles".to_string(),
                &[".yml", ".yaml"],
            ),
            CatalogKind::Trash => {
                let section = if is_sonarr { "sonarr" } else { "radarr" };
                (
                    format!("docs/json/{section}/cf"),
                    format!("docs/json/{section}/quality-profiles"),
                    &[".json"],
                )
            }
        };

        let listing = self
            .resolve_source_files(
                repo_url,
                branch,
                &cf_dir,
                &profiles_dir,
                extensions,
                if_none_match,
            )
            .await?;

        let SourceListing::Files {
            etag,
            mut cf_urls,
            profile_urls,
        } = listing
        else {
            return Ok(QualitySyncResult {
                kind: catalog_kind.as_str().to_string(),
                skipped_not_modified: true,
                etag: if_none_match.map(str::to_string),
                custom_formats: Vec::new(),
                profiles: Vec::new(),
                warnings: Vec::new(),
            });
        };

        let mut warnings = Vec::new();
        let selected_set: BTreeSet<&str> =
            selected_profile_urls.iter().map(String::as_str).collect();
        let mut target_profile_urls: Vec<String> = if selected_set.is_empty() {
            profile_urls
        } else {
            profile_urls
                .into_iter()
                .filter(|u| selected_set.contains(u.as_str()))
                .collect()
        };

        if cf_urls.len() > MAX_CUSTOM_FORMAT_URLS {
            warnings.push(format!(
                "Truncated custom formats list from {} to {MAX_CUSTOM_FORMAT_URLS}",
                cf_urls.len()
            ));
            cf_urls.truncate(MAX_CUSTOM_FORMAT_URLS);
        }
        if target_profile_urls.len() > MAX_PROFILE_URLS {
            warnings.push(format!(
                "Truncated profiles list from {} to {MAX_PROFILE_URLS}",
                target_profile_urls.len()
            ));
            target_profile_urls.truncate(MAX_PROFILE_URLS);
        }

        let (raw_profiles, raw_cfs) = tokio::join!(
            self.fetch_many(target_profile_urls),
            self.fetch_many(cf_urls)
        );

        match catalog_kind {
            CatalogKind::Profilarr => {
                let mut parsed_profiles = Vec::new();
                let mut needed_cf_names = BTreeSet::new();
                for (url, res) in raw_profiles {
                    let safe_url = redact_url_secrets(&url);
                    match res.and_then(|txt| {
                        serde_saphyr::from_str::<ProfilarrQualityProfile>(&txt)
                            .map_err(|e| anyhow::anyhow!("{e}"))
                    }) {
                        Ok(prof) => {
                            for cf in &prof.custom_formats {
                                needed_cf_names.insert(cf.name.to_ascii_lowercase());
                            }
                            parsed_profiles.push((url, prof));
                        }
                        Err(err) => warnings.push(format!(
                            "Skipped invalid Profilarr profile {safe_url}: {err}"
                        )),
                    }
                }

                let mut custom_formats = Vec::new();
                let mut name_to_ext_id = BTreeMap::new();
                for (url, res) in raw_cfs {
                    let safe_url = redact_url_secrets(&url);
                    match res.and_then(|txt| {
                        serde_saphyr::from_str::<ProfilarrCustomFormat>(&txt)
                            .map_err(|e| anyhow::anyhow!("{e}"))
                    }) {
                        Ok(cf) => {
                            let lower = cf.name.to_ascii_lowercase();
                            if !selected_set.is_empty() && !needed_cf_names.contains(&lower) {
                                continue;
                            }
                            let slug = slug_from_url(&url, &cf.name);
                            let external_id = format!("profilarr:{slug}");
                            let converted = convert_profilarr_cf(&cf, &external_id);
                            name_to_ext_id.insert(lower, external_id);
                            custom_formats.push(converted);
                        }
                        Err(err) => warnings
                            .push(format!("Skipped invalid Profilarr CF {safe_url}: {err}")),
                    }
                }

                let profiles = parsed_profiles
                    .into_iter()
                    .map(|(url, prof)| {
                        let slug = slug_from_url(&url, &prof.name);
                        let external_id = format!("profilarr:{slug}");
                        convert_profilarr_profile(&prof, media_type, &external_id, &name_to_ext_id)
                    })
                    .collect();

                Ok(QualitySyncResult {
                    kind: catalog_kind.as_str().to_string(),
                    skipped_not_modified: false,
                    etag,
                    custom_formats,
                    profiles,
                    warnings,
                })
            }
            CatalogKind::Trash => {
                let mut parsed_profiles = Vec::new();
                let mut needed_trash_ids = BTreeSet::new();
                let mut needed_cf_names = BTreeSet::new();
                for (url, res) in raw_profiles {
                    let safe_url = redact_url_secrets(&url);
                    match res.and_then(|txt| {
                        serde_json::from_str::<TrashQualityProfile>(&txt)
                            .map_err(|e| anyhow::anyhow!("{e}"))
                    }) {
                        Ok(prof) => {
                            for (cf_name, tid) in &prof.format_items {
                                needed_trash_ids.insert(tid.clone());
                                needed_cf_names.insert(cf_name.to_ascii_lowercase());
                            }
                            for cf_name in prof.format_scores.keys() {
                                needed_cf_names.insert(cf_name.to_ascii_lowercase());
                            }
                            parsed_profiles.push(prof);
                        }
                        Err(err) => {
                            warnings.push(format!("Skipped invalid TRaSH profile {safe_url}: {err}"))
                        }
                    }
                }

                let mut custom_formats = Vec::new();
                let mut trash_id_to_ext_id = BTreeMap::new();
                let mut name_to_ext_id = BTreeMap::new();
                for (url, res) in raw_cfs {
                    let safe_url = redact_url_secrets(&url);
                    match res.and_then(|txt| {
                        serde_json::from_str::<TrashCustomFormat>(&txt)
                            .map_err(|e| anyhow::anyhow!("{e}"))
                    }) {
                        Ok(cf) => {
                            let lower = cf.name.to_ascii_lowercase();
                            if !selected_set.is_empty()
                                && !needed_trash_ids.contains(&cf.trash_id)
                                && !needed_cf_names.contains(&lower)
                            {
                                continue;
                            }
                            let converted = convert_trash_cf(&cf, is_sonarr);
                            trash_id_to_ext_id
                                .insert(cf.trash_id.clone(), converted.external_id.clone());
                            name_to_ext_id.insert(lower, converted.external_id.clone());
                            custom_formats.push(converted);
                        }
                        Err(err) => {
                            warnings.push(format!("Skipped invalid TRaSH CF {safe_url}: {err}"))
                        }
                    }
                }

                let profiles = parsed_profiles
                    .into_iter()
                    .map(|prof| {
                        convert_trash_profile(
                            &prof,
                            media_type,
                            &trash_id_to_ext_id,
                            &name_to_ext_id,
                        )
                    })
                    .collect();

                Ok(QualitySyncResult {
                    kind: catalog_kind.as_str().to_string(),
                    skipped_not_modified: false,
                    etag,
                    custom_formats,
                    profiles,
                    warnings,
                })
            }
        }
    }

    async fn fetch_many(&self, urls: Vec<String>) -> Vec<(String, Result<String>)> {
        stream::iter(urls)
            .map(|url| async move {
                let res = self.fetch_text(&url).await;
                (url, res)
            })
            .buffer_unordered(FETCH_CONCURRENCY)
            .collect()
            .await
    }

    /// Parse a pasted Profilarr YAML or TRaSH JSON payload purely without database access.
    pub fn parse_raw_payload(
        kind: &str,
        media_type: &str,
        payload: &str,
    ) -> Result<ParsedRawPayload> {
        let is_sonarr = is_sonarr_media_type(media_type);
        match CatalogKind::parse(kind)? {
            CatalogKind::Profilarr => {
                if let Ok(cf) = serde_saphyr::from_str::<ProfilarrCustomFormat>(payload)
                    && !cf.conditions.is_empty()
                {
                    let slug = slugify(&cf.name);
                    let ext_id = format!("profilarr:{slug}");
                    return Ok(ParsedRawPayload::CustomFormat(convert_profilarr_cf(
                        &cf, &ext_id,
                    )));
                }
                if let Ok(prof) = serde_saphyr::from_str::<ProfilarrQualityProfile>(payload) {
                    let slug = slugify(&prof.name);
                    let ext_id = format!("profilarr:{slug}");
                    return Ok(ParsedRawPayload::QualityProfile(convert_profilarr_profile(
                        &prof,
                        media_type,
                        &ext_id,
                        &BTreeMap::new(),
                    )));
                }
                bail!(
                    "Could not parse payload as a Profilarr Custom Format or Quality Profile YAML"
                );
            }
            CatalogKind::Trash => {
                if let Ok(cf) = serde_json::from_str::<TrashCustomFormat>(payload)
                    && !cf.specifications.is_empty()
                {
                    return Ok(ParsedRawPayload::CustomFormat(convert_trash_cf(
                        &cf, is_sonarr,
                    )));
                }
                if let Ok(prof) = serde_json::from_str::<TrashQualityProfile>(payload) {
                    return Ok(ParsedRawPayload::QualityProfile(convert_trash_profile(
                        &prof,
                        media_type,
                        &BTreeMap::new(),
                        &BTreeMap::new(),
                    )));
                }
                bail!("Could not parse payload as a TRaSH Guides Custom Format or Quality Profile JSON");
            }
        }
    }
}

fn is_sonarr_media_type(media_type: &str) -> bool {
    matches!(
        media_type.trim().to_ascii_lowercase().as_str(),
        "tv" | "series" | "anime"
    )
}

fn is_github_host(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return false;
    };
    let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) else {
        return false;
    };
    matches!(
        host.as_str(),
        "github.com" | "api.github.com" | "raw.githubusercontent.com"
    )
}

fn is_raw_githubusercontent(raw_url: &str) -> bool {
    Url::parse(raw_url.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.eq_ignore_ascii_case("raw.githubusercontent.com")))
        .unwrap_or(false)
}

fn convert_profilarr_cf(cf: &ProfilarrCustomFormat, external_id: &str) -> SyncedCustomFormat {
    let conditions = cf
        .conditions
        .iter()
        .filter_map(|c| {
            let pat = c.pattern.as_deref().or(c.regex.as_deref())?.trim();
            if pat.is_empty() {
                return None;
            }
            Some(FormatCondition {
                name: if c.name.trim().is_empty() {
                    c.cond_type.clone()
                } else {
                    c.name.clone()
                },
                condition_type: c.cond_type.clone(),
                pattern: pat.to_string(),
                negate: c.negate,
                required: c.required,
            })
        })
        .collect();

    SyncedCustomFormat {
        external_id: external_id.to_string(),
        name: cf.name.clone(),
        description: cf.description.clone(),
        include_when_renaming: cf.include_when_renaming,
        conditions,
        source: "profilarr".to_string(),
    }
}

fn convert_trash_cf(cf: &TrashCustomFormat, is_sonarr: bool) -> SyncedCustomFormat {
    let conditions = cf
        .specifications
        .iter()
        .filter_map(|spec| {
            if spec.implementation.eq_ignore_ascii_case("SizeSpecification") {
                let min = spec.fields.get("min").and_then(|v| v.as_f64());
                let max = spec.fields.get("max").and_then(|v| v.as_f64());
                if min.is_some() || max.is_some() {
                    let min_v = min.unwrap_or(0.0);
                    let max_v = max.unwrap_or(0.0);
                    return Some(FormatCondition {
                        name: spec.name.clone(),
                        condition_type: "size".to_string(),
                        pattern: format!("{min_v}..{max_v}"),
                        negate: spec.negate,
                        required: spec.required,
                    });
                }
            }
            let val = spec.fields.get("value")?;
            let pattern = match val {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => {
                    map_arr_numeric_field(&spec.implementation, n, is_sonarr)?
                }
                _ => return None,
            };
            Some(FormatCondition {
                name: spec.name.clone(),
                condition_type: map_trash_implementation(&spec.implementation).to_string(),
                pattern,
                negate: spec.negate,
                required: spec.required,
            })
        })
        .collect();

    SyncedCustomFormat {
        external_id: format!("trash:{}", cf.trash_id),
        name: cf.name.clone(),
        description: Some(format!("Synced from TRaSH Guides ({})", cf.trash_id)),
        include_when_renaming: cf.include_when_renaming,
        conditions,
        source: "trash".to_string(),
    }
}

fn convert_profilarr_profile(
    prof: &ProfilarrQualityProfile,
    media_type: &str,
    external_id: &str,
    name_to_ext_id: &BTreeMap<String, String>,
) -> SyncedQualityProfile {
    let mut allowed_map: BTreeMap<String, QualityTierConfig> = BTreeMap::new();
    let mut group_to_best: BTreeMap<String, String> = BTreeMap::new();

    fn collect_profilarr_qualities(
        entries: &[ProfilarrQualityEntry],
        parent_allowed: bool,
        parent_group: Option<&str>,
        out: &mut BTreeMap<String, QualityTierConfig>,
        group_to_best: &mut BTreeMap<String, String>,
    ) {
        for q in entries {
            let effective_allowed = parent_allowed && q.allowed;
            if q.qualities.is_empty() {
                if let Some(canon) = normalize_external_quality(&q.name) {
                    if let Some(grp) = parent_group {
                        let key = grp.to_ascii_lowercase();
                        let new_rank = CANONICAL_QUALITIES
                            .iter()
                            .position(|c| c.eq_ignore_ascii_case(&canon))
                            .unwrap_or(usize::MAX);
                        let replace = group_to_best.get(&key).is_none_or(|prev| {
                            let prev_rank = CANONICAL_QUALITIES
                                .iter()
                                .position(|c| c.eq_ignore_ascii_case(prev))
                                .unwrap_or(usize::MAX);
                            new_rank < prev_rank
                        });
                        if replace {
                            group_to_best.insert(key, canon.clone());
                        }
                    }
                    out.insert(
                        canon.clone(),
                        QualityTierConfig {
                            name: canon,
                            allowed: effective_allowed,
                            min_mb_per_min: q.min_mb_per_min,
                            max_mb_per_min: q.max_mb_per_min,
                            group: parent_group.map(str::to_string),
                        },
                    );
                }
            } else {
                let grp_name = q.name.trim();
                let next_group = if grp_name.is_empty() {
                    parent_group
                } else {
                    Some(grp_name)
                };
                collect_profilarr_qualities(
                    &q.qualities,
                    effective_allowed,
                    next_group,
                    out,
                    group_to_best,
                );
            }
        }
    }

    collect_profilarr_qualities(
        &prof.qualities,
        true,
        None,
        &mut allowed_map,
        &mut group_to_best,
    );

    let tiers = build_canonical_tiers(&allowed_map);
    let cutoff = prof
        .cutoff_quality
        .as_deref()
        .and_then(|c| {
            normalize_external_quality(c)
                .or_else(|| group_to_best.get(&c.trim().to_ascii_lowercase()).cloned())
        })
        .or_else(|| tiers.iter().find(|t| t.allowed).map(|t| t.name.clone()))
        .unwrap_or_else(|| "Bluray-1080p".to_string());

    let mut format_scores = BTreeMap::new();
    for entry in &prof.custom_formats {
        let lower = entry.name.to_ascii_lowercase();
        let key = name_to_ext_id
            .get(&lower)
            .cloned()
            .unwrap_or_else(|| format!("profilarr:{}", slugify(&entry.name)));
        format_scores.insert(key, entry.score);
    }

    SyncedQualityProfile {
        external_id: external_id.to_string(),
        name: prof.name.clone(),
        media_type: media_type.to_string(),
        upgrade_allowed: prof.upgrade_allowed,
        cutoff_quality: cutoff,
        min_format_score: prof.min_format_score,
        cutoff_format_score: prof.cutoff_format_score,
        min_upgrade_increment: prof.min_upgrade_increment.max(1),
        qualities: tiers,
        format_scores,
        source: "profilarr".to_string(),
    }
}

fn convert_trash_profile(
    prof: &TrashQualityProfile,
    media_type: &str,
    trash_id_to_ext_id: &BTreeMap<String, String>,
    name_to_ext_id: &BTreeMap<String, String>,
) -> SyncedQualityProfile {
    let mut allowed_map: BTreeMap<String, QualityTierConfig> = BTreeMap::new();
    let mut group_to_best: BTreeMap<String, String> = BTreeMap::new();

    for item in &prof.items {
        if item.items.is_empty() {
            if let Some(canon) = normalize_external_quality(&item.name) {
                allowed_map.insert(
                    canon.clone(),
                    QualityTierConfig {
                        name: canon,
                        allowed: item.allowed,
                        min_mb_per_min: None,
                        max_mb_per_min: None,
                        group: None,
                    },
                );
            }
        } else {
            let group_name = item.name.trim();
            let group_opt = (!group_name.is_empty()).then(|| group_name.to_string());
            let mut best_in_group: Option<(usize, String)> = None;
            for sub in &item.items {
                if let Some(canon) = normalize_external_quality(sub) {
                    let rank = CANONICAL_QUALITIES
                        .iter()
                        .position(|c| c.eq_ignore_ascii_case(&canon))
                        .unwrap_or(usize::MAX);
                    if best_in_group.as_ref().is_none_or(|(r, _)| rank < *r) {
                        best_in_group = Some((rank, canon.clone()));
                    }
                    allowed_map.insert(
                        canon.clone(),
                        QualityTierConfig {
                            name: canon,
                            allowed: item.allowed,
                            min_mb_per_min: None,
                            max_mb_per_min: None,
                            group: group_opt.clone(),
                        },
                    );
                }
            }
            if let (Some(g), Some((_, best))) = (group_opt, best_in_group) {
                group_to_best.insert(g.to_ascii_lowercase(), best);
            }
        }
    }

    let tiers = build_canonical_tiers(&allowed_map);
    let cutoff = prof
        .cutoff
        .as_deref()
        .and_then(|c| {
            normalize_external_quality(c)
                .or_else(|| group_to_best.get(&c.trim().to_ascii_lowercase()).cloned())
        })
        .or_else(|| tiers.iter().find(|t| t.allowed).map(|t| t.name.clone()))
        .unwrap_or_else(|| "Bluray-1080p".to_string());

    let mut format_scores = BTreeMap::new();
    for (cf_name, score) in &prof.format_scores {
        if let Some(tid) = prof.format_items.get(cf_name) {
            let key = trash_id_to_ext_id
                .get(tid)
                .cloned()
                .unwrap_or_else(|| format!("trash:{tid}"));
            format_scores.insert(key, *score);
            continue;
        }
        let lower = cf_name.to_ascii_lowercase();
        let key = name_to_ext_id
            .get(&lower)
            .cloned()
            .unwrap_or_else(|| format!("trash:{}", slugify(cf_name)));
        format_scores.insert(key, *score);
    }

    SyncedQualityProfile {
        external_id: format!("trash:{}", prof.trash_id),
        name: prof.name.clone(),
        media_type: media_type.to_string(),
        upgrade_allowed: prof.upgrade_allowed,
        cutoff_quality: cutoff,
        min_format_score: prof.min_format_score,
        cutoff_format_score: prof.cutoff_format_score,
        min_upgrade_increment: prof.min_upgrade_increment.max(1),
        qualities: tiers,
        format_scores,
        source: "trash".to_string(),
    }
}

fn build_canonical_tiers(map: &BTreeMap<String, QualityTierConfig>) -> Vec<QualityTierConfig> {
    CANONICAL_QUALITIES
        .iter()
        .map(|q| {
            map.get(*q).cloned().unwrap_or_else(|| QualityTierConfig {
                name: (*q).to_string(),
                allowed: false,
                min_mb_per_min: None,
                max_mb_per_min: None,
                group: None,
            })
        })
        .collect()
}

pub fn map_trash_implementation(impl_name: &str) -> &'static str {
    match impl_name {
        "ReleaseGroupSpecification" => "release_group",
        "ResolutionSpecification" => "resolution",
        "SourceSpecification" => "source",
        "QualityModifierSpecification" => "quality_modifier",
        "EditionSpecification" => "edition",
        "LanguageSpecification" => "language",
        "IndexerFlagSpecification" => "indexer_flag",
        "SizeSpecification" => "size",
        _ => "release_title",
    }
}

/// Maps Radarr or Sonarr v3 numeric specification field values to canonical regex patterns.
///
/// Radarr and Sonarr use different integer enums for `SourceSpecification`.
pub fn map_arr_numeric_field(
    impl_name: &str,
    n: &serde_json::Number,
    is_sonarr: bool,
) -> Option<String> {
    let v = n.as_i64()?;
    match impl_name {
        "ResolutionSpecification" => Some(format!("{v}p")),
        "SourceSpecification" => {
            if is_sonarr {
                match v {
                    1 => Some("HDTV".to_string()),
                    2 => Some("Raw-?HD".to_string()),
                    3 => Some("WEB-?DL".to_string()),
                    4 => Some("WEBRip".to_string()),
                    5 => Some("DVD".to_string()),
                    6 => Some("BluRay".to_string()),
                    7 => Some("REMUX".to_string()),
                    _ => None,
                }
            } else {
                match v {
                    1 => Some("CAM".to_string()),
                    2 => Some("TELESYNC".to_string()),
                    3 => Some("TELECINE".to_string()),
                    4 => Some("WORKPRINT".to_string()),
                    5 => Some("DVD".to_string()),
                    6 => Some("HDTV".to_string()),
                    7 => Some("WEB-?DL".to_string()),
                    8 => Some("WEBRip".to_string()),
                    9 => Some("BluRay".to_string()),
                    _ => None,
                }
            }
        }
        "QualityModifierSpecification" => match v {
            1 => Some("REGIONAL".to_string()),
            2 => Some("SCREENER".to_string()),
            3 => Some("RAW-?HD".to_string()),
            4 => Some("BR-?DISK".to_string()),
            5 => Some("REMUX".to_string()),
            _ => None,
        },
        "LanguageSpecification" => match v {
            -2 => Some("Original".to_string()),
            -1 => Some("Any".to_string()),
            1 => Some("English".to_string()),
            2 => Some("French".to_string()),
            3 => Some("Spanish".to_string()),
            4 => Some("German".to_string()),
            5 => Some("Italian".to_string()),
            8 => Some("Japanese".to_string()),
            10 => Some("Chinese".to_string()),
            21 => Some("Korean".to_string()),
            _ => None,
        },
        "IndexerFlagSpecification" => match v {
            1 => Some("G_Freeleech".to_string()),
            2 => Some("G_Halfleech".to_string()),
            4 => Some("G_DoubleUpload".to_string()),
            8 => Some("PTP_Golden".to_string()),
            16 => Some("PTP_Approved".to_string()),
            32 => Some("G_Internal".to_string()),
            64 => Some("G_Scene".to_string()),
            128 => Some("G_Freeleech75".to_string()),
            256 => Some("G_Freeleech25".to_string()),
            512 => Some("G_Nuked".to_string()),
            _ => Some(v.to_string()),
        },
        _ => Some(v.to_string()),
    }
}

fn url_filename_stem(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let raw_file = without_query.rsplit('/').next().unwrap_or("item");
    let stem = raw_file
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(raw_file);
    stem.replace("%20", " ")
}

/// Extract a stable slug from a URL filename stem using `rsplit_once('.')` and `%20` decoding.
pub fn slug_from_url(url: &str, fallback_name: &str) -> String {
    let stem = url_filename_stem(url);
    let slug = slugify(&stem);
    if slug.is_empty() {
        slugify(fallback_name)
    } else {
        slug
    }
}

pub fn slugify(input: &str) -> String {
    input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}
