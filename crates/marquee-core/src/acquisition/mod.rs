pub mod cdh;
pub mod grab;
pub mod search;

pub use cdh::{
    CdhCycleSummary, JOB_COMPLETED_DOWNLOAD_HANDLING, JOB_MISSING_UPGRADE_SWEEP,
    JOB_PROCESS_DELAYED_GRABS, JOB_RSS_SYNC, QueueEntryView,
};
pub use grab::{
    DelayedProcessSummary, GrabOutcome, GrabReleaseRequest, PendingDelayedGrabView,
    TrackedDownloadView,
};
pub use search::{EvaluatedReleaseView, RssSyncSummary, SweepSummary, TargetSearchResult};

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Duration, Utc};
use marquee_db::entities::{
    activity_history, download_blocklist, download_clients, indexers, media_items,
    remote_path_mappings, version_targets,
};
use marquee_db::{DbPools, PageRequest, Paginated};
use marquee_domain::{
    ActivityEventType, ActivityHistoryId, BlocklistId, DownloadClientId, DownloadClientType,
    DownloadProtocol, EpisodeId, FreeleechMode, IndexerId, IndexerProtocol, LibraryId,
    MediaItemId, MediaType, RemotePathMappingId, TrackedDownloadId, VersionTargetId,
};
use marquee_integrations::downloads::{
    ClientConnection, ClientTestResult, DownloadClient, RemotePathMappingRule,
    build_download_client, client_protocol, is_blackhole,
};
use marquee_integrations::http::{
    HttpClientFactory, configured_env_proxy_url, redact_additional_params, redact_urls_in_text,
    reject_cloud_metadata_url, same_url_origin, validate_base_url,
};
use marquee_integrations::indexers::{
    HttpIndexerClient, IndexerCapabilities, IndexerClient, IndexerConfig, IndexerError,
};
use marquee_integrations::resilience::HttpResilience;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, Set,
};
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config_store::ConfigStore;
use crate::crypto::SecretKey;
use crate::error::{CoreError, is_foreign_key_violation, is_unique_violation};
use crate::events::EventBus;
use crate::importer::ImportService;
use crate::quality::QualityService;

pub(crate) fn aad_download_client(id: i64) -> Vec<u8> {
    format!("download_clients:secret_enc:{id}").into_bytes()
}

pub(crate) fn aad_indexer(id: i64) -> Vec<u8> {
    format!("indexers:api_key_enc:{id}").into_bytes()
}

pub(crate) fn aad_pending_grab(id: i64) -> Vec<u8> {
    format!("pending_delayed_grabs:download_url_enc:{id}").into_bytes()
}

#[derive(Debug, Clone)]
pub struct SaveDownloadClientInput {
    pub name: String,
    pub client_type: DownloadClientType,
    pub base_url: String,
    pub username: Option<String>,
    pub secret: Option<String>,
    pub category_movies: Option<String>,
    pub category_tv: Option<String>,
    pub category_anime: Option<String>,
    pub priority: i32,
    pub enabled: bool,
    pub remove_completed: bool,
    pub remove_failed: bool,
    pub add_paused: bool,
    pub ignore_tls_errors: bool,
    pub seed_relocate_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadClientView {
    pub id: DownloadClientId,
    pub name: String,
    pub client_type: DownloadClientType,
    pub protocol: DownloadProtocol,
    pub base_url: String,
    pub username: Option<String>,
    pub has_secret: bool,
    pub category_movies: String,
    pub category_tv: String,
    pub category_anime: String,
    pub priority: i32,
    pub enabled: bool,
    pub remove_completed: bool,
    pub remove_failed: bool,
    pub add_paused: bool,
    pub ignore_tls_errors: bool,
    pub seed_relocate_path: Option<String>,
    pub last_error: Option<String>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct SaveRemotePathMappingInput {
    pub host: String,
    pub remote_path: String,
    pub local_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemotePathMappingView {
    pub id: RemotePathMappingId,
    pub host: String,
    pub remote_path: String,
    pub local_path: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct SaveIndexerInput {
    pub name: String,
    pub protocol: IndexerProtocol,
    pub base_url: String,
    pub api_key: Option<String>,
    pub categories: Vec<i32>,
    pub enabled: bool,
    pub enable_rss: bool,
    pub enable_interactive_search: bool,
    pub enable_automatic_search: bool,
    pub priority: i32,
    pub rate_limit_per_min: i32,
    pub minimum_seeders: i32,
    pub use_proxy: bool,
    pub download_client_id: Option<DownloadClientId>,
    pub api_path: Option<String>,
    pub additional_params: Option<String>,
    pub retention_days: Option<i32>,
    pub allow_insecure_tls: bool,
    pub seed_ratio_limit: Option<f64>,
    pub seed_time_limit_mins: Option<i32>,
    pub season_pack_seed_time_mins: Option<i32>,
    pub freeleech_mode: FreeleechMode,
    pub skip_stalled_strikes: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndexerView {
    pub id: IndexerId,
    pub name: String,
    pub protocol: IndexerProtocol,
    pub base_url: String,
    pub has_api_key: bool,
    pub categories: Vec<i32>,
    pub enabled: bool,
    pub enable_rss: bool,
    pub enable_interactive_search: bool,
    pub enable_automatic_search: bool,
    pub priority: i32,
    pub rate_limit_per_min: i32,
    pub minimum_seeders: i32,
    pub use_proxy: bool,
    pub download_client_id: Option<DownloadClientId>,
    pub api_path: String,
    pub additional_params: Option<String>,
    pub retention_days: Option<i32>,
    pub allow_insecure_tls: bool,
    pub total_queries: i64,
    pub total_failures: i64,
    pub consecutive_failures: i32,
    pub avg_response_ms: i32,
    pub last_error: Option<String>,
    pub backoff_until: Option<DateTime<Utc>>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub seed_ratio_limit: Option<f64>,
    pub seed_time_limit_mins: Option<i32>,
    pub season_pack_seed_time_mins: Option<i32>,
    pub freeleech_mode: FreeleechMode,
    pub skip_stalled_strikes: bool,
    pub last_rss_guid: Option<String>,
    pub last_rss_pub_date: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlocklistEntryView {
    pub id: BlocklistId,
    pub media_item_id: Option<MediaItemId>,
    pub indexer_name: Option<String>,
    pub protocol: DownloadProtocol,
    pub release_title: String,
    pub download_id: Option<String>,
    pub reason: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct AddBlocklistInput {
    pub media_item_id: Option<MediaItemId>,
    pub indexer_name: Option<String>,
    pub protocol: DownloadProtocol,
    pub release_title: String,
    pub download_id: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ActivityHistoryFilter {
    pub media_item_id: Option<MediaItemId>,
    pub version_target_id: Option<VersionTargetId>,
    pub event_type: Option<ActivityEventType>,
    #[serde(default)]
    pub library_id: Option<LibraryId>,
    #[serde(default)]
    pub media_types: Option<Vec<MediaType>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActivityHistoryView {
    pub id: ActivityHistoryId,
    pub event_type: ActivityEventType,
    pub media_item_id: Option<MediaItemId>,
    pub version_target_id: Option<VersionTargetId>,
    pub episode_id: Option<EpisodeId>,
    pub tracked_download_id: Option<TrackedDownloadId>,
    pub source_title: String,
    pub quality: Option<String>,
    pub custom_format_score: Option<i32>,
    pub protocol: Option<DownloadProtocol>,
    pub indexer_name: Option<String>,
    pub download_client_name: Option<String>,
    pub details: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct AcquisitionService {
    pub(crate) db: DbPools,
    pub(crate) secret_key: Arc<SecretKey>,
    pub(crate) config_store: ConfigStore,
    pub(crate) quality: QualityService,
    pub(crate) importer: ImportService,
    pub(crate) events: EventBus,
    pub(crate) http_factory: HttpClientFactory,
    pub(crate) http_resilience: HttpResilience,
}

impl AcquisitionService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: DbPools,
        secret_key: Arc<SecretKey>,
        config_store: ConfigStore,
        quality: QualityService,
        importer: ImportService,
        events: EventBus,
        http_factory: HttpClientFactory,
        http_resilience: HttpResilience,
    ) -> Self {
        Self {
            db,
            secret_key,
            config_store,
            quality,
            importer,
            events,
            http_factory,
            http_resilience,
        }
    }

    pub async fn list_download_clients(&self) -> Result<Vec<DownloadClientView>, CoreError> {
        let rows = download_clients::Entity::find()
            .order_by_asc(download_clients::Column::Priority)
            .order_by_asc(download_clients::Column::Name)
            .all(self.db.read().conn())
            .await?;
        Ok(rows.into_iter().map(model_to_client_view).collect())
    }

    pub async fn get_download_client(
        &self,
        id: DownloadClientId,
    ) -> Result<DownloadClientView, CoreError> {
        let row = download_clients::Entity::find_by_id(id.as_i64())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Download client {} not found", id.as_i64()))
            })?;
        Ok(model_to_client_view(row))
    }

    pub async fn create_download_client(
        &self,
        input: SaveDownloadClientInput,
    ) -> Result<DownloadClientView, CoreError> {
        let name = validate_required_name(&input.name, 128, "name")?;
        let base_url = validate_client_url(input.client_type, &input.base_url)?;
        let protocol = client_protocol(input.client_type);
        let raw_secret = input
            .secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let seed_relocate = validate_optional_path(input.seed_relocate_path.as_deref())?;
        let now = Utc::now().fixed_offset();
        let secret_key = self.secret_key.clone();

        let saved = self
            .db
            .write_tx(|tx| {
                let name = name.clone();
                let base_url = base_url.clone();
                let username = clean_opt(input.username.clone(), 128);
                let raw_secret = raw_secret.clone();
                let cat_movies = normalize_category(input.category_movies.as_deref(), "movies");
                let cat_tv = normalize_category(input.category_tv.as_deref(), "tv");
                let cat_anime = normalize_category(input.category_anime.as_deref(), "anime");
                let seed_relocate = seed_relocate.clone();
                let secret_key = secret_key.clone();
                Box::pin(async move {
                    let mut inserted = download_clients::ActiveModel {
                        name: Set(name),
                        client_type: Set(input.client_type.as_str().to_string()),
                        protocol: Set(protocol.as_str().to_string()),
                        base_url: Set(base_url),
                        username: Set(username),
                        secret_enc: Set(None),
                        category_movies: Set(cat_movies),
                        category_tv: Set(cat_tv),
                        category_anime: Set(cat_anime),
                        priority: Set(input.priority.max(1)),
                        enabled: Set(input.enabled),
                        remove_completed: Set(input.remove_completed),
                        remove_failed: Set(input.remove_failed),
                        add_paused: Set(input.add_paused),
                        ignore_tls_errors: Set(input.ignore_tls_errors),
                        seed_relocate_path: Set(seed_relocate),
                        last_error: Set(None),
                        last_checked_at: Set(None),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("A download client with that name already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    if let Some(sec) = raw_secret {
                        let enc = secret_key.encrypt_with_aad(&sec, &aad_download_client(inserted.id))?;
                        let mut active: download_clients::ActiveModel = inserted.into();
                        active.secret_enc = Set(Some(enc));
                        inserted = active.update(tx).await?;
                    }
                    Ok::<_, CoreError>(inserted)
                })
            })
            .await?;

        Ok(model_to_client_view(saved))
    }

    pub async fn update_download_client(
        &self,
        id: DownloadClientId,
        input: SaveDownloadClientInput,
    ) -> Result<DownloadClientView, CoreError> {
        let name = validate_required_name(&input.name, 128, "name")?;
        let base_url = validate_client_url(input.client_type, &input.base_url)?;
        let protocol = client_protocol(input.client_type);
        let new_secret_op: Option<Option<String>> = match input.secret.as_deref() {
            None => None,
            Some(raw) if raw.trim().is_empty() => Some(None),
            Some(raw) => Some(Some(
                self.secret_key
                    .encrypt_with_aad(raw.trim(), &aad_download_client(id.as_i64()))?,
            )),
        };
        let seed_relocate = validate_optional_path(input.seed_relocate_path.as_deref())?;
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let name = name.clone();
                let base_url = base_url.clone();
                let username = clean_opt(input.username.clone(), 128);
                let new_secret_op = new_secret_op.clone();
                let cat_movies = normalize_category(input.category_movies.as_deref(), "movies");
                let cat_tv = normalize_category(input.category_tv.as_deref(), "tv");
                let cat_anime = normalize_category(input.category_anime.as_deref(), "anime");
                let seed_relocate = seed_relocate.clone();
                Box::pin(async move {
                    let Some(row) = download_clients::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Download client {} not found",
                            id.as_i64()
                        )));
                    };
                    if !is_blackhole(input.client_type)
                        && new_secret_op.is_none()
                        && row.secret_enc.is_some()
                        && !same_url_origin(&row.base_url, &base_url)
                    {
                        return Err(CoreError::validation(
                            "Changing client base_url origin requires providing a new secret or clearing it explicitly",
                            Some("secret"),
                        ));
                    }
                    let mut active: download_clients::ActiveModel = row.into();
                    active.name = Set(name);
                    active.client_type = Set(input.client_type.as_str().to_string());
                    active.protocol = Set(protocol.as_str().to_string());
                    active.base_url = Set(base_url);
                    active.username = Set(username);
                    if let Some(sec) = new_secret_op {
                        active.secret_enc = Set(sec);
                    }
                    active.category_movies = Set(cat_movies);
                    active.category_tv = Set(cat_tv);
                    active.category_anime = Set(cat_anime);
                    active.priority = Set(input.priority.max(1));
                    active.enabled = Set(input.enabled);
                    active.remove_completed = Set(input.remove_completed);
                    active.remove_failed = Set(input.remove_failed);
                    active.add_paused = Set(input.add_paused);
                    active.ignore_tls_errors = Set(input.ignore_tls_errors);
                    active.seed_relocate_path = Set(seed_relocate);
                    active.updated_at = Set(now);
                    active.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("A download client with that name already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })
                })
            })
            .await?;

        Ok(model_to_client_view(saved))
    }

    pub async fn delete_download_client(&self, id: DownloadClientId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = download_clients::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await
                        .map_err(|e| {
                            if is_foreign_key_violation(&e) {
                                CoreError::Conflict(
                                    "Cannot delete download client referenced by tracked downloads"
                                        .into(),
                                )
                            } else {
                                CoreError::from(e)
                            }
                        })?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Download client {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    pub async fn test_download_client(
        &self,
        id: DownloadClientId,
    ) -> Result<ClientTestResult, CoreError> {
        let row = download_clients::Entity::find_by_id(id.as_i64())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| {
                CoreError::NotFound(format!("Download client {} not found", id.as_i64()))
            })?;
        let client = self.build_client_adapter(&row)?;
        let res = client.test().await;
        let now = Utc::now().fixed_offset();

        let (result, last_err) = match res {
            Ok(mut test_res) => {
                test_res.message = redact_urls_in_text(&test_res.message);
                let err = (!test_res.ok).then(|| test_res.message.clone());
                (test_res, err)
            }
            Err(err) => {
                let msg = redact_urls_in_text(&err.to_string());
                let ctype = row
                    .client_type
                    .parse::<DownloadClientType>()
                    .unwrap_or(DownloadClientType::Qbittorrent);
                (
                    ClientTestResult {
                        ok: false,
                        client_type: ctype,
                        version: None,
                        message: msg.clone(),
                    },
                    Some(msg),
                )
            }
        };

        let _ = self
            .db
            .write_tx(|tx| {
                let last_err = last_err.clone();
                Box::pin(async move {
                    if let Some(existing) = download_clients::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    {
                        let mut active: download_clients::ActiveModel = existing.into();
                        active.last_error = Set(last_err);
                        active.last_checked_at = Set(Some(now));
                        active.update(tx).await?;
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await;

        Ok(result)
    }

    pub async fn list_remote_path_mappings(&self) -> Result<Vec<RemotePathMappingView>, CoreError> {
        let rows = remote_path_mappings::Entity::find()
            .order_by_asc(remote_path_mappings::Column::Host)
            .order_by_asc(remote_path_mappings::Column::Id)
            .all(self.db.read().conn())
            .await?;
        Ok(rows.into_iter().map(model_to_mapping_view).collect())
    }

    pub async fn create_remote_path_mapping(
        &self,
        input: SaveRemotePathMappingInput,
    ) -> Result<RemotePathMappingView, CoreError> {
        let host = validate_required_name(&input.host, 255, "host")?;
        let remote_path = validate_required_remote_path(&input.remote_path, "remote_path")?;
        let local_path = validate_required_local_path(&input.local_path, "local_path")?;
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let host = host.clone();
                let remote_path = remote_path.clone();
                let local_path = local_path.clone();
                Box::pin(async move {
                    remote_path_mappings::ActiveModel {
                        host: Set(host),
                        remote_path: Set(remote_path),
                        local_path: Set(local_path),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(CoreError::from)
                })
            })
            .await?;

        Ok(model_to_mapping_view(saved))
    }

    pub async fn update_remote_path_mapping(
        &self,
        id: RemotePathMappingId,
        input: SaveRemotePathMappingInput,
    ) -> Result<RemotePathMappingView, CoreError> {
        let host = validate_required_name(&input.host, 255, "host")?;
        let remote_path = validate_required_remote_path(&input.remote_path, "remote_path")?;
        let local_path = validate_required_local_path(&input.local_path, "local_path")?;
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let host = host.clone();
                let remote_path = remote_path.clone();
                let local_path = local_path.clone();
                Box::pin(async move {
                    let Some(row) = remote_path_mappings::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "Remote path mapping {} not found",
                            id.as_i64()
                        )));
                    };
                    let mut active: remote_path_mappings::ActiveModel = row.into();
                    active.host = Set(host);
                    active.remote_path = Set(remote_path);
                    active.local_path = Set(local_path);
                    active.updated_at = Set(now);
                    active.update(tx).await.map_err(CoreError::from)
                })
            })
            .await?;

        Ok(model_to_mapping_view(saved))
    }

    pub async fn delete_remote_path_mapping(
        &self,
        id: RemotePathMappingId,
    ) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = remote_path_mappings::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Remote path mapping {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    pub async fn list_indexers(&self) -> Result<Vec<IndexerView>, CoreError> {
        let rows = indexers::Entity::find()
            .order_by_asc(indexers::Column::Priority)
            .order_by_asc(indexers::Column::Name)
            .all(self.db.read().conn())
            .await?;
        Ok(rows.into_iter().map(model_to_indexer_view).collect())
    }

    pub async fn get_indexer(&self, id: IndexerId) -> Result<IndexerView, CoreError> {
        let row = indexers::Entity::find_by_id(id.as_i64())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Indexer {} not found", id.as_i64())))?;
        Ok(model_to_indexer_view(row))
    }

    pub async fn create_indexer(&self, input: SaveIndexerInput) -> Result<IndexerView, CoreError> {
        let name = validate_required_name(&input.name, 128, "name")?;
        let base_url = validate_indexer_url(input.protocol, &input.base_url)?;
        let raw_key = input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let cats_json = serde_json::to_string(&input.categories).unwrap_or_else(|_| "[]".into());
        let api_path = validate_api_path(input.api_path.as_deref())?;
        let additional_params = validate_additional_params(input.additional_params.as_deref())?;
        let now = Utc::now().fixed_offset();
        let secret_key = self.secret_key.clone();

        let saved = self
            .db
            .write_tx(|tx| {
                let name = name.clone();
                let base_url = base_url.clone();
                let raw_key = raw_key.clone();
                let cats_json = cats_json.clone();
                let api_path = api_path.clone();
                let additional_params = additional_params.clone();
                let secret_key = secret_key.clone();
                Box::pin(async move {
                    if let Some(dc_id) = input.download_client_id
                        && download_clients::Entity::find_by_id(dc_id.as_i64())
                            .one(tx)
                            .await?
                            .is_none()
                    {
                        return Err(CoreError::validation(
                            "Referenced download_client_id does not exist",
                            Some("download_client_id"),
                        ));
                    }

                    let mut inserted = indexers::ActiveModel {
                        name: Set(name),
                        protocol: Set(input.protocol.as_str().to_string()),
                        base_url: Set(base_url),
                        api_key_enc: Set(None),
                        categories_json: Set(cats_json),
                        enabled: Set(input.enabled),
                        enable_rss: Set(input.enable_rss),
                        enable_interactive_search: Set(input.enable_interactive_search),
                        enable_automatic_search: Set(input.enable_automatic_search),
                        priority: Set(input.priority.max(1)),
                        rate_limit_per_min: Set(input.rate_limit_per_min.max(1)),
                        minimum_seeders: Set(input.minimum_seeders.max(0)),
                        use_proxy: Set(input.use_proxy),
                        download_client_id: Set(input.download_client_id.map(DownloadClientId::as_i64)),
                        api_path: Set(api_path),
                        additional_params: Set(additional_params),
                        retention_days: Set(input.retention_days.filter(|&d| d >= 0)),
                        allow_insecure_tls: Set(input.allow_insecure_tls),
                        total_queries: Set(0),
                        total_failures: Set(0),
                        consecutive_failures: Set(0),
                        avg_response_ms: Set(0),
                        last_error: Set(None),
                        backoff_until: Set(None),
                        last_checked_at: Set(None),
                        seed_ratio_limit: Set(input.seed_ratio_limit.filter(|&r| r >= 0.0)),
                        seed_time_limit_mins: Set(input.seed_time_limit_mins.filter(|&m| m >= 0)),
                        season_pack_seed_time_mins: Set(
                            input.season_pack_seed_time_mins.filter(|&m| m >= 0)
                        ),
                        freeleech_mode: Set(input.freeleech_mode.as_str().to_string()),
                        skip_stalled_strikes: Set(input.skip_stalled_strikes),
                        last_rss_guid: Set(None),
                        last_rss_pub_date: Set(None),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("An indexer with that name already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    if let Some(key) = raw_key {
                        let enc = secret_key.encrypt_with_aad(&key, &aad_indexer(inserted.id))?;
                        let mut active: indexers::ActiveModel = inserted.into();
                        active.api_key_enc = Set(Some(enc));
                        inserted = active.update(tx).await?;
                    }
                    Ok::<_, CoreError>(inserted)
                })
            })
            .await?;

        Ok(model_to_indexer_view(saved))
    }

    pub async fn update_indexer(
        &self,
        id: IndexerId,
        input: SaveIndexerInput,
    ) -> Result<IndexerView, CoreError> {
        let name = validate_required_name(&input.name, 128, "name")?;
        let base_url = validate_indexer_url(input.protocol, &input.base_url)?;
        let new_key_op: Option<Option<String>> = match input.api_key.as_deref() {
            None => None,
            Some(raw) if raw.trim().is_empty() => Some(None),
            Some(raw) => Some(Some(
                self.secret_key
                    .encrypt_with_aad(raw.trim(), &aad_indexer(id.as_i64()))?,
            )),
        };
        let cats_json = serde_json::to_string(&input.categories).unwrap_or_else(|_| "[]".into());
        let api_path = validate_api_path(input.api_path.as_deref())?;
        let additional_params = validate_additional_params(input.additional_params.as_deref())?;
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let name = name.clone();
                let base_url = base_url.clone();
                let new_key_op = new_key_op.clone();
                let cats_json = cats_json.clone();
                let api_path = api_path.clone();
                let additional_params = additional_params.clone();
                Box::pin(async move {
                    let Some(row) = indexers::Entity::find_by_id(id.as_i64()).one(tx).await? else {
                        return Err(CoreError::NotFound(format!(
                            "Indexer {} not found",
                            id.as_i64()
                        )));
                    };
                    if new_key_op.is_none()
                        && row.api_key_enc.is_some()
                        && !same_url_origin(&row.base_url, &base_url)
                    {
                        return Err(CoreError::validation(
                            "Changing indexer base_url origin requires providing a new api_key or clearing it explicitly",
                            Some("api_key"),
                        ));
                    }
                    if let Some(dc_id) = input.download_client_id
                        && download_clients::Entity::find_by_id(dc_id.as_i64())
                            .one(tx)
                            .await?
                            .is_none()
                    {
                        return Err(CoreError::validation(
                            "Referenced download_client_id does not exist",
                            Some("download_client_id"),
                        ));
                    }

                    let mut active: indexers::ActiveModel = row.into();
                    active.name = Set(name);
                    active.protocol = Set(input.protocol.as_str().to_string());
                    active.base_url = Set(base_url);
                    if let Some(key_opt) = new_key_op {
                        active.api_key_enc = Set(key_opt);
                    }
                    active.categories_json = Set(cats_json);
                    active.enabled = Set(input.enabled);
                    active.enable_rss = Set(input.enable_rss);
                    active.enable_interactive_search = Set(input.enable_interactive_search);
                    active.enable_automatic_search = Set(input.enable_automatic_search);
                    active.priority = Set(input.priority.max(1));
                    active.rate_limit_per_min = Set(input.rate_limit_per_min.max(1));
                    active.minimum_seeders = Set(input.minimum_seeders.max(0));
                    active.use_proxy = Set(input.use_proxy);
                    active.download_client_id =
                        Set(input.download_client_id.map(DownloadClientId::as_i64));
                    active.api_path = Set(api_path);
                    active.additional_params = Set(additional_params);
                    active.retention_days = Set(input.retention_days.filter(|&d| d >= 0));
                    active.allow_insecure_tls = Set(input.allow_insecure_tls);
                    active.seed_ratio_limit = Set(input.seed_ratio_limit.filter(|&r| r >= 0.0));
                    active.seed_time_limit_mins =
                        Set(input.seed_time_limit_mins.filter(|&m| m >= 0));
                    active.season_pack_seed_time_mins =
                        Set(input.season_pack_seed_time_mins.filter(|&m| m >= 0));
                    active.freeleech_mode = Set(input.freeleech_mode.as_str().to_string());
                    active.skip_stalled_strikes = Set(input.skip_stalled_strikes);
                    active.updated_at = Set(now);
                    active.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("An indexer with that name already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })
                })
            })
            .await?;

        Ok(model_to_indexer_view(saved))
    }

    pub async fn delete_indexer(&self, id: IndexerId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = indexers::Entity::delete_by_id(id.as_i64()).exec(tx).await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Indexer {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    pub async fn test_indexer(&self, id: IndexerId) -> Result<IndexerCapabilities, CoreError> {
        let row = indexers::Entity::find_by_id(id.as_i64())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Indexer {} not found", id.as_i64())))?;
        let client = self.build_indexer_adapter(&row)?;
        let started = Instant::now();
        let res = client.capabilities().await;
        let latency_ms = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);

        match res {
            Ok(caps) => {
                self.record_indexer_outcome(row.id, true, latency_ms, None, None, false)
                    .await;
                Ok(caps)
            }
            Err(err) => {
                let redacted = redact_urls_in_text(&err.to_string());
                let (retry_after, is_local) = classify_indexer_error(&err);
                self.record_indexer_outcome(
                    row.id,
                    false,
                    latency_ms,
                    Some(redacted.clone()),
                    retry_after,
                    is_local,
                )
                .await;
                Err(CoreError::BadRequest(format!(
                    "Indexer capability test failed: {redacted}"
                )))
            }
        }
    }

    pub async fn list_blocklist(
        &self,
        media_item_id: Option<MediaItemId>,
        page: PageRequest,
    ) -> Result<Paginated<BlocklistEntryView>, CoreError> {
        let conn = self.db.read().conn();
        let norm = page.normalized();
        let mut cond = Condition::all();
        if let Some(mid) = media_item_id {
            cond = cond.add(download_blocklist::Column::MediaItemId.eq(mid.as_i64()));
        }
        let total = download_blocklist::Entity::find()
            .filter(cond.clone())
            .count(conn)
            .await?;
        let rows = download_blocklist::Entity::find()
            .filter(cond)
            .order_by_desc(download_blocklist::Column::CreatedAt)
            .order_by_desc(download_blocklist::Column::Id)
            .offset(norm.offset)
            .limit(norm.page_size)
            .all(conn)
            .await?;
        let items = rows.into_iter().map(model_to_blocklist_view).collect();
        Ok(Paginated::new(items, norm, total))
    }

    pub async fn add_blocklist_entry(
        &self,
        input: AddBlocklistInput,
    ) -> Result<BlocklistEntryView, CoreError> {
        let title = validate_required_name(&input.release_title, 512, "release_title")?;
        let reason = validate_required_name(&input.reason, 512, "reason")?;
        let now = Utc::now().fixed_offset();

        let saved = self
            .db
            .write_tx(|tx| {
                let title = title.clone();
                let reason = reason.clone();
                let indexer_name = clean_opt(input.indexer_name.clone(), 128);
                let download_id = clean_opt(input.download_id.clone(), 255);
                Box::pin(async move {
                    download_blocklist::ActiveModel {
                        media_item_id: Set(input.media_item_id.map(MediaItemId::as_i64)),
                        indexer_name: Set(indexer_name),
                        protocol: Set(input.protocol.as_str().to_string()),
                        release_title: Set(title),
                        download_id: Set(download_id),
                        reason: Set(reason),
                        created_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(CoreError::from)
                })
            })
            .await?;

        Ok(model_to_blocklist_view(saved))
    }

    pub async fn delete_blocklist_entry(&self, id: BlocklistId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = download_blocklist::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!(
                            "Blocklist entry {} not found",
                            id.as_i64()
                        )));
                    }
                    Ok::<_, CoreError>(())
                })
            })
            .await
    }

    pub async fn clear_blocklist(&self) -> Result<u64, CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = download_blocklist::Entity::delete_many().exec(tx).await?;
                    Ok::<_, CoreError>(res.rows_affected)
                })
            })
            .await
    }

    pub async fn is_release_blocklisted(
        &self,
        release_title: &str,
        download_id: Option<&str>,
    ) -> Result<bool, CoreError> {
        let mut cond = Condition::any()
            .add(download_blocklist::Column::ReleaseTitle.eq(release_title.trim()));
        if let Some(did) = download_id.map(str::trim).filter(|s| !s.is_empty()) {
            cond = cond.add(download_blocklist::Column::DownloadId.eq(did));
        }
        let count = download_blocklist::Entity::find()
            .filter(cond)
            .count(self.db.read().conn())
            .await?;
        Ok(count > 0)
    }

    pub async fn list_activity_history(
        &self,
        filter: ActivityHistoryFilter,
        page: PageRequest,
    ) -> Result<Paginated<ActivityHistoryView>, CoreError> {
        let conn = self.db.read().conn();
        let norm = page.normalized();
        let mut cond = Condition::all();
        if let Some(mid) = filter.media_item_id {
            cond = cond.add(activity_history::Column::MediaItemId.eq(mid.as_i64()));
        }
        if let Some(tid) = filter.version_target_id {
            cond = cond.add(activity_history::Column::VersionTargetId.eq(tid.as_i64()));
        }
        if let Some(et) = filter.event_type {
            cond = cond.add(activity_history::Column::EventType.eq(et.as_str()));
        }
        if filter.library_id.is_some()
            || filter
                .media_types
                .as_ref()
                .is_some_and(|mts| !mts.is_empty())
        {
            use sea_orm::sea_query::{Expr, ExprTrait, JoinType, Query};
            let mut sub = Query::select();
            sub.column((version_targets::Entity, version_targets::Column::Id))
                .from(version_targets::Entity);
            if let Some(lib_id) = filter.library_id {
                sub.and_where(
                    Expr::col((version_targets::Entity, version_targets::Column::LibraryId))
                        .eq(lib_id.as_i64()),
                );
            }
            if let Some(ref mts) = filter.media_types
                && !mts.is_empty()
            {
                let mt_strs: Vec<&str> = mts.iter().copied().map(MediaType::as_str).collect();
                sub.join(
                    JoinType::InnerJoin,
                    media_items::Entity,
                    Expr::col((media_items::Entity, media_items::Column::Id))
                        .equals((version_targets::Entity, version_targets::Column::MediaItemId)),
                );
                sub.and_where(
                    Expr::col((media_items::Entity, media_items::Column::MediaType))
                        .is_in(mt_strs),
                );
            }
            cond = cond.add(activity_history::Column::VersionTargetId.in_subquery(sub));
        }

        let total = activity_history::Entity::find()
            .filter(cond.clone())
            .count(conn)
            .await?;
        let rows = activity_history::Entity::find()
            .filter(cond)
            .order_by_desc(activity_history::Column::CreatedAt)
            .order_by_desc(activity_history::Column::Id)
            .offset(norm.offset)
            .limit(norm.page_size)
            .all(conn)
            .await?;
        let items = rows.into_iter().map(model_to_history_view).collect();
        Ok(Paginated::new(items, norm, total))
    }

    pub(crate) fn build_client_adapter(
        &self,
        row: &download_clients::Model,
    ) -> Result<Box<dyn DownloadClient>, CoreError> {
        let ctype = row.client_type.parse::<DownloadClientType>()?;
        let secret = match row.secret_enc.as_deref() {
            Some(enc) => Some(
                self.secret_key
                    .decrypt_with_aad(enc, &aad_download_client(row.id))?
                    .expose_secret()
                    .to_string(),
            ),
            None => None,
        };
        let conn = ClientConnection {
            client_type: ctype,
            base_url: row.base_url.clone(),
            username: row.username.clone(),
            secret,
            ignore_tls_errors: row.ignore_tls_errors,
            completed_path: row.seed_relocate_path.clone(),
        };
        Ok(build_download_client(
            self.http_factory.clone(),
            row.id.to_string(),
            row.name.clone(),
            conn,
        ))
    }

    pub(crate) fn build_indexer_adapter(
        &self,
        row: &indexers::Model,
    ) -> Result<HttpIndexerClient, CoreError> {
        if row.use_proxy && configured_env_proxy_url().is_none() {
            return Err(CoreError::validation(
                format!(
                    "Indexer '{}' requires proxy (use_proxy = true) but no outbound proxy URL is configured",
                    row.name
                ),
                Some("use_proxy"),
            ));
        }
        let protocol = row.protocol.parse::<IndexerProtocol>()?;
        let api_key = match row.api_key_enc.as_deref() {
            Some(enc) => Some(
                self.secret_key
                    .decrypt_with_aad(enc, &aad_indexer(row.id))?,
            ),
            None => None,
        };
        let categories: Vec<i32> = serde_json::from_str(&row.categories_json).unwrap_or_default();
        let cfg = IndexerConfig {
            id: row.id.to_string(),
            name: row.name.clone(),
            protocol,
            base_url: row.base_url.clone(),
            api_path: Some(row.api_path.clone()),
            api_key,
            categories,
            rate_limit_per_min: u32::try_from(row.rate_limit_per_min.max(1)).ok(),
            additional_params: row.additional_params.clone(),
            retention_days: row.retention_days,
            allow_insecure_tls: row.allow_insecure_tls,
        };
        Ok(HttpIndexerClient::new(
            self.http_factory.clone(),
            self.http_resilience.clone(),
            cfg,
        ))
    }

    pub(crate) async fn load_remote_path_rules(
        &self,
    ) -> Result<Vec<RemotePathMappingRule>, CoreError> {
        let rows = remote_path_mappings::Entity::find()
            .order_by_asc(remote_path_mappings::Column::Id)
            .all(self.db.read().conn())
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| RemotePathMappingRule {
                host: r.host,
                remote_path: r.remote_path,
                local_path: r.local_path,
            })
            .collect())
    }

    pub(crate) async fn record_indexer_outcome(
        &self,
        indexer_id: i64,
        ok: bool,
        latency_ms: i32,
        err: Option<String>,
        retry_after_secs: Option<u64>,
        is_local_throttle: bool,
    ) {
        let now = Utc::now();
        let now_fixed = now.fixed_offset();
        let err = err.map(|e| redact_urls_in_text(&e));
        let _ = self
            .db
            .write_tx(|tx| {
                let err = err.clone();
                Box::pin(async move {
                    let Some(row) = indexers::Entity::find_by_id(indexer_id).one(tx).await? else {
                        return Ok::<_, CoreError>(());
                    };
                    let prev_q = row.total_queries.max(0);
                    let new_q = prev_q.saturating_add(1);
                    let prev_avg = i64::from(row.avg_response_ms.max(0));
                    let new_avg = ((prev_avg * prev_q + i64::from(latency_ms.max(0))) / new_q)
                        .clamp(0, i64::from(i32::MAX)) as i32;

                    let mut active: indexers::ActiveModel = row.clone().into();
                    active.total_queries = Set(new_q);
                    active.avg_response_ms = Set(new_avg);
                    active.last_checked_at = Set(Some(now_fixed));
                    active.updated_at = Set(now_fixed);
                    if ok {
                        active.consecutive_failures = Set(0);
                        active.last_error = Set(None);
                        active.backoff_until = Set(None);
                    } else if is_local_throttle {
                        active.last_error = Set(err);
                    } else {
                        let new_cf = row.consecutive_failures.saturating_add(1);
                        active.total_failures = Set(row.total_failures.saturating_add(1));
                        active.consecutive_failures = Set(new_cf);
                        active.last_error = Set(err);
                        if let Some(ra) = retry_after_secs {
                            let secs = i64::try_from(ra.clamp(1, 3600)).unwrap_or(60);
                            active.backoff_until =
                                Set(Some((now + Duration::seconds(secs)).fixed_offset()));
                        } else if new_cf >= 2 {
                            let shift = u32::try_from(new_cf - 2).unwrap_or(10).min(6);
                            let backoff_secs = (60i64.saturating_mul(1i64 << shift)).min(3600);
                            active.backoff_until =
                                Set(Some((now + Duration::seconds(backoff_secs)).fixed_offset()));
                        }
                    }
                    active.update(tx).await?;
                    Ok::<_, CoreError>(())
                })
            })
            .await;
    }
}

pub(crate) fn classify_indexer_error(err: &anyhow::Error) -> (Option<u64>, bool) {
    if let Some(ie) = err.downcast_ref::<IndexerError>() {
        match ie {
            IndexerError::LocalRateLimited(_) => return (None, true),
            IndexerError::RateLimited { retry_after_secs } => {
                return (Some(retry_after_secs.unwrap_or(60)), false);
            }
            _ => {}
        }
    }
    (None, false)
}

fn validate_required_name(raw: &str, max_len: usize, field: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return Err(CoreError::validation(
            format!("{field} must be between 1 and {max_len} characters"),
            Some(field),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_indexer_url(protocol: IndexerProtocol, raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if protocol == IndexerProtocol::TorrentRss {
        reject_cloud_metadata_url(trimmed)
            .map_err(|e| CoreError::validation(format!("Invalid base_url: {e}"), Some("base_url")))?;
        let parsed = url::Url::parse(trimmed).map_err(|_| {
            CoreError::validation("Invalid RSS base_url", Some("base_url"))
        })?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(CoreError::validation(
                "base_url must not contain embedded username or password credentials",
                Some("base_url"),
            ));
        }
        if parsed.fragment().is_some() {
            return Err(CoreError::validation(
                "base_url must not contain a URL fragment",
                Some("base_url"),
            ));
        }
        return Ok(trimmed.to_string());
    }
    let clean = validate_base_url(trimmed, trimmed)
        .map_err(|e| CoreError::validation(format!("Invalid base_url: {e}"), Some("base_url")))?;
    let parsed = url::Url::parse(&clean)
        .map_err(|_| CoreError::validation("Invalid base_url", Some("base_url")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CoreError::validation(
            "base_url must not contain embedded username or password credentials",
            Some("base_url"),
        ));
    }
    Ok(clean)
}

fn validate_api_path(raw: Option<&str>) -> Result<String, CoreError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok("/api".to_string());
    };
    if trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(CoreError::validation(
            "api_path must be 1..128 non-control characters",
            Some("api_path"),
        ));
    }
    if !trimmed.starts_with('/')
        || trimmed.contains("..")
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('\\')
    {
        return Err(CoreError::validation(
            "api_path must start with '/' and cannot contain '..', '?', '#', or '\\'",
            Some("api_path"),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_additional_params(raw: Option<&str>) -> Result<Option<String>, CoreError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return Err(CoreError::validation(
            "additional_params must not exceed 512 characters or contain control bytes",
            Some("additional_params"),
        ));
    }
    Ok(Some(trimmed.to_string()))
}

fn validate_http_url_no_creds(raw: &str, field: &str) -> Result<String, CoreError> {
    let clean = validate_base_url(raw.trim(), raw.trim())
        .map_err(|e| CoreError::validation(format!("Invalid {field}: {e}"), Some(field)))?;
    let parsed = url::Url::parse(&clean)
        .map_err(|_| CoreError::validation(format!("Invalid {field}"), Some(field)))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CoreError::validation(
            format!("{field} must not contain embedded username or password credentials"),
            Some(field),
        ));
    }
    Ok(clean)
}

fn has_traversal_or_control(raw: &str) -> bool {
    raw.chars().any(char::is_control)
        || raw.split(['/', '\\']).any(|seg| seg == "..")
}

fn is_cross_platform_abs(raw: &str) -> bool {
    raw.starts_with('/')
        || raw.starts_with("\\\\")
        || (raw.len() >= 3
            && raw.as_bytes()[0].is_ascii_alphabetic()
            && raw.as_bytes()[1] == b':'
            && matches!(raw.as_bytes()[2], b'/' | b'\\'))
}

fn validate_client_url(client_type: DownloadClientType, raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if is_blackhole(client_type) {
        if trimmed.is_empty()
            || trimmed.len() > 512
            || has_traversal_or_control(trimmed)
            || !Path::new(trimmed).is_absolute()
        {
            return Err(CoreError::validation(
                "Blackhole watch folder path must be an absolute path without '..'",
                Some("base_url"),
            ));
        }
        return Ok(trimmed.to_string());
    }
    validate_http_url_no_creds(trimmed, "base_url")
}

fn validate_optional_path(raw: Option<&str>) -> Result<Option<String>, CoreError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.len() > 512 || has_traversal_or_control(s) || !Path::new(s).is_absolute() {
        return Err(CoreError::validation(
            "seed_relocate_path must be an absolute path without '..' or control bytes",
            Some("seed_relocate_path"),
        ));
    }
    Ok(Some(s.to_string()))
}

fn validate_required_remote_path(raw: &str, field: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || has_traversal_or_control(trimmed)
        || !is_cross_platform_abs(trimmed)
    {
        return Err(CoreError::validation(
            format!("{field} must be a valid absolute path up to 512 characters without '..'"),
            Some(field),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_required_local_path(raw: &str, field: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || has_traversal_or_control(trimmed)
        || !Path::new(trimmed).is_absolute()
    {
        return Err(CoreError::validation(
            format!("{field} must be a valid absolute local path up to 512 characters without '..'"),
            Some(field),
        ));
    }
    Ok(trimmed.to_string())
}

fn normalize_category(raw: Option<&str>, fallback: &str) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .chars()
        .take(64)
        .collect()
}

pub(crate) fn clean_opt(raw: Option<String>, max_len: usize) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(max_len).collect())
}

fn model_to_client_view(r: download_clients::Model) -> DownloadClientView {
    let client_type = r
        .client_type
        .parse::<DownloadClientType>()
        .unwrap_or(DownloadClientType::Qbittorrent);
    let protocol = r
        .protocol
        .parse::<DownloadProtocol>()
        .unwrap_or_else(|_| client_protocol(client_type));
    DownloadClientView {
        id: DownloadClientId::new(r.id),
        name: r.name,
        client_type,
        protocol,
        base_url: r.base_url,
        username: r.username,
        has_secret: r.secret_enc.is_some(),
        category_movies: r.category_movies,
        category_tv: r.category_tv,
        category_anime: r.category_anime,
        priority: r.priority,
        enabled: r.enabled,
        remove_completed: r.remove_completed,
        remove_failed: r.remove_failed,
        add_paused: r.add_paused,
        ignore_tls_errors: r.ignore_tls_errors,
        seed_relocate_path: r.seed_relocate_path,
        last_error: r.last_error,
        last_checked_at: r.last_checked_at.map(|dt| dt.with_timezone(&Utc)),
        created_at: r.created_at.with_timezone(&Utc),
        updated_at: r.updated_at.with_timezone(&Utc),
    }
}

fn model_to_mapping_view(r: remote_path_mappings::Model) -> RemotePathMappingView {
    RemotePathMappingView {
        id: RemotePathMappingId::new(r.id),
        host: r.host,
        remote_path: r.remote_path,
        local_path: r.local_path,
        created_at: r.created_at.with_timezone(&Utc),
        updated_at: r.updated_at.with_timezone(&Utc),
    }
}

fn model_to_indexer_view(r: indexers::Model) -> IndexerView {
    let protocol = r
        .protocol
        .parse::<IndexerProtocol>()
        .unwrap_or(IndexerProtocol::Torznab);
    let freeleech_mode = r
        .freeleech_mode
        .parse::<FreeleechMode>()
        .unwrap_or(FreeleechMode::None);
    let categories: Vec<i32> = serde_json::from_str(&r.categories_json).unwrap_or_default();
    IndexerView {
        id: IndexerId::new(r.id),
        name: r.name,
        protocol,
        base_url: r.base_url,
        has_api_key: r.api_key_enc.is_some(),
        categories,
        enabled: r.enabled,
        enable_rss: r.enable_rss,
        enable_interactive_search: r.enable_interactive_search,
        enable_automatic_search: r.enable_automatic_search,
        priority: r.priority,
        rate_limit_per_min: r.rate_limit_per_min,
        minimum_seeders: r.minimum_seeders,
        use_proxy: r.use_proxy,
        download_client_id: r.download_client_id.map(DownloadClientId::new),
        api_path: r.api_path,
        additional_params: r
            .additional_params
            .as_deref()
            .map(redact_additional_params),
        retention_days: r.retention_days,
        allow_insecure_tls: r.allow_insecure_tls,
        total_queries: r.total_queries,
        total_failures: r.total_failures,
        consecutive_failures: r.consecutive_failures,
        avg_response_ms: r.avg_response_ms,
        last_error: r.last_error,
        backoff_until: r.backoff_until.map(|dt| dt.with_timezone(&Utc)),
        last_checked_at: r.last_checked_at.map(|dt| dt.with_timezone(&Utc)),
        seed_ratio_limit: r.seed_ratio_limit,
        seed_time_limit_mins: r.seed_time_limit_mins,
        season_pack_seed_time_mins: r.season_pack_seed_time_mins,
        freeleech_mode,
        skip_stalled_strikes: r.skip_stalled_strikes,
        last_rss_guid: r.last_rss_guid,
        last_rss_pub_date: r.last_rss_pub_date.map(|dt| dt.with_timezone(&Utc)),
        created_at: r.created_at.with_timezone(&Utc),
        updated_at: r.updated_at.with_timezone(&Utc),
    }
}

fn model_to_blocklist_view(r: download_blocklist::Model) -> BlocklistEntryView {
    let protocol = r
        .protocol
        .parse::<DownloadProtocol>()
        .unwrap_or(DownloadProtocol::Torrent);
    BlocklistEntryView {
        id: BlocklistId::new(r.id),
        media_item_id: r.media_item_id.map(MediaItemId::new),
        indexer_name: r.indexer_name,
        protocol,
        release_title: r.release_title,
        download_id: r.download_id,
        reason: r.reason,
        created_at: r.created_at.with_timezone(&Utc),
    }
}

fn model_to_history_view(r: activity_history::Model) -> ActivityHistoryView {
    let event_type = r
        .event_type
        .parse::<ActivityEventType>()
        .unwrap_or(ActivityEventType::Grabbed);
    let protocol = r
        .protocol
        .as_deref()
        .and_then(|s| s.parse::<DownloadProtocol>().ok());
    let details = serde_json::from_str(&r.details_json).unwrap_or(Value::Null);
    ActivityHistoryView {
        id: ActivityHistoryId::new(r.id),
        event_type,
        media_item_id: r.media_item_id.map(MediaItemId::new),
        version_target_id: r.version_target_id.map(VersionTargetId::new),
        episode_id: r.episode_id.map(EpisodeId::new),
        tracked_download_id: r.tracked_download_id.map(TrackedDownloadId::new),
        source_title: r.source_title,
        quality: r.quality,
        custom_format_score: r.custom_format_score,
        protocol,
        indexer_name: r.indexer_name,
        download_client_name: r.download_client_name,
        details,
        created_at: r.created_at.with_timezone(&Utc),
    }
}
