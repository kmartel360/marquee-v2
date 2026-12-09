use anyhow::{Context, Result, bail};
use reqwest::header::{COOKIE, SET_COOKIE};
use serde::Deserialize;

use marquee_domain::{DownloadClientType, DownloadProtocol};

use crate::downloads::{
    AddDownloadRequest, ClientConnection, ClientTestResult, QueueItem, TorrentFileEntry,
    extract_magnet_infohash, normalize_client_tags,
};
use crate::http::redact_url_secrets;

#[derive(Deserialize)]
struct QbitTorrentFile {
    name: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct QbitTorrentInfo {
    hash: String,
    name: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    size: i64,
    #[serde(default)]
    amount_left: i64,
    #[serde(default)]
    progress: f64,
    #[serde(default)]
    dlspeed: i64,
    #[serde(default)]
    eta: i64,
    #[serde(default)]
    ratio: Option<f64>,
    #[serde(default)]
    seeding_time: Option<i64>,
    #[serde(default)]
    num_seeds: Option<i32>,
    #[serde(default)]
    content_path: String,
    #[serde(default)]
    save_path: String,
}

enum QbitAuth {
    None,
    Cookie(String),
    Bearer(String),
}

fn apply_auth(req: reqwest::RequestBuilder, auth: &QbitAuth) -> reqwest::RequestBuilder {
    match auth {
        QbitAuth::None => req,
        QbitAuth::Cookie(c) => req.header(COOKIE, c),
        QbitAuth::Bearer(key) => req.bearer_auth(key),
    }
}

async fn authenticate(http: &reqwest::Client, conn: &ClientConnection) -> Result<QbitAuth> {
    let username = conn.username.as_deref().unwrap_or("").trim();
    let secret = conn.secret.as_deref().unwrap_or("");
    if username.is_empty() && secret.trim().is_empty() {
        return Ok(QbitAuth::None);
    }
    // qBittorrent v5.2+ WebUI API key mode: no username, stateless Bearer token header.
    if username.is_empty() {
        return Ok(QbitAuth::Bearer(secret.trim().to_string()));
    }

    let url = format!("{}/api/v2/auth/login", conn.base_url.trim_end_matches('/'));
    let res = http
        .post(&url)
        .form(&[("username", username), ("password", secret)])
        .send()
        .await
        .map_err(|e| e.without_url())
        .with_context(|| format!("qBittorrent login request failed at {}", redact_url_secrets(&url)))?;

    if !res.status().is_success() {
        bail!("qBittorrent login returned HTTP {}", res.status());
    }

    let cookie = res
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|s| s.split(';').next())
        .find(|pair| pair.starts_with("SID="))
        .map(str::to_string);

    let body = res.text().await.unwrap_or_default();
    if body.trim().eq_ignore_ascii_case("Fails.") {
        bail!("qBittorrent rejected credentials");
    }

    Ok(match cookie {
        Some(c) => QbitAuth::Cookie(c),
        None => QbitAuth::None,
    })
}

pub async fn test(http: &reqwest::Client, conn: &ClientConnection) -> Result<ClientTestResult> {
    let auth = authenticate(http, conn).await?;
    let url = format!("{}/api/v2/app/version", conn.base_url.trim_end_matches('/'));
    let req = apply_auth(http.get(&url), &auth);

    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("qBittorrent version probe failed")?;
    if !res.status().is_success() {
        bail!("qBittorrent version endpoint returned HTTP {}", res.status());
    }
    let version = res.text().await.unwrap_or_default().trim().to_string();
    let mode_suffix = if matches!(auth, QbitAuth::Bearer(_)) {
        " (API key)"
    } else {
        ""
    };
    Ok(ClientTestResult {
        ok: true,
        client_type: DownloadClientType::Qbittorrent,
        version: Some(version.clone()),
        message: format!("Connected to qBittorrent {version}{mode_suffix}"),
    })
}

pub async fn add_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    add: &AddDownloadRequest,
) -> Result<Option<String>> {
    let auth = authenticate(http, conn).await?;
    let url = format!("{}/api/v2/torrents/add", conn.base_url.trim_end_matches('/'));

    // qBittorrent WebUI `/api/v2/torrents/add` requires `multipart/form-data`.
    let mut form = reqwest::multipart::Form::new();
    let mode = if let Some(bytes) = &add.torrent_bytes {
        let safe_name: String = add
            .title
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                    c
                } else {
                    '_'
                }
            })
            .take(120)
            .collect();
        let filename = if safe_name.trim().is_empty() {
            "release.torrent".to_string()
        } else {
            format!("{}.torrent", safe_name.trim())
        };
        let part = reqwest::multipart::Part::bytes(bytes.clone())
            .file_name(filename)
            .mime_str("application/x-bittorrent")
            .context("Failed to construct .torrent multipart upload")?;
        form = form.part("torrents", part);
        "torrent_file"
    } else {
        form = form.text("urls", add.download_url.clone());
        "url"
    };

    if !add.category.trim().is_empty() {
        form = form.text("category", add.category.clone());
    }
    let clean_tags = normalize_client_tags(&add.tags);
    if !clean_tags.is_empty() {
        form = form.text("tags", clean_tags.join(","));
    }
    if add.paused {
        // qBittorrent v4 uses `paused`, v5+ renamed it to `stopped`.
        form = form.text("paused", "true").text("stopped", "true");
    }
    if let Some(ratio) = add.seed_ratio_limit.filter(|r| *r >= 0.0) {
        form = form.text("ratioLimit", format!("{ratio:.2}"));
    }
    if let Some(mins) = add.seed_time_limit_mins.filter(|m| *m >= 0) {
        form = form.text("seedingTimeLimit", mins.to_string());
    }

    let req = apply_auth(http.post(&url).multipart(form), &auth);
    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("qBittorrent add torrent failed")?;
    if !res.status().is_success() {
        bail!("qBittorrent add returned HTTP {}", res.status());
    }
    let body = res.text().await.unwrap_or_default();
    if body.trim().eq_ignore_ascii_case("Fails.") {
        bail!("qBittorrent rejected torrent ({mode})");
    }
    tracing::info!(
        title = %add.title,
        category = %add.category,
        mode,
        response = %body.trim(),
        "handed torrent to qBittorrent"
    );
    Ok(extract_magnet_infohash(&add.download_url))
}

pub async fn fetch_queue(
    http: &reqwest::Client,
    conn: &ClientConnection,
    client_id: &str,
    client_name: &str,
) -> Result<Vec<QueueItem>> {
    let auth = authenticate(http, conn).await?;
    let url = format!("{}/api/v2/torrents/info", conn.base_url.trim_end_matches('/'));
    let req = apply_auth(http.get(&url), &auth);

    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("qBittorrent queue fetch failed")?;
    if !res.status().is_success() {
        bail!("qBittorrent torrents/info returned HTTP {}", res.status());
    }
    let rows: Vec<QbitTorrentInfo> = res
        .json()
        .await
        .map_err(|e| e.without_url())
        .context("Invalid qBittorrent JSON")?;

    Ok(rows
        .into_iter()
        .map(|t| {
            let is_metadata_stalled = t.state == "metaDL";
            let is_stalled = t.state == "stalledDL";
            let status = map_state(&t.state, t.progress);
            let output_path = if !t.content_path.is_empty() {
                Some(t.content_path)
            } else if !t.save_path.is_empty() {
                Some(t.save_path)
            } else {
                None
            };
            let error_message = if status == "failed" {
                Some(format!("qBittorrent state: {}", t.state))
            } else {
                None
            };
            QueueItem {
                client_id: client_id.to_string(),
                client_name: client_name.to_string(),
                client_type: DownloadClientType::Qbittorrent,
                protocol: DownloadProtocol::Torrent,
                external_id: t.hash,
                title: t.name,
                category: if t.category.is_empty() {
                    None
                } else {
                    Some(t.category)
                },
                labels: Vec::new(),
                status: status.to_string(),
                status_detail: None,
                size_bytes: t.size.max(0) as u64,
                remaining_bytes: t.amount_left.max(0) as u64,
                progress_pct: (t.progress * 100.0).clamp(0.0, 100.0),
                download_speed_bps: t.dlspeed.max(0) as u64,
                eta_seconds: if t.eta > 0 && t.eta < 8_640_000 {
                    Some(t.eta)
                } else {
                    None
                },
                seed_ratio: t.ratio.filter(|r| *r >= 0.0),
                seed_time_secs: t.seeding_time.filter(|s| *s >= 0),
                is_metadata_stalled,
                is_stalled,
                seeder_count: t.num_seeds.filter(|s| *s >= 0),
                remote_output_path: output_path,
                mapped_output_path: None,
                error_message,
            }
        })
        .collect())
}

fn validate_qbit_hash(external_id: &str) -> Result<&str> {
    let trimmed = external_id.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("all")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        bail!("Invalid qBittorrent torrent hash; 'all' and multi-hash delimiters are not allowed")
    }
    Ok(trimmed)
}

pub async fn remove_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
    delete_files: bool,
) -> Result<()> {
    let hash = validate_qbit_hash(external_id)?;
    let auth = authenticate(http, conn).await?;
    let url = format!("{}/api/v2/torrents/delete", conn.base_url.trim_end_matches('/'));
    let req = apply_auth(
        http.post(&url).form(&[
            ("hashes", hash),
            ("deleteFiles", if delete_files { "true" } else { "false" }),
        ]),
        &auth,
    );
    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("qBittorrent delete failed")?;
    if !res.status().is_success() {
        bail!("qBittorrent delete returned HTTP {}", res.status());
    }
    Ok(())
}

pub async fn fetch_torrent_files(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
) -> Result<Vec<TorrentFileEntry>> {
    let auth = authenticate(http, conn).await?;
    let url = format!(
        "{}/api/v2/torrents/files",
        conn.base_url.trim_end_matches('/')
    );
    let req = apply_auth(http.get(&url).query(&[("hash", external_id)]), &auth);
    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("qBittorrent torrents/files request failed")?;
    if !res.status().is_success() {
        bail!("qBittorrent torrents/files returned HTTP {}", res.status());
    }
    let rows: Vec<QbitTorrentFile> = res
        .json()
        .await
        .map_err(|e| e.without_url())
        .context("Invalid qBittorrent files JSON")?;
    Ok(rows
        .into_iter()
        .map(|f| TorrentFileEntry {
            path: f.name,
            size_bytes: f.size,
        })
        .collect())
}

pub async fn relocate_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
    destination_path: &str,
) -> Result<()> {
    let hash = validate_qbit_hash(external_id)?;
    let auth = authenticate(http, conn).await?;
    let url = format!(
        "{}/api/v2/torrents/setLocation",
        conn.base_url.trim_end_matches('/')
    );
    let req = apply_auth(
        http.post(&url)
            .form(&[("hashes", hash), ("location", destination_path)]),
        &auth,
    );
    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("qBittorrent setLocation failed")?;
    if !res.status().is_success() {
        bail!("qBittorrent setLocation returned HTTP {}", res.status());
    }
    Ok(())
}

pub async fn set_seed_limits(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
    ratio: Option<f64>,
    mins: Option<i32>,
) -> Result<()> {
    let hash = validate_qbit_hash(external_id)?;
    let auth = authenticate(http, conn).await?;
    let url = format!(
        "{}/api/v2/torrents/setShareLimits",
        conn.base_url.trim_end_matches('/')
    );
    let ratio_str = ratio
        .filter(|r| *r >= 0.0)
        .map(|r| format!("{r:.2}"))
        .unwrap_or_else(|| "-2".to_string());
    let mins_str = mins
        .filter(|m| *m >= 0)
        .map(|m| m.to_string())
        .unwrap_or_else(|| "-2".to_string());
    let req = apply_auth(
        http.post(&url).form(&[
            ("hashes", hash),
            ("ratioLimit", ratio_str.as_str()),
            ("seedingTimeLimit", mins_str.as_str()),
            ("inactiveSeedingTimeLimit", "-2"),
        ]),
        &auth,
    );
    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("qBittorrent setShareLimits failed")?;
    if !res.status().is_success() {
        bail!("qBittorrent setShareLimits returned HTTP {}", res.status());
    }
    Ok(())
}

fn map_state(state: &str, progress: f64) -> &'static str {
    match state {
        "error" | "missingFiles" => "failed",
        "moving" => "moving",
        "pausedDL" | "stoppedDL" => "paused",
        "pausedUP" | "stoppedUP" => "completed",
        "uploading" | "stalledUP" | "forcedUP" | "queuedUP" => "seeding",
        "queuedDL" | "checkingDL" | "metaDL" | "allocating" => "queued",
        "downloading" | "forcedDL" | "stalledDL" => "downloading",
        _ if progress >= 1.0 => "completed",
        _ => "downloading",
    }
}
