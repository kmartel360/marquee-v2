use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use marquee_domain::{DownloadProtocol, MediaType};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientTestResult {
    pub ok: bool,
    pub message: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueItem {
    pub external_id: String,
    pub title: String,
    pub category: Option<String>,
    pub labels: Vec<String>,
    pub state: String,
    pub progress: f64,
    pub size_bytes: i64,
    pub remaining_bytes: i64,
    pub eta_secs: Option<i64>,
    pub download_speed_bytes: Option<i64>,
    pub save_path: Option<String>,
    pub content_path: Option<String>,
    pub ratio: Option<f64>,
    pub seeding_time_secs: Option<i64>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFileEntry {
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct AddDownloadRequest {
    pub protocol: DownloadProtocol,
    pub download_url: String,
    pub title: String,
    pub category: String,
    pub paused: bool,
    pub seed_ratio_limit: Option<f64>,
    pub seed_time_limit_mins: Option<i32>,
}

#[derive(Debug, Clone)]
pub struct AddDownloadResult {
    pub external_id: Option<String>,
}

#[async_trait]
pub trait DownloadClient: Send + Sync {
    async fn test(&self) -> Result<ClientTestResult>;
    async fn list_queue(&self) -> Result<Vec<QueueItem>>;
    async fn add(&self, req: &AddDownloadRequest) -> Result<AddDownloadResult>;
    async fn remove(&self, external_id: &str, delete_files: bool) -> Result<()>;
    async fn list_files(&self, external_id: &str) -> Result<Vec<TorrentFileEntry>>;
    async fn relocate(&self, external_id: &str, target_path: &str) -> Result<()>;
    async fn set_seed_limits(
        &self,
        external_id: &str,
        ratio: Option<f64>,
        mins: Option<i32>,
    ) -> Result<()>;
}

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
    async fn search(&self, query: &str, media_type: Option<MediaType>) -> Result<Vec<MetadataSearchResult>>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaServerTestResult {
    pub ok: bool,
    pub server_name: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
}

#[async_trait]
pub trait MediaServerClient: Send + Sync {
    async fn test(&self) -> Result<MediaServerTestResult>;
    async fn refresh_path(&self, path: &str) -> Result<()>;
    async fn refresh_all(&self) -> Result<()>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationPayload {
    pub event: String,
    pub title: String,
    pub message: String,
    pub fields: Vec<(String, String)>,
}

#[async_trait]
pub trait NotificationChannel: Send + Sync {
    async fn send(&self, payload: &NotificationPayload) -> Result<()>;
}
