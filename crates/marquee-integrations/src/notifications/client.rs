use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use marquee_domain::NotificationChannelType;

use crate::http::{HttpClientFactory, reject_cloud_metadata_url};

use super::{ChannelPublicConfig, ChannelSecretConfig, NotificationPayload, hmac_sha256_hex};

const DEFAULT_PUSHOVER_URL: &str = "https://api.pushover.net/1/messages.json";
const DEFAULT_TELEGRAM_API_BASE: &str = "https://api.telegram.org";

/// Deliver a single notification to the configured channel.
/// Always validates outbound URLs against cloud metadata SSRF and strips URLs from `reqwest::Error`.
pub async fn send_notification(
    http: &HttpClientFactory,
    channel_type: NotificationChannelType,
    pub_cfg: &ChannelPublicConfig,
    sec_cfg: &ChannelSecretConfig,
    allow_insecure_tls: bool,
    payload: &NotificationPayload,
) -> Result<()> {
    let client = http.build_no_redirects(allow_insecure_tls, None)?;

    match channel_type {
        NotificationChannelType::Discord => send_discord(&client, pub_cfg, sec_cfg, payload).await,
        NotificationChannelType::Ntfy => send_ntfy(&client, pub_cfg, sec_cfg, payload).await,
        NotificationChannelType::Gotify => send_gotify(&client, pub_cfg, sec_cfg, payload).await,
        NotificationChannelType::Pushover => {
            send_pushover(&client, pub_cfg, sec_cfg, payload).await
        }
        NotificationChannelType::Telegram => {
            send_telegram(&client, pub_cfg, sec_cfg, payload).await
        }
        NotificationChannelType::Webhook => send_webhook(&client, pub_cfg, sec_cfg, payload).await,
    }
}

async fn send_discord(
    client: &reqwest::Client,
    pub_cfg: &ChannelPublicConfig,
    sec_cfg: &ChannelSecretConfig,
    payload: &NotificationPayload,
) -> Result<()> {
    let url = sec_cfg
        .webhook_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Discord webhook URL is required")?;
    reject_cloud_metadata_url(url)?;

    let detail_fields = extract_detail_fields(payload.details.as_ref());
    let discord_title: String = payload.title.chars().take(256).collect();
    let discord_desc: String = payload.message.chars().take(4096).collect();
    let mut embed = json!({
        "title": discord_title,
        "description": discord_desc,
        "color": payload.event.discord_color(),
        "footer": { "text": format!("Marquee · {}", payload.event.as_str()) },
        "timestamp": payload.timestamp.to_rfc3339(),
    });
    if !detail_fields.is_empty() {
        embed["fields"] = Value::Array(
            detail_fields
                .into_iter()
                .map(|(name, value)| {
                    json!({
                        "name": name,
                        "value": value,
                        "inline": value.len() <= 40,
                    })
                })
                .collect(),
        );
    }

    let mut body = json!({ "embeds": [embed] });
    if let Some(username) = pub_cfg
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body["username"] = json!(username);
    }

    let res = client
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to deliver Discord webhook")?;

    if !res.status().is_success() {
        bail!("{}", format_http_error("Discord", res).await);
    }
    Ok(())
}

async fn send_ntfy(
    client: &reqwest::Client,
    pub_cfg: &ChannelPublicConfig,
    sec_cfg: &ChannelSecretConfig,
    payload: &NotificationPayload,
) -> Result<()> {
    let raw_url = pub_cfg
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("ntfy topic URL is required")?;
    reject_cloud_metadata_url(raw_url)?;

    let parsed = url::Url::parse(raw_url).context("Invalid ntfy topic URL")?;
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|s| s.filter(|seg| !seg.is_empty()).collect())
        .unwrap_or_default();
    let topic = segments.last().map(|s| (*s).to_string());

    let mut req = if let Some(topic_name) = topic {
        // Use ntfy's JSON publish endpoint so non-ASCII UTF-8 / emoji titles work reliably
        // without violating HTTP header ASCII restrictions.
        // Preserve any reverse-proxy subpath preceding the topic segment.
        let prefix_segments = &segments[..segments.len() - 1];
        let mut root = parsed.clone();
        if prefix_segments.is_empty() {
            root.set_path("/");
        } else {
            root.set_path(&format!("/{}/", prefix_segments.join("/")));
        }
        root.set_query(None);
        root.set_fragment(None);
        let full_message = format_plain_message(&payload.message, payload.details.as_ref());
        let mut body = json!({
            "topic": topic_name,
            "title": payload.title.replace(['\r', '\n'], " "),
            "message": full_message,
            "tags": ["marquee", payload.event.as_str()],
        });
        if let Some(prio) = pub_cfg.priority {
            body["priority"] = json!(prio.clamp(1, 5));
        }
        client.post(root.as_str()).json(&body)
    } else {
        // Fallback if a bare root URL was supplied: strip non-ASCII for header safety.
        let safe_title: String = payload
            .title
            .replace(['\r', '\n'], " ")
            .chars()
            .filter(|c| c.is_ascii())
            .collect();
        let full_message = format_plain_message(&payload.message, payload.details.as_ref());
        let mut r = client
            .post(raw_url)
            .header("Title", safe_title)
            .header("Tags", format!("marquee,{}", payload.event.as_str()))
            .body(full_message);
        if let Some(prio) = pub_cfg.priority {
            r = r.header("Priority", prio.clamp(1, 5).to_string());
        }
        r
    };

    if let Some(token) = sec_cfg
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        req = req.bearer_auth(token);
    }

    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to deliver ntfy notification")?;

    if !res.status().is_success() {
        bail!("{}", format_http_error("ntfy", res).await);
    }
    Ok(())
}

async fn send_gotify(
    client: &reqwest::Client,
    pub_cfg: &ChannelPublicConfig,
    sec_cfg: &ChannelSecretConfig,
    payload: &NotificationPayload,
) -> Result<()> {
    let base = pub_cfg
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Gotify server URL is required")?
        .trim_end_matches('/');
    let url = if base.ends_with("/message") {
        base.to_string()
    } else {
        format!("{base}/message")
    };
    reject_cloud_metadata_url(&url)?;

    let token = sec_cfg
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Gotify app token is required")?;

    let body = json!({
        "title": payload.title,
        "message": format_plain_message(&payload.message, payload.details.as_ref()),
        "priority": pub_cfg.priority.unwrap_or(5).clamp(0, 10),
    });

    let res = client
        .post(&url)
        .header("X-Gotify-Key", token)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to deliver Gotify notification")?;

    if !res.status().is_success() {
        bail!("{}", format_http_error("Gotify", res).await);
    }
    Ok(())
}

async fn send_pushover(
    client: &reqwest::Client,
    pub_cfg: &ChannelPublicConfig,
    sec_cfg: &ChannelSecretConfig,
    payload: &NotificationPayload,
) -> Result<()> {
    let url = pub_cfg
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_PUSHOVER_URL);
    reject_cloud_metadata_url(url)?;

    let token = sec_cfg
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Pushover API token is required")?;
    let user_key = sec_cfg
        .user_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Pushover user key is required")?;

    let body = json!({
        "token": token,
        "user": user_key,
        "title": payload.title,
        "message": format_plain_message(&payload.message, payload.details.as_ref()),
        "priority": pub_cfg.priority.unwrap_or(0).clamp(-2, 1),
    });

    let res = client
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to deliver Pushover notification")?;

    if !res.status().is_success() {
        bail!("{}", format_http_error("Pushover", res).await);
    }
    Ok(())
}

async fn send_telegram(
    client: &reqwest::Client,
    pub_cfg: &ChannelPublicConfig,
    sec_cfg: &ChannelSecretConfig,
    payload: &NotificationPayload,
) -> Result<()> {
    let base = pub_cfg
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_TELEGRAM_API_BASE)
        .trim_end_matches('/');
    reject_cloud_metadata_url(base)?;

    let token = sec_cfg
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Telegram bot token is required")?;
    if token
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '?' | '#' | '/'))
    {
        bail!("Telegram bot token contains invalid URL characters");
    }
    let chat_id = pub_cfg
        .chat_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Telegram chat ID is required")?;

    let mut text = format!(
        "<b>{}</b>\n{}",
        escape_html(&payload.title),
        escape_html(&payload.message)
    );
    let detail_fields = extract_detail_fields(payload.details.as_ref());
    if !detail_fields.is_empty() {
        text.push('\n');
        for (k, v) in detail_fields {
            text.push_str(&format!("\n<b>{}:</b> {}", escape_html(&k), escape_html(&v)));
        }
    }
    let url = format!("{base}/bot{token}/sendMessage");
    let body = json!({
        "chat_id": chat_id,
        "text": text,
        "parse_mode": "HTML",
    });

    let res = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to deliver Telegram notification")?;

    if !res.status().is_success() {
        bail!("{}", format_http_error("Telegram", res).await);
    }
    Ok(())
}

async fn send_webhook(
    client: &reqwest::Client,
    pub_cfg: &ChannelPublicConfig,
    sec_cfg: &ChannelSecretConfig,
    payload: &NotificationPayload,
) -> Result<()> {
    let url = pub_cfg
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Webhook URL is required")?;
    reject_cloud_metadata_url(url)?;

    let body_bytes = serde_json::to_vec(payload).context("Failed to serialize webhook payload")?;
    let mut req = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Marquee-Event", payload.event.as_str())
        .body(body_bytes.clone());

    if let Some(secret) = sec_cfg
        .signing_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let sig = hmac_sha256_hex(secret.as_bytes(), &body_bytes);
        req = req.header("X-Marquee-Signature-256", format!("sha256={sig}"));
    }

    let res = req
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("Failed to deliver outbound webhook")?;

    if !res.status().is_success() {
        bail!("{}", format_http_error("Webhook", res).await);
    }
    Ok(())
}

fn extract_detail_fields(details: Option<&Value>) -> Vec<(String, String)> {
    let Some(Value::Object(map)) = details else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, val) in map {
        if matches!(
            key.as_str(),
            "media_item_id" | "version_target_id" | "episode_id" | "source"
        ) {
            continue;
        }
        let formatted_val = match val {
            Value::Null => continue,
            Value::String(s) if s.trim().is_empty() => continue,
            Value::String(s) => s.trim().chars().take(200).collect::<String>(),
            Value::Bool(b) => if *b { "Yes" } else { "No" }.to_string(),
            Value::Number(n) => n.to_string(),
            other => other.to_string().chars().take(200).collect::<String>(),
        };
        let label = match key.as_str() {
            "release_title" => "Release".to_string(),
            "relative_path" | "destination_path" => "Path".to_string(),
            "transfer_method" => "Transfer".to_string(),
            "download_client" => "Client".to_string(),
            "renamed" => "Files Renamed".to_string(),
            other => other
                .split('_')
                .filter(|part| !part.is_empty())
                .map(|part| {
                    let mut chars = part.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
        };
        out.push((label, formatted_val));
        if out.len() >= 10 {
            break;
        }
    }
    out
}

fn format_plain_message(message: &str, details: Option<&Value>) -> String {
    let fields = extract_detail_fields(details);
    if fields.is_empty() {
        return message.to_string();
    }
    let mut out = String::from(message);
    out.push('\n');
    for (k, v) in fields {
        out.push_str(&format!("\n{k}: {v}"));
    }
    out
}

async fn format_http_error(provider: &str, res: reqwest::Response) -> String {
    let status = res.status();
    let snippet = res
        .text()
        .await
        .ok()
        .map(|body| {
            let trimmed = body.trim();
            // Prefer structured `message` / `error` / `description` / `errors` fields if JSON.
            if let Ok(json_val) = serde_json::from_str::<Value>(trimmed) {
                for key in ["message", "description", "error"] {
                    if let Some(s) = json_val.get(key).and_then(Value::as_str)
                        && !s.trim().is_empty()
                    {
                        return s.trim().chars().take(180).collect::<String>();
                    }
                }
                if let Some(arr) = json_val.get("errors").and_then(Value::as_array) {
                    let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
                    if !joined.is_empty() {
                        return joined.join("; ").chars().take(180).collect::<String>();
                    }
                }
            }
            trimmed
                .replace(['\r', '\n'], " ")
                .chars()
                .take(180)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());

    match snippet {
        Some(detail) => format!("{provider} returned HTTP {status}: {detail}"),
        None => format!("{provider} returned HTTP {status}"),
    }
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
