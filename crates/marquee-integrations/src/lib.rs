pub mod downloads;
pub mod http;
pub mod media_servers;
pub mod mediainfo;
pub mod notifications;
pub mod resilience;

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use marquee_domain::{DownloadProtocol, MediaType};

pub use downloads::{
    AddDownloadRequest, AddDownloadResult, ClientConnection, ClientTestResult, DownloadClient,
    HttpDownloadClient, QueueItem, RemotePathMappingRule, ResolvedTorrentPayload, TorrentFileEntry,
    apply_remote_path_mappings, build_download_client, client_protocol, extract_magnet_infohash,
    is_blackhole, normalize_client_tags, resolve_torrent_payload,
};
pub use http::{
    HttpClientFactory, is_blocked_metadata_ip, redact_additional_params, redact_url_secrets,
    reject_cloud_metadata_url, same_url_origin,
};
pub use media_servers::{
    HttpMediaServerClient, MediaServerClient, MediaServerEvent, MediaServerTestResult, PathMapping,
    PlexDiscoveryStore, RemoteLibraryInfo, apply_path_mappings,
};
pub use mediainfo::{MediaInfoProber, ProbedMediaInfo, ffprobe_available, parse_ffprobe_json};
pub use notifications::{
    ChannelPublicConfig, ChannelSecretConfig, HttpNotificationChannel, NotificationChannel,
    NotificationEvent, NotificationPayload, hmac_sha256_hex,
};
pub use resilience::{HttpResilience, TransientError, is_transient_status};

// ============================================================================
// Phase 2B-2 Forward-Compatible Contracts (Indexers & Metadata Providers)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexerCapabilities {
    pub supports_movies: bool,
    pub supports_tv: bool,
    pub supports_anime: bool,
    pub categories: Vec<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchQueryParams {
    pub query: Option<String>,
    pub media_type: Option<MediaType>,
    pub tmdb_id: Option<i32>,
    pub tvdb_id: Option<i32>,
    pub imdb_id: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub categories: Vec<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawRelease {
    pub guid: String,
    pub title: String,
    pub download_url: String,
    pub info_url: Option<String>,
    pub protocol: DownloadProtocol,
    pub size_bytes: Option<i64>,
    pub seeders: Option<i32>,
    pub peers: Option<i32>,
    pub published_at: Option<DateTime<Utc>>,
    pub flags: Vec<String>,
}

#[async_trait]
pub trait IndexerClient: Send + Sync {
    async fn capabilities(&self) -> Result<IndexerCapabilities>;
    async fn search(&self, query: &SearchQueryParams) -> Result<Vec<RawRelease>>;
    async fn rss(&self, categories: &[i32]) -> Result<Vec<RawRelease>>;
}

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
