use std::path::Path;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "flv", "mpg", "mpeg",
];

/// Sonarr/Radarr-compatible release revision (`PROPER`, `REPACK`, `REAL`, anime `v2`/`v3`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ReleaseRevision {
    /// `1` = initial release, `2` = PROPER/REPACK/RERIP/v2, `3` = REPACK2/v3, etc.
    pub version: u8,
    /// Number of `REAL` tags (`REAL.PROPER` -> `1`, `REAL.REAL` -> `2`).
    pub real: u8,
    pub is_repack: bool,
}

impl Default for ReleaseRevision {
    fn default() -> Self {
        Self {
            version: 1,
            real: 0,
            is_repack: false,
        }
    }
}

impl ReleaseRevision {
    pub fn is_proper(&self) -> bool {
        self.version > 1 || self.real > 0
    }

    pub fn label(&self) -> Option<&'static str> {
        if self.real > 0 {
            Some("REAL")
        } else if self.is_repack && self.version > 1 {
            Some("REPACK")
        } else if self.version > 1 {
            Some("PROPER")
        } else {
            None
        }
    }
}

impl Ord for ReleaseRevision {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.real, self.version).cmp(&(other.real, other.version))
    }
}

impl PartialOrd for ReleaseRevision {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ParsedRelease {
    pub title: String,
    pub year: Option<i32>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<i32>,
    pub absolute_episode: Option<i32>,
    /// Inclusive end episode for anime batch/range releases (e.g., `01-12` -> `Some(12)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absolute_episode_end: Option<i32>,
    /// Daily show air date (`YYYY-MM-DD`) when parsed from release title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_date: Option<String>,
    pub resolution: Option<String>,
    pub quality_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_modifier: Option<String>,
    pub video_codec: Option<String>,
    pub hdr_format: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<String>,
    pub edition: Option<String>,
    pub release_group: Option<String>,
    pub languages: Vec<String>,
    #[serde(default)]
    pub revision: ReleaseRevision,
    /// True when the release is an anime/season batch pack (e.g., `01-12`, `Batch`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_batch: bool,
    /// True when the release explicitly advertises Dual Audio (e.g., JP + EN).
    #[serde(default, skip_serializing_if = "is_false")]
    pub dual_audio: bool,
    /// Video bit depth when specified (e.g., `10` for `10bit` / `Hi10P`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_depth: Option<u8>,
    /// True when the release is tagged `Uncensored` / `UNCEN`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub uncensored: bool,
    /// Trailing/bracketed 8-hex-digit CRC32 checksum common in fansub releases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crc32: Option<String>,
    /// True when the filename looks like an anime BD extra (`NCOP`, `NCED`, `PV`, `CM`, `Menu`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_extra: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Detect anime Blu-ray extras that should not be matched as numbered episodes
/// (`NCOP`, `NCED`, `Creditless Opening/Ending`, `PV`, `CM`, `Menu`).
pub fn is_anime_extra_filename(raw_name: &str) -> bool {
    let raw_stem = strip_known_extension(raw_name);
    let trailing_group = extract_release_group(raw_stem);
    is_anime_extra_with_group(raw_stem, trailing_group.as_deref())
}

fn is_anime_extra_with_group(raw_stem: &str, trailing_group: Option<&str>) -> bool {
    let stem = raw_stem.to_ascii_lowercase();
    let tokens: Vec<&str> = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();

    if stem.contains("creditless") || stem.contains("textless") {
        return true;
    }

    // Never treat a trailing `-GROUP` release group (e.g. `...x264-CM`) as an anime extra.
    let trailing_group_lower = trailing_group.map(|g| g.to_ascii_lowercase());
    let last_idx = tokens.len().saturating_sub(1);

    for (idx, tok) in tokens.iter().enumerate() {
        if *tok == "ncop"
            || *tok == "nced"
            || (tok.starts_with("ncop") && tok[4..].chars().all(|c| c.is_ascii_digit() || c == 'v'))
            || (tok.starts_with("nced") && tok[4..].chars().all(|c| c.is_ascii_digit() || c == 'v'))
            || *tok == "bdmenu"
            || *tok == "dvdmenu"
        {
            return true;
        }

        if idx == last_idx && trailing_group_lower.as_deref() == Some(*tok) {
            continue;
        }

        if *tok == "pv"
            || (tok.starts_with("pv")
                && tok.len() <= 4
                && tok[2..].chars().all(|c| c.is_ascii_digit()))
            || *tok == "cm"
            || (tok.starts_with("cm")
                && tok.len() <= 4
                && tok[2..].chars().all(|c| c.is_ascii_digit()))
        {
            return true;
        }

        if *tok == "menu" || *tok == "menus" {
            let prev = idx.checked_sub(1).and_then(|i| tokens.get(i)).copied();
            let next = tokens.get(idx + 1).copied();
            let is_standalone = tokens.len() == 1;
            let has_disc_prefix = matches!(prev, Some("bd" | "dvd" | "disc" | "bluray" | "bdmv"));
            let has_number_suffix = next
                .map(|n| !n.is_empty() && n.len() <= 2 && n.chars().all(|c| c.is_ascii_digit()))
                .unwrap_or(false);
            let is_delimited_extra = stem.contains(" - menu")
                || stem.contains("[menu]")
                || stem.contains("(menu)");
            if is_standalone || has_disc_prefix || has_number_suffix || is_delimited_extra {
                return true;
            }
        }
    }

    false
}

pub fn is_video_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if !VIDEO_EXTENSIONS
        .iter()
        .any(|v| v.eq_ignore_ascii_case(ext))
    {
        return false;
    }

    // Ignore sample / trailer files using whole-token matching so titles like
    // "Free Samples (2012).mkv" are not skipped.
    let lower = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    let is_sample = lower == "sample"
        || tokens.first() == Some(&"sample")
        || tokens.last() == Some(&"sample");
    let is_trailer = lower.ends_with("-trailer") || lower.contains(".trailer");
    let is_anime_extra = tokens.iter().any(|t| {
        *t == "ncop"
            || *t == "nced"
            || (t.starts_with("ncop") && t[4..].chars().all(|c| c.is_ascii_digit() || c == 'v'))
            || (t.starts_with("nced") && t[4..].chars().all(|c| c.is_ascii_digit() || c == 'v'))
            || *t == "bdmenu"
    }) || lower.contains("creditless");
    !(is_sample || is_trailer || is_anime_extra)
}

/// Strip a leading path and trailing media/archive extension if present, without truncating
/// dotted scene release titles like `Movie.2024.2160p.BluRay.REMUX-FraMeSToR`.
pub fn strip_known_extension(raw_name: &str) -> &str {
    let trimmed = raw_name.trim();
    let basename = trimmed
        .rsplit_once(['/', '\\'])
        .map(|(_, tail)| tail)
        .unwrap_or(trimmed);
    if let Some((head, ext)) = basename.rsplit_once('.')
        && !head.is_empty()
        && (VIDEO_EXTENSIONS.iter().any(|v| v.eq_ignore_ascii_case(ext))
            || matches!(
                ext.to_ascii_lowercase().as_str(),
                "nzb" | "torrent" | "rar" | "zip" | "srt" | "ass" | "ssa" | "sub" | "idx" | "vtt" | "nfo"
            ))
    {
        return head.trim();
    }
    basename
}

struct TokenSpan<'a> {
    text: &'a str,
    start: usize,
}

fn tokenize_alnum(s: &str) -> Vec<TokenSpan<'_>> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphanumeric() {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                i += 1;
            }
            out.push(TokenSpan {
                text: &s[start..i],
                start,
            });
        } else {
            i += 1;
        }
    }
    out
}

#[inline]
fn tokens_has(tokens: &[TokenSpan<'_>], needle: &str) -> bool {
    tokens.iter().any(|t| t.text == needle)
}

#[inline]
fn tokens_has_since(tokens: &[TokenSpan<'_>], min_start: usize, needle: &str) -> bool {
    tokens
        .iter()
        .any(|t| t.start >= min_start && t.text == needle)
}

#[inline]
fn tokens_has_chan(tokens: &[TokenSpan<'_>], prefix: &str) -> bool {
    tokens.iter().any(|t| {
        if t.text == prefix {
            return true;
        }
        if let Some(rest) = t.text.strip_prefix(prefix) {
            return rest.len() == 1 && matches!(rest.as_bytes()[0], b'1' | b'2' | b'5' | b'6' | b'7' | b'8');
        }
        false
    })
}

fn has_bounded_pattern(upper: &str, pat: &str) -> bool {
    let bytes = upper.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = upper[offset..].find(pat) {
        let start = offset + rel;
        let end = start + pat.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_digit();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_digit();
        if left_ok && right_ok {
            return true;
        }
        offset = start + 1;
    }
    false
}

/// Fast, zero-dependency release & media filename parser.
pub fn parse_release_name(raw_name: &str) -> ParsedRelease {
    let stem = strip_known_extension(raw_name);
    let upper = stem.to_ascii_uppercase();
    let tokens = tokenize_alnum(&upper);

    let season_marker = extract_season_episodes_with_pos(&upper);
    let (season, episodes, season_idx) = match season_marker {
        Some((idx, s, eps)) => (Some(s), eps, Some(idx)),
        None => (None, Vec::new(), None),
    };
    let episode = episodes.first().copied();
    let air_date_match = if season.is_none() {
        extract_air_date_with_pos(stem)
    } else {
        None
    };
    let (air_date, air_date_idx) = match air_date_match {
        Some((idx, ad)) => (Some(ad), Some(idx)),
        None => (None, None),
    };
    let year_match = if let Some(ad) = air_date.as_deref() {
        ad.get(..4)
            .and_then(|y| y.parse::<i32>().ok())
            .map(|y| (air_date_idx.unwrap_or(0), y))
    } else {
        extract_year_with_pos(stem)
    };
    let (year, year_idx) = match year_match {
        Some((idx, y)) => (Some(y), Some(idx)),
        None => (None, None),
    };

    let first_tech_idx = find_first_technical_token(&upper);
    let post_group_start = if stem.starts_with('[') {
        stem.find(']').map(|i| i + 1).unwrap_or(0)
    } else {
        0
    };
    // Title ends at the earliest structural or technical marker after any leading `[Group]`.
    // When no structural/technical marker exists, gate ambiguous short metadata tokens off.
    let metadata_start = [season_idx, air_date_idx, year_idx, first_tech_idx]
        .into_iter()
        .flatten()
        .filter(|&idx| idx >= post_group_start)
        .min()
        .unwrap_or(upper.len());

    let resolution = if tokens_has(&tokens, "2160P")
        || upper.contains("3840X2160")
        || tokens_has(&tokens, "4K")
        || tokens_has(&tokens, "UHD")
    {
        Some("2160p".to_string())
    } else if tokens_has(&tokens, "1080P") || upper.contains("1920X1080") {
        Some("1080p".to_string())
    } else if tokens_has(&tokens, "1080I") {
        Some("1080i".to_string())
    } else if tokens_has(&tokens, "720P") || upper.contains("1280X720") {
        Some("720p".to_string())
    } else if tokens_has(&tokens, "720I") {
        Some("720i".to_string())
    } else if tokens_has(&tokens, "480P")
        || tokens_has(&tokens, "576P")
        || upper.contains("848X480")
    {
        Some("480p".to_string())
    } else {
        None
    };

    let quality_modifier = if tokens_has(&tokens, "REMUX") {
        Some("REMUX".to_string())
    } else if tokens_has(&tokens, "BRDISK")
        || upper.contains("BR-DISK")
        || tokens_has(&tokens, "BDMV")
        || tokens_has(&tokens, "BD25")
        || tokens_has(&tokens, "BD50")
    {
        Some("BRDISK".to_string())
    } else if tokens_has(&tokens, "RAWHD") || upper.contains("RAW-HD") {
        Some("RAWHD".to_string())
    } else if tokens_has(&tokens, "REGIONAL") {
        Some("REGIONAL".to_string())
    } else {
        None
    };

    let release_group = extract_release_group(stem);

    let has_unambiguous_cam = tokens_has(&tokens, "HDCAM")
        || tokens_has(&tokens, "CAMRIP")
        || tokens_has(&tokens, "WORKPRINT");
    let has_unambiguous_ts = tokens_has(&tokens, "HDTS")
        || tokens_has(&tokens, "TSRIP")
        || tokens_has(&tokens, "TELESYNC")
        || tokens_has(&tokens, "TELECINE")
        || tokens_has(&tokens, "HDTC")
        || tokens_has(&tokens, "DVDSCR")
        || tokens_has(&tokens, "BDSCR")
        || tokens_has(&tokens, "WEBSCR")
        || tokens_has(&tokens, "SCREENER");

    let quality_source = if has_unambiguous_cam {
        Some("CAM".to_string())
    } else if has_unambiguous_ts {
        Some("Telesync".to_string())
    } else if tokens_has(&tokens, "BLURAY")
        || upper.contains("BLU-RAY")
        || tokens_has(&tokens, "BDRIP")
        || tokens_has(&tokens, "BRRIP")
        || tokens_has(&tokens, "REMUX")
        || tokens_has(&tokens, "BDMV")
        || tokens_has(&tokens, "BRDISK")
        || upper.contains("BR-DISK")
        || tokens_has_since(&tokens, metadata_start, "BD")
    {
        Some("BluRay".to_string())
    } else if upper.contains("WEB-DL")
        || tokens_has(&tokens, "WEBDL")
        || (tokens_has_since(&tokens, metadata_start, "WEB")
            && !tokens_has(&tokens, "WEBRIP")
            && !upper.contains("WEB-RIP"))
    {
        Some("WEB-DL".to_string())
    } else if tokens_has(&tokens, "WEBRIP") || upper.contains("WEB-RIP") {
        Some("WEBRip".to_string())
    } else if tokens_has(&tokens, "HDTV")
        || tokens_has(&tokens, "PDTV")
        || tokens_has(&tokens, "TVRIP")
    {
        Some("HDTV".to_string())
    } else if tokens_has(&tokens, "DVDRIP")
        || tokens_has_since(&tokens, metadata_start, "DVD")
        || tokens_has(&tokens, "SDTV")
    {
        Some("DVD".to_string())
    } else if tokens_has_since(&tokens, metadata_start, "CAM")
        || tokens_has_since(&tokens, metadata_start, "WP")
    {
        Some("CAM".to_string())
    } else if tokens_has_since(&tokens, metadata_start, "TS")
        || tokens_has_since(&tokens, metadata_start, "TC")
        || tokens_has_since(&tokens, metadata_start, "SCR")
    {
        Some("Telesync".to_string())
    } else {
        None
    };

    let video_codec = if tokens_has(&tokens, "AV1") {
        Some("AV1".to_string())
    } else if tokens_has(&tokens, "HEVC")
        || tokens_has(&tokens, "X265")
        || upper.contains("H.265")
        || upper.contains("H 265")
        || tokens_has(&tokens, "H265")
    {
        Some("HEVC".to_string())
    } else if tokens_has(&tokens, "X264")
        || upper.contains("H.264")
        || upper.contains("H 264")
        || tokens_has(&tokens, "H264")
        || tokens_has(&tokens, "AVC")
    {
        Some("H.264".to_string())
    } else if tokens_has(&tokens, "VP9") {
        Some("VP9".to_string())
    } else if upper.contains("VC-1") || tokens_has(&tokens, "VC1") {
        Some("VC-1".to_string())
    } else if tokens_has(&tokens, "MPEG2") || upper.contains("MPEG-2") {
        Some("MPEG2".to_string())
    } else if tokens_has(&tokens, "XVID") || tokens_has(&tokens, "DIVX") {
        Some("XviD".to_string())
    } else {
        None
    };

    let has_dv = tokens_has(&tokens, "DOVI")
        || upper.contains("DOLBY VISION")
        || upper.contains("DOLBY.VISION")
        || tokens_has(&tokens, "DV");
    let has_hdr10_plus = upper.contains("HDR10+") || tokens_has(&tokens, "HDR10PLUS");
    let has_hdr10 = tokens_has(&tokens, "HDR10") || tokens_has(&tokens, "HDR");
    let has_hlg = tokens_has(&tokens, "HLG");

    let hdr_format = if has_dv && has_hdr10_plus {
        Some("DV HDR10+".to_string())
    } else if has_hdr10_plus {
        Some("HDR10+".to_string())
    } else if has_dv && has_hdr10 {
        Some("DV HDR10".to_string())
    } else if has_dv {
        Some("DV".to_string())
    } else if has_hdr10 {
        Some("HDR10".to_string())
    } else if has_hlg {
        Some("HLG".to_string())
    } else {
        None
    };

    let has_atmos = tokens_has(&tokens, "ATMOS");
    let audio_codec = if tokens_has(&tokens, "TRUEHD") && has_atmos {
        Some("TrueHD Atmos".to_string())
    } else if tokens_has(&tokens, "TRUEHD") {
        Some("TrueHD".to_string())
    } else if upper.contains("DTS:X") || upper.contains("DTS-X") || tokens_has(&tokens, "DTSX") {
        Some("DTS:X".to_string())
    } else if upper.contains("DTS-HD")
        || tokens_has(&tokens, "DTSHD")
        || tokens_has(&tokens, "DTSHDMA")
    {
        if tokens_has(&tokens, "HR") || tokens_has(&tokens, "HRA") || upper.contains("DTS-HD.HR") {
            Some("DTS-HD HR".to_string())
        } else {
            Some("DTS-HD MA".to_string())
        }
    } else if tokens_has_chan(&tokens, "DDP")
        || upper.contains("DD+")
        || tokens_has(&tokens, "EAC3")
        || upper.contains("E-AC-3")
        || upper.contains("E-AC3")
    {
        if has_atmos {
            Some("DDP Atmos".to_string())
        } else {
            Some("DDP".to_string())
        }
    } else if tokens_has_chan(&tokens, "AC3")
        || upper.contains("AC-3")
        || tokens_has_chan(&tokens, "DD")
    {
        Some("AC3".to_string())
    } else if tokens_has(&tokens, "FLAC") {
        Some("FLAC".to_string())
    } else if tokens_has_chan(&tokens, "AAC") {
        Some("AAC".to_string())
    } else if tokens_has_chan(&tokens, "DTS") {
        Some("DTS".to_string())
    } else if tokens_has(&tokens, "OPUS") {
        Some("Opus".to_string())
    } else if tokens_has(&tokens, "LPCM") || tokens_has(&tokens, "PCM") {
        Some("PCM".to_string())
    } else {
        None
    };

    let audio_channels = if has_bounded_pattern(&upper, "7.1") {
        Some("7.1".to_string())
    } else if has_bounded_pattern(&upper, "5.1") {
        Some("5.1".to_string())
    } else if has_bounded_pattern(&upper, "2.0") {
        Some("2.0".to_string())
    } else if has_bounded_pattern(&upper, "1.0") {
        Some("1.0".to_string())
    } else {
        None
    };

    let edition = extract_edition(stem);
    let languages = extract_languages_with_tokens(&upper, &tokens, metadata_start);
    let revision = extract_revision_with_tokens(&tokens, metadata_start);
    let (absolute_episode, absolute_episode_end) = if season.is_none() && air_date.is_none() {
        extract_anime_episode_or_range(stem)
    } else {
        (None, None)
    };
    let is_batch = absolute_episode_end.is_some()
        || tokens_has(&tokens, "BATCH")
        || (season.is_some() && episodes.is_empty());
    let dual_audio = languages.iter().any(|l| l.eq_ignore_ascii_case("Dual Audio"));
    let bit_depth = extract_bit_depth_with_tokens(&upper, &tokens);
    let uncensored = tokens_has(&tokens, "UNCENSORED") || tokens_has(&tokens, "UNCEN");
    let crc32 = extract_crc32(stem);
    let is_extra = is_anime_extra_with_group(stem, release_group.as_deref());
    let title = extract_clean_title_fast(
        stem,
        year,
        season_idx,
        air_date.as_deref(),
        first_tech_idx,
        absolute_episode.is_some(),
    );

    ParsedRelease {
        title,
        year,
        season,
        episode,
        episodes,
        absolute_episode,
        absolute_episode_end,
        air_date,
        resolution,
        quality_source,
        quality_modifier,
        video_codec,
        hdr_format,
        audio_codec,
        audio_channels,
        edition,
        release_group,
        languages,
        revision,
        is_batch,
        dual_audio,
        bit_depth,
        uncensored,
        crc32,
        is_extra,
    }
}

pub fn make_sort_title(title: &str) -> String {
    let lower = title.trim().to_ascii_lowercase();
    for prefix in ["the ", "an ", "a "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    lower
}

pub fn extract_languages(upper: &str) -> Vec<String> {
    let tokens = tokenize_alnum(upper);
    extract_languages_with_tokens(upper, &tokens, 0)
}

fn extract_languages_with_tokens(
    upper: &str,
    tokens: &[TokenSpan<'_>],
    metadata_start: usize,
) -> Vec<String> {
    let mut langs: Vec<String> = Vec::new();
    let mut push_unique = |name: &str| {
        if !langs.iter().any(|l| l.eq_ignore_ascii_case(name)) {
            langs.push(name.to_string());
        }
    };

    if tokens_has(tokens, "MULTI") || tokens_has(tokens, "MULTILINGUAL") {
        push_unique("Multi");
    }
    if upper.contains("DUAL.AUDIO")
        || upper.contains("DUAL AUDIO")
        || upper.contains("DUAL-AUDIO")
        || tokens_has(tokens, "DUALAUDIO")
    {
        push_unique("Dual Audio");
    }

    // Long unambiguous words can match anywhere in the title/metadata;
    // short 3-letter ISO codes (e.g. CHI, DAN, FIN, NOR) must appear in the metadata region
    // so show titles like `The.Chi` do not false-positive as Chinese.
    const LANG_ENTRIES: &[(&[&str], &[&str], &str)] = &[
        (&["ENGLISH"], &["ENG"], "English"),
        (
            &["FRENCH", "TRUEFRENCH", "VFF", "VFQ", "VFI", "VF2", "SUBFRENCH"],
            &["FRA", "FRE"],
            "French",
        ),
        (&["GERMAN", "DEUTSCH"], &["GER", "DEU"], "German"),
        (&["SPANISH", "ESPANOL", "CASTELLANO", "LATINO"], &["SPA", "ESP"], "Spanish"),
        (&["ITALIAN", "ITALIANO"], &["ITA"], "Italian"),
        (&["JAPANESE"], &["JAP", "JPN"], "Japanese"),
        (&["KOREAN"], &["KOR"], "Korean"),
        (&["CHINESE", "MANDARIN", "CANTONESE"], &["CHI", "ZHO"], "Chinese"),
        (&["RUSSIAN"], &["RUS"], "Russian"),
        (&["PORTUGUESE", "BRAZILIAN", "PTBR"], &["POR"], "Portuguese"),
        (&["POLISH", "PLDUB", "LEKTOR"], &["POL"], "Polish"),
        (&["DUTCH", "FLEMISH"], &["NLD", "DUT"], "Dutch"),
        (&["SWEDISH"], &["SWE"], "Swedish"),
        (&["NORWEGIAN"], &["NOR"], "Norwegian"),
        (&["DANISH"], &["DAN"], "Danish"),
        (&["FINNISH"], &["FIN"], "Finnish"),
        (&["HINDI"], &["HIN"], "Hindi"),
        (&["ARABIC"], &["ARA"], "Arabic"),
        (&["TURKISH"], &["TUR"], "Turkish"),
        (&["CZECH"], &["CZE", "CES"], "Czech"),
        (&["HUNGARIAN"], &["HUN"], "Hungarian"),
        (&["GREEK"], &["GRE", "ELL"], "Greek"),
        (&["HEBREW"], &["HEB"], "Hebrew"),
        (&["THAI"], &["THA"], "Thai"),
        (&["VIETNAMESE"], &["VIE"], "Vietnamese"),
        (&["UKRAINIAN"], &["UKR"], "Ukrainian"),
    ];

    for (long_toks, short_iso, label) in LANG_ENTRIES {
        if long_toks.iter().any(|t| tokens_has(tokens, t))
            || short_iso
                .iter()
                .any(|t| tokens_has_since(tokens, metadata_start, t))
        {
            push_unique(label);
        }
    }

    if langs.is_empty() {
        langs.push("English".to_string());
    }

    langs
}

fn extract_edition(stem: &str) -> Option<String> {
    let lower = stem.to_ascii_lowercase();
    if let Some(idx) = lower.find("{edition-") {
        let rest = &stem[idx + 9..];
        if let Some(end) = rest.find('}') {
            let val = rest[..end].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }

    // Tokenize with apostrophes stripped so "Director's Cut" and "Directors.Cut" normalize identically,
    // and whole-token matching prevents false positives like "Climax" matching "IMAX".
    let normalized = stem.replace(['\'', '’'], "");
    let tokens: Vec<String> = normalized
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let has_seq = |seq: &[&str]| -> bool {
        if seq.is_empty() || tokens.len() < seq.len() {
            return false;
        }
        tokens
            .windows(seq.len())
            .any(|w| w.iter().zip(seq.iter()).all(|(a, b)| a == b))
    };

    const MULTI_WORD_EDITIONS: &[(&[&str], &str)] = &[
        (&["imax", "enhanced"], "IMAX Enhanced"),
        (&["directors", "cut"], "Director's Cut"),
        (&["director", "cut"], "Director's Cut"),
        (&["extended", "cut"], "Extended Cut"),
        (&["extended", "edition"], "Extended Edition"),
        (&["final", "cut"], "Final Cut"),
        (&["ultimate", "cut"], "Ultimate Cut"),
        (&["ultimate", "edition"], "Ultimate Edition"),
        (&["special", "edition"], "Special Edition"),
        (&["collectors", "edition"], "Collector's Edition"),
        (&["anniversary", "edition"], "Anniversary Edition"),
        (&["theatrical", "cut"], "Theatrical"),
        (&["theatrical", "edition"], "Theatrical"),
        (&["open", "matte"], "Open Matte"),
        (&["criterion", "collection"], "Criterion"),
        (&["criterion", "edition"], "Criterion"),
        (&["rogue", "cut"], "Rogue Cut"),
        (&["assembly", "cut"], "Assembly Cut"),
        (&["unrated", "cut"], "Unrated"),
        (&["unrated", "edition"], "Unrated"),
    ];

    for (seq, label) in MULTI_WORD_EDITIONS {
        if has_seq(seq) {
            return Some((*label).to_string());
        }
    }

    const SINGLE_TOKEN_EDITIONS: &[(&str, &str)] = &[
        ("imax", "IMAX"),
        ("extended", "Extended"),
        ("unrated", "Unrated"),
        ("theatrical", "Theatrical"),
        ("uncut", "Uncut"),
        ("remastered", "Remastered"),
        ("redux", "Redux"),
        ("criterion", "Criterion"),
        ("hybrid", "Hybrid"),
    ];

    for (tok, label) in SINGLE_TOKEN_EDITIONS {
        if tokens.iter().any(|t| t == tok) {
            return Some((*label).to_string());
        }
    }

    None
}

fn extract_season_episodes_with_pos(upper: &str) -> Option<(usize, i32, Vec<i32>)> {
    if let Some((idx, s, eps)) = find_sxxexx(upper) {
        return Some((idx, s, eps));
    }
    if let Some((idx, s, eps)) = find_nxnn(upper) {
        return Some((idx, s, eps));
    }
    if let Some((idx, s)) = find_season_pack(upper) {
        return Some((idx, s, Vec::new()));
    }
    None
}

/// Extract a season number from a parent folder name such as `Season 01`, `S02`, or `Specials`.
pub fn extract_season_from_folder(folder_name: &str) -> Option<i32> {
    let trimmed = folder_name.trim();
    if trimmed.eq_ignore_ascii_case("specials") || trimmed.eq_ignore_ascii_case("special") {
        return Some(0);
    }
    let upper = trimmed.to_ascii_uppercase();
    find_season_pack(&upper).map(|(_, s)| s)
}

/// Extract a bare episode number from a filename inside a season folder when no `SxxExx`
/// marker is present (e.g. `01 - Pilot.mkv`, `Ep 02 - Title.mkv`, `E03.mkv`, `04. Title.mkv`).
pub fn extract_bare_episode_number(raw_name: &str) -> Option<i32> {
    let stem = strip_known_extension(raw_name).trim();
    if stem.is_empty() {
        return None;
    }
    let upper = stem.to_ascii_uppercase();
    let bytes = upper.as_bytes();

    // Form 1: Leading `E01` / `EP01` / `EP 01` / `EPISODE 01`
    for prefix in ["EPISODE", "EP", "E"] {
        if let Some(rest) = upper.strip_prefix(prefix) {
            let trimmed = rest.trim_start_matches([' ', '.', '_', '-']);
            let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
            if (1..=3).contains(&digits.len())
                && let Ok(ep) = digits.parse::<i32>()
                && (0..=999).contains(&ep)
            {
                let after_idx = digits.len();
                if after_idx == trimmed.len()
                    || !trimmed.as_bytes()[after_idx].is_ascii_alphanumeric()
                {
                    return Some(ep);
                }
            }
        }
    }

    // Form 2: Leading 1-3 digit number followed by separator (`01 - Pilot`, `01. Pilot`, `01_Pilot`)
    if bytes[0].is_ascii_digit() {
        let mut j = 0;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if (1..=3).contains(&j)
            && (j == bytes.len() || matches!(bytes[j], b' ' | b'.' | b'_' | b'-'))
            && let Ok(ep) = upper[..j].parse::<i32>()
            && (0..=999).contains(&ep)
        {
            return Some(ep);
        }
    }

    // Form 3: ` - 01` or `OVA 01` / `Part 01`
    if let (Some(num), None) = extract_anime_episode_or_range(stem) {
        return Some(num);
    }

    None
}

/// Matches season-only pack markers like `S01`, `S1`, `Season.1`, or `Season 01`
/// (never matching `S01E01`, which `find_sxxexx` handles first).
fn find_season_pack(upper: &str) -> Option<(usize, i32)> {
    let bytes = upper.as_bytes();
    for i in 0..bytes.len() {
        if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        // Form 1: S01 / S1 (1-2 digits, bounded by non-alphanumeric)
        if bytes[i] == b'S' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let len = j - (i + 1);
            if (1..=2).contains(&len)
                && (j == bytes.len() || !bytes[j].is_ascii_alphanumeric())
                && let Ok(s) = upper[i + 1..j].parse::<i32>()
            {
                return Some((i, s));
            }
        }
        // Form 2: SEASON 1 / SEASON.01 / SEASON_1
        if bytes[i..].starts_with(b"SEASON") {
            let mut j = i + 6;
            if j < bytes.len() && matches!(bytes[j], b' ' | b'.' | b'_' | b'-') {
                while j < bytes.len() && matches!(bytes[j], b' ' | b'.' | b'_' | b'-') {
                    j += 1;
                }
                let start_digits = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let len = j - start_digits;
                if (1..=2).contains(&len)
                    && (j == bytes.len() || !bytes[j].is_ascii_alphanumeric())
                    && let Ok(s) = upper[start_digits..j].parse::<i32>()
                {
                    return Some((i, s));
                }
            }
        }
    }
    None
}

fn find_sxxexx(upper: &str) -> Option<(usize, i32, Vec<i32>)> {
    let bytes = upper.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'S'
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
            && i + 1 < bytes.len()
            && bytes[i + 1].is_ascii_digit()
        {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j < bytes.len()
                && bytes[j] == b'E'
                && j + 1 < bytes.len()
                && bytes[j + 1].is_ascii_digit()
            {
                let mut k = j + 1;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                if let (Ok(s), Ok(first_ep)) =
                    (upper[i + 1..j].parse::<i32>(), upper[j + 1..k].parse::<i32>())
                {
                    let mut eps = vec![first_ep];
                    let mut pos = k;
                    // Consume chained multi-episode markers:
                    // E01E02, E01-E02, E01.E02, E01-03, AND S01E01.S01E02 / S01E01-S01E02 (Duplicate style)
                    while pos < bytes.len() {
                        let is_range = bytes[pos] == b'-';
                        let next_pos = if matches!(bytes[pos], b'-' | b'.' | b'_' | b' ') {
                            pos + 1
                        } else {
                            pos
                        };
                        // Duplicate style: `.S01E02` / `-S01E02` / ` S01E02` for matching season `s`
                        if next_pos < bytes.len()
                            && bytes[next_pos] == b'S'
                            && next_pos + 1 < bytes.len()
                            && bytes[next_pos + 1].is_ascii_digit()
                        {
                            let mut sj = next_pos + 1;
                            while sj < bytes.len() && bytes[sj].is_ascii_digit() {
                                sj += 1;
                            }
                            if sj < bytes.len()
                                && bytes[sj] == b'E'
                                && sj + 1 < bytes.len()
                                && bytes[sj + 1].is_ascii_digit()
                                && let Ok(dup_s) = upper[next_pos + 1..sj].parse::<i32>()
                                && dup_s == s
                            {
                                let mut sm = sj + 1;
                                while sm < bytes.len() && bytes[sm].is_ascii_digit() {
                                    sm += 1;
                                }
                                if let Ok(next_ep) = upper[sj + 1..sm].parse::<i32>() {
                                    let prev = *eps.last().unwrap_or(&first_ep);
                                    if is_range && next_ep > prev && (next_ep - prev) <= 200 {
                                        for ep in (prev + 1)..=next_ep {
                                            if !eps.contains(&ep) {
                                                eps.push(ep);
                                            }
                                        }
                                    } else if !eps.contains(&next_ep) {
                                        eps.push(next_ep);
                                    }
                                    pos = sm;
                                    continue;
                                }
                            }
                        }

                        if !matches!(bytes[pos], b' ')
                            && next_pos < bytes.len()
                            && bytes[next_pos] == b'E'
                            && next_pos + 1 < bytes.len()
                            && bytes[next_pos + 1].is_ascii_digit()
                        {
                            let mut m = next_pos + 1;
                            while m < bytes.len() && bytes[m].is_ascii_digit() {
                                m += 1;
                            }
                            if let Ok(next_ep) = upper[next_pos + 1..m].parse::<i32>() {
                                let prev = *eps.last().unwrap_or(&first_ep);
                                if is_range && next_ep > prev && (next_ep - prev) <= 200 {
                                    for ep in (prev + 1)..=next_ep {
                                        if !eps.contains(&ep) {
                                            eps.push(ep);
                                        }
                                    }
                                } else if !eps.contains(&next_ep) {
                                    eps.push(next_ep);
                                }
                                pos = m;
                                continue;
                            }
                        } else if is_range
                            && next_pos < bytes.len()
                            && bytes[next_pos].is_ascii_digit()
                        {
                            // Unprefixed range like `S01E01-02` / `S01E01-12` (guard against `-1080p` / `-2024`)
                            let mut m = next_pos;
                            while m < bytes.len() && bytes[m].is_ascii_digit() {
                                m += 1;
                            }
                            let digit_len = m - next_pos;
                            let next_is_unit = m < bytes.len()
                                && matches!(bytes[m], b'P' | b'I' | b'X' | b'K');
                            if (1..=3).contains(&digit_len)
                                && !next_is_unit
                                && (m == bytes.len() || !bytes[m].is_ascii_alphanumeric())
                                && let Ok(next_ep) = upper[next_pos..m].parse::<i32>()
                            {
                                let prev = *eps.last().unwrap_or(&first_ep);
                                if next_ep > prev && (next_ep - prev) <= 200 {
                                    for ep in (prev + 1)..=next_ep {
                                        if !eps.contains(&ep) {
                                            eps.push(ep);
                                        }
                                    }
                                    pos = m;
                                    continue;
                                }
                            }
                        }
                        break;
                    }
                    return Some((i, s, eps));
                }
            }
        }
    }
    None
}

/// Matches `NxNN` / `NNxNN` (including bracketed forms like `[1x21]`, `01x05`).
/// Guards against resolutions (`1920x1080`, `720x480`), aspect ratios (`4x3`, `16x9`),
/// and codec tags (`x264`, `x265`).
fn find_nxnn(upper: &str) -> Option<(usize, i32, Vec<i32>)> {
    let bytes = upper.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let season_len = j - i;
            if (1..=2).contains(&season_len)
                && j < bytes.len()
                && bytes[j] == b'X'
                && j + 1 < bytes.len()
                && bytes[j + 1].is_ascii_digit()
            {
                let mut k = j + 1;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                let ep_len = k - (j + 1);
                if (2..=3).contains(&ep_len)
                    && (k == bytes.len() || !bytes[k].is_ascii_alphanumeric())
                    && let (Ok(s), Ok(first_ep)) =
                        (upper[i..j].parse::<i32>(), upper[j + 1..k].parse::<i32>())
                {
                    let mut eps = vec![first_ep];
                    // Optional range `1x01-02` / `1x01-03`
                    if k + 1 < bytes.len()
                        && bytes[k] == b'-'
                        && bytes[k + 1].is_ascii_digit()
                    {
                        let mut m = k + 1;
                        while m < bytes.len() && bytes[m].is_ascii_digit() {
                            m += 1;
                        }
                        let next_len = m - (k + 1);
                        let next_is_unit = m < bytes.len()
                            && matches!(bytes[m], b'P' | b'I' | b'X' | b'K');
                        if (1..=3).contains(&next_len)
                            && !next_is_unit
                            && (m == bytes.len() || !bytes[m].is_ascii_alphanumeric())
                            && let Ok(next_ep) = upper[k + 1..m].parse::<i32>()
                            && next_ep > first_ep
                            && (next_ep - first_ep) <= 10
                        {
                            for ep in (first_ep + 1)..=next_ep {
                                eps.push(ep);
                            }
                        }
                    }
                    let marker_start = if i > 0 && matches!(bytes[i - 1], b'[' | b'(') {
                        i - 1
                    } else {
                        i
                    };
                    return Some((marker_start, s, eps));
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

/// Extract daily show air date (`YYYY-MM-DD`, `YYYY.MM.DD`, or `YYYY_MM_DD`) plus byte offset.
fn extract_air_date_with_pos(stem: &str) -> Option<(usize, String)> {
    let bytes = stem.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    for i in 0..=bytes.len() - 10 {
        let sep = bytes[i + 4];
        if !matches!(sep, b'-' | b'.' | b'_') || bytes[i + 7] != sep {
            continue;
        }
        if i > 0 && bytes[i - 1].is_ascii_digit() {
            continue;
        }
        if i + 10 < bytes.len() && bytes[i + 10].is_ascii_digit() {
            continue;
        }
        let y_ok = bytes[i..i + 4].iter().all(|b| b.is_ascii_digit());
        let m_ok = bytes[i + 5..i + 7].iter().all(|b| b.is_ascii_digit());
        let d_ok = bytes[i + 8..i + 10].iter().all(|b| b.is_ascii_digit());
        if !(y_ok && m_ok && d_ok) {
            continue;
        }
        if let (Ok(y), Ok(m), Ok(d)) = (
            stem[i..i + 4].parse::<i32>(),
            stem[i + 5..i + 7].parse::<u32>(),
            stem[i + 8..i + 10].parse::<u32>(),
        ) && (1950..=2035).contains(&y)
            && is_valid_calendar_date(y, m, d)
        {
            return Some((i, format!("{y:04}-{m:02}-{d:02}")));
        }
    }
    None
}

fn is_valid_calendar_date(year: i32, month: u32, day: u32) -> bool {
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if is_leap { 29 } else { 28 }
        }
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

/// Extract `PROPER`, `REPACK`, `REPACK2`, `RERIP`, `REAL`, and anime `v2`/`v3` revision metadata.
fn extract_revision_with_tokens(tokens: &[TokenSpan<'_>], metadata_start: usize) -> ReleaseRevision {
    let mut rev = ReleaseRevision::default();
    for tok in tokens {
        match tok.text {
            // Only count `REAL` when in the metadata region so titles like `Real Steel`
            // are not promoted to `REAL.PROPER`.
            "REAL" if tok.start >= metadata_start => rev.real = rev.real.saturating_add(1),
            "PROPER" => rev.version = rev.version.max(2),
            "PROPER2" => rev.version = rev.version.max(3),
            "REPACK" | "RERIP" => {
                rev.version = rev.version.max(2);
                rev.is_repack = true;
            }
            "REPACK2" | "RERIP2" => {
                rev.version = rev.version.max(3);
                rev.is_repack = true;
            }
            "REPACK3" | "RERIP3" => {
                rev.version = rev.version.max(4);
                rev.is_repack = true;
            }
            _ => {}
        }

        // Anime / scene episode version suffix: `01v2`, `E05v2`, `1071v3`, `S01E01v2`
        if let Some((prefix, ver_str)) = tok.text.rsplit_once('V')
            && !prefix.is_empty()
            && ver_str.len() == 1
            && let Ok(ver) = ver_str.parse::<u8>()
            && (2..=9).contains(&ver)
            && prefix.as_bytes().last().is_some_and(|b| b.is_ascii_digit())
            && is_episode_version_prefix(prefix)
        {
            rev.version = rev.version.max(ver);
        }
    }

    rev
}

fn is_episode_version_prefix(prefix: &str) -> bool {
    if prefix.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if let Some(rest) = prefix.strip_prefix('E')
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    if let Some(rest) = prefix.strip_prefix('S')
        && let Some((s, e)) = rest.split_once('E')
    {
        return !s.is_empty()
            && !e.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && e.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn extract_bit_depth_with_tokens(upper: &str, tokens: &[TokenSpan<'_>]) -> Option<u8> {
    if tokens_has(tokens, "10BIT")
        || upper.contains("10-BIT")
        || upper.contains("10 BIT")
        || tokens_has(tokens, "HI10P")
        || tokens_has(tokens, "HI10")
    {
        Some(10)
    } else if tokens_has(tokens, "8BIT") || upper.contains("8-BIT") || upper.contains("8 BIT") {
        Some(8)
    } else {
        None
    }
}

fn extract_crc32(stem: &str) -> Option<String> {
    // Fansub CRC32 checksums appear as an 8-character hex token in brackets: `[A1B2C3D4]`
    let bytes = stem.as_bytes();
    let mut i = 0;
    let mut found = None;
    while i < bytes.len() {
        if (bytes[i] == b'[' || bytes[i] == b'(') && i + 9 < bytes.len() {
            let close = if bytes[i] == b'[' { b']' } else { b')' };
            if bytes[i + 9] == close
                && bytes[i + 1..i + 9].iter().all(|b| b.is_ascii_hexdigit())
            {
                let candidate = &stem[i + 1..i + 9];
                // Avoid pure-decimal numbers like dates `(20240101)` unless hex letters appear
                if candidate.chars().any(|c| c.is_ascii_alphabetic()) {
                    found = Some(candidate.to_ascii_uppercase());
                }
            }
        }
        i += 1;
    }
    found
}

fn parse_ep_or_range_prefix(s: &str) -> Option<(i32, Option<i32>)> {
    let trimmed = s.trim_start_matches(['#', 'E', 'e']);
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 4 {
        return None;
    }
    let start = digits.parse::<i32>().ok()?;
    let rest = &trimmed[digits.len()..];
    let is_res_unit = rest
        .as_bytes()
        .first()
        .is_some_and(|b| matches!(b, b'p' | b'P' | b'i' | b'I'));
    if is_res_unit || !(0..=2000).contains(&start) || (1950..=2035).contains(&start) {
        return None;
    }

    // Check for batch/range separator (`01-12`, `01~24`, `01 - 12`)
    let rest_trim = rest.trim_start();
    if let Some(after_sep) = rest_trim.strip_prefix('-').or_else(|| rest_trim.strip_prefix('~')) {
        let after_sep = after_sep.trim_start().trim_start_matches(['#', 'E', 'e']);
        let end_digits: String = after_sep.chars().take_while(|c| c.is_ascii_digit()).collect();
        let after_end = &after_sep[end_digits.len()..];
        let end_is_res = after_end
            .as_bytes()
            .first()
            .is_some_and(|b| matches!(b, b'p' | b'P' | b'i' | b'I'));
        if !end_digits.is_empty()
            && end_digits.len() <= 4
            && !end_is_res
            && let Ok(end) = end_digits.parse::<i32>()
            && end > start
            && (end - start) <= 2000
            && !(1950..=2035).contains(&end)
        {
            return Some((start, Some(end)));
        }
    }

    // Validate token boundary after single episode number (space, bracket, end, or `v2`)
    let valid_after = rest.is_empty()
        || !rest.as_bytes()[0].is_ascii_alphanumeric()
        || (rest.len() >= 2
            && matches!(rest.as_bytes()[0], b'v' | b'V')
            && rest.as_bytes()[1].is_ascii_digit()
            && (rest.len() == 2 || !rest.as_bytes()[2].is_ascii_alphanumeric()));

    if valid_after {
        Some((start, None))
    } else {
        None
    }
}

fn extract_anime_episode_or_range(stem: &str) -> (Option<i32>, Option<i32>) {
    // Pattern 1: `[SubsPlease] Title - 01 (1080p)` or multi-dash
    // `[SubsPlease] Bleach - Thousand-Year Blood War - 01 (1080p) [HASH]`
    // or batch `[Judas] Frieren - 01-28 (1080p BD)`
    let parts: Vec<&str> = stem.split(" - ").collect();
    if parts.len() >= 2 {
        for part in parts.iter().skip(1).rev() {
            if let Some((start, end)) = parse_ep_or_range_prefix(part.trim()) {
                return (Some(start), end);
            }
        }
    }

    // Pattern 2: Bracketed or parenthesized batch range `(01-12)` / `[01-24]` / `(01~12)`
    let bytes = stem.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'(' || bytes[i] == b'[' {
            let close = if bytes[i] == b'(' { b')' } else { b']' };
            if let Some(rel_end) = stem[i + 1..].find(close as char) {
                let inner = stem[i + 1..i + 1 + rel_end].trim();
                if let Some((start, Some(end))) = parse_ep_or_range_prefix(inner) {
                    return (Some(start), Some(end));
                }
            }
        }
    }

    // Pattern 3: Leading `[SubGroup] Title 01 [1080p]` / `[SubGroup] Title 01v2 (1080p)`
    if stem.starts_with('[')
        && let Some(end) = stem.find(']')
    {
        let rest = stem[end + 1..].trim();
        let head = rest.split(['[', '(']).next().unwrap_or(rest).trim();
        if let Some(last_tok) = head.split_whitespace().last()
            && let Some((start, end_ep)) = parse_ep_or_range_prefix(last_tok)
            && (end_ep.is_some()
                || last_tok
                    .trim_start_matches(['#', 'E', 'e'])
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .count()
                    >= 2)
        {
            return (Some(start), end_ep);
        }
    }
    (None, None)
}

fn extract_year_with_pos(stem: &str) -> Option<(usize, i32)> {
    let bytes = stem.as_bytes();

    // Pass 1: Prefer parenthesized year `(2024)` (taking the last one in case title has a year).
    let mut paren_year = None;
    for i in 0..bytes.len() {
        if bytes[i] == b'('
            && i + 5 < bytes.len()
            && bytes[i + 5] == b')'
            && bytes[i + 1..i + 5].iter().all(|b| b.is_ascii_digit())
            && let Ok(slice) = std::str::from_utf8(&bytes[i + 1..i + 5])
            && let Ok(y) = slice.parse::<i32>()
            && (1888..=2035).contains(&y)
        {
            paren_year = Some((i, y));
        }
    }
    if paren_year.is_some() {
        return paren_year;
    }

    // Pass 2: Standalone 4-digit year, excluding resolution tokens like `1920x1080` or `2160p`.
    let mut found = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start == 4 {
                let prev_is_x = start > 0 && matches!(bytes[start - 1], b'x' | b'X');
                let next_is_res = i < bytes.len()
                    && (matches!(bytes[i], b'p' | b'P' | b'i' | b'I')
                        || (matches!(bytes[i], b'x' | b'X')
                            && i + 1 < bytes.len()
                            && bytes[i + 1].is_ascii_digit()));
                if !prev_is_x
                    && !next_is_res
                    && let Ok(y) = stem[start..i].parse::<i32>()
                    && (1888..=2035).contains(&y)
                {
                    found = Some((start, y));
                }
            }
        } else {
            i += 1;
        }
    }
    found
}

fn is_non_group_bracket_tag(grp: &str) -> bool {
    let up = grp.trim().to_ascii_uppercase();
    matches!(
        up.as_str(),
        "1080P"
            | "2160P"
            | "720P"
            | "480P"
            | "576P"
            | "1080I"
            | "720I"
            | "4K"
            | "UHD"
            | "REQ"
            | "TGX"
            | "EZTV"
            | "RARTV"
            | "RARBG"
            | "MULTI"
            | "DUAL"
            | "BATCH"
            | "BD"
            | "X264"
            | "X265"
            | "HEVC"
            | "AV1"
            | "HDR"
            | "HDR10"
            | "DV"
            | "FLAC"
    ) || up.bytes().all(|b| b.is_ascii_digit())
}

fn is_tech_or_tracker_paren(inner: &str) -> bool {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return true;
    }
    let up = trimmed.to_ascii_uppercase();
    find_first_technical_token(&up).is_some()
        || matches!(up.as_str(), "TGX" | "EZTV" | "RARTV" | "RARBG" | "REQ")
}

fn extract_release_group(stem: &str) -> Option<String> {
    // Leading bracketed anime group `[SubsPlease]` (ignore non-group tags like `[1080p]` / `[REQ]`)
    if let Some(rest) = stem.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        let grp = rest[..end].trim();
        if !grp.is_empty() && grp.len() <= 32 && !is_non_group_bracket_tag(grp) {
            return Some(grp.to_string());
        }
    }

    // Strip trailing bracketed tracker tags like `[rartv]`, `[eztv]`, `[TGx]` or `(1080p)`
    let mut cleaned = stem.trim();
    loop {
        if let Some(open) = cleaned.rfind('[')
            && cleaned.ends_with(']')
            && open > 0
        {
            cleaned = cleaned[..open].trim_end();
            continue;
        }
        if let Some(open) = cleaned.rfind('(')
            && cleaned.ends_with(')')
            && open > 0
            && is_tech_or_tracker_paren(&cleaned[open + 1..cleaned.len() - 1])
        {
            cleaned = cleaned[..open].trim_end();
            continue;
        }
        break;
    }
    cleaned = cleaned.trim_end_matches([']', ')']);

    // Trailing `-GROUP` (also tolerating trailing revision tags like `-NTb.REPACK` or `-NTb.PROPER.REAL`)
    // Reject `" - "` (whitespace adjacent to the hyphen) so single-word episode titles like
    // `House (2004) - S01E01 - Pilot` or `1883 - S01E03 - River [1080p]` are never misread as `-GROUP`.
    if let Some((prefix, raw_tail)) = cleaned.rsplit_once('-') {
        if prefix.ends_with(char::is_whitespace) || raw_tail.starts_with(char::is_whitespace) {
            return None;
        }
        // Require a release/technical marker (or bracketed metadata) before `-GROUP` so
        // hyphenated titles like `House (2004) - S03E08 - Whac-A-Mole` or `Half-Wit` are
        // never misread as `-Mole` / `-Wit` release groups.
        let prefix_lower = prefix.to_ascii_lowercase();
        let has_release_context = prefix.ends_with(']')
            || [
                "2160p", "1080p", "1080i", "720p", "720i", "576p", "480p", "4k", "uhd", "x264",
                "x265", "h264", "h.264", "h265", "h.265", "hevc", "av1", "xvid", "divx",
                "web-dl", "webdl", "webrip", "web.", "bluray", "blu-ray", "bdrip", "brrip",
                "remux", "hdtv", "dvdrip", "aac", "ac3", "eac3", "ddp", "dd5", "dts", "truehd",
                "atmos", "flac", "hdr", "10bit", "repack", "proper",
            ]
            .iter()
            .any(|tok| prefix_lower.contains(tok));
        if !has_release_context {
            return None;
        }
        let mut tail = raw_tail.trim();
        loop {
            let mut stripped = false;
            for suffix in [
                ".REPACK3", ".REPACK2", ".REPACK", ".PROPER2", ".PROPER", ".RERIP", ".REAL",
                " REPACK", " PROPER", " REAL",
            ] {
                if tail.len() > suffix.len()
                    && tail.as_bytes()[tail.len() - suffix.len()..]
                        .eq_ignore_ascii_case(suffix.as_bytes())
                {
                    tail = tail[..tail.len() - suffix.len()].trim();
                    stripped = true;
                    break;
                }
            }
            if !stripped {
                break;
            }
        }
        let grp = tail.trim();
        if !grp.is_empty()
            && grp.len() <= 24
            && grp
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !matches!(
                grp.to_ascii_uppercase().as_str(),
                "DL" | "RIP"
                    | "HD"
                    | "MA"
                    | "RAY"
                    | "WEB"
                    | "BLURAY"
                    | "1080P"
                    | "2160P"
                    | "720P"
                    | "480P"
                    | "576P"
                    | "X264"
                    | "X265"
                    | "H264"
                    | "H265"
                    | "264"
                    | "265"
                    | "HEVC"
                    | "AV1"
                    | "XVID"
                    | "DIVX"
                    | "ATMOS"
                    | "HDR"
                    | "HDR10"
                    | "DV"
                    | "DOVI"
                    | "10BIT"
                    | "DTS"
                    | "AAC"
                    | "AC3"
                    | "EAC3"
                    | "FLAC"
                    | "PROPER"
                    | "REPACK"
                    | "REAL"
            )
        {
            return Some(grp.to_string());
        }
    }
    None
}

fn extract_clean_title_fast(
    stem: &str,
    year: Option<i32>,
    season_idx: Option<usize>,
    air_date: Option<&str>,
    precomputed_tech_idx: Option<usize>,
    has_anime_ep: bool,
) -> String {
    let mut working = stem;
    let mut had_leading_group = false;
    let mut trimmed_left = 0usize;

    // Strip leading `[Group]` tag if present
    if working.starts_with('[')
        && let Some(end) = working.find(']')
    {
        let after = working[end + 1..].trim_start();
        trimmed_left = stem.len() - after.len();
        working = after.trim_end();
        had_leading_group = true;
    }

    // Truncate at daily air date (e.g. `2026-03-15` or `2026.03.15`)
    if let Some(ad) = air_date {
        let dotted = ad.replace('-', ".");
        let underscored = ad.replace('-', "_");
        for pat in [ad, dotted.as_str(), underscored.as_str()] {
            if let Some(idx) = working.find(pat)
                && idx > 1
            {
                working = &working[..idx];
                break;
            }
        }
    }

    // Truncate at SxxExx if TV (offset-adjusted if leading `[Group]` was stripped)
    if let Some(raw_s_idx) = season_idx {
        if let Some(rel) = raw_s_idx.checked_sub(trimmed_left)
            && rel <= working.len()
            && rel > 0
            && working.is_char_boundary(rel)
        {
            working = &working[..rel];
        } else {
            let upper = working.to_ascii_uppercase();
            if let Some(idx) = find_season_marker(&upper) {
                working = &working[..idx];
            }
        }
    }

    // Truncate at LAST `(YYYY)` or `YYYY` so titles containing years like `1984.1984.1080p` keep `1984`.
    if let Some(y) = year {
        let y_str = y.to_string();
        let paren_y = format!("({y_str})");
        if let Some(idx) = working.rfind(&paren_y)
            && idx > 0
        {
            working = &working[..idx];
        } else if let Some(idx) = working.rfind(&y_str)
            && idx > 1
        {
            working = &working[..idx];
        }
    }

    // Truncate at ` - <num>` for anime (supporting multi-dash titles like `Bleach - TYBW - 01`)
    let mut ep_dash_cut = None;
    for (idx, _) in working.match_indices(" - ") {
        let after = working[idx + 3..].trim();
        if parse_ep_or_range_prefix(after).is_some() {
            ep_dash_cut = Some(idx);
            break;
        }
    }
    if let Some(idx) = ep_dash_cut {
        working = &working[..idx];
    }

    // Truncate at first `[` or `{`
    for ch in ['[', '{'] {
        if let Some(idx) = working.find(ch)
            && idx > 1
        {
            working = &working[..idx];
        }
    }

    // Truncate at parenthesized technical/batch metadata like `(1080p)` or `(01-12)` or `(BD 1080p)`
    if let Some(idx) = working.find('(')
        && idx > 1
        && let Some(rel_end) = working[idx + 1..].find(')')
    {
        let inner = working[idx + 1..idx + 1 + rel_end].trim();
        let inner_upper = inner.to_ascii_uppercase();
        if inner.is_empty()
            || parse_ep_or_range_prefix(inner).is_some()
            || find_first_technical_token(&inner_upper).is_some()
            || inner_upper.contains("DUAL")
            || inner_upper.contains("BATCH")
            || inner_upper.contains("BD")
            || inner_upper.contains("1280X720")
            || inner_upper.contains("1920X1080")
        {
            working = &working[..idx];
        }
    }

    // Strip Pattern 3 trailing anime episode number (`One Piece 1071v2` -> `One Piece`).
    if had_leading_group && has_anime_ep {
        let trimmed = working.trim_end();
        if let Some((head, last_tok)) = trimmed.rsplit_once(char::is_whitespace)
            && !head.trim().is_empty()
            && parse_ep_or_range_prefix(last_tok).is_some()
        {
            working = head;
        }
    }

    // Truncate at the first technical quality/codec/source token when present.
    let tech_rel = precomputed_tech_idx
        .and_then(|t| t.checked_sub(trimmed_left))
        .filter(|&r| r < working.len() && working.is_char_boundary(r))
        .or_else(|| find_first_technical_token(&working.to_ascii_uppercase()));
    if let Some(idx) = tech_rel
        && idx > 1
    {
        working = &working[..idx];
    }

    working
        .replace(['.', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['-', '(', ' '])
        .trim()
        .to_string()
}

fn find_first_technical_token(upper: &str) -> Option<usize> {
    const TECH_TOKENS: &[&str] = &[
        "2160P", "1080P", "1080I", "720P", "720I", "480P", "576P", "4K", "UHD", "BLURAY",
        "BDRIP", "BRRIP", "REMUX", "WEBDL", "WEBRIP", "HDTV", "DVDRIP", "X264", "X265", "H264",
        "H265", "HEVC", "AV1", "XVID", "HDR10", "HDR10PLUS", "DOVI", "ATMOS", "TRUEHD",
        "PROPER", "REPACK",
    ];
    let bytes = upper.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphanumeric() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let tok = &upper[start..i];
            if TECH_TOKENS.contains(&tok) {
                return Some(start);
            }
            // Handle hyphenated WEB-DL / WEB-RIP / BLU-RAY
            if (tok == "WEB" || tok == "BLU")
                && i < bytes.len()
                && bytes[i] == b'-'
                && i + 1 < bytes.len()
            {
                let mut end = i + 1;
                while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
                    end += 1;
                }
                let combined = &upper[start..end];
                if matches!(combined, "WEB-DL" | "WEB-RIP" | "BLU-RAY") {
                    return Some(start);
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

fn find_season_marker(upper: &str) -> Option<usize> {
    if let Some((idx, _, _)) = find_sxxexx(upper) {
        return Some(idx);
    }
    if let Some((idx, _, _)) = find_nxnn(upper) {
        return Some(idx);
    }
    if let Some((idx, _)) = find_season_pack(upper) {
        return Some(idx);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_common_and_scene_editions() {
        assert_eq!(
            parse_release_name("Blade.Runner.1982.Final.Cut.2160p.UHD.BluRay.REMUX-FraMeSToR.mkv")
                .edition
                .as_deref(),
            Some("Final Cut")
        );
        assert_eq!(
            parse_release_name("Kingdom.of.Heaven.2005.Directors.Cut.1080p.BluRay.x264-GROUP.mkv")
                .edition
                .as_deref(),
            Some("Director's Cut")
        );
        assert_eq!(
            parse_release_name("Dune.Part.Two.2024.IMAX.Enhanced.2160p.WEB-DL.mkv")
                .edition
                .as_deref(),
            Some("IMAX Enhanced")
        );
        assert_eq!(
            parse_release_name("Dune.Part.Two.2024.IMAX.2160p.REMUX.mkv")
                .edition
                .as_deref(),
            Some("IMAX")
        );
        assert_eq!(
            parse_release_name("Spider-Man.2002.Open.Matte.1080p.WEB-DL.mkv")
                .edition
                .as_deref(),
            Some("Open Matte")
        );
        assert_eq!(
            parse_release_name("The.Lord.of.the.Rings.2001.Extended.Edition.2160p.mkv")
                .edition
                .as_deref(),
            Some("Extended Edition")
        );
        assert_eq!(
            parse_release_name("Movie (2024) {edition-Custom Super Cut} [Remux-2160p].mkv")
                .edition
                .as_deref(),
            Some("Custom Super Cut")
        );
    }

    #[test]
    fn avoids_substring_edition_false_positives() {
        assert_eq!(
            parse_release_name("Climax.2018.1080p.BluRay.x264-GROUP.mkv").edition,
            None
        );
    }

    #[test]
    fn parses_season_packs_separately_from_single_episodes() {
        let pack_s = parse_release_name("1883.S01.1080p.WEB-DL.DDP5.1.H.264-GROUP");
        assert_eq!(pack_s.season, Some(1));
        assert_eq!(pack_s.episode, None);
        assert_eq!(pack_s.title, "1883");

        let pack_word = parse_release_name("1883.Season.1.Complete.2160p.WEB-DL-GROUP");
        assert_eq!(pack_word.season, Some(1));
        assert_eq!(pack_word.episode, None);
        assert_eq!(pack_word.title, "1883");

        let single_ep = parse_release_name("1883.S01E01.1080p.WEB-DL.DDP5.1.H.264-GROUP");
        assert_eq!(single_ep.season, Some(1));
        assert_eq!(single_ep.episode, Some(1));
        assert_eq!(single_ep.episodes, vec![1]);
        assert_eq!(single_ep.title, "1883");
    }

    #[test]
    fn handles_sample_tokens_resolution_years_and_yearless_titles() {
        assert!(is_video_file(Path::new("Free Samples (2012).mkv")));
        assert!(!is_video_file(Path::new("Inception.2010-sample.mkv")));
        assert!(!is_video_file(Path::new("sample.mkv")));

        let res_year = parse_release_name("Movie (2020) [1920x1080].mkv");
        assert_eq!(res_year.year, Some(2020));
        assert_eq!(res_year.title, "Movie");

        let no_paren_res = parse_release_name("Movie.2020.1920x1080.x264.mkv");
        assert_eq!(no_paren_res.year, Some(2020));

        let yearless = parse_release_name("Inception.1080p.BluRay.x264-GROUP.mkv");
        assert_eq!(yearless.year, None);
        assert_eq!(yearless.title, "Inception");
    }

    #[test]
    fn parses_multi_episodes_and_season_folder_fallbacks() {
        let multi = parse_release_name("Show.S01E01E02.1080p.WEB-DL.mkv");
        assert_eq!(multi.season, Some(1));
        assert_eq!(multi.episode, Some(1));
        assert_eq!(multi.episodes, vec![1, 2]);

        let ranged = parse_release_name("Show.S02E03-E05.720p.mkv");
        assert_eq!(ranged.season, Some(2));
        assert_eq!(ranged.episodes, vec![3, 4, 5]);

        assert_eq!(extract_season_from_folder("Season 01"), Some(1));
        assert_eq!(extract_season_from_folder("Specials"), Some(0));
        assert_eq!(extract_bare_episode_number("01 - Pilot.mkv"), Some(1));
        assert_eq!(extract_bare_episode_number("Ep 04 - Finale.mkv"), Some(4));
    }

    #[test]
    fn parses_multibyte_utf8_titles_without_panicking() {
        // Curly apostrophe ’ (3 UTF-8 bytes) previously panicked in find_season_pack
        // when scanning byte-by-byte with `upper[i..].starts_with("SEASON")`.
        let movie = parse_release_name(
            "Marvel’s.What.If.2024.2160p.WEB-DL.DDP5.1.Atmos.H.265-GROUP.mkv",
        );
        assert_eq!(movie.year, Some(2024));
        assert_eq!(movie.resolution.as_deref(), Some("2160p"));

        let season_pack =
            parse_release_name("Schitt’s.Creek.Season.01.1080p.BluRay.x264-GROUP");
        assert_eq!(season_pack.season, Some(1));
        assert!(season_pack.episodes.is_empty());

        let intl = parse_release_name(
            "Amélie – Le Fabuleux Destin (2001) 1080p BluRay x265-GRP.mkv",
        );
        assert_eq!(intl.year, Some(2001));
        assert_eq!(intl.resolution.as_deref(), Some("1080p"));

        let cjk = parse_release_name("鬼滅の刃.S01E01.1080p.WEB-DL.mkv");
        assert_eq!(cjk.season, Some(1));

        // Accented/Unicode trailing titles after `-` previously panicked in extract_release_group
        // when slicing `&tail[tail.len() - suffix.len()..]` mid-character (e.g. 'é' in "Entrée (2)").
        let entree = parse_release_name(
            "And Just Like That. (2021) - S02E11 - The Last Supper - Entrée (2).mkv",
        );
        assert_eq!(entree.season, Some(2));
        assert_eq!(entree.episodes, vec![11]);

        let ellipsis = parse_release_name(
            "And Just Like That. (2021) - S03E12 - And Just Like That….mkv",
        );
        assert_eq!(ellipsis.season, Some(3));
        assert_eq!(ellipsis.episodes, vec![12]);

        let sera = parse_release_name("House (2004) - S03E06 - Que Será Será.mkv");
        assert_eq!(sera.season, Some(3));
        assert_eq!(sera.episodes, vec![6]);

        // Single-word and hyphenated episode titles must NEVER be parsed as a release group
        let pilot = parse_release_name("House (2004) - S01E01 - Pilot.mkv");
        assert_eq!(pilot.release_group, None);
        let river = parse_release_name("1883 - S01E03 - River [1080p][AAC 2.0][HEVC].mp4");
        assert_eq!(river.release_group, None);
        let mole = parse_release_name("House (2004) - S03E08 - Whac-A-Mole.mkv");
        assert_eq!(mole.release_group, None);
        let half_wit = parse_release_name("House (2004) - S03E15 - Half-Wit.mkv");
        assert_eq!(half_wit.release_group, None);
        let c_word = parse_release_name("House (2004) - S08E19 - The C-Word.mkv");
        assert_eq!(c_word.release_group, None);
        // Tight `-GROUP` after brackets or tech tokens MUST still be extracted
        let elite = parse_release_name(
            "Happy's Place - S03E06 - Not So Secret Santa [1080p][AC3 5.1][HEVC]-ELiTE.mkv",
        );
        assert_eq!(elite.release_group.as_deref(), Some("ELiTE"));
        assert_eq!(cjk.episode, Some(1));
    }

    #[test]
    fn parses_revisions_daily_air_dates_unprefixed_ranges_and_anime_subgroups() {
        // PROPER / REPACK / REAL + trailing tag release group
        let repack = parse_release_name("Show.S01E01.1080p.WEB-DL.H.264-NTb.REPACK");
        assert_eq!(repack.release_group.as_deref(), Some("NTb"));
        assert!(repack.revision.is_repack);
        assert_eq!(repack.revision.version, 2);
        assert_eq!(repack.revision.label(), Some("REPACK"));

        let real_proper = parse_release_name("Show.S01E01.REAL.PROPER.1080p.WEB-DL-FLUX[rartv]");
        assert_eq!(real_proper.release_group.as_deref(), Some("FLUX"));
        assert_eq!(real_proper.revision.real, 1);
        assert_eq!(real_proper.revision.version, 2);
        assert!(real_proper.revision > repack.revision);

        // Daily show air date
        let daily = parse_release_name("The.Daily.Show.2026.03.15.1080p.WEB-DL-NTb");
        assert_eq!(daily.air_date.as_deref(), Some("2026-03-15"));
        assert_eq!(daily.title, "The Daily Show");
        assert_eq!(daily.release_group.as_deref(), Some("NTb"));

        // Unprefixed multi-episode ranges
        let s_range = parse_release_name("Show.S01E01-03.1080p.WEB-DL-GRP");
        assert_eq!(s_range.season, Some(1));
        assert_eq!(s_range.episodes, vec![1, 2, 3]);

        let nx_range = parse_release_name("Show.1x01-02.720p.HDTV-GRP");
        assert_eq!(nx_range.season, Some(1));
        assert_eq!(nx_range.episodes, vec![1, 2]);

        // Anime without ` - ` separator + v2 revision
        let anime = parse_release_name("[Judas] One Piece 1071v2 [1080p][DEADBEEF].mkv");
        assert_eq!(anime.release_group.as_deref(), Some("Judas"));
        assert_eq!(anime.absolute_episode, Some(1071));
        assert_eq!(anime.revision.version, 2);
    }

    #[test]
    fn avoids_false_anime_extra_and_handles_empty_parens_and_replacement_chars() {
        // Real movies / scene groups must not be flagged as anime extras
        let the_menu = parse_release_name("The Menu (2022).mkv");
        assert!(!the_menu.is_extra);
        assert_eq!(the_menu.title, "The Menu");
        assert_eq!(the_menu.year, Some(2022));

        let cm_group = parse_release_name("The.Son.2022.1080p.WEBRip.DD5.1.x264-CM.mkv");
        assert!(!cm_group.is_extra);
        assert_eq!(cm_group.release_group.as_deref(), Some("CM"));

        // Genuine anime extras still detected
        assert!(is_anime_extra_filename("[Group] Frieren - NCOP01 (BD 1080p).mkv"));
        assert!(is_anime_extra_filename("BD Menu.mkv"));
        assert!(is_anime_extra_filename("[Group] Show - Menu 01.mkv"));
        assert!(is_anime_extra_filename("PV01.mkv"));
        assert!(is_anime_extra_filename("CM01.mkv"));

        // Empty parentheses stripped cleanly from folder/file titles
        let empty_parens = parse_release_name("Greenland Migration ()");
        assert_eq!(empty_parens.title, "Greenland Migration");
        assert_eq!(empty_parens.year, None);

        // Corrupted UTF-8 replacement characters must never panic
        for s in [
            "Alien\u{FFFD} (1992)",
            "D\u{FFFD}j\u{FFFD} Vu (2006)",
            "L\u{FFFD}on The Professional (1994)",
        ] {
            let parsed = parse_release_name(s);
            assert!(!parsed.title.is_empty());
        }
    }

    #[test]
    fn hardens_audio_hdr_remux_languages_dates_and_episodes() {
        // Attached audio channels + no false positives on Flack / [12AC3F45]
        let aac = parse_release_name("Flack.S01E01.1080p.BluRay.x265.AAC5.1-QxR");
        assert_eq!(aac.audio_codec.as_deref(), Some("AAC"));
        assert_eq!(aac.audio_channels.as_deref(), Some("5.1"));

        let dd = parse_release_name("Show.2024.1080p.WEB-DL.DD5.1.H.264-GRP");
        assert_eq!(dd.audio_codec.as_deref(), Some("AC3"));
        assert_eq!(dd.audio_channels.as_deref(), Some("5.1"));

        let crc = parse_release_name("Anime.01.1080p.AAC.[12AC3F45].mkv");
        assert_eq!(crc.audio_codec.as_deref(), Some("AAC"));

        // Dotted daily dates must NOT become audio channels
        let daily = parse_release_name("Daily.Show.2022.03.15.1080p.WEB-DL-NTb");
        assert_eq!(daily.audio_channels, None);
        let daily2 = parse_release_name("Daily.Show.2025.10.15.1080p.WEB-DL-NTb");
        assert_eq!(daily2.audio_channels, None);

        // DV + HDR10+ preserves DV AND HDR10+; Remux keeps quality_source = BluRay + quality_modifier = REMUX
        let remux = parse_release_name(
            "Movie.2024.2160p.UHD.BluRay.REMUX.DV.HDR10+.TrueHD.Atmos.HEVC-FraMeSToR",
        );
        assert_eq!(remux.quality_source.as_deref(), Some("BluRay"));
        assert_eq!(remux.quality_modifier.as_deref(), Some("REMUX"));
        assert_eq!(remux.hdr_format.as_deref(), Some("DV HDR10+"));

        // Title safety: `The.Chi` not Chinese; `Cam.2018` BluRay not CAM; `Real.Steel` not REAL revision
        let chi = parse_release_name("The.Chi.S01E01.1080p.WEB-DL.x264-GRP");
        assert_eq!(chi.languages, vec!["English"]);

        let cam_movie = parse_release_name("Cam.2018.1080p.BluRay.x264-GRP");
        assert_eq!(cam_movie.quality_source.as_deref(), Some("BluRay"));

        let real_steel = parse_release_name("Real.Steel.2011.1080p.BluRay.x264-GRP");
        assert_eq!(real_steel.revision.real, 0);

        // Duplicate multi-episode + >10 episode range + 1984 title + Pattern 3 anime title strip
        let dup = parse_release_name("Show.S01E01.S01E02.1080p.WEB-DL-GRP");
        assert_eq!(dup.episodes, vec![1, 2]);

        let long_range = parse_release_name("Show.S01E01-E12.1080p.WEB-DL-GRP");
        assert_eq!(long_range.episodes, (1..=12).collect::<Vec<_>>());

        let m1984 = parse_release_name("1984.1984.1080p.BluRay.x264-GRP");
        assert_eq!(m1984.title, "1984");
        assert_eq!(m1984.year, Some(1984));

        let anime = parse_release_name("[Judas] One Piece 1071v2 [1080p][DEADBEEF].mkv");
        assert_eq!(anime.title, "One Piece");
    }

    #[test]
    fn yearless_titles_do_not_false_match_ambiguous_metadata_tokens() {
        let chi = parse_release_name("The Chi.mkv");
        assert_eq!(chi.languages, vec!["English"]);

        let real_steel = parse_release_name("Real Steel.mkv");
        assert_eq!(real_steel.revision.real, 0);
        assert!(!real_steel.revision.is_proper());

        let cam = parse_release_name("The Cam.mkv");
        assert_eq!(cam.quality_source, None);

        let web = parse_release_name("Web of Lies.mkv");
        assert_eq!(web.quality_source, None);
    }

    #[test]
    fn parses_pre_1920_years_and_rejects_impossible_air_dates() {
        let moon = parse_release_name("A Trip to the Moon (1902).mkv");
        assert_eq!(moon.year, Some(1902));
        assert_eq!(moon.title, "A Trip to the Moon");

        let intolerance = parse_release_name("Intolerance.1916.1080p.BluRay.x264-GRP.mkv");
        assert_eq!(intolerance.year, Some(1916));
        assert_eq!(intolerance.title, "Intolerance");

        assert_eq!(parse_release_name("Show.2024-02-31.1080p.WEB-DL.mkv").air_date, None);
        assert_eq!(parse_release_name("Show.2024-04-31.1080p.WEB-DL.mkv").air_date, None);
        assert_eq!(parse_release_name("Show.2023-02-29.1080p.WEB-DL.mkv").air_date, None);
        assert_eq!(
            parse_release_name("Show.2024-02-29.1080p.WEB-DL.mkv").air_date.as_deref(),
            Some("2024-02-29")
        );
    }
}
