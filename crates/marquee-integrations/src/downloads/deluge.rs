use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use reqwest::header::{COOKIE, SET_COOKIE};
use serde::Deserialize;
use serde_json::{Value, json};

use marquee_domain::{DownloadClientType, DownloadProtocol};

use crate::downloads::{
    AddDownloadRequest, ClientConnection, ClientTestResult, QueueItem, TorrentFileEntry,
};
use crate::http::redact_url_secrets;

#[derive(Deserialize)]
struct DelugeRpcResponse {
    result: Option<Value>,
    error: Option<Value>,
}

fn rpc_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/json") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/json")
    }
}

async fn login(http: &reqwest::Client, conn: &ClientConnection) -> Result<Option<String>> {
    let url = rpc_url(&conn.base_url);
    let password = conn.secret.as_deref().unwrap_or("");
    let res = http
        .post(&url)
        .json(&json!({
            "id": 1,
            "method": "auth.login",
            "params": [password]
        }))
        .send()
        .await
        .map_err(|e| e.without_url())
        .with_context(|| format!("Deluge auth.login failed at {}", redact_url_secrets(&url)))?;

    if !res.status().is_success() {
        bail!("Deluge auth.login returned HTTP {}", res.status());
    }

    let cookie = res
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|s| s.split(';').next())
        .find(|pair| pair.starts_with("_session_id="))
        .map(str::to_string);

    let parsed: DelugeRpcResponse = res
        .json()
        .await
        .map_err(|e| e.without_url())
        .context("Invalid Deluge auth JSON")?;
    if parsed.error.is_some() || parsed.result == Some(Value::Bool(false)) {
        bail!("Deluge rejected password");
    }

    // Fresh or restarted Deluge Web UI instances often start disconnected from `deluged`.
    if let Ok(Value::Bool(false)) =
        rpc_call(http, conn, cookie.as_deref(), "web.connected", json!([])).await
        && let Ok(Value::Array(hosts)) =
            rpc_call(http, conn, cookie.as_deref(), "web.get_hosts", json!([])).await
    {
        let host_id = hosts
            .iter()
            .find(|h| {
                h.get(1)
                    .and_then(Value::as_str)
                    .is_some_and(|addr| addr == "127.0.0.1" || addr == "localhost")
            })
            .or_else(|| hosts.first())
            .and_then(|h| h.get(0))
            .and_then(Value::as_str);

        if let Some(id) = host_id {
            let _ = rpc_call(http, conn, cookie.as_deref(), "web.connect", json!([id])).await;
        }
    }

    Ok(cookie)
}

async fn rpc_call(
    http: &reqwest::Client,
    conn: &ClientConnection,
    cookie: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Value> {
    let url = rpc_url(&conn.base_url);
    let mut req = http.post(&url).json(&json!({
        "id": 2,
        "method": method,
        "params": params
    }));
    if let Some(c) = cookie {
        req = req.header(COOKIE, c);
    }
    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .with_context(|| format!("Deluge RPC '{method}' failed"))?;
    if !res.status().is_success() {
        bail!("Deluge RPC '{method}' returned HTTP {}", res.status());
    }
    let parsed: DelugeRpcResponse = res
        .json()
        .await
        .map_err(|e| e.without_url())
        .context("Invalid Deluge JSON")?;
    if let Some(err) = parsed.error {
        bail!("Deluge RPC '{method}' error: {err}");
    }
    Ok(parsed.result.unwrap_or(Value::Null))
}

pub async fn test(http: &reqwest::Client, conn: &ClientConnection) -> Result<ClientTestResult> {
    let cookie = login(http, conn).await?;
    // Deluge 2.x replaced `daemon.info` with `daemon.get_version`; try 2.x first and fall back to 1.x.
    let version_val =
        match rpc_call(http, conn, cookie.as_deref(), "daemon.get_version", json!([])).await {
            Ok(v) => v,
            Err(v2_err) => rpc_call(http, conn, cookie.as_deref(), "daemon.info", json!([]))
                .await
                .map_err(|v1_err| {
                    anyhow::anyhow!(
                        "Deluge Web UI authenticated, but daemon version check failed (is deluged connected?): {v2_err}; fallback daemon.info: {v1_err}"
                    )
                })?,
        };
    let version = version_val
        .as_str()
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "connected".to_string());

    Ok(ClientTestResult {
        ok: true,
        client_type: DownloadClientType::Deluge,
        version: Some(version.clone()),
        message: format!("Connected to Deluge ({version})"),
    })
}

pub async fn add_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    add: &AddDownloadRequest,
) -> Result<Option<String>> {
    let cookie = login(http, conn).await?;
    let options = json!({ "add_paused": add.paused });

    let (method, params) = if let Some(bytes) = &add.torrent_bytes {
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
        (
            "core.add_torrent_file",
            json!([filename, BASE64_STANDARD.encode(bytes), options]),
        )
    } else if add
        .download_url
        .trim()
        .to_ascii_lowercase()
        .starts_with("magnet:")
    {
        ("core.add_torrent_magnet", json!([add.download_url, options]))
    } else {
        ("core.add_torrent_url", json!([add.download_url, options]))
    };

    let hash_val = rpc_call(http, conn, cookie.as_deref(), method, params).await?;

    let hash = hash_val.as_str().map(str::to_string);
    if let Some(ref h) = hash {
        let cat = add.category.trim();
        if !cat.is_empty() {
            let _ = rpc_call(http, conn, cookie.as_deref(), "label.add", json!([cat])).await;
            let _ = rpc_call(
                http,
                conn,
                cookie.as_deref(),
                "label.set_torrent",
                json!([h, cat]),
            )
            .await;
        }
        if let Some(ratio) = add.seed_ratio_limit.filter(|r| *r >= 0.0) {
            let _ = rpc_call(
                http,
                conn,
                cookie.as_deref(),
                "core.set_torrent_options",
                json!([[h], {
                    "stop_at_ratio": true,
                    "stop_ratio": ratio
                }]),
            )
            .await;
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
    let cookie = login(http, conn).await?;
    let result = rpc_call(
        http,
        conn,
        cookie.as_deref(),
        "core.get_torrents_status",
        json!([
            {},
            [
                "name",
                "state",
                "total_size",
                "progress",
                "download_payload_rate",
                "eta",
                "ratio",
                "seeding_time",
                "num_seeds",
                "save_path",
                "label",
                "message"
            ]
        ]),
    )
    .await?;

    let Some(map) = result.as_object() else {
        return Ok(Vec::new());
    };

    Ok(map
        .iter()
        .map(|(hash, t)| {
            let name = t
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Unknown")
                .to_string();
            let state = t.get("state").and_then(Value::as_str).unwrap_or("");
            let progress = t.get("progress").and_then(Value::as_f64).unwrap_or(0.0);
            let total_size = t.get("total_size").and_then(Value::as_u64).unwrap_or(0);
            let remaining =
                ((total_size as f64) * (1.0 - (progress / 100.0).clamp(0.0, 1.0))) as u64;
            let status = match state {
                "Error" => "failed",
                "Moving" => "moving",
                "Paused" if progress >= 100.0 => "completed",
                "Paused" => "paused",
                "Seeding" => "seeding",
                "Queued" | "Checking" => "queued",
                _ => "downloading",
            };
            let save_path = t
                .get("save_path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|dir| format!("{}/{}", dir.trim_end_matches(['/', '\\']), name));
            let error_message = if status == "failed" {
                t.get("message")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            } else {
                None
            };

            let dl_rate = t
                .get("download_payload_rate")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let is_metadata_stalled = state == "Downloading" && total_size == 0;
            let is_stalled =
                state == "Downloading" && dl_rate == 0 && progress < 100.0 && !is_metadata_stalled;
            let seeder_count = t
                .get("num_seeds")
                .and_then(Value::as_i64)
                .map(|n| n as i32);

            QueueItem {
                client_id: client_id.to_string(),
                client_name: client_name.to_string(),
                client_type: DownloadClientType::Deluge,
                protocol: DownloadProtocol::Torrent,
                external_id: hash.clone(),
                title: name,
                category: t
                    .get("label")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                labels: Vec::new(),
                status: status.to_string(),
                status_detail: None,
                size_bytes: total_size,
                remaining_bytes: remaining,
                progress_pct: progress.clamp(0.0, 100.0),
                download_speed_bps: dl_rate,
                eta_seconds: t.get("eta").and_then(Value::as_i64).filter(|&e| e > 0),
                seed_ratio: t.get("ratio").and_then(Value::as_f64).filter(|r| *r >= 0.0),
                seed_time_secs: t
                    .get("seeding_time")
                    .and_then(Value::as_i64)
                    .filter(|s| *s >= 0),
                is_metadata_stalled,
                is_stalled,
                seeder_count,
                remote_output_path: save_path,
                mapped_output_path: None,
                error_message,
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
    let cookie = login(http, conn).await?;
    rpc_call(
        http,
        conn,
        cookie.as_deref(),
        "core.remove_torrent",
        json!([external_id, delete_files]),
    )
    .await?;
    Ok(())
}

pub async fn fetch_torrent_files(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
) -> Result<Vec<TorrentFileEntry>> {
    let cookie = login(http, conn).await?;
    let val = rpc_call(
        http,
        conn,
        cookie.as_deref(),
        "core.get_torrent_status",
        json!([external_id, ["files"]]),
    )
    .await?;

    let mut out = Vec::new();
    if let Some(files) = val.get("files").and_then(Value::as_array) {
        for f in files {
            if let Some(p) = f.get("path").and_then(Value::as_str) {
                out.push(TorrentFileEntry {
                    path: p.to_string(),
                    size_bytes: f.get("size").and_then(Value::as_u64).unwrap_or(0),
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
    let cookie = login(http, conn).await?;
    rpc_call(
        http,
        conn,
        cookie.as_deref(),
        "core.move_storage",
        json!([[external_id], destination_path]),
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
        let cookie = login(http, conn).await?;
        rpc_call(
            http,
            conn,
            cookie.as_deref(),
            "core.set_torrent_options",
            json!([[external_id], {
                "stop_at_ratio": true,
                "stop_ratio": r
            }]),
        )
        .await?;
    }
    Ok(())
}
