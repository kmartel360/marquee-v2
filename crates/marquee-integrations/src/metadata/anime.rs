use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, TimeZone, Utc};
use reqwest::StatusCode;
use serde::{Deserialize, Deserializer, Serialize};

use marquee_domain::EpisodeOrdering;

use crate::http::{
    DEFAULT_MAX_RESPONSE_BYTES, HttpClientFactory, read_limited_bytes, read_limited_json,
    reject_cloud_metadata_url,
};
use crate::metadata::{deserialize_null_default, send_with_429_retry};
use crate::resilience::HttpResilience;

pub const DEFAULT_ANILIST_URL: &str = "https://graphql.anilist.co";
pub const DEFAULT_FRIBB_URL: &str =
    "https://raw.githubusercontent.com/Fribb/anime-lists/master/anime-list-full.json";
pub const DEFAULT_XEM_BASE_URL: &str = "https://thexem.info";

const ANILIST_TIMEOUT: Duration = Duration::from_secs(12);
const FRIBB_TIMEOUT: Duration = Duration::from_secs(60);
const FRIBB_MAX_BYTES: usize = 50 * 1024 * 1024;
const XEM_TIMEOUT: Duration = Duration::from_secs(10);

pub fn normalize_episode_ordering(raw: &str) -> EpisodeOrdering {
    match raw.trim().to_ascii_lowercase().as_str() {
        "tmdb_episode_group" | "episode_group" => EpisodeOrdering::TmdbEpisodeGroup,
        "absolute" => EpisodeOrdering::Absolute,
        "tvdb_aired" | "tvdb" => EpisodeOrdering::TvdbAired,
        _ => EpisodeOrdering::TmdbAired,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AniListRelation {
    pub relation_type: String,
    pub anilist_id: i32,
    pub title: String,
    pub format: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AniListNextAiring {
    pub episode: i32,
    pub airing_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AniListMediaInfo {
    pub anilist_id: i32,
    pub mal_id: Option<i32>,
    pub title_romaji: Option<String>,
    pub title_english: Option<String>,
    pub title_native: Option<String>,
    pub synonyms: Vec<String>,
    pub episodes: Option<i32>,
    pub format: Option<String>,
    pub status: Option<String>,
    pub next_airing: Option<AniListNextAiring>,
    pub relations: Vec<AniListRelation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FribbEntry {
    pub id: String,
    pub anilist_id: Option<i32>,
    pub anidb_id: Option<i32>,
    pub mal_id: Option<i32>,
    pub tmdb_id: Option<i32>,
    pub tvdb_id: Option<i32>,
    pub imdb_id: Option<String>,
    pub media_type: String,
    pub season_tmdb: Option<i32>,
    pub season_tvdb: Option<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct FribbIndex {
    pub etag: Option<String>,
    entries: Vec<FribbEntry>,
    by_tmdb: HashMap<i32, Vec<usize>>,
    by_tvdb: HashMap<i32, Vec<usize>>,
    by_anilist: HashMap<i32, usize>,
    by_anidb: HashMap<i32, usize>,
    by_mal: HashMap<i32, usize>,
}

impl FribbIndex {
    pub fn from_entries(etag: Option<String>, entries: Vec<FribbEntry>) -> Self {
        let mut by_tmdb: HashMap<i32, Vec<usize>> = HashMap::new();
        let mut by_tvdb: HashMap<i32, Vec<usize>> = HashMap::new();
        let mut by_anilist = HashMap::new();
        let mut by_anidb = HashMap::new();
        let mut by_mal = HashMap::new();

        for (idx, entry) in entries.iter().enumerate() {
            if let Some(tmdb) = entry.tmdb_id {
                by_tmdb.entry(tmdb).or_default().push(idx);
            }
            if let Some(tvdb) = entry.tvdb_id {
                by_tvdb.entry(tvdb).or_default().push(idx);
            }
            if let Some(al) = entry.anilist_id {
                by_anilist.entry(al).or_insert(idx);
            }
            if let Some(adb) = entry.anidb_id {
                by_anidb.entry(adb).or_insert(idx);
            }
            if let Some(mal) = entry.mal_id {
                by_mal.entry(mal).or_insert(idx);
            }
        }

        Self {
            etag,
            entries,
            by_tmdb,
            by_tvdb,
            by_anilist,
            by_anidb,
            by_mal,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[FribbEntry] {
        &self.entries
    }

    pub fn lookup_by_tmdb(&self, tmdb_id: i32) -> Vec<&FribbEntry> {
        self.by_tmdb
            .get(&tmdb_id)
            .map(|idxs| idxs.iter().filter_map(|&i| self.entries.get(i)).collect())
            .unwrap_or_default()
    }

    pub fn lookup_by_tvdb(&self, tvdb_id: i32) -> Vec<&FribbEntry> {
        self.by_tvdb
            .get(&tvdb_id)
            .map(|idxs| idxs.iter().filter_map(|&i| self.entries.get(i)).collect())
            .unwrap_or_default()
    }

    pub fn lookup_by_anilist(&self, anilist_id: i32) -> Option<&FribbEntry> {
        self.by_anilist
            .get(&anilist_id)
            .and_then(|&i| self.entries.get(i))
    }

    pub fn lookup_by_anidb(&self, anidb_id: i32) -> Option<&FribbEntry> {
        self.by_anidb
            .get(&anidb_id)
            .and_then(|&i| self.entries.get(i))
    }

    pub fn lookup_by_mal(&self, mal_id: i32) -> Option<&FribbEntry> {
        self.by_mal.get(&mal_id).and_then(|&i| self.entries.get(i))
    }
}

#[derive(Debug, Clone)]
pub enum FribbSyncResult {
    SkippedNotModified,
    Updated {
        etag: Option<String>,
        total_parsed: usize,
        skipped_malformed: usize,
        indexed: usize,
        index: Arc<FribbIndex>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct XemEpisodeMapping {
    pub tvdb_season: i32,
    pub tvdb_episode: i32,
    pub tvdb_absolute: Option<i32>,
    pub scene_season: Option<i32>,
    pub scene_episode: Option<i32>,
    pub scene_absolute: Option<i32>,
    pub anidb_season: Option<i32>,
    pub anidb_episode: Option<i32>,
    pub anidb_absolute: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowEpisodeKey {
    pub season_number: i32,
    pub episode_number: i32,
    pub existing_absolute: Option<i32>,
    pub has_air_timestamp: bool,
}

#[derive(Debug, Clone)]
pub struct AnimeCourAiring {
    pub anilist_id: i32,
    pub season_tmdb: Option<i32>,
    pub season_tvdb: Option<i32>,
    pub next_airing: Option<AniListNextAiring>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorrelatedEpisodeUpdate {
    pub season_number: i32,
    pub episode_number: i32,
    pub absolute_number: Option<i32>,
    pub scene_season: Option<i32>,
    pub scene_episode: Option<i32>,
    pub scene_absolute: Option<i32>,
    pub air_timestamp: Option<DateTime<Utc>>,
}

pub fn collect_unique_aliases(info: &AniListMediaInfo, extra: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |val: &str| {
        let trimmed = val.trim();
        if trimmed.is_empty() || trimmed.len() > 200 {
            return;
        }
        let key = trimmed.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(trimmed.to_string());
        }
    };

    if let Some(t) = info.title_english.as_deref() {
        push(t);
    }
    if let Some(t) = info.title_romaji.as_deref() {
        push(t);
    }
    if let Some(t) = info.title_native.as_deref() {
        push(t);
    }
    for s in &info.synonyms {
        push(s);
    }
    for e in extra {
        push(e);
    }
    out
}

/// Correlate sequential/TMDB show episodes against TheXEM mappings and multi-cour AniList `nextAiringEpisode`.
///
/// Multi-cour rule: AniList restarts episode numbers at `1` per cour entry. When `FribbEntry.season_tmdb`
/// (or `season_tvdb`) is present on a cour, we match `(ep.season_number == cour_season && ep.episode_number == na.episode)`.
/// Otherwise we fall back to `absolute_number == na.episode` or `(season_number == 1 && episode_number == na.episode)`.
pub fn correlate_anime_episodes(
    episodes: &[ShowEpisodeKey],
    xem_mappings: &[XemEpisodeMapping],
    cours: &[AnimeCourAiring],
) -> Vec<CorrelatedEpisodeUpdate> {
    let xem_by_tvdb: HashMap<(i32, i32), &XemEpisodeMapping> = xem_mappings
        .iter()
        .map(|m| ((m.tvdb_season, m.tvdb_episode), m))
        .collect();

    let mut running_abs = 0i32;
    let mut updates = Vec::with_capacity(episodes.len());

    for ep in episodes {
        if ep.season_number > 0 {
            running_abs += 1;
        }
        let target_abs = ep
            .existing_absolute
            .or((ep.season_number > 0).then_some(running_abs));
        let xem = xem_by_tvdb.get(&(ep.season_number, ep.episode_number)).copied();
        let absolute_number = xem.and_then(|x| x.tvdb_absolute).or(target_abs);

        let mut air_timestamp = None;
        if !ep.has_air_timestamp {
            for cour in cours {
                let Some(na) = &cour.next_airing else {
                    continue;
                };
                let target_season = cour.season_tmdb.or(cour.season_tvdb);
                let matched = match target_season {
                    Some(s) => ep.season_number == s && ep.episode_number == na.episode,
                    None => {
                        absolute_number == Some(na.episode)
                            || (ep.season_number == 1 && ep.episode_number == na.episode)
                    }
                };
                if matched
                    && let Some(dt) = Utc.timestamp_opt(na.airing_at, 0).single()
                {
                    air_timestamp = Some(dt);
                    break;
                }
            }
        }

        updates.push(CorrelatedEpisodeUpdate {
            season_number: ep.season_number,
            episode_number: ep.episode_number,
            absolute_number,
            scene_season: xem.and_then(|x| x.scene_season),
            scene_episode: xem.and_then(|x| x.scene_episode),
            scene_absolute: xem.and_then(|x| x.scene_absolute),
            air_timestamp,
        });
    }

    updates
}

const ANILIST_BY_ID_QUERY: &str = r#"
query ($id: Int) {
  Media(id: $id, type: ANIME) {
    id
    idMal
    format
    status
    episodes
    title {
      romaji
      english
      native
    }
    synonyms
    nextAiringEpisode {
      episode
      airingAt
    }
    relations {
      edges {
        relationType
        node {
          id
          format
          title {
            romaji
            english
          }
        }
      }
    }
  }
}
"#;

const ANILIST_SEARCH_QUERY: &str = r#"
query ($search: String) {
  Page(page: 1, perPage: 5) {
    media(search: $search, type: ANIME, sort: POPULARITY_DESC) {
      id
      idMal
      format
      status
      episodes
      title {
        romaji
        english
        native
      }
      synonyms
      nextAiringEpisode {
        episode
        airingAt
      }
      relations {
        edges {
          relationType
          node {
            id
            format
            title {
              romaji
              english
            }
          }
        }
      }
    }
  }
}
"#;

#[derive(Deserialize)]
struct AniListErrorItem {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    status: Option<i32>,
}

#[derive(Deserialize)]
struct AniListSingleResponse {
    data: Option<AniListSingleData>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    errors: Vec<AniListErrorItem>,
}

#[derive(Deserialize)]
struct AniListSingleData {
    #[serde(rename = "Media")]
    media: Option<AniListMediaRaw>,
}

#[derive(Deserialize)]
struct AniListPageResponse {
    data: Option<AniListPageData>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    errors: Vec<AniListErrorItem>,
}

#[derive(Deserialize)]
struct AniListPageData {
    #[serde(rename = "Page")]
    page: Option<AniListPageInner>,
}

#[derive(Deserialize)]
struct AniListPageInner {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    media: Vec<AniListMediaRaw>,
}

#[derive(Deserialize)]
struct AniListMediaRaw {
    id: i32,
    #[serde(rename = "idMal")]
    id_mal: Option<i32>,
    format: Option<String>,
    status: Option<String>,
    episodes: Option<i32>,
    title: Option<AniListTitleRaw>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    synonyms: Vec<String>,
    #[serde(rename = "nextAiringEpisode")]
    next_airing_episode: Option<AniListNextAiringRaw>,
    relations: Option<AniListRelationsRaw>,
}

#[derive(Deserialize)]
struct AniListTitleRaw {
    romaji: Option<String>,
    english: Option<String>,
    native: Option<String>,
}

#[derive(Deserialize)]
struct AniListNextAiringRaw {
    episode: i32,
    #[serde(rename = "airingAt")]
    airing_at: i64,
}

#[derive(Deserialize)]
struct AniListRelationsRaw {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    edges: Vec<AniListRelationEdgeRaw>,
}

#[derive(Deserialize)]
struct AniListRelationEdgeRaw {
    #[serde(rename = "relationType")]
    relation_type: Option<String>,
    node: Option<AniListRelationNodeRaw>,
}

#[derive(Deserialize)]
struct AniListRelationNodeRaw {
    id: i32,
    format: Option<String>,
    title: Option<AniListTitleRaw>,
}

impl From<AniListMediaRaw> for AniListMediaInfo {
    fn from(raw: AniListMediaRaw) -> Self {
        let (title_romaji, title_english, title_native) = match raw.title {
            Some(t) => (
                t.romaji.filter(|s| !s.trim().is_empty()),
                t.english.filter(|s| !s.trim().is_empty()),
                t.native.filter(|s| !s.trim().is_empty()),
            ),
            None => (None, None, None),
        };
        let relations = raw
            .relations
            .map(|r| {
                r.edges
                    .into_iter()
                    .filter_map(|e| {
                        let node = e.node?;
                        let title = node
                            .title
                            .and_then(|t| t.english.or(t.romaji))
                            .unwrap_or_default();
                        if title.trim().is_empty() {
                            return None;
                        }
                        Some(AniListRelation {
                            relation_type: e.relation_type.unwrap_or_else(|| "OTHER".to_string()),
                            anilist_id: node.id,
                            title,
                            format: node.format,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        Self {
            anilist_id: raw.id,
            mal_id: raw.id_mal,
            title_romaji,
            title_english,
            title_native,
            synonyms: raw
                .synonyms
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            episodes: raw.episodes,
            format: raw.format,
            status: raw.status,
            next_airing: raw.next_airing_episode.map(|n| AniListNextAiring {
                episode: n.episode,
                airing_at: n.airing_at,
            }),
            relations,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum FribbTmdbId {
    Int(i32),
    Str(String),
    Obj {
        tv: Option<i32>,
        movie: Option<i32>,
    },
}

impl FribbTmdbId {
    fn as_id(&self) -> Option<i32> {
        match self {
            Self::Int(v) if *v > 0 => Some(*v),
            Self::Str(s) => s.trim().parse::<i32>().ok().filter(|&v| v > 0),
            Self::Obj { tv, movie } => tv.or(*movie).filter(|&v| v > 0),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct FribbSeasonMap {
    tmdb: Option<i32>,
    tvdb: Option<i32>,
}

#[derive(Deserialize)]
struct FribbEntryRaw {
    #[serde(default)]
    anilist_id: Option<i32>,
    #[serde(default)]
    anidb_id: Option<i32>,
    #[serde(default)]
    mal_id: Option<i32>,
    #[serde(default)]
    themoviedb_id: Option<FribbTmdbId>,
    #[serde(default)]
    thetvdb_id: Option<i32>,
    #[serde(default)]
    imdb_id: Option<String>,
    #[serde(rename = "type", default)]
    entry_type: Option<String>,
    #[serde(default)]
    season: Option<FribbSeasonMap>,
}

fn normalize_fribb_type(raw: Option<&str>) -> String {
    match raw.unwrap_or("").trim().to_ascii_uppercase().as_str() {
        "MOVIE" => "movie".to_string(),
        "OVA" => "ova".to_string(),
        "ONA" => "ona".to_string(),
        "SPECIAL" => "special".to_string(),
        _ => "tv".to_string(),
    }
}

fn deterministic_mapping_id(e: &FribbEntryRaw, idx: usize) -> String {
    if let Some(al) = e.anilist_id {
        format!("fribb:al:{al}")
    } else if let Some(adb) = e.anidb_id {
        format!("fribb:adb:{adb}")
    } else if let Some(mal) = e.mal_id {
        format!("fribb:mal:{mal}")
    } else {
        format!("fribb:row:{idx}")
    }
}

#[derive(Deserialize)]
struct XemResponse {
    result: Option<String>,
    #[serde(default, deserialize_with = "deserialize_xem_data")]
    data: Vec<XemDataRow>,
}

#[derive(Deserialize)]
struct XemDataRow {
    tvdb: Option<XemNumSet>,
    scene: Option<XemNumSet>,
    anidb: Option<XemNumSet>,
}

#[derive(Deserialize)]
struct XemNumSet {
    season: Option<i32>,
    episode: Option<i32>,
    absolute: Option<i32>,
}

/// TheXEM returns `"data": "failure"` (a string) or `"data": null` or an empty object when a mapping
/// does not exist. Deserialize all non-array shapes safely to an empty vector.
fn deserialize_xem_data<'de, D>(deserializer: D) -> std::result::Result<Vec<XemDataRow>, D::Error>
where
    D: Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    match val {
        serde_json::Value::Array(items) => {
            let mut rows = Vec::with_capacity(items.len());
            for item in items {
                if let Ok(row) = serde_json::from_value::<XemDataRow>(item) {
                    rows.push(row);
                }
            }
            Ok(rows)
        }
        _ => Ok(Vec::new()),
    }
}

/// Hardened Anime metadata adapter combining AniList GraphQL, Fribb `anime-lists`, and TheXEM.
/// Owns its in-memory `FribbIndex` lock cleanly with zero process-global `OnceLock`.
#[derive(Clone)]
pub struct AnimeClient {
    http: HttpClientFactory,
    resilience: HttpResilience,
    anilist_url: String,
    fribb_url: String,
    xem_base_url: String,
    fribb_cache: Arc<RwLock<Option<Arc<FribbIndex>>>>,
}

impl std::fmt::Debug for AnimeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimeClient")
            .field("anilist_url", &self.anilist_url)
            .field("fribb_url", &self.fribb_url)
            .field("xem_base_url", &self.xem_base_url)
            .finish()
    }
}

impl AnimeClient {
    pub fn new(
        http: HttpClientFactory,
        anilist_url: impl AsRef<str>,
        fribb_url: impl AsRef<str>,
        xem_base_url: impl AsRef<str>,
    ) -> Result<Self> {
        let anilist_url = normalize_endpoint(anilist_url.as_ref(), DEFAULT_ANILIST_URL);
        let fribb_url = normalize_endpoint(fribb_url.as_ref(), DEFAULT_FRIBB_URL);
        let xem_base_url = normalize_endpoint(xem_base_url.as_ref(), DEFAULT_XEM_BASE_URL);

        reject_cloud_metadata_url(&anilist_url)?;
        reject_cloud_metadata_url(&fribb_url)?;
        reject_cloud_metadata_url(&xem_base_url)?;

        Ok(Self {
            http,
            resilience: HttpResilience::new(),
            anilist_url,
            fribb_url,
            xem_base_url,
            fribb_cache: Arc::new(RwLock::new(None)),
        })
    }

    pub fn with_resilience(mut self, resilience: HttpResilience) -> Self {
        self.resilience = resilience;
        self
    }

    pub fn cached_fribb_index(&self) -> Option<Arc<FribbIndex>> {
        self.fribb_cache
            .read()
            .expect("fribb index lock poisoned")
            .clone()
    }

    pub async fn fetch_anilist_by_id(&self, anilist_id: i32) -> Result<Option<AniListMediaInfo>> {
        let client = self.http.build(false, None)?;
        let body = serde_json::json!({
            "query": ANILIST_BY_ID_QUERY,
            "variables": { "id": anilist_id },
        });
        let res = send_with_429_retry("anilist", || {
            client
                .post(&self.anilist_url)
                .timeout(ANILIST_TIMEOUT)
                .json(&body)
        })
        .await
        .context("AniList GraphQL request failed")?;

        if res.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !res.status().is_success() {
            bail!("AniList returned HTTP {}", res.status());
        }

        let parsed: AniListSingleResponse = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .context("Invalid AniList JSON")?;
        if !parsed.errors.is_empty() {
            let is_not_found = parsed.errors.iter().all(|e| {
                e.status == Some(404)
                    || e.message
                        .as_deref()
                        .is_some_and(|m| m.eq_ignore_ascii_case("Not Found."))
                    || e.message
                        .as_deref()
                        .is_some_and(|m| m.eq_ignore_ascii_case("Not Found"))
            });
            if is_not_found {
                return Ok(None);
            }
            let msgs: Vec<&str> = parsed
                .errors
                .iter()
                .filter_map(|e| e.message.as_deref())
                .collect();
            bail!("AniList GraphQL error: {}", msgs.join("; "));
        }
        Ok(parsed
            .data
            .and_then(|d| d.media)
            .map(AniListMediaInfo::from))
    }

    pub async fn search_anilist_by_title(&self, title: &str) -> Result<Vec<AniListMediaInfo>> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let client = self.http.build(false, None)?;
        let body = serde_json::json!({
            "query": ANILIST_SEARCH_QUERY,
            "variables": { "search": trimmed },
        });
        let res = send_with_429_retry("anilist", || {
            client
                .post(&self.anilist_url)
                .timeout(ANILIST_TIMEOUT)
                .json(&body)
        })
        .await
        .context("AniList GraphQL search failed")?;

        if !res.status().is_success() {
            bail!("AniList search returned HTTP {}", res.status());
        }

        let parsed: AniListPageResponse = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .context("Invalid AniList search JSON")?;
        if !parsed.errors.is_empty() {
            let msgs: Vec<&str> = parsed
                .errors
                .iter()
                .filter_map(|e| e.message.as_deref())
                .collect();
            bail!("AniList GraphQL search error: {}", msgs.join("; "));
        }

        Ok(parsed
            .data
            .and_then(|d| d.page)
            .map(|p| p.media.into_iter().map(AniListMediaInfo::from).collect())
            .unwrap_or_default())
    }

    pub async fn sync_fribb_index(&self, if_none_match: Option<&str>) -> Result<FribbSyncResult> {
        let client = self.http.build(false, None)?;
        let mut req = client.get(&self.fribb_url).timeout(FRIBB_TIMEOUT);
        if let Some(etag) = if_none_match.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.header(reqwest::header::IF_NONE_MATCH, etag);
        }

        let res = req
            .send()
            .await
            .map_err(|e| e.without_url())
            .context("Failed to fetch Fribb anime-lists")?;

        if res.status() == StatusCode::NOT_MODIFIED {
            return Ok(FribbSyncResult::SkippedNotModified);
        }
        if !res.status().is_success() {
            bail!("Fribb anime-lists returned HTTP {}", res.status());
        }

        let new_etag = res
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let bytes = read_limited_bytes(res, FRIBB_MAX_BYTES)
            .await
            .context("Failed reading Fribb anime-lists body")?;
        let raw_values: Vec<serde_json::Value> =
            serde_json::from_slice(&bytes).context("Invalid Fribb anime-lists top-level JSON")?;
        let total_parsed = raw_values.len();

        let mut skipped_malformed = 0usize;
        let mut seen_ids = HashSet::with_capacity(total_parsed);
        let mut entries = Vec::with_capacity(total_parsed);

        for (idx, val) in raw_values.into_iter().enumerate() {
            let Ok(e) = serde_json::from_value::<FribbEntryRaw>(val) else {
                skipped_malformed += 1;
                continue;
            };
            let tmdb_id = e.themoviedb_id.as_ref().and_then(FribbTmdbId::as_id);
            let id_count = [
                e.anilist_id.is_some(),
                e.anidb_id.is_some(),
                e.mal_id.is_some(),
                tmdb_id.is_some(),
                e.thetvdb_id.is_some(),
            ]
            .into_iter()
            .filter(|&b| b)
            .count();
            if id_count < 2 {
                continue;
            }

            let id = deterministic_mapping_id(&e, idx);
            if !seen_ids.insert(id.clone()) {
                continue;
            }

            let (season_tmdb, season_tvdb) = match e.season {
                Some(s) => (s.tmdb, s.tvdb),
                None => (None, None),
            };

            entries.push(FribbEntry {
                id,
                anilist_id: e.anilist_id,
                anidb_id: e.anidb_id,
                mal_id: e.mal_id,
                tmdb_id,
                tvdb_id: e.thetvdb_id,
                imdb_id: e.imdb_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                media_type: normalize_fribb_type(e.entry_type.as_deref()),
                season_tmdb,
                season_tvdb,
            });
        }

        let indexed = entries.len();
        let index = Arc::new(FribbIndex::from_entries(new_etag.clone(), entries));
        {
            let mut guard = self.fribb_cache.write().expect("fribb index lock poisoned");
            *guard = Some(Arc::clone(&index));
        }

        Ok(FribbSyncResult::Updated {
            etag: new_etag,
            total_parsed,
            skipped_malformed,
            indexed,
            index,
        })
    }

    pub async fn fetch_xem_mappings(&self, origin: &str, id: i32) -> Result<Vec<XemEpisodeMapping>> {
        let clean_origin = origin.trim().to_ascii_lowercase();
        if !matches!(clean_origin.as_str(), "tvdb" | "anidb") {
            bail!("Unsupported TheXEM origin '{origin}'; expected 'tvdb' or 'anidb'");
        }

        let client = self.http.build(false, None)?;
        let url = format!("{}/map/all", self.xem_base_url);
        let id_str = id.to_string();
        let res = send_with_429_retry("thexem", || {
            client
                .get(&url)
                .timeout(XEM_TIMEOUT)
                .query(&[("id", id_str.as_str()), ("origin", clean_origin.as_str())])
        })
        .await
        .context("TheXEM request failed")?;

        if res.status() == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !res.status().is_success() {
            bail!("TheXEM returned HTTP {}", res.status());
        }

        let parsed: XemResponse = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .context("Invalid TheXEM JSON")?;
        if parsed.result.as_deref() != Some("success") {
            return Ok(Vec::new());
        }

        let mut out = Vec::new();
        for row in parsed.data {
            let Some(tvdb) = row.tvdb else { continue };
            let (Some(s), Some(e)) = (tvdb.season, tvdb.episode) else {
                continue;
            };
            let scene = row.scene;
            let anidb = row.anidb;
            out.push(XemEpisodeMapping {
                tvdb_season: s,
                tvdb_episode: e,
                tvdb_absolute: tvdb.absolute,
                scene_season: scene.as_ref().and_then(|x| x.season),
                scene_episode: scene.as_ref().and_then(|x| x.episode),
                scene_absolute: scene.as_ref().and_then(|x| x.absolute),
                anidb_season: anidb.as_ref().and_then(|x| x.season),
                anidb_episode: anidb.as_ref().and_then(|x| x.episode),
                anidb_absolute: anidb.as_ref().and_then(|x| x.absolute),
            });
        }
        Ok(out)
    }

    pub async fn fetch_xem_by_tvdb(&self, tvdb_id: i32) -> Result<Vec<XemEpisodeMapping>> {
        self.fetch_xem_mappings("tvdb", tvdb_id).await
    }

    pub async fn fetch_xem_by_anidb(&self, anidb_id: i32) -> Result<Vec<XemEpisodeMapping>> {
        self.fetch_xem_mappings("anidb", anidb_id).await
    }
}

fn normalize_endpoint(raw: &str, default_url: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        default_url.to_string()
    } else {
        trimmed.to_string()
    }
}
