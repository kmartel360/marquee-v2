use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::Semaphore;
use utoipa::ToSchema;

const DEFAULT_MAX_CONCURRENT_FFPROBE: usize = 4;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ProbedMediaInfo {
    pub resolution: Option<String>,
    pub video_codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_bit_depth: Option<u8>,
    pub hdr_format: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<String>,
    pub runtime_secs: Option<u64>,
    #[serde(default)]
    pub audio_languages: Vec<String>,
    #[serde(default)]
    pub subtitle_languages: Vec<String>,
}

/// Bounded concurrency runner for `ffprobe` inspection.
///
/// Replaces v1's static `OnceLock<Arc<Semaphore>>` with an explicit instance-owned handle.
#[derive(Debug, Clone)]
pub struct MediaInfoProber {
    semaphore: Arc<Semaphore>,
}

impl Default for MediaInfoProber {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_CONCURRENT_FFPROBE)
    }
}

impl MediaInfoProber {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(max_concurrent.max(1))),
        }
    }

    pub fn with_semaphore(semaphore: Arc<Semaphore>) -> Self {
        Self { semaphore }
    }

    /// Run `ffprobe` on a media file and extract real technical metadata.
    /// Returns `None` if `ffprobe` is not installed, times out, or fails cleanly.
    pub async fn probe_file(&self, path: &Path) -> Option<ProbedMediaInfo> {
        let is_file = tokio::fs::metadata(path)
            .await
            .map(|m| m.is_file())
            .unwrap_or(false);
        if !is_file {
            return None;
        }

        let _permit = self.semaphore.acquire().await.ok()?;

        let mut cmd = Command::new("ffprobe");
        cmd.args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-i",
        ])
        .arg(path)
        .kill_on_drop(true);

        let output = match tokio::time::timeout(Duration::from_secs(15), cmd.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(err)) => {
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(path = %path.display(), error = %err, "ffprobe execution failed");
                }
                return None;
            }
            Err(_) => {
                tracing::warn!(path = %path.display(), "ffprobe timed out after 15s");
                return None;
            }
        };

        if !output.status.success() {
            tracing::warn!(
                path = %path.display(),
                status = ?output.status.code(),
                "ffprobe exited with non-zero status"
            );
            return None;
        }

        let parsed = parse_ffprobe_json(&output.stdout);
        if parsed.is_none() {
            tracing::debug!(path = %path.display(), "failed to parse ffprobe JSON output");
        }
        parsed
    }
}

/// Check if `ffprobe` is available on the system PATH.
pub async fn ffprobe_available() -> bool {
    let mut cmd = Command::new("ffprobe");
    cmd.arg("-version").kill_on_drop(true);
    let res = tokio::time::timeout(Duration::from_secs(3), cmd.output()).await;
    matches!(res, Ok(Ok(out)) if out.status.success())
}

#[derive(Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    #[serde(default)]
    format: Option<FfprobeFormat>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeDisposition {
    #[serde(default)]
    attached_pic: Option<i32>,
    #[serde(default)]
    default: Option<i32>,
    #[serde(default)]
    comment: Option<i32>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    profile: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    bits_per_raw_sample: Option<String>,
    pix_fmt: Option<String>,
    channels: Option<u32>,
    channel_layout: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    #[serde(default)]
    disposition: Option<FfprobeDisposition>,
    #[serde(default)]
    side_data_list: Vec<serde_json::Value>,
    #[serde(default)]
    tags: Option<serde_json::Map<String, serde_json::Value>>,
}

pub fn parse_ffprobe_json(bytes: &[u8]) -> Option<ProbedMediaInfo> {
    let parsed: FfprobeOutput = serde_json::from_slice(bytes).ok()?;
    let mut info = ProbedMediaInfo::default();

    if let Some(dur) = parsed
        .format
        .and_then(|f| f.duration)
        .and_then(|d| d.parse::<f64>().ok())
        && dur.is_finite()
        && dur > 0.0
    {
        info.runtime_secs = Some(dur.round() as u64);
    }

    let mut best_audio_score: Option<i32> = None;

    for stream in &parsed.streams {
        match stream.codec_type.as_deref() {
            Some("video") if info.video_codec.is_none() => {
                // Skip attached cover art streams (disposition.attached_pic or mjpeg/png)
                if stream
                    .disposition
                    .as_ref()
                    .and_then(|d| d.attached_pic)
                    == Some(1)
                    || matches!(stream.codec_name.as_deref(), Some("mjpeg" | "png"))
                {
                    continue;
                }
                info.resolution = classify_resolution(stream.width, stream.height);
                info.video_codec = classify_video_codec(stream.codec_name.as_deref());
                info.video_bit_depth = classify_video_bit_depth(stream);
                info.hdr_format = classify_hdr(stream);
            }
            Some("audio") => {
                let codec = classify_audio_codec(
                    stream.codec_name.as_deref(),
                    stream.profile.as_deref(),
                );
                let channels =
                    classify_audio_channels(stream.channels, stream.channel_layout.as_deref());
                let score = score_audio_stream(stream, codec.as_deref());
                if best_audio_score.is_none_or(|best| score > best) {
                    best_audio_score = Some(score);
                    info.audio_codec = codec;
                    info.audio_channels = channels;
                }
                if let Some(lang) = stream
                    .tags
                    .as_ref()
                    .and_then(|t| t.get("language"))
                    .and_then(|v| v.as_str())
                {
                    let lang = lang.trim().to_ascii_lowercase();
                    if !lang.is_empty() && !info.audio_languages.contains(&lang) {
                        info.audio_languages.push(lang);
                    }
                }
            }
            Some("subtitle") => {
                if let Some(lang) = stream
                    .tags
                    .as_ref()
                    .and_then(|t| t.get("language"))
                    .and_then(|v| v.as_str())
                {
                    let lang = lang.trim().to_ascii_lowercase();
                    if !lang.is_empty() && !info.subtitle_languages.contains(&lang) {
                        info.subtitle_languages.push(lang);
                    }
                }
            }
            _ => {}
        }
    }

    Some(info)
}

fn classify_video_bit_depth(stream: &FfprobeStream) -> Option<u8> {
    if let Some(bits) = stream
        .bits_per_raw_sample
        .as_deref()
        .and_then(|s| s.trim().parse::<u8>().ok())
        && (8..=16).contains(&bits)
    {
        return Some(bits);
    }
    let pix = stream.pix_fmt.as_deref()?.to_ascii_lowercase();
    if pix.contains("12le") || pix.contains("12be") || pix.contains("p12") {
        Some(12)
    } else if pix.contains("10le") || pix.contains("10be") || pix.contains("p10") {
        Some(10)
    } else if !pix.is_empty() {
        Some(8)
    } else {
        None
    }
}

fn score_audio_stream(stream: &FfprobeStream, codec: Option<&str>) -> i32 {
    let mut score = 0i32;

    let is_comment_disp = stream
        .disposition
        .as_ref()
        .and_then(|d| d.comment)
        == Some(1);
    let title_lower = stream
        .tags
        .as_ref()
        .and_then(|t| t.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_comment_title = title_lower.contains("commentary")
        || title_lower.contains("audio description")
        || title_lower.contains("descriptive");

    if is_comment_disp || is_comment_title {
        score -= 500;
    }

    if stream
        .disposition
        .as_ref()
        .and_then(|d| d.default)
        == Some(1)
        && !(is_comment_disp || is_comment_title)
    {
        score += 40;
    }

    score += match codec.unwrap_or("") {
        "TrueHD Atmos" => 100,
        "DTS-X" => 95,
        "TrueHD" | "DTS-HD MA" => 85,
        "DDP Atmos" => 80,
        "DTS-HD HRA" | "FLAC" | "PCM" => 70,
        "DDP" | "DTS" => 55,
        "AC3" => 40,
        "AAC" | "Opus" => 30,
        _ => 10,
    };

    score += (stream.channels.unwrap_or(0).min(12) as i32) * 5;
    score
}

fn classify_resolution(width: Option<u32>, height: Option<u32>) -> Option<String> {
    let w = width.unwrap_or(0);
    let h = height.unwrap_or(0);
    if w >= 3200 || h >= 1800 {
        Some("2160p".to_string())
    } else if w >= 1600 || h >= 900 {
        Some("1080p".to_string())
    } else if w >= 1100 || h >= 640 {
        Some("720p".to_string())
    } else if w > 0 || h > 0 {
        Some("480p".to_string())
    } else {
        None
    }
}

fn classify_video_codec(codec: Option<&str>) -> Option<String> {
    match codec?.to_ascii_lowercase().as_str() {
        "hevc" | "h265" => Some("HEVC".to_string()),
        "h264" | "avc" => Some("H.264".to_string()),
        "av1" => Some("AV1".to_string()),
        "vp9" => Some("VP9".to_string()),
        "mpeg2video" => Some("MPEG2".to_string()),
        "vc1" => Some("VC-1".to_string()),
        other => Some(other.to_ascii_uppercase()),
    }
}

fn classify_hdr(stream: &FfprobeStream) -> Option<String> {
    let side_data_str = serde_json::to_string(&stream.side_data_list)
        .unwrap_or_default()
        .to_ascii_lowercase();

    let has_dv = side_data_str.contains("dovi") || side_data_str.contains("dolby vision");
    let has_hdr10_plus =
        side_data_str.contains("hdr10+") || side_data_str.contains("hdr dynamic metadata");
    let is_pq = matches!(stream.color_transfer.as_deref(), Some("smpte2084"));
    let is_hlg = matches!(stream.color_transfer.as_deref(), Some("arib-std-b67"));
    let is_bt2020 = matches!(stream.color_primaries.as_deref(), Some("bt2020"));

    if has_dv && has_hdr10_plus {
        Some("DV HDR10+".to_string())
    } else if has_dv && is_pq {
        Some("DV HDR10".to_string())
    } else if has_dv {
        Some("DV".to_string())
    } else if has_hdr10_plus {
        Some("HDR10+".to_string())
    } else if is_pq && is_bt2020 {
        Some("HDR10".to_string())
    } else if is_hlg {
        Some("HLG".to_string())
    } else {
        None
    }
}

fn classify_audio_codec(codec: Option<&str>, profile: Option<&str>) -> Option<String> {
    let c = codec?.to_ascii_lowercase();
    let p = profile.unwrap_or("").to_ascii_lowercase();
    match c.as_str() {
        "truehd" => {
            if p.contains("atmos") {
                Some("TrueHD Atmos".to_string())
            } else {
                Some("TrueHD".to_string())
            }
        }
        "eac3" => {
            if p.contains("atmos") || p.contains("joc") {
                Some("DDP Atmos".to_string())
            } else {
                Some("DDP".to_string())
            }
        }
        "ac3" => Some("AC3".to_string()),
        "dts" => {
            if p.contains("dts:x") || p.contains("dtsx") {
                Some("DTS-X".to_string())
            } else if p.contains("ma") {
                Some("DTS-HD MA".to_string())
            } else if p.contains("hra") {
                Some("DTS-HD HRA".to_string())
            } else {
                Some("DTS".to_string())
            }
        }
        "flac" => Some("FLAC".to_string()),
        "aac" => Some("AAC".to_string()),
        "opus" => Some("Opus".to_string()),
        "pcm_s16le" | "pcm_s24le" | "pcm_bluray" => Some("PCM".to_string()),
        other => Some(other.to_ascii_uppercase()),
    }
}

fn classify_audio_channels(channels: Option<u32>, layout: Option<&str>) -> Option<String> {
    if let Some(l) = layout {
        let lower = l.to_ascii_lowercase();
        if lower.contains("7.1") {
            return Some("7.1".to_string());
        } else if lower.contains("5.1") {
            return Some("5.1".to_string());
        } else if lower.contains("stereo") || lower.contains("2.0") {
            return Some("2.0".to_string());
        } else if lower.contains("mono") || lower.contains("1.0") {
            return Some("1.0".to_string());
        }
    }
    match channels? {
        8 => Some("7.1".to_string()),
        6 => Some("5.1".to_string()),
        2 => Some("2.0".to_string()),
        1 => Some("1.0".to_string()),
        n => Some(format!("{n}.0")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_4k_dv_atmos_payload() {
        let json = r#"{
            "format": { "duration": "9960.4" },
            "streams": [
                {
                    "codec_type": "video",
                    "codec_name": "hevc",
                    "width": 3840,
                    "height": 1600,
                    "color_transfer": "smpte2084",
                    "color_primaries": "bt2020",
                    "side_data_list": [{ "side_data_type": "DOVI configuration record" }]
                },
                {
                    "codec_type": "audio",
                    "codec_name": "truehd",
                    "profile": "Dolby TrueHD + Dolby Atmos",
                    "channels": 8,
                    "channel_layout": "7.1"
                },
                {
                    "codec_type": "subtitle",
                    "tags": { "language": "eng" }
                }
            ]
        }"#;

        let info = parse_ffprobe_json(json.as_bytes()).expect("should parse");
        assert_eq!(info.resolution.as_deref(), Some("2160p"));
        assert_eq!(info.video_codec.as_deref(), Some("HEVC"));
        assert_eq!(info.hdr_format.as_deref(), Some("DV HDR10"));
        assert_eq!(info.audio_codec.as_deref(), Some("TrueHD Atmos"));
        assert_eq!(info.audio_channels.as_deref(), Some("7.1"));
        assert_eq!(info.runtime_secs, Some(9960));
        assert_eq!(info.subtitle_languages, vec!["eng"]);
    }

    #[test]
    fn prefers_best_non_commentary_audio_track_and_extracts_bit_depth() {
        let json = r#"{
            "format": { "duration": "7200.0" },
            "streams": [
                {
                    "codec_type": "video",
                    "codec_name": "hevc",
                    "width": 1920,
                    "height": 1080,
                    "pix_fmt": "yuv420p10le"
                },
                {
                    "codec_type": "audio",
                    "codec_name": "ac3",
                    "channels": 2,
                    "channel_layout": "stereo",
                    "disposition": { "comment": 1 },
                    "tags": { "language": "eng", "title": "Director Commentary" }
                },
                {
                    "codec_type": "audio",
                    "codec_name": "truehd",
                    "profile": "Dolby TrueHD + Dolby Atmos",
                    "channels": 8,
                    "channel_layout": "7.1",
                    "disposition": { "default": 1 },
                    "tags": { "language": "eng" }
                },
                {
                    "codec_type": "audio",
                    "codec_name": "eac3",
                    "channels": 6,
                    "channel_layout": "5.1",
                    "tags": { "language": "jpn" }
                }
            ]
        }"#;

        let info = parse_ffprobe_json(json.as_bytes()).expect("should parse");
        assert_eq!(info.video_bit_depth, Some(10));
        assert_eq!(info.audio_codec.as_deref(), Some("TrueHD Atmos"));
        assert_eq!(info.audio_channels.as_deref(), Some("7.1"));
        assert_eq!(info.audio_languages, vec!["eng", "jpn"]);
    }
}
