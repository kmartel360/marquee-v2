use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use marquee_domain::{DownloadClientType, DownloadProtocol};

use crate::downloads::{
    AddDownloadRequest, ClientConnection, ClientTestResult, QueueItem, TorrentFileEntry,
    normalize_client_tags,
};

const SESSION_HEADER: &str = "X-Transmission-Session-Id";

#[derive(Deserialize)]
struct RpcResponse {
    result: String,
    #[serde(default)]
    arguments: Value,
}

fn rpc_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/transmission/rpc") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/transmission/rpc")
    }
}

async fn rpc_call(
    http: &reqwest::Client,
    conn: &ClientConnection,
    method: &str,
    arguments: Value,
) -> Result<Value> {
    let url = rpc_url(&conn.base_url);
    let payload = json!({ "method": method, "arguments": arguments });

    let send = |session_id: Option<&str>| {
        let mut req = http.post(&url).json(&payload);
        if let Some(u) = conn.username.as_deref().filter(|s| !s.is_empty()) {
            req = req.basic_auth(u, conn.secret.as_deref());
        }
        if let Some(sid) = session_id {
            req = req.header(SESSION_HEADER, sid);
        }
        req.send()
    };

    let mut res = send(None)
        .await
        .map_err(|e| e.without_url())
        .context("Transmission RPC request failed")?;
    if res.status() == StatusCode::CONFLICT {
        let sid = res
            .headers()
            .get(SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .context("Transmission 409 missing X-Transmission-Session-Id header")?;
        res = send(Some(&sid))
            .await
            .map_err(|e| e.without_url())
            .context("Transmission RPC retry failed")?;
    }

    if !res.status().is_success() {
        bail!("Transmission RPC returned HTTP {}", res.status());
    }

    let parsed: RpcResponse = res
        .json()
        .await
        .map_err(|e| e.without_url())
        .context("Invalid Transmission JSON")?;
    if parsed.result != "success" {
        bail!("Transmission RPC error: {}", parsed.result);
    }
    Ok(parsed.arguments)
}

pub async fn test(http: &reqwest::Client, conn: &ClientConnection) -> Result<ClientTestResult> {
    let args = rpc_call(http, conn, "session-get", json!({})).await?;
    let version = args
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    Ok(ClientTestResult {
        ok: true,
        client_type: DownloadClientType::Transmission,
        version: Some(version.clone()),
        message: format!("Connected to Transmission {version}"),
    })
}

pub async fn add_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    add: &AddDownloadRequest,
) -> Result<Option<String>> {
    let args = if let Some(bytes) = &add.torrent_bytes {
        json!({
            "metainfo": BASE64_STANDARD.encode(bytes),
            "paused": add.paused,
        })
    } else {
        json!({
            "filename": add.download_url,
            "paused": add.paused,
        })
    };
    let mut raw_labels: Vec<String> = Vec::new();
    let cat = add.category.trim();
    if !cat.is_empty() {
        raw_labels.push(cat.to_string());
    }
    raw_labels.extend(add.tags.iter().cloned());
    let labels = normalize_client_tags(&raw_labels);

    let resp = rpc_call(http, conn, "torrent-add", args).await?;
    let hash = resp
        .get("torrent-added")
        .or_else(|| resp.get("torrent-duplicate"))
        .and_then(|t| t.get("hashString"))
        .and_then(Value::as_str)
        .map(str::to_string);

    // Transmission does not accept `labels` on `torrent-add`; apply labels and ratio limits via
    // `torrent-set`. (`seedIdleLimit` is an inactivity timeout, not total seeding time, so total
    // seed-time limits are enforced by CDH via `secondsSeeding`.)
    if let Some(ref h) = hash {
        let ratio_opt = add.seed_ratio_limit.filter(|r| *r >= 0.0);
        if !labels.is_empty() || ratio_opt.is_some() {
            let mut set_args = json!({ "ids": [h] });
            if !labels.is_empty() {
                set_args["labels"] = json!(labels);
            }
            if let Some(ratio) = ratio_opt {
                set_args["seedRatioLimit"] = json!(ratio);
                set_args["seedRatioMode"] = json!(1);
            }
            let _ = rpc_call(http, conn, "torrent-set", set_args).await;
        }
    }

    Ok(hash)
}

pub async fn fetch_queue(
    http: &reqwest::Client,
    conn: &ClientConnection,
    client_id: &str,
    client_name: &str,
) -> Result<Vec<QueueItem>> {
    let args = rpc_call(
        http,
        conn,
        "torrent-get",
        json!({
            "fields": [
                "id", "hashString", "name", "status", "totalSize",
                "leftUntilDone", "percentDone", "rateDownload", "eta",
                "uploadRatio", "secondsSeeding", "metadataPercentComplete", "peersSendingToUs",
                "downloadDir", "error", "errorString", "labels"
            ]
        }),
    )
    .await?;

    let torrents = args
        .get("torrents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    Ok(torrents
        .into_iter()
        .map(|t| {
            let hash = t
                .get("hashString")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let name = t
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Unknown")
                .to_string();
            let err_code = t.get("error").and_then(Value::as_i64).unwrap_or(0);
            let err_str = t
                .get("errorString")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let status_num = t.get("status").and_then(Value::as_i64).unwrap_or(0);
            let pct = t.get("percentDone").and_then(Value::as_f64).unwrap_or(0.0);
            // Transmission error codes: 0 = OK, 1 = tracker warning, 2 = tracker error, 3 = local error.
            let status = if err_code >= 3 && pct < 1.0 {
                "failed"
            } else {
                match status_num {
                    0 if pct >= 1.0 => "completed",
                    0 => "paused",
                    1..=3 => "queued",
                    4 => "downloading",
                    5 | 6 => "seeding",
                    _ => "downloading",
                }
            };
            let labels: Vec<String> = t
                .get("labels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let category = labels.first().cloned();
            let download_dir = t
                .get("downloadDir")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|dir| format!("{}/{}", dir.trim_end_matches(['/', '\\']), name));
            let eta = t.get("eta").and_then(Value::as_i64).filter(|&e| e >= 0);

            let rate_dl = t.get("rateDownload").and_then(Value::as_u64).unwrap_or(0);
            let meta_pct = t
                .get("metadataPercentComplete")
                .and_then(Value::as_f64)
                .unwrap_or(1.0);
            let is_metadata_stalled = status_num == 4 && meta_pct < 1.0;
            let is_stalled = status_num == 4 && rate_dl == 0 && pct < 1.0 && !is_metadata_stalled;
            let seeder_count = t
                .get("peersSendingToUs")
                .and_then(Value::as_i64)
                .map(|n| n as i32);

            QueueItem {
                client_id: client_id.to_string(),
                client_name: client_name.to_string(),
                client_type: DownloadClientType::Transmission,
                protocol: DownloadProtocol::Torrent,
                external_id: hash,
                title: name,
                category,
                labels,
                status: status.to_string(),
                status_detail: None,
                size_bytes: t.get("totalSize").and_then(Value::as_u64).unwrap_or(0),
                remaining_bytes: t.get("leftUntilDone").and_then(Value::as_u64).unwrap_or(0),
                progress_pct: (pct * 100.0).clamp(0.0, 100.0),
                download_speed_bps: rate_dl,
                eta_seconds: eta,
                seed_ratio: t.get("uploadRatio").and_then(Value::as_f64).filter(|r| *r >= 0.0),
                seed_time_secs: t
                    .get("secondsSeeding")
                    .and_then(Value::as_i64)
                    .filter(|s| *s >= 0),
                is_metadata_stalled,
                is_stalled,
                seeder_count,
                remote_output_path: download_dir,
                mapped_output_path: None,
                error_message: if status == "failed" { err_str } else { None },
            }
        })
        .collect())
}

pub async fn remove_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
    delete_files: bool,
) -> Result<()> {
    rpc_call(
        http,
        conn,
        "torrent-remove",
        json!({
            "ids": [external_id],
            "delete-local-data": delete_files
        }),
    )
    .await?;
    Ok(())
}

pub async fn fetch_torrent_files(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
) -> Result<Vec<TorrentFileEntry>> {
    let args = rpc_call(
        http,
        conn,
        "torrent-get",
        json!({
            "ids": [external_id],
            "fields": ["files"]
        }),
    )
    .await?;

    let mut out = Vec::new();
    if let Some(files) = args
        .get("torrents")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|t| t.get("files"))
        .and_then(Value::as_array)
    {
        for f in files {
            if let Some(name) = f.get("name").and_then(Value::as_str) {
                out.push(TorrentFileEntry {
                    path: name.to_string(),
                    size_bytes: f.get("length").and_then(Value::as_u64).unwrap_or(0),
                });
            }
        }
    }
    Ok(out)
}

pub async fn relocate_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
    destination_path: &str,
) -> Result<()> {
    rpc_call(
        http,
        conn,
        "torrent-set-location",
        json!({
            "ids": [external_id],
            "location": destination_path,
            "move": true
        }),
    )
    .await?;
    Ok(())
}

pub async fn set_seed_limits(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
    ratio: Option<f64>,
    _mins: Option<i32>,
) -> Result<()> {
    if let Some(r) = ratio.filter(|r| *r >= 0.0) {
        rpc_call(
            http,
            conn,
            "torrent-set",
            json!({
                "ids": [external_id],
                "seedRatioLimit": r,
                "seedRatioMode": 1
            }),
        )
        .await?;
    }
    Ok(())
}
