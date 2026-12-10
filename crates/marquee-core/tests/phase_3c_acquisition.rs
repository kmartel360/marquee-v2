use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{Duration as ChronoDuration, Utc};
use marquee_core::{
    ActivityHistoryFilter, AddBlocklistInput, AppRuntime, CoreError, CreateLibraryInput,
    CreateVersionTargetInput, GrabOutcome, GrabReleaseRequest, JOB_COMPLETED_DOWNLOAD_HANDLING,
    JOB_RSS_SYNC, PreferredProtocol, SaveDelayProfileInput, SaveDownloadClientInput,
    SaveIndexerInput, SaveQualityProfileInput, SaveReleaseProfileInput, SaveRemotePathMappingInput,
    SecretKey, UpsertMovieInput,
};
use marquee_db::entities::{active_download_claims, download_clients, indexers, outbox_events};
use marquee_db::{DbPools, PageRequest};
use marquee_domain::naming::MediaManagementConfig;
use marquee_domain::quality::{FormatCondition, QualityTierConfig};
use marquee_domain::{
    ActivityEventType, DelayedGrabState, DownloadClientType, DownloadProtocol, DownloadState,
    ExternalIdProvider, FreeleechMode, IndexerProtocol, JobState, MediaType, MinimumAvailability,
    MonitorPreset, ProfileMode, QueueClass, ScanProfileMode, SourceKind, VirtualMediaType,
};
use sea_orm::{EntityTrait, PaginatorTrait};
use serde_json::json;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

async fn test_runtime() -> (TempDir, Arc<AppRuntime>) {
    let dir = TempDir::new().expect("temp dir");
    let db_path = dir.path().join("phase_3c_test.sqlite");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let db = DbPools::connect_and_migrate(&url)
        .await
        .expect("connect and migrate");
    let key = Arc::new(SecretKey::ephemeral_for_tests());
    let rt = Arc::new(AppRuntime::new(db, key));

    let mut cfg = MediaManagementConfig::preset_trash();
    cfg.use_ffprobe = false;
    rt.importer
        .update_media_management_config(cfg)
        .await
        .expect("disable ffprobe in tests");

    (dir, rt)
}

async fn setup_movie_target(
    rt: &AppRuntime,
    root_path: &std::path::Path,
) -> (
    marquee_core::LibraryView,
    marquee_core::MediaItemDetail,
    marquee_core::QualityProfileView,
    marquee_core::VersionTargetDetail,
) {
    let cf_dv = rt
        .quality
        .create_custom_format(marquee_core::SaveCustomFormatInput {
            name: "DV".to_string(),
            description: None,
            include_when_renaming: false,
            conditions: vec![FormatCondition {
                name: "DV".to_string(),
                condition_type: "hdr".to_string(),
                pattern: "^DV$".to_string(),
                negate: false,
                required: true,
            }],
        })
        .await
        .unwrap();

    let prof = rt
        .quality
        .create_profile(SaveQualityProfileInput {
            name: "Movie 4K".to_string(),
            media_type: VirtualMediaType::Movie,
            mode: ProfileMode::Advanced,
            upgrade_allowed: true,
            cutoff_quality: "Remux-2160p".to_string(),
            min_format_score: 0,
            cutoff_format_score: 500,
            min_upgrade_increment: 1,
            qualities: vec![
                QualityTierConfig {
                    name: "Remux-2160p".to_string(),
                    allowed: true,
                    min_mb_per_min: None,
                    max_mb_per_min: None,
                    group: None,
                },
                QualityTierConfig {
                    name: "Bluray-1080p".to_string(),
                    allowed: true,
                    min_mb_per_min: None,
                    max_mb_per_min: None,
                    group: None,
                },
                QualityTierConfig {
                    name: "WEBDL-1080p".to_string(),
                    allowed: true,
                    min_mb_per_min: None,
                    max_mb_per_min: None,
                    group: None,
                },
            ],
            format_scores: BTreeMap::from([(cf_dv.id, 500)]),
            simple_config: None,
        })
        .await
        .unwrap();

    let lib = rt
        .libraries
        .create(CreateLibraryInput {
            name: "Movies".to_string(),
            media_type: MediaType::Movie,
            default_quality_profile_id: Some(prof.id),
            scan_quality_profile_mode: ScanProfileMode::LibraryDefault,
            scan_quality_profile_id: None,
            default_monitor_preset: MonitorPreset::All,
            default_minimum_availability: MinimumAvailability::Released,
            default_use_season_folders: false,
            monitor_on_scan: false,
            enabled: true,
            root_folders: vec![root_path.to_string_lossy().to_string()],
            default_tag_ids: vec![],
        })
        .await
        .unwrap();

    let movie = rt
        .catalog
        .upsert_movie(UpsertMovieInput {
            title: "Inception".to_string(),
            year: Some(2010),
            overview: None,
            status: Some("released".to_string()),
            poster_url: None,
            backdrop_url: None,
            runtime_mins: Some(148),
            content_rating: None,
            original_language: Some("en".to_string()),
            collection_id: None,
            in_cinemas_date: None,
            digital_release_date: None,
            physical_release_date: None,
            external_ids: vec![(ExternalIdProvider::TmdbMovie, "27205".to_string())],
            aliases: vec![],
            genres: vec![],
            synced_now: true,
        })
        .await
        .unwrap();

    let target = rt
        .targets
        .create_target(CreateVersionTargetInput {
            media_item_id: movie.id,
            library_id: lib.id,
            root_folder_id: lib.root_folders[0].id,
            label: "Default".to_string(),
            folder_path: "Inception (2010)".to_string(),
            quality_profile_id: Some(prof.id),
            monitored: true,
            monitor_preset: MonitorPreset::All,
            edition: None,
            minimum_availability: MinimumAvailability::Released,
            use_season_folders: false,
            source_kind: SourceKind::Manual,
            tag_ids: vec![],
            inherit_library_defaults: false,
        })
        .await
        .unwrap();

    (lib, movie, prof, target)
}

async fn mount_qbit_auth_and_version(srv: &MockServer, version: &str) {
    Mock::given(method("GET"))
        .and(path("/api/v2/app/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(version))
        .mount(srv)
        .await;
}

#[tokio::test]
async fn download_clients_indexers_mappings_and_blocklist_crud_and_secret_encryption() {
    let (_dir, rt) = test_runtime().await;
    let qbit_srv = MockServer::start().await;
    mount_qbit_auth_and_version(&qbit_srv, "v5.0.3").await;

    let idx_srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api"))
        .and(query_param("t", "caps"))
        .and(query_param("apikey", "secret-idx-key"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<caps>
  <server title="TestTorznab" />
  <searching>
    <search available="yes" />
    <movie-search available="yes" />
    <tv-search available="yes" />
  </searching>
  <categories>
    <category id="2000" name="Movies" />
  </categories>
</caps>"#,
        ))
        .mount(&idx_srv)
        .await;

    // 1. Download client CRUD + SSRF reject + secret encryption
    let bad_ssrf = rt
        .acquisition
        .create_download_client(SaveDownloadClientInput {
            name: "SSRF".to_string(),
            client_type: DownloadClientType::Qbittorrent,
            base_url: "http://169.254.169.254/".to_string(),
            username: None,
            secret: Some("pass".to_string()),
            category_movies: None,
            category_tv: None,
            category_anime: None,
            priority: 1,
            enabled: true,
            remove_completed: true,
            remove_failed: true,
            add_paused: false,
            ignore_tls_errors: false,
            seed_relocate_path: None,
        })
        .await;
    assert!(matches!(bad_ssrf, Err(CoreError::Validation { .. })));

    let client = rt
        .acquisition
        .create_download_client(SaveDownloadClientInput {
            name: "qBit Main".to_string(),
            client_type: DownloadClientType::Qbittorrent,
            base_url: qbit_srv.uri(),
            username: None,
            secret: Some("qbit-bearer-token".to_string()),
            category_movies: Some("movies".to_string()),
            category_tv: None,
            category_anime: None,
            priority: 1,
            enabled: true,
            remove_completed: true,
            remove_failed: true,
            add_paused: false,
            ignore_tls_errors: false,
            seed_relocate_path: None,
        })
        .await
        .unwrap();
    assert!(client.has_secret);
    assert_eq!(client.protocol, DownloadProtocol::Torrent);

    // Verify encrypted at rest in DB
    let raw_dc = download_clients::Entity::find_by_id(client.id.as_i64())
        .one(rt.db.read().conn())
        .await
        .unwrap()
        .unwrap();
    let enc_secret = raw_dc.secret_enc.unwrap();
    assert!(enc_secret.starts_with("v2:"));
    assert!(!enc_secret.contains("qbit-bearer-token"));

    // Preserve existing secret when updating with secret: None
    let updated_dc = rt
        .acquisition
        .update_download_client(
            client.id,
            SaveDownloadClientInput {
                name: "qBit Main".to_string(),
                client_type: DownloadClientType::Qbittorrent,
                base_url: qbit_srv.uri(),
                username: None,
                secret: None,
                category_movies: Some("radarr".to_string()),
                category_tv: None,
                category_anime: None,
                priority: 2,
                enabled: true,
                remove_completed: true,
                remove_failed: true,
                add_paused: false,
                ignore_tls_errors: false,
                seed_relocate_path: None,
            },
        )
        .await
        .unwrap();
    assert!(updated_dc.has_secret);
    assert_eq!(updated_dc.category_movies, "radarr");

    let dc_test = rt.acquisition.test_download_client(client.id).await.unwrap();
    assert!(dc_test.ok);
    assert_eq!(dc_test.version.as_deref(), Some("v5.0.3"));

    // 2. Remote Path Mapping CRUD
    let rpm = rt
        .acquisition
        .create_remote_path_mapping(SaveRemotePathMappingInput {
            host: "*".to_string(),
            remote_path: "/downloads/complete".to_string(),
            local_path: "/mnt/downloads".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(
        rt.acquisition.list_remote_path_mappings().await.unwrap().len(),
        1
    );
    rt.acquisition.delete_remote_path_mapping(rpm.id).await.unwrap();

    // 3. Indexer CRUD + encrypted api_key + test_indexer
    let idx = rt
        .acquisition
        .create_indexer(SaveIndexerInput {
            name: "Main Torznab".to_string(),
            protocol: IndexerProtocol::Torznab,
            base_url: idx_srv.uri(),
            api_key: Some("secret-idx-key".to_string()),
            categories: vec![2000],
            enabled: true,
            enable_rss: true,
            enable_interactive_search: true,
            enable_automatic_search: true,
            priority: 10,
            rate_limit_per_min: 60,
            minimum_seeders: 1,
            use_proxy: false,
            download_client_id: Some(client.id),
            api_path: Some("/api".to_string()),
            additional_params: None,
            retention_days: None,
            allow_insecure_tls: false,
            seed_ratio_limit: Some(1.5),
            seed_time_limit_mins: Some(1440),
            season_pack_seed_time_mins: None,
            freeleech_mode: FreeleechMode::None,
            skip_stalled_strikes: false,
        })
        .await
        .unwrap();
    assert!(idx.has_api_key);
    let raw_idx = indexers::Entity::find_by_id(idx.id.as_i64())
        .one(rt.db.read().conn())
        .await
        .unwrap()
        .unwrap();
    assert!(raw_idx.api_key_enc.as_deref().unwrap().starts_with("v2:"));

    let caps = rt.acquisition.test_indexer(idx.id).await.unwrap();
    assert_eq!(caps.server_title.as_deref(), Some("TestTorznab"));

    // 4. Blocklist CRUD
    let bl = rt
        .acquisition
        .add_blocklist_entry(AddBlocklistInput {
            media_item_id: None,
            indexer_name: Some("Main Torznab".to_string()),
            protocol: DownloadProtocol::Torrent,
            release_title: "Bad.Release.2024.1080p-FAKE".to_string(),
            download_id: Some("badhash123".to_string()),
            reason: "Malware detected".to_string(),
        })
        .await
        .unwrap();
    assert!(
        rt.acquisition
            .is_release_blocklisted("Bad.Release.2024.1080p-FAKE", None)
            .await
            .unwrap()
    );
    rt.acquisition.delete_blocklist_entry(bl.id).await.unwrap();
    assert!(
        !rt.acquisition
            .is_release_blocklisted("Bad.Release.2024.1080p-FAKE", None)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn unified_grab_claim_locking_prevents_double_grab_and_releases_on_failure() {
    let (dir, rt) = test_runtime().await;
    let movies_root = dir.path().join("movies");
    std::fs::create_dir_all(&movies_root).unwrap();
    let (_, _, _, target) = setup_movie_target(&rt, &movies_root).await;

    let qbit_srv = MockServer::start().await;
    mount_qbit_auth_and_version(&qbit_srv, "v5.0.3").await;

    let add_calls = Arc::new(AtomicUsize::new(0));
    struct ConditionalAddResponder(Arc<AtomicUsize>);
    impl Respond for ConditionalAddResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                // First submit fails (client HTTP 500) so claim lock must be released
                ResponseTemplate::new(500).set_body_string("client unavailable")
            } else {
                ResponseTemplate::new(200).set_body_string("Ok.")
            }
        }
    }

    Mock::given(method("POST"))
        .and(path("/api/v2/torrents/add"))
        .respond_with(ConditionalAddResponder(add_calls.clone()))
        .mount(&qbit_srv)
        .await;

    let dc = rt
        .acquisition
        .create_download_client(SaveDownloadClientInput {
            name: "qBit".to_string(),
            client_type: DownloadClientType::Qbittorrent,
            base_url: qbit_srv.uri(),
            username: None,
            secret: Some("tok".to_string()),
            category_movies: Some("movies".to_string()),
            category_tv: None,
            category_anime: None,
            priority: 1,
            enabled: true,
            remove_completed: true,
            remove_failed: true,
            add_paused: false,
            ignore_tls_errors: false,
            seed_relocate_path: None,
        })
        .await
        .unwrap();

    // 1. First grab fails on client submit -> claim deleted & failure history written
    let failed = rt
        .acquisition
        .grab_release(GrabReleaseRequest {
            version_target_id: target.summary.id,
            episode_ids: vec![],
            release_title: "Inception.2010.1080p.BluRay.x264-GRP".to_string(),
            download_url: "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: Some("Manual".to_string()),
            download_client_id: Some(dc.id),
            quality: None,
            custom_format_score: None,
            size_bytes: Some(1_000_000),
            published_at: None,
            info_hash: None,
            is_season_pack: false,
            bypass_delay: true,
        })
        .await;
    assert!(failed.is_err());

    let claims_after_fail = active_download_claims::Entity::find()
        .count(rt.db.read().conn())
        .await
        .unwrap();
    assert_eq!(claims_after_fail, 0);

    // 2. Second grab succeeds -> state=queued, claim locked, notification outbox queued
    let grabbed = rt
        .acquisition
        .grab_release(GrabReleaseRequest {
            version_target_id: target.summary.id,
            episode_ids: vec![],
            release_title: "Inception.2010.2160p.UHD.BluRay.REMUX.DV.HEVC-GRP".to_string(),
            download_url: "magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: Some("Manual".to_string()),
            download_client_id: Some(dc.id),
            quality: None,
            custom_format_score: Some(500),
            size_bytes: Some(2_000_000),
            published_at: None,
            info_hash: None,
            is_season_pack: false,
            bypass_delay: true,
        })
        .await
        .unwrap();
    assert_eq!(grabbed.state, DownloadState::Queued);
    assert_eq!(
        grabbed.external_id.as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );

    // 3. Concurrent double-grab for same target rejected immediately with Conflict before touching client
    let dup = rt
        .acquisition
        .grab_release(GrabReleaseRequest {
            version_target_id: target.summary.id,
            episode_ids: vec![],
            release_title: "Inception.2010.1080p.WEB-DL-ALT".to_string(),
            download_url: "magnet:?xt=urn:btih:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: None,
            download_client_id: Some(dc.id),
            quality: None,
            custom_format_score: None,
            size_bytes: None,
            published_at: None,
            info_hash: None,
            is_season_pack: false,
            bypass_delay: true,
        })
        .await;
    assert!(matches!(dup, Err(CoreError::Conflict(_))));
    assert_eq!(add_calls.load(Ordering::SeqCst), 2);

    let history = rt
        .acquisition
        .list_activity_history(
            ActivityHistoryFilter {
                version_target_id: Some(target.summary.id),
                ..Default::default()
            },
            PageRequest::default(),
        )
        .await
        .unwrap();
    assert_eq!(history.items.len(), 2);
    assert!(history.items.iter().any(|h| h.event_type == ActivityEventType::Grabbed));
    assert!(history.items.iter().any(|h| h.event_type == ActivityEventType::Failed));

    let outbox_count = outbox_events::Entity::find()
        .count(rt.db.read().conn())
        .await
        .unwrap();
    assert_eq!(outbox_count, 1);
}

#[tokio::test]
async fn delay_profile_hold_supersede_bypass_and_process_due_grab() {
    let (dir, rt) = test_runtime().await;
    let movies_root = dir.path().join("movies");
    std::fs::create_dir_all(&movies_root).unwrap();
    let (_, _, _, target) = setup_movie_target(&rt, &movies_root).await;

    let qbit_srv = MockServer::start().await;
    mount_qbit_auth_and_version(&qbit_srv, "v5.0.3").await;
    Mock::given(method("POST"))
        .and(path("/api/v2/torrents/add"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Ok."))
        .mount(&qbit_srv)
        .await;

    rt.acquisition
        .create_download_client(SaveDownloadClientInput {
            name: "qBit".to_string(),
            client_type: DownloadClientType::Qbittorrent,
            base_url: qbit_srv.uri(),
            username: None,
            secret: Some("tok".to_string()),
            category_movies: None,
            category_tv: None,
            category_anime: None,
            priority: 1,
            enabled: true,
            remove_completed: true,
            remove_failed: true,
            add_paused: false,
            ignore_tls_errors: false,
            seed_relocate_path: None,
        })
        .await
        .unwrap();

    // Update default delay profile: 60 min torrent delay, bypass only for highest quality
    let dps = rt.quality.list_delay_profiles().await.unwrap();
    let default_dp = dps.into_iter().find(|d| d.is_default).unwrap();
    rt.quality
        .update_delay_profile(
            default_dp.id,
            SaveDelayProfileInput {
                name: default_dp.name,
                priority: default_dp.priority,
                enabled: true,
                is_default: true,
                preferred_protocol: PreferredProtocol::Usenet,
                usenet_delay_mins: 0,
                torrent_delay_mins: 60,
                fallback_protocol_delay_mins: 120,
                min_usenet_age_mins: 0,
                bypass_if_highest_quality: true,
                bypass_if_above_cf_score: Some(1000),
                tag_ids: vec![],
            },
        )
        .await
        .unwrap();

    // 1. Non-highest quality WEBDL-1080p -> held in pending_delayed_grabs (encrypted URL)
    let out1 = rt
        .acquisition
        .hold_or_grab_release(GrabReleaseRequest {
            version_target_id: target.summary.id,
            episode_ids: vec![],
            release_title: "Inception.2010.1080p.WEB-DL.H264-GRP".to_string(),
            download_url: "magnet:?xt=urn:btih:1111111111111111111111111111111111111111".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: Some("Idx1".to_string()),
            download_client_id: None,
            quality: Some("WEBDL-1080p".to_string()),
            custom_format_score: Some(0),
            size_bytes: None,
            published_at: Some(Utc::now()),
            info_hash: None,
            is_season_pack: false,
            bypass_delay: false,
        })
        .await
        .unwrap();
    let hold1 = match out1 {
        GrabOutcome::Delayed(d) => d,
        GrabOutcome::Grabbed(_) => panic!("expected delayed hold for non-highest quality"),
    };
    assert_eq!(hold1.state, DelayedGrabState::Pending);

    // 2. Higher quality Bluray-1080p (also delayed) supersedes hold1!
    let out2 = rt
        .acquisition
        .hold_or_grab_release(GrabReleaseRequest {
            version_target_id: target.summary.id,
            episode_ids: vec![],
            release_title: "Inception.2010.1080p.BluRay.x264-GRP".to_string(),
            download_url: "magnet:?xt=urn:btih:2222222222222222222222222222222222222222".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: Some("Idx1".to_string()),
            download_client_id: None,
            quality: Some("Bluray-1080p".to_string()),
            custom_format_score: Some(0),
            size_bytes: None,
            published_at: Some(Utc::now()),
            info_hash: None,
            is_season_pack: false,
            bypass_delay: false,
        })
        .await
        .unwrap();
    let hold2 = match out2 {
        GrabOutcome::Delayed(d) => d,
        GrabOutcome::Grabbed(_) => panic!("expected Bluray-1080p to supersede hold1 as pending hold"),
    };
    let superseded_list = rt
        .acquisition
        .list_pending_delayed_grabs(Some(DelayedGrabState::Superseded), PageRequest::default())
        .await
        .unwrap();
    assert!(superseded_list.items.iter().any(|h| h.id == hold1.id));

    // Grab hold2 immediately via grab_delayed_now -> transitions Pending -> Grabbed
    let grabbed_from_hold = rt.acquisition.grab_delayed_now(hold2.id).await.unwrap();
    assert_eq!(grabbed_from_hold.state, DownloadState::Queued);

    // Prepare target2 + target3 to verify highest_quality bypass AND cancel_delayed_grab
    let item2 = rt
        .catalog
        .upsert_movie(UpsertMovieInput {
            title: "Tenet".to_string(),
            year: Some(2020),
            overview: None,
            status: Some("released".to_string()),
            poster_url: None,
            backdrop_url: None,
            runtime_mins: Some(150),
            content_rating: None,
            original_language: Some("en".to_string()),
            collection_id: None,
            in_cinemas_date: None,
            digital_release_date: None,
            physical_release_date: None,
            external_ids: vec![(ExternalIdProvider::TmdbMovie, "577922".to_string())],
            aliases: vec![],
            genres: vec![],
            synced_now: true,
        })
        .await
        .unwrap();
    let prof_id = target.summary.quality_profile_id.unwrap();
    let target2 = rt
        .targets
        .create_target(CreateVersionTargetInput {
            media_item_id: item2.id,
            library_id: target.summary.library_id,
            root_folder_id: target.summary.root_folder_id,
            label: "Default".to_string(),
            folder_path: "Tenet (2020)".to_string(),
            quality_profile_id: Some(prof_id),
            monitored: true,
            monitor_preset: MonitorPreset::All,
            edition: None,
            minimum_availability: MinimumAvailability::Released,
            use_season_folders: false,
            source_kind: SourceKind::Manual,
            tag_ids: vec![],
            inherit_library_defaults: false,
        })
        .await
        .unwrap();

    // Verify hold + process_due_delayed_grabs via a ~1s remaining window on target2 before bypass test
    let short_hold = match rt
        .acquisition
        .hold_or_grab_release(GrabReleaseRequest {
            version_target_id: target2.summary.id,
            episode_ids: vec![],
            release_title: "Tenet.2020.1080p.WEB-DL.H264-GRP".to_string(),
            download_url: "magnet:?xt=urn:btih:4444444444444444444444444444444444444444".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: None,
            download_client_id: None,
            quality: Some("WEBDL-1080p".to_string()),
            custom_format_score: Some(0),
            size_bytes: None,
            published_at: Some(Utc::now() - ChronoDuration::seconds(7199)), // 120m = 7200s -> 1s left!
            info_hash: None,
            is_season_pack: false,
            bypass_delay: false,
        })
        .await
        .unwrap()
    {
        GrabOutcome::Delayed(d) => d,
        GrabOutcome::Grabbed(_) => panic!("expected 1s delay remaining"),
    };
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let due_summary = rt.acquisition.process_due_delayed_grabs().await.unwrap();
    assert_eq!(due_summary.grabbed, 1);
    let _ = short_hold;

    // Test bypass_if_highest_quality grabs Remux-2160p immediately on a 3rd target + cancel on a hold!
    let item3 = rt
        .catalog
        .upsert_movie(UpsertMovieInput {
            title: "Memento".to_string(),
            year: Some(2000),
            overview: None,
            status: Some("released".to_string()),
            poster_url: None,
            backdrop_url: None,
            runtime_mins: Some(113),
            content_rating: None,
            original_language: Some("en".to_string()),
            collection_id: None,
            in_cinemas_date: None,
            digital_release_date: None,
            physical_release_date: None,
            external_ids: vec![(ExternalIdProvider::TmdbMovie, "77".to_string())],
            aliases: vec![],
            genres: vec![],
            synced_now: true,
        })
        .await
        .unwrap();
    let target3 = rt
        .targets
        .create_target(CreateVersionTargetInput {
            media_item_id: item3.id,
            library_id: target.summary.library_id,
            root_folder_id: target.summary.root_folder_id,
            label: "Default".to_string(),
            folder_path: "Memento (2000)".to_string(),
            quality_profile_id: Some(prof_id),
            monitored: true,
            monitor_preset: MonitorPreset::All,
            edition: None,
            minimum_availability: MinimumAvailability::Released,
            use_season_folders: false,
            source_kind: SourceKind::Manual,
            tag_ids: vec![],
            inherit_library_defaults: false,
        })
        .await
        .unwrap();

    let cancel_hold = match rt
        .acquisition
        .hold_or_grab_release(GrabReleaseRequest {
            version_target_id: target3.summary.id,
            episode_ids: vec![],
            release_title: "Memento.2000.1080p.WEB-DL-GRP".to_string(),
            download_url: "magnet:?xt=urn:btih:5555555555555555555555555555555555555555".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: None,
            download_client_id: None,
            quality: Some("WEBDL-1080p".to_string()),
            custom_format_score: Some(0),
            size_bytes: None,
            published_at: Some(Utc::now()),
            info_hash: None,
            is_season_pack: false,
            bypass_delay: false,
        })
        .await
        .unwrap()
    {
        GrabOutcome::Delayed(d) => d,
        GrabOutcome::Grabbed(_) => panic!("expected delayed hold on target3"),
    };
    let cancelled = rt
        .acquisition
        .cancel_delayed_grab(cancel_hold.id)
        .await
        .unwrap();
    assert_eq!(cancelled.state, DelayedGrabState::Cancelled);

    let highest_out = rt
        .acquisition
        .hold_or_grab_release(GrabReleaseRequest {
            version_target_id: target3.summary.id,
            episode_ids: vec![],
            release_title: "Memento.2000.2160p.UHD.BluRay.REMUX.DV.HEVC-GRP".to_string(),
            download_url: "magnet:?xt=urn:btih:3333333333333333333333333333333333333333".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: None,
            download_client_id: None,
            quality: Some("Remux-2160p".to_string()),
            custom_format_score: Some(500),
            size_bytes: None,
            published_at: Some(Utc::now()),
            info_hash: None,
            is_season_pack: false,
            bypass_delay: false,
        })
        .await
        .unwrap();
    assert!(matches!(highest_out, GrabOutcome::Grabbed(_)));
}

#[tokio::test]
async fn search_scoring_release_profile_filtering_and_rss_sync() {
    let (dir, rt) = test_runtime().await;
    let movies_root = dir.path().join("movies");
    std::fs::create_dir_all(&movies_root).unwrap();
    let (_, _, _, target) = setup_movie_target(&rt, &movies_root).await;

    // Require "REMUX" or ignore "CAMRip" via ReleaseProfile
    rt.quality
        .create_release_profile(SaveReleaseProfileInput {
            name: "No Mini-Encodes".to_string(),
            enabled: true,
            required: vec![],
            ignored: vec!["CAMRip".to_string(), "/YIFY$/i".to_string()],
            indexer_id: None,
            tag_ids: vec![],
        })
        .await
        .unwrap();

    // Disable default delay profile so RSS sync grabs immediately
    let dps = rt.quality.list_delay_profiles().await.unwrap();
    let default_dp = dps.into_iter().find(|d| d.is_default).unwrap();
    rt.quality
        .update_delay_profile(
            default_dp.id,
            SaveDelayProfileInput {
                name: default_dp.name,
                priority: default_dp.priority,
                enabled: false,
                is_default: true,
                preferred_protocol: default_dp.preferred_protocol,
                usenet_delay_mins: 0,
                torrent_delay_mins: 0,
                fallback_protocol_delay_mins: 0,
                min_usenet_age_mins: 0,
                bypass_if_highest_quality: true,
                bypass_if_above_cf_score: None,
                tag_ids: vec![],
            },
        )
        .await
        .unwrap();

    let qbit_srv = MockServer::start().await;
    mount_qbit_auth_and_version(&qbit_srv, "v5.0.3").await;
    Mock::given(method("POST"))
        .and(path("/api/v2/torrents/add"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Ok."))
        .mount(&qbit_srv)
        .await;

    rt.acquisition
        .create_download_client(SaveDownloadClientInput {
            name: "qBit".to_string(),
            client_type: DownloadClientType::Qbittorrent,
            base_url: qbit_srv.uri(),
            username: None,
            secret: Some("tok".to_string()),
            category_movies: None,
            category_tv: None,
            category_anime: None,
            priority: 1,
            enabled: true,
            remove_completed: true,
            remove_failed: true,
            add_paused: false,
            ignore_tls_errors: false,
            seed_relocate_path: None,
        })
        .await
        .unwrap();

    let idx_srv = MockServer::start().await;
    let search_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed">
  <channel>
    <item>
      <title>Inception.2010.1080p.BluRay.x264-YIFY</title>
      <guid>g1</guid>
      <enclosure url="magnet:?xt=urn:btih:0000000000000000000000000000000000000001" length="1500000000" type="application/x-bittorrent" />
      <torznab:attr name="seeders" value="100" />
    </item>
    <item>
      <title>Inception.2010.2160p.UHD.BluRay.REMUX.DV.TrueHD.HEVC-FraMeSToR</title>
      <guid>g2</guid>
      <enclosure url="magnet:?xt=urn:btih:0000000000000000000000000000000000000002" length="55000000000" type="application/x-bittorrent" />
      <torznab:attr name="seeders" value="15" />
    </item>
  </channel>
</rss>"#;

    Mock::given(method("GET"))
        .and(path("/api"))
        .and(query_param("t", "movie"))
        .respond_with(ResponseTemplate::new(200).set_body_string(search_xml))
        .mount(&idx_srv)
        .await;

    Mock::given(method("GET"))
        .and(path("/api"))
        .and(query_param("t", "search"))
        .respond_with(ResponseTemplate::new(200).set_body_string(search_xml))
        .mount(&idx_srv)
        .await;

    rt.acquisition
        .create_indexer(SaveIndexerInput {
            name: "Tracker1".to_string(),
            protocol: IndexerProtocol::Torznab,
            base_url: idx_srv.uri(),
            api_key: Some("k".to_string()),
            categories: vec![2000],
            enabled: true,
            enable_rss: true,
            enable_interactive_search: true,
            enable_automatic_search: true,
            priority: 1,
            rate_limit_per_min: 60,
            minimum_seeders: 2,
            use_proxy: false,
            download_client_id: None,
            api_path: Some("/api".to_string()),
            additional_params: None,
            retention_days: None,
            allow_insecure_tls: false,
            seed_ratio_limit: None,
            seed_time_limit_mins: None,
            season_pack_seed_time_mins: None,
            freeleech_mode: FreeleechMode::None,
            skip_stalled_strikes: false,
        })
        .await
        .unwrap();

    // 1. Interactive search ranks accepted DV Remux first and rejects YIFY via release profile
    let search_res = rt
        .acquisition
        .search_target(target.summary.id, None, None, true)
        .await
        .unwrap();
    assert_eq!(search_res.releases.len(), 2);
    assert!(search_res.releases[0].accepted);
    assert_eq!(search_res.releases[0].quality, "Remux-2160p");
    assert_eq!(search_res.releases[0].custom_format_score, 500);
    assert!(!search_res.releases[1].accepted);
    assert!(
        search_res.releases[1]
            .rejection_reasons
            .iter()
            .any(|r| r.contains("No Mini-Encodes"))
    );

    // 2. RSS Sync job picks up g2 automatically and skips on 2nd run via last_rss_guid sentinel
    let job = rt
        .jobs
        .enqueue(marquee_core::EnqueueJobRequest {
            kind: JOB_RSS_SYNC.to_string(),
            queue_class: QueueClass::ExternalApi,
            dedup_key: Some("rss_sync".to_string()),
            priority: 1,
            payload: json!({}),
            max_attempts: 1,
            created_by_user_id: None,
        })
        .await
        .unwrap();
    assert_eq!(rt.jobs.dispatch_due_once(&rt).await.unwrap(), 1);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let j = rt.jobs.get(job.job_id).await.unwrap();
        if !matches!(j.state, JobState::Queued | JobState::Running) {
            assert_eq!(j.state, JobState::Succeeded);
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let summary2 = rt.acquisition.rss_sync(CancellationToken::new()).await.unwrap();
    assert_eq!(summary2.releases_fetched, 0);
}

#[tokio::test]
async fn completed_download_handling_state_machine_hygiene_remote_mapping_and_manual_import() {
    let (dir, rt) = test_runtime().await;
    let movies_root = dir.path().join("movies");
    let local_dl_root = dir.path().join("local_downloads");
    std::fs::create_dir_all(&movies_root).unwrap();
    std::fs::create_dir_all(&local_dl_root).unwrap();
    let (_, _, _, target) = setup_movie_target(&rt, &movies_root).await;

    // Remote path mapping translates `/remote_dl` -> `local_dl_root`
    rt.acquisition
        .create_remote_path_mapping(SaveRemotePathMappingInput {
            host: "*".to_string(),
            remote_path: "/remote_dl".to_string(),
            local_path: local_dl_root.to_string_lossy().to_string(),
        })
        .await
        .unwrap();

    let completed_release_dir = local_dl_root.join("Inception.2010.2160p.REMUX");
    std::fs::create_dir_all(&completed_release_dir).unwrap();
    let completed_mkv =
        completed_release_dir.join("Inception.2010.2160p.UHD.BluRay.REMUX.DV.HEVC-GRP.mkv");
    std::fs::write(&completed_mkv, b"inception-4k-stream").unwrap();

    let qbit_srv = MockServer::start().await;
    mount_qbit_auth_and_version(&qbit_srv, "v5.0.3").await;
    Mock::given(method("POST"))
        .and(path("/api/v2/torrents/add"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Ok."))
        .mount(&qbit_srv)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v2/torrents/delete"))
        .respond_with(ResponseTemplate::new(200).set_body_string(""))
        .mount(&qbit_srv)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v2/torrents/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "Inception.2010.2160p.UHD.BluRay.REMUX.DV.HEVC-GRP.mkv", "size": 19 }
        ])))
        .mount(&qbit_srv)
        .await;

    // Queue state transitions: uploading (seeding) -> second poll: completed/absent -> Imported
    let poll_phase = Arc::new(AtomicUsize::new(0));
    struct QbitQueueResponder(Arc<AtomicUsize>);
    impl Respond for QbitQueueResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let phase = self.0.load(Ordering::SeqCst);
            let items = match phase {
                0 => json!([{
                    "hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "name": "Inception.2010.2160p.UHD.BluRay.REMUX.DV.HEVC-GRP",
                    "category": "movies",
                    "state": "uploading",
                    "size": 19,
                    "amount_left": 0,
                    "progress": 1.0,
                    "dlspeed": 0,
                    "eta": 8640000,
                    "ratio": 1.2,
                    "seeding_time": 600,
                    "num_seeds": 5,
                    "content_path": "/remote_dl/Inception.2010.2160p.REMUX",
                    "save_path": "/remote_dl"
                }]),
                1 => json!([]), // removed after seeding -> finalizes ImportedSeeding -> Imported
                2 => json!([{
                    "hash": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "name": "Tenet.2020.Packed.Archive",
                    "category": "movies",
                    "state": "pausedUP",
                    "size": 100,
                    "amount_left": 0,
                    "progress": 1.0,
                    "dlspeed": 0,
                    "eta": 8640000,
                    "ratio": 0.0,
                    "seeding_time": 0,
                    "num_seeds": 2,
                    "content_path": "/remote_dl/Tenet.2020.RAR",
                    "save_path": "/remote_dl"
                }]),
                _ => json!([]),
            };
            ResponseTemplate::new(200).set_body_json(items)
        }
    }

    Mock::given(method("GET"))
        .and(path("/api/v2/torrents/info"))
        .respond_with(QbitQueueResponder(poll_phase.clone()))
        .mount(&qbit_srv)
        .await;

    let dc = rt
        .acquisition
        .create_download_client(SaveDownloadClientInput {
            name: "qBit".to_string(),
            client_type: DownloadClientType::Qbittorrent,
            base_url: qbit_srv.uri(),
            username: None,
            secret: Some("tok".to_string()),
            category_movies: Some("movies".to_string()),
            category_tv: None,
            category_anime: None,
            priority: 1,
            enabled: true,
            remove_completed: true,
            remove_failed: true,
            add_paused: false,
            ignore_tls_errors: false,
            seed_relocate_path: None,
        })
        .await
        .unwrap();

    // Grab movie 1 -> seeding import via CDH + remote path mapping
    let td1 = rt
        .acquisition
        .grab_release(GrabReleaseRequest {
            version_target_id: target.summary.id,
            episode_ids: vec![],
            release_title: "Inception.2010.2160p.UHD.BluRay.REMUX.DV.HEVC-GRP".to_string(),
            download_url: "magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: None,
            download_client_id: Some(dc.id),
            quality: Some("Remux-2160p".to_string()),
            custom_format_score: Some(500),
            size_bytes: Some(19),
            published_at: None,
            info_hash: None,
            is_season_pack: false,
            bypass_delay: true,
        })
        .await
        .unwrap();

    // Check list_queue applies remote path mapping
    let queue_before = rt.acquisition.list_queue().await.unwrap();
    assert_eq!(queue_before.len(), 1);
    assert_eq!(
        queue_before[0].item.mapped_output_path.as_deref(),
        Some(completed_release_dir.to_string_lossy().as_ref())
    );

    // Run CDH cycle 1 (seeding -> ImportedSeeding, claim released!)
    let cdh_job = rt
        .jobs
        .enqueue(marquee_core::EnqueueJobRequest {
            kind: JOB_COMPLETED_DOWNLOAD_HANDLING.to_string(),
            queue_class: QueueClass::DiskIo,
            dedup_key: Some("cdh:1".to_string()),
            priority: 1,
            payload: json!({}),
            max_attempts: 1,
            created_by_user_id: None,
        })
        .await
        .unwrap();
    assert_eq!(rt.jobs.dispatch_due_once(&rt).await.unwrap(), 1);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let j = rt.jobs.get(cdh_job.job_id).await.unwrap();
        if !matches!(j.state, JobState::Queued | JobState::Running) {
            assert_eq!(j.state, JobState::Succeeded);
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let claims_mid = active_download_claims::Entity::find()
        .count(rt.db.read().conn())
        .await
        .unwrap();
    assert_eq!(claims_mid, 0);

    let vt_after = rt.targets.get_target(target.summary.id).await.unwrap();
    assert_eq!(vt_after.summary.file_count, 1);
    assert!(vt_after.summary.cutoff_met);

    // Phase 1: removed from client after seeding -> ImportedSeeding -> Imported
    poll_phase.store(1, Ordering::SeqCst);
    let cdh2 = rt
        .acquisition
        .process_completed_downloads(CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(cdh2.seeding_completed, 1);

    // Phase 2: packed RAR archive -> NeedsManualImport -> recover via manual_import_tracked_download!
    let rar_dir = local_dl_root.join("Tenet.2020.RAR");
    std::fs::create_dir_all(&rar_dir).unwrap();
    std::fs::write(rar_dir.join("tenet.rar"), b"Rar!").unwrap();

    let tenet = rt
        .catalog
        .upsert_movie(UpsertMovieInput {
            title: "Tenet".to_string(),
            year: Some(2020),
            overview: None,
            status: Some("released".to_string()),
            poster_url: None,
            backdrop_url: None,
            runtime_mins: Some(150),
            content_rating: None,
            original_language: Some("en".to_string()),
            collection_id: None,
            in_cinemas_date: None,
            digital_release_date: None,
            physical_release_date: None,
            external_ids: vec![(ExternalIdProvider::TmdbMovie, "577922".to_string())],
            aliases: vec![],
            genres: vec![],
            synced_now: true,
        })
        .await
        .unwrap();
    let vt_tenet = rt
        .targets
        .create_target(CreateVersionTargetInput {
            media_item_id: tenet.id,
            library_id: target.summary.library_id,
            root_folder_id: target.summary.root_folder_id,
            label: "Default".to_string(),
            folder_path: "Tenet (2020)".to_string(),
            quality_profile_id: target.summary.quality_profile_id,
            monitored: true,
            monitor_preset: MonitorPreset::All,
            edition: None,
            minimum_availability: MinimumAvailability::Released,
            use_season_folders: false,
            source_kind: SourceKind::Manual,
            tag_ids: vec![],
            inherit_library_defaults: false,
        })
        .await
        .unwrap();

    poll_phase.store(2, Ordering::SeqCst);
    let td2 = rt
        .acquisition
        .grab_release(GrabReleaseRequest {
            version_target_id: vt_tenet.summary.id,
            episode_ids: vec![],
            release_title: "Tenet.2020.2160p.REMUX".to_string(),
            download_url: "magnet:?xt=urn:btih:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB".to_string(),
            protocol: DownloadProtocol::Torrent,
            indexer_id: None,
            indexer_name: None,
            download_client_id: Some(dc.id),
            quality: Some("Remux-2160p".to_string()),
            custom_format_score: None,
            size_bytes: Some(100),
            published_at: None,
            info_hash: None,
            is_season_pack: false,
            bypass_delay: true,
        })
        .await
        .unwrap();

    let cdh3 = rt
        .acquisition
        .process_completed_downloads(CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(cdh3.needs_manual, 1);

    // Extracted file appears manually -> recover via manual_import_tracked_download!
    let unpacked_mkv = rar_dir.join("Tenet.2020.2160p.UHD.BluRay.REMUX.mkv");
    std::fs::write(&unpacked_mkv, b"unpacked-tenet").unwrap();
    let man_res = rt
        .acquisition
        .manual_import_tracked_download(
            td2.id,
            unpacked_mkv,
            vt_tenet.summary.id,
            vec![],
        )
        .await
        .unwrap();
    assert!(man_res.destination_path.exists());

    // Final check: both td1 and td2 claims released, zero active claims
    let claims_end = active_download_claims::Entity::find()
        .count(rt.db.read().conn())
        .await
        .unwrap();
    assert_eq!(claims_end, 0);
    let _ = td1;
}
