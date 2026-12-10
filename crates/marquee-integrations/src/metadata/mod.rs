pub mod anime;
pub mod tmdb;
pub mod tvmaze;
pub mod tvdb;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use marquee_domain::MediaType;

pub(crate) use crate::http::deserialize_null_default;
use crate::resilience::HttpResilience;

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

/// Send a metadata HTTP request through the instance-owned [`HttpResilience`] retry policy.
pub(crate) async fn send_with_resilience<F>(
    resilience: &HttpResilience,
    provider_label: &str,
    make_req: F,
) -> Result<reqwest::Response>
where
    F: FnMut() -> reqwest::RequestBuilder,
{
    resilience.send_with_retry(provider_label, make_req).await
}
