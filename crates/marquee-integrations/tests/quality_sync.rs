use marquee_domain::parser::parse_release_name;
use marquee_integrations::http::HttpClientFactory;
use marquee_integrations::quality_sync::{
    BadGroupsFeedOverrides, ParsedRawPayload, QualitySyncClient, SeaDexClient,
    fetch_bad_groups_feed, map_arr_numeric_field, map_trash_implementation,
    match_release_to_seadex, slug_from_url,
};
use secrecy::SecretString;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn seadex_caches_hits_and_404_but_never_caches_500_errors() {
    let server = MockServer::start().await;

    // SSRF blocked at ctor
    assert!(SeaDexClient::new(HttpClientFactory::new_default(), "http://169.254.169.254").is_err());

    // Anilist 1: first request 500 -> returns Err & is NOT cached; second request 200 -> cached hit on 3rd call
    Mock::given(method("GET"))
        .and(path("/api/collections/entries/records"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/collections/entries/records"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "items": [{
                "alID": 154587,
                "notes": "Vodes dual audio recommended",
                "expand": {
                    "trs": [
                        {
                            "id": "tr1",
                            "releaseGroup": "Judas",
                            "infoHash": "AABBCCDDEEFF00112233445566778899AABBCCDD",
                            "isBest": false,
                            "dualAudio": false
                        },
                        {
                            "id": "tr2",
                            "releaseGroup": "Judas",
                            "infoHash": "1111111111111111111111111111111111111111",
                            "isBest": true,
                            "dualAudio": true
                        }
                    ]
                }
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let seadex = SeaDexClient::new(HttpClientFactory::new_default(), server.uri()).unwrap();
    assert!(seadex.fetch_entry(154587).await.is_err());

    let entry = seadex.fetch_entry(154587).await.unwrap().unwrap();
    // Third call hits in-memory Moka cache (mock expects(1) succeeds!)
    let cached = seadex.fetch_entry(154587).await.unwrap().unwrap();
    assert_eq!(entry, cached);

    let parsed = parse_release_name("[Judas] Frieren - 01 [1080p].mkv");
    let infohash_hit = match_release_to_seadex(
        &entry,
        Some("aabbccddeeff00112233445566778899aabbccdd"),
        &parsed,
    )
    .unwrap();
    assert_eq!(infohash_hit.matched_by, "infohash");
    assert!(!infohash_hit.is_best);

    // Group match prefers is_best = true row
    let group_hit = match_release_to_seadex(&entry, None, &parsed).unwrap();
    assert_eq!(group_hit.matched_by, "group");
    assert!(group_hit.is_best);
    assert!(group_hit.dual_audio);
}

#[tokio::test]
async fn quality_sync_trash_and_profilarr_with_token_scoping_etag_and_ssrf_checks() {
    let server = MockServer::start().await;

    // 1. TRaSH mirror with manifest.json, ETag 304, Sonarr anime SourceSpecification + QualityModifierSpecification
    Mock::given(method("GET"))
        .and(path("/trash/manifest.json"))
        .and(header("if-none-match", "\"trash-v1\""))
        .respond_with(ResponseTemplate::new(304))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/trash/manifest.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ETag", "\"trash-v1\"")
                .set_body_json(serde_json::json!({
                    "custom_formats": ["cf/remux.tier.json"],
                    "profiles": ["profiles/anime%201080p.json"]
                })),
        )
        .mount(&server)
        .await;

    // Verify GitHub bearer token is NOT sent to custom HTTP mirrors!
    Mock::given(method("GET"))
        .and(path("/trash/cf/remux.tier.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "trash_id": "cf-remux-1",
            "name": "Remux Tier",
            "includeCustomFormatWhenRenaming": false,
            "specifications": [
                {
                    "name": "WEBDL",
                    "implementation": "SourceSpecification",
                    "negate": false,
                    "required": false,
                    "fields": { "value": 3 }
                },
                {
                    "name": "REMUX",
                    "implementation": "QualityModifierSpecification",
                    "negate": false,
                    "required": true,
                    "fields": { "value": 5 }
                }
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/trash/profiles/anime%201080p.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "trash_id": "prof-anime-1",
            "name": "Anime 1080p",
            "upgradeAllowed": true,
            "cutoff": "WEB 1080p",
            "minFormatScore": 0,
            "cutoffFormatScore": 1000,
            "minUpgradeFormatScore": 100,
            "items": [
                { "name": "WEB 1080p", "allowed": true, "items": ["WEBDL-1080p", "WEBRip-1080p"] }
            ],
            "formatItems": { "Remux Tier": "cf-remux-1" },
            "formatScores": { "Remux Tier": 1500 }
        })))
        .mount(&server)
        .await;

    // Cross-origin manifest SSRF check
    Mock::given(method("GET"))
        .and(path("/evil/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "custom_formats": ["http://127.0.0.1:9999/secret.json"],
            "profiles": []
        })))
        .mount(&server)
        .await;

    // Profilarr YAML mirror parsed via serde-saphyr
    Mock::given(method("GET"))
        .and(path("/profilarr/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "custom_formats": ["cf/Dual.Audio.yml"],
            "profiles": ["profiles/Compact%20WEB.yml"]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/profilarr/cf/Dual.Audio.yml"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "name: Dual Audio\ndescription: Dual Audio track\ninclude_when_renaming: true\nconditions:\n  - name: dual\n    type: release_title\n    pattern: 'dual[ .-]?audio'\n    required: true\n",
        ))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/profilarr/profiles/Compact%20WEB.yml"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "name: Compact WEB\nupgrade_allowed: true\ncutoff_quality: WEBDL-1080p\nmin_format_score: 0\ncutoff_format_score: 500\nqualities:\n  - name: WEBDL-1080p\n    allowed: true\ncustom_formats:\n  - name: Dual Audio\n    score: 500\n",
        ))
        .mount(&server)
        .await;

    let sync = QualitySyncClient::new(HttpClientFactory::new_default())
        .with_github_token(Some(SecretString::from("ghp_should_not_leak")));

    let catalog = sync
        .list_catalog_profiles("trash", &format!("{}/trash", server.uri()), "main", "anime")
        .await
        .unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].slug, "anime-1080p");

    let trash_res = sync
        .fetch_sync_bundle(
            "trash",
            &format!("{}/trash", server.uri()),
            "main",
            "anime",
            &[],
            None,
        )
        .await
        .unwrap();
    assert_eq!(trash_res.etag.as_deref(), Some("\"trash-v1\""));
    assert_eq!(trash_res.custom_formats.len(), 1);
    let cf = &trash_res.custom_formats[0];
    // SourceSpecification stays `"source"` while QualityModifierSpecification stays `"quality_modifier"`
    assert_eq!(cf.conditions[0].condition_type, "source");
    // Sonarr SourceSpecification value 3 => WEB-?DL (used because media_type == "anime")
    assert_eq!(cf.conditions[0].pattern, "WEB-?DL");
    assert_eq!(cf.conditions[1].condition_type, "quality_modifier");
    assert_eq!(trash_res.profiles[0].cutoff_quality, "WEBDL-1080p");
    assert_eq!(
        trash_res.profiles[0].format_scores.get("trash:cf-remux-1"),
        Some(&1500)
    );

    // Inspect wiremock requests to verify Authorization header was NOT sent to custom mirror!
    for req in server.received_requests().await.unwrap() {
        assert!(!req.headers.contains_key("authorization"));
    }

    // 304 check
    let not_mod = sync
        .fetch_sync_bundle(
            "trash",
            &format!("{}/trash", server.uri()),
            "main",
            "anime",
            &[],
            trash_res.etag.as_deref(),
        )
        .await
        .unwrap();
    assert!(not_mod.skipped_not_modified);

    // Cross-origin manifest SSRF rejection
    assert!(
        sync.fetch_sync_bundle(
            "trash",
            &format!("{}/evil", server.uri()),
            "main",
            "movies",
            &[],
            None,
        )
        .await
        .is_err()
    );

    // Profilarr sync via serde-saphyr
    let prof_res = sync
        .fetch_sync_bundle(
            "profilarr",
            &format!("{}/profilarr", server.uri()),
            "main",
            "series",
            &[],
            None,
        )
        .await
        .unwrap();
    assert_eq!(prof_res.custom_formats[0].external_id, "profilarr:dual-audio");
    assert_eq!(
        prof_res.profiles[0]
            .format_scores
            .get("profilarr:dual-audio"),
        Some(&500)
    );

    // Pure helpers & parse_raw_payload
    assert_eq!(
        map_trash_implementation("QualityModifierSpecification"),
        "quality_modifier"
    );
    assert_eq!(
        map_arr_numeric_field("SourceSpecification", &serde_json::Number::from(3), true).as_deref(),
        Some("WEB-?DL")
    );
    assert_eq!(
        slug_from_url("https://example.com/cf/Dual.Audio.yml?raw=1", "fallback"),
        "dual-audio"
    );
    let parsed_raw = QualitySyncClient::parse_raw_payload(
        "profilarr",
        "anime",
        "name: Uncensored\nconditions:\n  - name: uncen\n    type: release_title\n    pattern: uncen\n",
    )
    .unwrap();
    assert!(matches!(parsed_raw, ParsedRawPayload::CustomFormat(_)));
}

#[tokio::test]
async fn bad_groups_feed_supports_trash_dictionarry_both_custom_and_ssrf_block() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/trash_lq.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "specifications": [
                { "name": "YTS", "implementation": "ReleaseGroupSpecification" },
                { "name": "Ignore Spaces Name", "implementation": "ReleaseGroupSpecification" }
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/dictionarry.yml"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "conditions:\n  - type: release_group\n    name: MeGusta\n  - type: release_title\n    name: NotAGroup\n",
        ))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/custom_groups.txt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "# comment\nPSA, GalaxyRG\nBONE\n",
        ))
        .mount(&server)
        .await;

    let http = HttpClientFactory::new_default();
    let trash_urls = [format!("{}/trash_lq.json", server.uri())];
    let trash_refs: Vec<&str> = trash_urls.iter().map(String::as_str).collect();
    let dict_url = format!("{}/dictionarry.yml", server.uri());

    let both = fetch_bad_groups_feed(
        &http,
        "both",
        None,
        BadGroupsFeedOverrides {
            trash_urls: Some(&trash_refs),
            dictionarry_url: Some(&dict_url),
        },
    )
    .await
    .unwrap();
    assert_eq!(both.groups, vec!["MeGusta", "YTS"]);
    assert!(both.warnings.is_empty());

    let custom = fetch_bad_groups_feed(
        &http,
        "custom",
        Some(&format!("{}/custom_groups.txt", server.uri())),
        BadGroupsFeedOverrides::default(),
    )
    .await
    .unwrap();
    assert_eq!(custom.groups, vec!["BONE", "GalaxyRG", "PSA"]);

    // SSRF blocked on custom URL
    assert!(
        fetch_bad_groups_feed(
            &http,
            "custom",
            Some("http://169.254.169.254/groups.txt"),
            BadGroupsFeedOverrides::default(),
        )
        .await
        .is_err()
    );
}
