use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};

use marquee_domain::{DownloadClientType, DownloadProtocol};

use crate::downloads::{
    AddDownloadRequest, ClientConnection, ClientTestResult, QueueItem, TorrentFileEntry,
    extract_magnet_infohash,
};
use crate::http::redact_url_secrets;

#[derive(Debug, Clone, PartialEq)]
enum XmlVal {
    Str(String),
    Int(i64),
    Array(Vec<XmlVal>),
}

impl XmlVal {
    fn as_str(&self) -> String {
        match self {
            XmlVal::Str(s) => s.clone(),
            XmlVal::Int(n) => n.to_string(),
            XmlVal::Array(_) => String::new(),
        }
    }

    fn as_i64(&self) -> i64 {
        match self {
            XmlVal::Int(n) => *n,
            XmlVal::Str(s) => s.trim().parse::<i64>().unwrap_or(0),
            XmlVal::Array(_) => 0,
        }
    }
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn xml_unescape(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

enum XmlParam<'a> {
    Str(&'a str),
    Base64(String),
}

fn build_xmlrpc_call_typed(method: &str, params: &[XmlParam<'_>]) -> String {
    let mut xml = format!(
        "<?xml version=\"1.0\"?><methodCall><methodName>{}</methodName><params>",
        xml_escape(method)
    );
    for p in params {
        match p {
            XmlParam::Str(s) => {
                xml.push_str("<param><value><string>");
                xml.push_str(&xml_escape(s));
                xml.push_str("</string></value></param>");
            }
            XmlParam::Base64(b64) => {
                xml.push_str("<param><value><base64>");
                xml.push_str(b64);
                xml.push_str("</base64></value></param>");
            }
        }
    }
    xml.push_str("</params></methodCall>");
    xml
}

const MAX_XMLRPC_DEPTH: usize = 16;

fn parse_xmlrpc_value(s: &str) -> Option<(XmlVal, &str)> {
    parse_xmlrpc_value_depth(s, 0)
}

fn parse_xmlrpc_value_depth(s: &str, depth: usize) -> Option<(XmlVal, &str)> {
    if depth >= MAX_XMLRPC_DEPTH {
        return None;
    }
    let open = s.find("<value>")?;
    let mut rest = &s[open + 7..];
    rest = rest.trim_start();

    if let Some(after) = rest.strip_prefix("<array>") {
        let mut items = Vec::new();
        let after_trim = after.trim_start();
        if let Some(after_empty) = after_trim
            .strip_prefix("<data/>")
            .or_else(|| after_trim.strip_prefix("<data />"))
        {
            let array_end = after_empty.find("</array>")?;
            let after_array = &after_empty[array_end + 8..];
            let val_end = after_array.find("</value>")?;
            return Some((XmlVal::Array(items), &after_array[val_end + 8..]));
        }
        let data_start = after.find("<data>")?;
        let mut cursor = &after[data_start + 6..];
        loop {
            cursor = cursor.trim_start();
            if let Some(after_data) = cursor.strip_prefix("</data>") {
                let array_end = after_data.find("</array>")?;
                let after_array = &after_data[array_end + 8..];
                let val_end = after_array.find("</value>")?;
                return Some((XmlVal::Array(items), &after_array[val_end + 8..]));
            }
            if cursor.starts_with("<value>") {
                let (item, next) = parse_xmlrpc_value_depth(cursor, depth + 1)?;
                items.push(item);
                cursor = next;
            } else {
                let val_end = cursor.find("</value>")?;
                return Some((XmlVal::Array(items), &cursor[val_end + 8..]));
            }
        }
    }

    for tag in ["ex:i8", "i8", "i4", "int"] {
        let open_tag = format!("<{tag}>");
        let close_tag = format!("</{tag}>");
        if let Some(after) = rest.strip_prefix(&open_tag) {
            let end = after.find(&close_tag)?;
            let num = after[..end].trim().parse::<i64>().unwrap_or(0);
            let after_tag = &after[end + close_tag.len()..];
            let val_end = after_tag.find("</value>")?;
            return Some((XmlVal::Int(num), &after_tag[val_end + 8..]));
        }
    }

    if let Some(after) = rest.strip_prefix("<string>") {
        let end = after.find("</string>")?;
        let text = xml_unescape(&after[..end]);
        let after_tag = &after[end + 9..];
        let val_end = after_tag.find("</value>")?;
        return Some((XmlVal::Str(text), &after_tag[val_end + 8..]));
    }

    if let Some(after) = rest.strip_prefix("<string/>") {
        let val_end = after.find("</value>")?;
        return Some((XmlVal::Str(String::new()), &after[val_end + 8..]));
    }

    // Bare string inside <value>...</value>
    let val_end = rest.find("</value>")?;
    let text = xml_unescape(rest[..val_end].trim());
    Some((XmlVal::Str(text), &rest[val_end + 8..]))
}

async fn xmlrpc_call_typed(
    http: &reqwest::Client,
    conn: &ClientConnection,
    method: &str,
    params: &[XmlParam<'_>],
) -> Result<XmlVal> {
    let url = conn.base_url.trim().to_string();
    let payload = build_xmlrpc_call_typed(method, params);

    let mut req = http
        .post(&url)
        .header("Content-Type", "text/xml")
        .body(payload);
    if let Some(user) = conn.username.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        req = req.basic_auth(user, conn.secret.as_deref());
    }

    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .with_context(|| {
            format!(
                "rTorrent XML-RPC request '{method}' failed at {}",
                redact_url_secrets(&url)
            )
        })?;

    if !res.status().is_success() {
        bail!("rTorrent XML-RPC returned HTTP {}", res.status());
    }

    let body = res
        .text()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to read rTorrent XML-RPC response")?;

    let is_xmlrpc_fault = body
        .find("<methodResponse>")
        .map(|pos| body[pos + 16..].trim_start().starts_with("<fault>"))
        .unwrap_or(false);
    if is_xmlrpc_fault {
        let detail = body
            .split("<string>")
            .nth(1)
            .and_then(|s| s.split("</string>").next())
            .map(xml_unescape)
            .unwrap_or_else(|| "XML-RPC fault".to_string());
        bail!("rTorrent XML-RPC fault on '{method}': {detail}");
    }

    let (val, _) = parse_xmlrpc_value(&body)
        .with_context(|| format!("Failed to parse rTorrent XML-RPC response for '{method}'"))?;
    Ok(val)
}

async fn xmlrpc_call(
    http: &reqwest::Client,
    conn: &ClientConnection,
    method: &str,
    params: &[&str],
) -> Result<XmlVal> {
    let typed: Vec<XmlParam<'_>> = params.iter().copied().map(XmlParam::Str).collect();
    xmlrpc_call_typed(http, conn, method, &typed).await
}

pub async fn test(http: &reqwest::Client, conn: &ClientConnection) -> Result<ClientTestResult> {
    let version = xmlrpc_call(http, conn, "system.client_version", &[])
        .await?
        .as_str()
        .trim()
        .to_string();
    let version_opt = (!version.is_empty()).then_some(version.clone());
    Ok(ClientTestResult {
        ok: true,
        client_type: DownloadClientType::Rtorrent,
        version: version_opt,
        message: if version.is_empty() {
            "Connected to rTorrent XML-RPC".to_string()
        } else {
            format!("Connected to rTorrent {version}")
        },
    })
}

pub async fn add_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    add: &AddDownloadRequest,
) -> Result<Option<String>> {
    // Sanitize category to prevent rTorrent inline command chaining (`;` / quotes / control chars).
    let safe_cat: String = add
        .category
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ';' | '"' | '\'' | '\\'))
        .collect();
    let cat_cmd = if !safe_cat.is_empty() {
        Some(format!("d.custom1.set={safe_cat}"))
    } else {
        None
    };

    if let Some(bytes) = &add.torrent_bytes {
        let method = if add.paused {
            "load.raw"
        } else {
            "load.raw_start"
        };
        let mut params: Vec<XmlParam<'_>> = vec![
            XmlParam::Str(""),
            XmlParam::Base64(BASE64_STANDARD.encode(bytes)),
        ];
        if let Some(ref cmd) = cat_cmd {
            params.push(XmlParam::Str(cmd.as_str()));
        }
        xmlrpc_call_typed(http, conn, method, &params).await?;
    } else {
        let method = if add.paused {
            "load.normal"
        } else {
            "load.start"
        };
        let mut params: Vec<&str> = vec!["", add.download_url.as_str()];
        if let Some(ref cmd) = cat_cmd {
            params.push(cmd.as_str());
        }
        xmlrpc_call(http, conn, method, &params).await?;
    }
    Ok(extract_magnet_infohash(&add.download_url))
}

pub async fn fetch_queue(
    http: &reqwest::Client,
    conn: &ClientConnection,
    client_id: &str,
    client_name: &str,
) -> Result<Vec<QueueItem>> {
    let val = xmlrpc_call(
        http,
        conn,
        "d.multicall2",
        &[
            "",
            "main",
            "d.hash=",
            "d.name=",
            "d.custom1=",
            "d.size_bytes=",
            "d.left_bytes=",
            "d.down.rate=",
            "d.ratio=",
            "d.complete=",
            "d.is_active=",
            "d.directory=",
            "d.base_path=",
            "d.message=",
        ],
    )
    .await?;

    let XmlVal::Array(rows) = val else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let XmlVal::Array(cols) = row else {
            continue;
        };
        if cols.len() < 12 {
            continue;
        }
        let hash = cols[0].as_str();
        let name = cols[1].as_str();
        let category = cols[2].as_str().trim().to_string();
        let size_bytes = cols[3].as_i64().max(0) as u64;
        let left_bytes = cols[4].as_i64().max(0) as u64;
        let down_rate = cols[5].as_i64().max(0) as u64;
        let ratio_permille = cols[6].as_i64();
        let complete = cols[7].as_i64() == 1;
        let is_active = cols[8].as_i64() == 1;
        let directory = cols[9].as_str();
        let base_path = cols[10].as_str();
        let message = cols[11].as_str().trim().to_string();

        let progress_pct = if size_bytes > 0 {
            (((size_bytes.saturating_sub(left_bytes)) as f64 / size_bytes as f64) * 100.0)
                .clamp(0.0, 100.0)
        } else if complete {
            100.0
        } else {
            0.0
        };

        let status = if is_fatal_rtorrent_message(&message, complete, is_active) {
            "failed"
        } else if complete && is_active {
            "seeding"
        } else if complete {
            "completed"
        } else if !is_active {
            "paused"
        } else {
            "downloading"
        };

        let output_path = if !base_path.trim().is_empty() {
            Some(base_path)
        } else if !directory.trim().is_empty() {
            Some(directory)
        } else {
            None
        };

        let eta_seconds = if down_rate > 0 && left_bytes > 0 {
            Some((left_bytes / down_rate) as i64)
        } else {
            None
        };

        out.push(QueueItem {
            client_id: client_id.to_string(),
            client_name: client_name.to_string(),
            client_type: DownloadClientType::Rtorrent,
            protocol: DownloadProtocol::Torrent,
            external_id: hash,
            title: name,
            category: (!category.is_empty()).then_some(category),
            labels: Vec::new(),
            status: status.to_string(),
            status_detail: None,
            size_bytes,
            remaining_bytes: left_bytes,
            progress_pct,
            download_speed_bps: down_rate,
            eta_seconds,
            seed_ratio: (ratio_permille >= 0).then_some(ratio_permille as f64 / 1000.0),
            seed_time_secs: None,
            is_metadata_stalled: false,
            is_stalled: !complete && is_active && down_rate == 0,
            seeder_count: None,
            remote_output_path: output_path,
            mapped_output_path: None,
            error_message: (status == "failed").then_some(message),
        });
    }

    Ok(out)
}

pub async fn remove_download(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
    _delete_files: bool,
) -> Result<()> {
    xmlrpc_call(http, conn, "d.erase", &[external_id]).await?;
    Ok(())
}

pub async fn fetch_torrent_files(
    http: &reqwest::Client,
    conn: &ClientConnection,
    external_id: &str,
) -> Result<Vec<TorrentFileEntry>> {
    let val = xmlrpc_call(
        http,
        conn,
        "f.multicall",
        &[external_id, "", "f.path=", "f.size_bytes="],
    )
    .await?;

    let XmlVal::Array(rows) = val else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let XmlVal::Array(cols) = row else {
            continue;
        };
        if cols.len() >= 2 {
            out.push(TorrentFileEntry {
                path: cols[0].as_str(),
                size_bytes: cols[1].as_i64().max(0) as u64,
            });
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
    xmlrpc_call(http, conn, "d.directory.set", &[external_id, destination_path]).await?;
    Ok(())
}

/// Returns true only for fatal local rTorrent errors (e.g. disk full / storage / hash errors),
/// ignoring transient `Tracker:` announce warnings and already-completed torrents.
fn is_fatal_rtorrent_message(message: &str, complete: bool, is_active: bool) -> bool {
    let trimmed = message.trim();
    if trimmed.is_empty() || complete {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("tracker:") {
        return false;
    }
    !is_active
        && (lower.contains("storage error")
            || lower.contains("no space")
            || lower.contains("disk full")
            || lower.contains("permission denied")
            || lower.contains("hash check")
            || lower.contains("error"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_tracker_warnings_and_completed_torrents_in_rtorrent_message() {
        assert!(!is_fatal_rtorrent_message(
            "Tracker: [v4 : network error: ETIMEDOUT | v6 : network error: ENETUNREACH]",
            true,
            true
        ));
        assert!(!is_fatal_rtorrent_message(
            "Tracker: [v4 : network error: ETIMEDOUT | v6 : network error: ENETUNREACH]",
            false,
            false
        ));
        assert!(is_fatal_rtorrent_message(
            "Storage error: [No space left on device]",
            false,
            false
        ));
    }

    #[test]
    fn parses_nested_multicall_xmlrpc_response() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<methodResponse><params><param><value><array><data>
  <value><array><data>
    <value><string>ABC123HASH</string></value>
    <value><string>Movie.2025.1080p</string></value>
    <value><string>marquee-movies</string></value>
    <value><i8>1000000</i8></value>
    <value><i8>0</i8></value>
    <value><i8>0</i8></value>
    <value><i8>1500</i8></value>
    <value><i8>1</i8></value>
    <value><i8>1</i8></value>
    <value><string>/downloads</string></value>
    <value><string>/downloads/Movie.2025.1080p</string></value>
    <value><string></string></value>
  </data></array></value>
</data></array></value></param></params></methodResponse>"#;

        let (val, _) = parse_xmlrpc_value(xml).expect("valid xmlrpc");
        let XmlVal::Array(rows) = val else {
            panic!("expected outer array");
        };
        assert_eq!(rows.len(), 1);
        let XmlVal::Array(cols) = &rows[0] else {
            panic!("expected inner array");
        };
        assert_eq!(cols[0].as_str(), "ABC123HASH");
        assert_eq!(cols[1].as_str(), "Movie.2025.1080p");
        assert_eq!(cols[6].as_i64(), 1500);
    }
}
