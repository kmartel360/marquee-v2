use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use marquee_domain::MediaServerType;

use crate::http::{
    DEFAULT_MAX_RESPONSE_BYTES, HttpClientFactory, read_limited_json, reject_cloud_metadata_url,
};

use super::{MediaServerEvent, MediaServerTestResult, RemoteLibraryInfo};

const PLEX_PRODUCT: &str = "Marquee";
const PLEX_CLIENT_ID: &str = "marquee-media-server-client";

/// Test connectivity and credentials against a Plex, Jellyfin, or Emby server
/// and return server info plus discovered libraries.
pub async fn test_connection(
    http: &HttpClientFactory,
    server_type: MediaServerType,
    base_url: &str,
    api_token: &str,
    allow_insecure_tls: bool,
) -> Result<MediaServerTestResult> {
    let token = api_token.trim();
    if token.is_empty() {
        bail!("API token is required");
    }

    let base = base_url.trim().trim_end_matches('/');
    reject_cloud_metadata_url(base)?;
    let client = http.get_or_build_no_redirects(allow_insecure_tls, None).await?;

    match server_type {
        MediaServerType::Plex => test_plex(&client, base, token).await,
        MediaServerType::Jellyfin | MediaServerType::Emby => {
            test_jellyfin_emby(&client, base, token).await
        }
    }
}

/// Trigger a targeted path scan (when `mapped_path` is provided) or a full library refresh.
pub async fn refresh_library(
    http: &HttpClientFactory,
    server_type: MediaServerType,
    base_url: &str,
    api_token: &str,
    allow_insecure_tls: bool,
    mapped_path: Option<&str>,
    event: MediaServerEvent,
) -> Result<String> {
    let token = api_token.trim();
    if token.is_empty() {
        bail!("API token is not configured for this media server");
    }

    let base = base_url.trim().trim_end_matches('/');
    reject_cloud_metadata_url(base)?;
    let client = http.get_or_build_no_redirects(allow_insecure_tls, None).await?;

    match server_type {
        MediaServerType::Plex => refresh_plex(&client, base, token, mapped_path).await,
        MediaServerType::Jellyfin | MediaServerType::Emby => {
            refresh_jellyfin_emby(&client, base, token, mapped_path, event).await
        }
    }
}

// ============================================================================
// Plex Media Server
// ============================================================================

async fn test_plex(
    client: &reqwest::Client,
    base: &str,
    token: &str,
) -> Result<MediaServerTestResult> {
    let info_res = client
        .get(format!("{base}/"))
        .header("Accept", "application/json")
        .header("X-Plex-Token", token)
        .header("X-Plex-Product", PLEX_PRODUCT)
        .header("X-Plex-Version", env!("CARGO_PKG_VERSION"))
        .header("X-Plex-Client-Identifier", PLEX_CLIENT_ID)
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to connect to Plex Media Server")?;

    if !info_res.status().is_success() {
        bail!("Plex returned HTTP {}", info_res.status());
    }

    let info_json: Value = read_limited_json(info_res, DEFAULT_MAX_RESPONSE_BYTES)
        .await
        .context("Invalid JSON from Plex root endpoint")?;

    let container = info_json.get("MediaContainer").unwrap_or(&info_json);
    let server_name = container
        .get("friendlyName")
        .and_then(Value::as_str)
        .unwrap_or("Plex Media Server")
        .to_string();
    let server_version = container
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    let libraries = fetch_plex_sections(client, base, token).await?;

    Ok(MediaServerTestResult {
        server_name,
        server_version,
        libraries,
    })
}

async fn fetch_plex_sections(
    client: &reqwest::Client,
    base: &str,
    token: &str,
) -> Result<Vec<RemoteLibraryInfo>> {
    let res = client
        .get(format!("{base}/library/sections"))
        .header("Accept", "application/json")
        .header("X-Plex-Token", token)
        .header("X-Plex-Product", PLEX_PRODUCT)
        .header("X-Plex-Version", env!("CARGO_PKG_VERSION"))
        .header("X-Plex-Client-Identifier", PLEX_CLIENT_ID)
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to fetch Plex library sections")?;

    if !res.status().is_success() {
        bail!("Plex /library/sections returned HTTP {}", res.status());
    }

    let body: Value = read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
        .await
        .context("Invalid JSON from Plex /library/sections")?;

    let dirs = body
        .get("MediaContainer")
        .and_then(|mc| mc.get("Directory"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut out = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let id = dir
            .get("key")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .unwrap_or_default();
        let name = dir
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Untitled")
            .to_string();
        let media_type = dir
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let locations = dir
            .get("Location")
            .and_then(Value::as_array)
            .map(|locs| {
                locs.iter()
                    .filter_map(|l| l.get("path").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        if !id.is_empty() {
            out.push(RemoteLibraryInfo {
                id,
                name,
                media_type,
                locations,
            });
        }
    }
    Ok(out)
}

async fn refresh_plex(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    mapped_path: Option<&str>,
) -> Result<String> {
    if let Some(raw_path) = mapped_path.map(str::trim).filter(|s| !s.is_empty()) {
        let scan_dir = directory_for_plex_scan(raw_path);
        let scan_dir_lower = scan_dir.replace('\\', "/").to_ascii_lowercase();
        let sections = fetch_plex_sections(client, base, token).await?;
        let matched: Vec<&RemoteLibraryInfo> = sections
            .iter()
            .filter(|sec| {
                sec.locations.iter().any(|loc| {
                    let norm_loc = loc.replace('\\', "/");
                    let loc_trim = norm_loc.trim_end_matches('/').to_ascii_lowercase();
                    !loc_trim.is_empty()
                        && (scan_dir_lower == loc_trim
                            || scan_dir_lower.starts_with(&format!("{loc_trim}/")))
                })
            })
            .collect();

        if !matched.is_empty() {
            for sec in &matched {
                if sec.id.is_empty()
                    || !sec
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    bail!("Invalid Plex section ID '{}' returned by server", sec.id);
                }
                let res = client
                    .get(format!("{base}/library/sections/{}/refresh", sec.id))
                    .query(&[("path", scan_dir.as_str())])
                    .header("X-Plex-Token", token)
                    .header("X-Plex-Product", PLEX_PRODUCT)
                    .header("X-Plex-Version", env!("CARGO_PKG_VERSION"))
                    .header("X-Plex-Client-Identifier", PLEX_CLIENT_ID)
                    .send()
                    .await
                    .map_err(|e| e.without_url())
                    .with_context(|| {
                        format!("Failed to trigger Plex partial scan for '{}'", sec.name)
                    })?;

                if !res.status().is_success() {
                    bail!(
                        "Plex partial scan for '{}' returned HTTP {}",
                        sec.name,
                        res.status()
                    );
                }
            }
            let names: Vec<&str> = matched.iter().map(|s| s.name.as_str()).collect();
            return Ok(format!(
                "Triggered targeted Plex scan for [{}] at {}",
                names.join(", "),
                scan_dir
            ));
        }
    }

    let res = client
        .get(format!("{base}/library/sections/all/refresh"))
        .header("X-Plex-Token", token)
        .header("X-Plex-Product", PLEX_PRODUCT)
        .header("X-Plex-Version", env!("CARGO_PKG_VERSION"))
        .header("X-Plex-Client-Identifier", PLEX_CLIENT_ID)
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to trigger full Plex library refresh")?;

    if !res.status().is_success() {
        bail!("Plex full refresh returned HTTP {}", res.status());
    }

    Ok("Triggered full Plex library refresh".to_string())
}

fn is_media_or_sidecar_filename(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mkv"
            | "mp4"
            | "m4v"
            | "avi"
            | "mov"
            | "wmv"
            | "ts"
            | "m2ts"
            | "webm"
            | "flv"
            | "mpg"
            | "mpeg"
            | "srt"
            | "ass"
            | "ssa"
            | "sub"
            | "idx"
            | "vtt"
            | "nfo"
            | "jpg"
            | "jpeg"
            | "png"
            | "webp"
    )
}

fn directory_for_plex_scan(path: &str) -> String {
    let trimmed = path.trim();
    let is_windows = trimmed.starts_with(r"\\")
        || (trimmed.len() >= 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':');
    let normalized = trimmed.replace('\\', "/");
    let leaf = normalized.rsplit('/').next().unwrap_or(&normalized);
    // Only strip the filename when it has a real video/sidecar extension so directories with
    // dots in their title (e.g. "Mr. Robot" or "Dr. Strangelove (1964)") stay intact.
    let result = if is_media_or_sidecar_filename(leaf)
        && let Some((parent, _)) = normalized.rsplit_once('/')
        && !parent.is_empty()
    {
        if parent.len() == 2 && parent.as_bytes()[1] == b':' {
            format!("{parent}/")
        } else {
            parent.to_string()
        }
    } else {
        normalized
    };
    if is_windows {
        result.replace('/', "\\")
    } else {
        result
    }
}

// ============================================================================
// Jellyfin / Emby
// ============================================================================

async fn test_jellyfin_emby(
    client: &reqwest::Client,
    base: &str,
    token: &str,
) -> Result<MediaServerTestResult> {
    let info_res = client
        .get(format!("{base}/System/Info"))
        .header("X-Emby-Token", token)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to connect to Jellyfin/Emby server")?;

    if !info_res.status().is_success() {
        bail!("Jellyfin/Emby /System/Info returned HTTP {}", info_res.status());
    }

    let info: Value = read_limited_json(info_res, DEFAULT_MAX_RESPONSE_BYTES)
        .await
        .context("Invalid JSON from /System/Info")?;

    let server_name = info
        .get("ServerName")
        .and_then(Value::as_str)
        .unwrap_or("Media Server")
        .to_string();
    let server_version = info
        .get("Version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    let folders_res = client
        .get(format!("{base}/Library/VirtualFolders"))
        .header("X-Emby-Token", token)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to fetch Jellyfin/Emby virtual folders")?;

    if !folders_res.status().is_success() {
        bail!(
            "Jellyfin/Emby /Library/VirtualFolders returned HTTP {}",
            folders_res.status()
        );
    }

    let folders: Vec<Value> = read_limited_json(folders_res, DEFAULT_MAX_RESPONSE_BYTES)
        .await
        .context("Invalid JSON from Jellyfin/Emby /Library/VirtualFolders")?;
    let mut libraries = Vec::with_capacity(folders.len());
    for (idx, f) in folders.into_iter().enumerate() {
            let id = f
                .get("ItemId")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| idx.to_string());
            let name = f
                .get("Name")
                .and_then(Value::as_str)
                .unwrap_or("Untitled")
                .to_string();
            let media_type = f
                .get("CollectionType")
                .and_then(Value::as_str)
                .unwrap_or("mixed")
                .to_string();
            let locations = f
                .get("Locations")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();

            libraries.push(RemoteLibraryInfo {
                id,
                name,
                media_type,
                locations,
            });
    }

    Ok(MediaServerTestResult {
        server_name,
        server_version,
        libraries,
    })
}

async fn refresh_jellyfin_emby(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    mapped_path: Option<&str>,
    event: MediaServerEvent,
) -> Result<String> {
    if let Some(raw_path) = mapped_path.map(str::trim).filter(|s| !s.is_empty()) {
        let update_type = match event {
            MediaServerEvent::Import => "Created",
            MediaServerEvent::Upgrade | MediaServerEvent::Rename => "Modified",
            MediaServerEvent::Delete => "Deleted",
        };
        let payload = json!({
            "Updates": [
                {
                    "Path": raw_path,
                    "UpdateType": update_type
                }
            ]
        });

        let res = client
            .post(format!("{base}/Library/Media/Updated"))
            .header("X-Emby-Token", token)
            .json(&payload)
            .send()
            .await
            .map_err(|e| e.without_url())
            .context("Failed to notify Jellyfin/Emby of updated media path")?;

        if !res.status().is_success() {
            bail!(
                "Jellyfin/Emby /Library/Media/Updated returned HTTP {}",
                res.status()
            );
        }

        return Ok(format!(
            "Notified Jellyfin/Emby ({update_type}) for path {raw_path}"
        ));
    }

    let res = client
        .post(format!("{base}/Library/Refresh"))
        .header("X-Emby-Token", token)
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to trigger Jellyfin/Emby full library refresh")?;

    if !res.status().is_success() {
        bail!(
            "Jellyfin/Emby /Library/Refresh returned HTTP {}",
            res.status()
        );
    }

    Ok("Triggered full Jellyfin/Emby library refresh".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_for_plex_scan_strips_all_video_and_sidecar_extensions() {
        assert_eq!(
            directory_for_plex_scan("/media/Movies/Dune (2024)/sample.mkv"),
            "/media/Movies/Dune (2024)"
        );
        assert_eq!(
            directory_for_plex_scan("/media/Anime/Frieren/NCOP01.mkv"),
            "/media/Anime/Frieren"
        );
        assert_eq!(
            directory_for_plex_scan("/media/TV/Mr. Robot"),
            "/media/TV/Mr. Robot"
        );
    }
}
