pub mod anime;
pub mod tmdb;
pub mod tvmaze;
pub mod tvdb;

use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use reqwest::StatusCode;
use serde::{Deserialize, Deserializer, Serialize};

use marquee_domain::MediaType;

use crate::resilience::parse_retry_after;

pub use anime::{
    AniListMediaInfo, AniListNextAiring, AniListRelation, AnimeClient, AnimeCourAiring,
    CorrelatedEpisodeUpdate, DEFAULT_ANILIST_URL, DEFAULT_FRIBB_URL, DEFAULT_XEM_BASE_URL,
    FribbEntry, FribbIndex, FribbSyncResult, ShowEpisodeKey, XemEpisodeMapping,
    collect_unique_aliases, correlate_anime_episodes, normalize_episode_ordering,
};
pub use tmdb::{
    DEFAULT_TMDB_BASE_URL, DEFAULT_TMDB_LANGUAGE, DEFAULT_TMDB_REGION, TMDB_BACKDROP_BASE,
    TMDB_IMAGE_BASE, TmdbClient, TmdbCollectionDetails, TmdbCollectionPart, TmdbDiscoverEntry,
    TmdbEpisodeGroupDetails, TmdbEpisodeGroupSeason, TmdbEpisodeGroupSummary, TmdbEpisodeSummary,
    TmdbMovieDetails, TmdbMultiSearchResult, TmdbPreferences, TmdbSearchResult, TmdbSeasonSummary,
    TmdbTestOutcome, TmdbTvDetails, episode_group_type_label,
};
pub use tvdb::{
    DEFAULT_TVDB_BASE_URL, TvdbClient, TvdbEpisode, TvdbSeriesExtended, TvdbTestOutcome,
};
pub use tvmaze::{
    DEFAULT_TVMAZE_BASE_URL, TvMazeClient, TvMazeEpisodeAir, TvMazeShowMeta,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetadataSearchResult {
    pub external_id: String,
    pub media_type: MediaType,
    pub title: String,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
}

#[async_trait]
pub trait MetadataProvider: Send + Sync {
    async fn search(
        &self,
        query: &str,
        media_type: Option<MediaType>,
    ) -> Result<Vec<MetadataSearchResult>>;
}

/// Serde helper that treats explicit JSON `null` identically to a missing field for `Default` types.
pub(crate) fn deserialize_null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    let opt = Option::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

/// Send a metadata HTTP request with bounded `HTTP 429 Retry-After` backoff (up to 2 retries, 1..=5s wait).
pub(crate) async fn send_with_429_retry<F>(
    provider_label: &str,
    mut make_req: F,
) -> Result<reqwest::Response>
where
    F: FnMut() -> reqwest::RequestBuilder,
{
    for attempt in 0..3 {
        let res = make_req().send().await.map_err(|e| e.without_url())?;
        if res.status() == StatusCode::TOO_MANY_REQUESTS && attempt < 2 {
            let wait = parse_retry_after(res.headers())
                .unwrap_or_else(|| Duration::from_secs(1))
                .clamp(Duration::from_secs(1), Duration::from_secs(5));
            tracing::warn!(
                provider = provider_label,
                attempt = attempt + 1,
                wait_ms = wait.as_millis() as u64,
                "metadata API rate-limited (HTTP 429); backing off"
            );
            tokio::time::sleep(wait).await;
            continue;
        }
        return Ok(res);
    }
    unreachable!("loop always returns on attempt == 2")
}
