pub mod downloads;
pub mod http;
pub mod indexers;
pub mod media_servers;
pub mod mediainfo;
pub mod notifications;
pub mod resilience;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use marquee_domain::MediaType;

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
pub use indexers::{
    HttpIndexerClient, IndexerCapabilities, IndexerCategory, IndexerClient, IndexerConfig,
    IndexerError, ProwlarrClient, ProwlarrSnapshot, ProwlarrSystemStatus, ProwlarrTag, RawRelease,
    SearchQueryParams, SyncedProwlarrDownloadClient, SyncedProwlarrIndexer,
    build_api_url_with_path, build_client_url, fetch_rss_feed, indexer_matches_tags,
    is_masked_secret, is_prowlarr_proxy_url, normalize_torznab_flag, parse_caps_xml,
    parse_rss_xml, probe_capabilities, resolve_search_categories, search_indexer,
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
// Phase 2B-2b Forward-Compatible Contracts (Metadata Providers)
// ============================================================================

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
