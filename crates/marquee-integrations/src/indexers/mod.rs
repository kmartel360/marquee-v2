pub mod client;
pub mod prowlarr;

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};

use marquee_domain::{DownloadProtocol, IndexerProtocol, MediaType};

use crate::http::HttpClientFactory;
use crate::resilience::HttpResilience;

pub use client::{
    build_api_url_with_path, fetch_rss_feed, normalize_torznab_flag, parse_caps_xml,
    parse_rss_xml, probe_capabilities, resolve_search_categories, search_indexer,
};
pub use prowlarr::{
    ProwlarrClient, ProwlarrSnapshot, ProwlarrSystemStatus, ProwlarrTag,
    SyncedProwlarrDownloadClient, SyncedProwlarrIndexer, build_client_url, indexer_matches_tags,
    is_masked_secret, is_prowlarr_proxy_url,
};

/// Pure indexer connection & query configuration (replaces v1's SeaORM `indexers::Model` dependency).
#[derive(Debug, Clone)]
pub struct IndexerConfig {
    pub id: String,
    pub name: String,
    pub protocol: IndexerProtocol,
    pub base_url: String,
    pub api_path: Option<String>,
    pub api_key: Option<SecretString>,
    pub categories: Vec<i32>,
    pub rate_limit_per_min: Option<u32>,
    pub additional_params: Option<String>,
    pub retention_days: Option<i32>,
    pub allow_insecure_tls: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexerCategory {
    pub id: i32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexerCapabilities {
    pub server_title: Option<String>,
    pub supports_search: bool,
    pub supports_movies: bool,
    pub supports_tv: bool,
    pub supports_anime: bool,
    pub categories: Vec<IndexerCategory>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchQueryParams {
    pub query: Option<String>,
    pub media_type: Option<MediaType>,
    pub year: Option<i32>,
    pub tmdb_id: Option<i32>,
    pub tvdb_id: Option<i32>,
    pub imdb_id: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub categories: Vec<i32>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RawRelease {
    pub guid: String,
    pub title: String,
    pub download_url: String,
    pub info_url: Option<String>,
    pub protocol: DownloadProtocol,
    pub size_bytes: Option<u64>,
    pub seeders: Option<i32>,
    pub peers: Option<i32>,
    pub grabs: Option<i32>,
    pub info_hash: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub age_hours: Option<f64>,
    pub categories: Vec<i32>,
    pub download_volume_factor: Option<f64>,
    pub is_freeleech: bool,
    pub flags: Vec<String>,
    pub language: Option<String>,
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<i32>,
    pub tvdb_id: Option<i32>,
}

#[derive(Debug, thiserror::Error)]
pub enum IndexerError {
    #[error("Indexer API error {code}: {description}")]
    ApiError { code: i32, description: String },

    #[error("Indexer rate limited (HTTP 429)")]
    RateLimited { retry_after_secs: Option<u64> },

    #[error("Indexer transient HTTP error {0}")]
    TransientHttp(u16),

    #[error("Indexer returned HTTP {0}")]
    HttpStatus(u16),

    #[error("Blocked indexer URL: {0}")]
    SsrfBlocked(String),

    #[error("Invalid indexer XML response: {0}")]
    InvalidXml(String),

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl IndexerError {
    pub fn is_fallback_unsupported_param(&self) -> bool {
        matches!(self, Self::ApiError { code: 201 | 202, .. })
    }
}

#[async_trait]
pub trait IndexerClient: Send + Sync {
    async fn capabilities(&self) -> Result<IndexerCapabilities>;
    async fn search(&self, query: &SearchQueryParams) -> Result<Vec<RawRelease>>;
    async fn rss(&self, categories: &[i32]) -> Result<Vec<RawRelease>>;
}

#[derive(Clone)]
pub struct HttpIndexerClient {
    http: HttpClientFactory,
    resilience: HttpResilience,
    config: IndexerConfig,
}

impl HttpIndexerClient {
    pub fn new(http: HttpClientFactory, resilience: HttpResilience, config: IndexerConfig) -> Self {
        Self {
            http,
            resilience,
            config,
        }
    }

    pub fn config(&self) -> &IndexerConfig {
        &self.config
    }
}

#[async_trait]
impl IndexerClient for HttpIndexerClient {
    async fn capabilities(&self) -> Result<IndexerCapabilities> {
        probe_capabilities(&self.http, &self.config).await
    }

    async fn search(&self, query: &SearchQueryParams) -> Result<Vec<RawRelease>> {
        search_indexer(&self.http, &self.resilience, &self.config, query).await
    }

    async fn rss(&self, categories: &[i32]) -> Result<Vec<RawRelease>> {
        fetch_rss_feed(&self.http, &self.resilience, &self.config, categories).await
    }
}
