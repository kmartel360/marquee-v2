use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::parser::ParsedRelease;

use super::SeaDexMatch;
use super::QualityTierConfig;
use super::scorer::{MatchedFormat, normalize_language_code_or_name};

/// Canonical Quality Group assignment for Simple Lifecycle Mode profiles.
///
/// Multi-tier Simple stages (such as `1080p WEB`, `4K WEB`, `720p`, `SD / HDTV`, and `Disc`)
/// share an equal effective rank so every allowed tier inside a Simple target stage satisfies
/// that stage's cutoff instead of staying permanently "cutoff unmet".
///
/// Note: For `movie` profiles, `Remux-2160p` and `Bluray-2160p` remain ungrouped because Movie
/// Simple Profiles expose `4K Blu-ray` and `4K Remux` as distinct upgrade stages.
pub fn simple_stage_group_for_tier(media_type: &str, tier_name: &str) -> Option<&'static str> {
    let is_tv = matches!(
        media_type.trim().to_ascii_lowercase().as_str(),
        "series" | "tv" | "anime"
    );
    let is_movie = media_type.trim().eq_ignore_ascii_case("movie");

    match tier_name.trim().to_ascii_lowercase().as_str() {
        "remux-2160p" | "bluray-2160p" if is_tv => Some("Bluray 2160p"),
        "webdl-2160p" | "webrip-2160p" => Some("WEB 2160p"),
        "remux-1080p" | "bluray-1080p" => Some("Bluray 1080p"),
        "webdl-1080p" | "webrip-1080p" => Some("WEB 1080p"),
        "bluray-720p" | "webdl-720p" | "webrip-720p" => {
            Some(if is_movie { "720p HD" } else { "WEB 720p" })
        }
        "hdtv-720p" => {
            if is_movie {
                Some("720p HD")
            } else if is_tv {
                Some("SD / HDTV")
            } else {
                None
            }
        }
        "sd" if is_tv => Some("SD / HDTV"),
        _ => None,
    }
}

/// Apply canonical Simple Lifecycle Mode stage groups to a list of quality tiers and
/// ensure sibling tiers within any enabled Simple stage are all marked `allowed`.
pub fn apply_simple_stage_groups(media_type: &str, qualities: &mut [QualityTierConfig]) {
    for tier in qualities.iter_mut() {
        tier.group = simple_stage_group_for_tier(media_type, &tier.name).map(str::to_string);
    }

    let allowed_groups: Vec<String> = qualities
        .iter()
        .filter(|t| t.allowed)
        .filter_map(|t| t.group.as_deref())
        .map(str::to_ascii_lowercase)
        .collect();

    if !allowed_groups.is_empty() {
        for tier in qualities.iter_mut() {
            if let Some(ref g) = tier.group
                && allowed_groups.iter().any(|ag| ag == &g.to_ascii_lowercase())
            {
                tier.allowed = true;
            }
        }
    }
}

/// Curated offline fallback seed used only before the first live community feed sync.
pub const FALLBACK_BAD_GROUPS: &[&str] = &[
    "YTS", "YIFY", "MeGusta", "PSA", "GalaxyRG", "Pahe", "BONE", "SYNCOPY", "aXXo", "BrRip",
    "EVO", "FGT", "ION10", "LAMA", "NAHOM", "RARBG", "STUTTERSHIT", "Tigole", "VXT", "x0r",
];

const TRUSTED_ANIME_WEB_GROUPS: &[&str] = &[
    "SubsPlease", "Erai-raws", "ASW", "EMBER", "VARYG", "Judas", "DKB", "Tsundere-Raws",
];

/// Plain-English profile preferences used when a QualityProfile runs in Simple Lifecycle Mode
/// (bypassing external TRaSH/Profilarr Custom Format score math).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct SimpleProfileConfig {
    /// When `true`, Simple Lifecycle Mode drives scoring and ignores external CF scores.
    /// When `false`, the full TRaSH Guides / Profilarr Custom Format scoring engine runs.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// `any` | `h264` | `h265` | `h264_only`
    #[serde(default = "default_codec")]
    pub codec: String,
    /// `english_prefer` | `english_only` | `original` | `any`
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_true")]
    pub prefer_hdr: bool,
    /// Block AV1 and Dolby Vision without HDR10 fallback (prevents playback/tint issues).
    #[serde(default = "default_true")]
    pub avoid_incompatible: bool,
    #[serde(default)]
    pub prefer_surround: bool,
    #[serde(default = "default_true")]
    pub block_junk: bool,
    #[serde(default = "default_true")]
    pub block_known_bad_groups: bool,
    #[serde(default)]
    pub avoid_groups: Vec<String>,
    #[serde(default)]
    pub prefer_groups: Vec<String>,
    /// Optional curated anime preset: `"subbed_fast"` | `"dual_audio"` | `"archival_bd"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anime_preset: Option<String>,
    /// Boost SeaDex-verified Best (+3000) / Alt (+1500) releases when AniList ID is linked.
    #[serde(default)]
    pub prefer_seadex: bool,
}

fn default_true() -> bool {
    true
}

fn default_codec() -> String {
    "any".to_string()
}

fn default_language() -> String {
    "english_prefer".to_string()
}

impl Default for SimpleProfileConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            codec: default_codec(),
            language: default_language(),
            prefer_hdr: true,
            avoid_incompatible: true,
            prefer_surround: false,
            block_junk: true,
            block_known_bad_groups: true,
            avoid_groups: Vec::new(),
            prefer_groups: Vec::new(),
            anime_preset: None,
            prefer_seadex: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AnimeSimplePreset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub recommended_cutoff: &'static str,
    pub config: SimpleProfileConfig,
}

impl SimpleProfileConfig {
    /// Curated zero-config Simple Lifecycle Mode preset for anime libraries.
    pub fn for_anime_preset(preset: &str) -> Option<Self> {
        match preset.trim().to_ascii_lowercase().as_str() {
            "subbed_fast" => Some(Self {
                enabled: true,
                codec: "any".to_string(),
                language: "any".to_string(),
                prefer_hdr: false,
                avoid_incompatible: true,
                prefer_surround: false,
                block_junk: true,
                block_known_bad_groups: true,
                avoid_groups: Vec::new(),
                prefer_groups: TRUSTED_ANIME_WEB_GROUPS
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect(),
                anime_preset: Some("subbed_fast".to_string()),
                prefer_seadex: false,
            }),
            "dual_audio" => Some(Self {
                enabled: true,
                codec: "any".to_string(),
                language: "any".to_string(),
                prefer_hdr: false,
                avoid_incompatible: true,
                prefer_surround: false,
                block_junk: true,
                block_known_bad_groups: true,
                avoid_groups: Vec::new(),
                prefer_groups: TRUSTED_ANIME_WEB_GROUPS
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect(),
                anime_preset: Some("dual_audio".to_string()),
                prefer_seadex: true,
            }),
            "archival_bd" => Some(Self {
                enabled: true,
                codec: "any".to_string(),
                language: "any".to_string(),
                prefer_hdr: false,
                avoid_incompatible: true,
                prefer_surround: false,
                block_junk: true,
                block_known_bad_groups: true,
                avoid_groups: Vec::new(),
                prefer_groups: Vec::new(),
                anime_preset: Some("archival_bd".to_string()),
                prefer_seadex: true,
            }),
            _ => None,
        }
    }

    /// Default mode for a profile when no explicit `SimpleProfileConfig` has been saved yet:
    /// enables Simple Lifecycle Mode for `simple` and fresh `custom` profiles, while preserving
    /// Custom Format scoring for synced (`profilarr`/`trash`), seeded (`builtin`), or CF-scored profiles.
    pub fn for_profile(source: &str, has_format_scores: bool) -> Self {
        let use_simple = source.eq_ignore_ascii_case("simple")
            || (source.eq_ignore_ascii_case("custom") && !has_format_scores);
        Self {
            enabled: use_simple,
            ..Self::default()
        }
    }
}

pub fn anime_simple_presets() -> Vec<AnimeSimplePreset> {
    vec![
        AnimeSimplePreset {
            id: "subbed_fast",
            name: "Anime — Subbed Fast (Weekly)",
            description: "Grabs trusted weekly simulcast groups (SubsPlease, Erai-raws, EMBER, Judas) immediately on air and blocks raw/low-quality uploads.",
            recommended_cutoff: "WEBDL-1080p",
            config: SimpleProfileConfig::for_anime_preset("subbed_fast").unwrap(),
        },
        AnimeSimplePreset {
            id: "dual_audio",
            name: "Anime — Subbed → Dual Audio Upgrade",
            description: "Grabs weekly subbed releases on air day, then automatically upgrades when a Dual Audio or Blu-ray release drops (+2000 Dual Audio boost).",
            recommended_cutoff: "Bluray-1080p",
            config: SimpleProfileConfig::for_anime_preset("dual_audio").unwrap(),
        },
        AnimeSimplePreset {
            id: "archival_bd",
            name: "Anime — Archival / SeaDex Best",
            description: "Prioritizes SeaDex-verified Best Blu-ray releases (+3000), 10-bit encodes, FLAC audio, and Uncensored cuts.",
            recommended_cutoff: "Bluray-1080p",
            config: SimpleProfileConfig::for_anime_preset("archival_bd").unwrap(),
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct BadGroupsFeed {
    /// `trash` | `dictionarry` | `both` | `custom`
    #[serde(default = "default_feed_source")]
    pub source: String,
    #[serde(default)]
    pub custom_url: Option<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub last_synced_at: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
}

fn default_feed_source() -> String {
    "trash".to_string()
}

impl Default for BadGroupsFeed {
    fn default() -> Self {
        Self {
            source: default_feed_source(),
            custom_url: None,
            groups: FALLBACK_BAD_GROUPS.iter().map(|s| (*s).to_string()).collect(),
            last_synced_at: None,
            last_error: None,
        }
    }
}

/// Evaluate plain-English Simple Lifecycle Mode rules against a parsed release.
pub fn evaluate_simple_rules(
    raw_title: &str,
    parsed: &ParsedRelease,
    cfg: &SimpleProfileConfig,
    community_bad_groups: &[String],
    original_language: Option<&str>,
    seadex_match: Option<&SeaDexMatch>,
) -> (i32, Vec<MatchedFormat>, Vec<String>) {
    let mut score = 0i32;
    let mut matched = Vec::new();
    let mut rejections = Vec::new();
    let upper = raw_title.to_ascii_uppercase();

    // 1. Video codec preference
    let codec = parsed
        .video_codec
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_h264 = codec.contains("264") || codec.contains("avc");
    let is_h265 = codec.contains("265") || codec.contains("hevc");
    let is_av1 = codec.contains("av1") || upper.contains(".AV1.") || upper.contains(" AV1 ");

    match cfg.codec.to_ascii_lowercase().as_str() {
        "h264_only" => {
            if is_h265 || is_av1 {
                rejections.push("Blocked: H.264 only (release is H.265/HEVC or AV1)".to_string());
            } else if is_h264 {
                score += 150;
                matched.push(MatchedFormat {
                    id: "simple:h264".to_string(),
                    name: "H.264".to_string(),
                    score: 150,
                });
            }
        }
        "h264" => {
            if is_h264 {
                score += 150;
                matched.push(MatchedFormat {
                    id: "simple:h264".to_string(),
                    name: "Prefer H.264".to_string(),
                    score: 150,
                });
            }
        }
        "h265" if is_h265 => {
            score += 150;
            matched.push(MatchedFormat {
                id: "simple:h265".to_string(),
                name: "Prefer H.265 / HEVC".to_string(),
                score: 150,
            });
        }
        _ => {}
    }

    // 2. Playback compatibility (AV1 & DV-only without HDR10 fallback)
    if cfg.avoid_incompatible {
        if is_av1 {
            rejections.push("Blocked: AV1 codec (compatibility protection)".to_string());
        }
        let hdr = parsed.hdr_format.as_deref().unwrap_or("").to_ascii_lowercase();
        let is_dv_only = (hdr.contains("dolby") || hdr == "dv") && !hdr.contains("hdr10");
        if is_dv_only {
            rejections.push(
                "Blocked: Dolby Vision without HDR10 fallback (compatibility protection)"
                    .to_string(),
            );
        }
    }

    // 3. HDR preference
    if cfg.prefer_hdr
        && let Some(hdr) = parsed.hdr_format.as_deref()
        && !hdr.trim().is_empty()
    {
        score += 200;
        matched.push(MatchedFormat {
            id: "simple:hdr".to_string(),
            name: hdr.to_string(),
            score: 200,
        });
    }

    // 4. Surround / Atmos preference
    if cfg.prefer_surround
        && let Some(audio) = parsed.audio_codec.as_deref()
    {
        let a_low = audio.to_ascii_lowercase();
        if a_low.contains("atmos")
            || a_low.contains("truehd")
            || a_low.contains("dts-hd")
            || a_low.contains("ddp")
            || a_low.contains("eac3")
        {
            score += 150;
            matched.push(MatchedFormat {
                id: "simple:surround".to_string(),
                name: audio.to_string(),
                score: 150,
            });
        }
    }

    // 5. Junk / hardcoded subs / 3D / raw disc images (token-boundary aware to avoid
    // blocking titles like "The.Isolation.2024...").
    if cfg.block_junk {
        let has_junk_tok = upper
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .any(|tok| {
                matches!(
                    tok,
                    "HC" | "KORSUB"
                        | "3D"
                        | "HSBS"
                        | "H-SBS"
                        | "HOU"
                        | "BR-DISK"
                        | "BRDISK"
                        | "BDMV"
                        | "BD25"
                        | "BD50"
                        | "DVD-R"
                        | "DVDR"
                        | "ISO"
                )
            });
        let has_iso_ext = upper.ends_with(".ISO");
        if has_junk_tok
            || has_iso_ext
            || parsed
                .quality_modifier
                .as_deref()
                .is_some_and(|m| m.eq_ignore_ascii_case("BRDISK"))
        {
            rejections.push(
                "Blocked: Hardcoded subtitles, 3D, or raw disc image (BR-DISK/ISO)".to_string(),
            );
        }
    }

    // 6. Language preference
    let is_dual_token = |l: &str| {
        matches!(
            l.to_ascii_lowercase().as_str(),
            "english" | "multi" | "dual" | "dual-audio" | "dual audio"
        )
    };
    let has_english = parsed.dual_audio || parsed.languages.iter().any(|l| is_dual_token(l));
    let has_foreign = parsed.languages.iter().any(|l| !is_dual_token(l));
    let has_dual_or_multi =
        parsed.dual_audio || parsed.languages.iter().any(|l| l.eq_ignore_ascii_case("Multi"));

    match cfg.language.to_ascii_lowercase().as_str() {
        "english_only" => {
            if has_foreign && !has_english {
                rejections.push(format!(
                    "Blocked: Non-English release ({})",
                    parsed.languages.join(", ")
                ));
            }
        }
        "english_prefer" => {
            if has_english || !has_foreign {
                score += 100;
                matched.push(MatchedFormat {
                    id: "simple:english_prefer".to_string(),
                    name: "Prefer English".to_string(),
                    score: 100,
                });
            }
        }
        "original" => {
            if has_dual_or_multi {
                score += 150;
                matched.push(MatchedFormat {
                    id: "simple:dual".to_string(),
                    name: "Dual / Multi Audio".to_string(),
                    score: 150,
                });
            } else if let Some(orig) = original_language.and_then(normalize_language_code_or_name)
                && parsed
                    .languages
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case(orig))
            {
                score += 150;
                matched.push(MatchedFormat {
                    id: "simple:original_lang".to_string(),
                    name: format!("Original Language ({orig})"),
                    score: 150,
                });
            }
        }
        _ => {}
    }

    // 7. Release Groups (Preferred overrides community bad-group block;
    // community bad-group blocklist applies to retail tiers SD-4K only so opt-in
    // CAM / Workprint / Telesync / Screener releases are not silently blocked).
    let is_pre_retail = parsed.quality_source.as_deref().is_some_and(|s| {
        s.eq_ignore_ascii_case("CAM") || s.eq_ignore_ascii_case("Telesync")
    });
    if let Some(group) = parsed
        .release_group
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let is_preferred = cfg
            .prefer_groups
            .iter()
            .any(|g| g.trim().eq_ignore_ascii_case(group));
        let is_explicit_avoid = cfg
            .avoid_groups
            .iter()
            .any(|g| g.trim().eq_ignore_ascii_case(group));
        let is_community_bad = !is_pre_retail
            && cfg.block_known_bad_groups
            && community_bad_groups
                .iter()
                .any(|g| g.trim().eq_ignore_ascii_case(group));

        if is_explicit_avoid {
            rejections.push(format!("Blocked release group: {group}"));
        } else if is_preferred {
            score += 300;
            matched.push(MatchedFormat {
                id: format!("simple:group:{group}"),
                name: format!("Favorite Group ({group})"),
                score: 300,
            });
        } else if is_community_bad {
            rejections.push(format!("Blocked low-quality release group ({group})"));
        }
    }

    // 7b. Prefer untouched WEB-DL over re-encoded WEBRip when both share a WEB quality group.
    if parsed
        .quality_source
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("WEB-DL"))
    {
        score += 50;
        matched.push(MatchedFormat {
            id: "simple:webdl".to_string(),
            name: "WEB-DL".to_string(),
            score: 50,
        });
    }

    // 8. Anime Simple Lifecycle Presets & Native SeaDex Scoring
    if let Some(preset) = cfg
        .anime_preset
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let has_raw_token = upper
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|tok| matches!(tok, "RAW" | "RAWS" | "NOSUB"));
        let is_raw_only = (has_raw_token || upper.contains("NO SUB"))
            && !upper.contains("ERAI-RAWS")
            && !upper.contains("TSUNDERE-RAWS");
        if is_raw_only {
            rejections.push("Blocked: Raw anime release without subtitles".to_string());
        }

        match preset.to_ascii_lowercase().as_str() {
            "subbed_fast" => {
                if parsed.bit_depth == Some(10) {
                    score += 100;
                    matched.push(MatchedFormat {
                        id: "simple:anime_10bit".to_string(),
                        name: "10-bit".to_string(),
                        score: 100,
                    });
                }
            }
            "dual_audio" => {
                if parsed.dual_audio {
                    score += 2000;
                    matched.push(MatchedFormat {
                        id: "simple:anime_dual_audio".to_string(),
                        name: "Anime Dual Audio".to_string(),
                        score: 2000,
                    });
                }
                if parsed.uncensored {
                    score += 150;
                    matched.push(MatchedFormat {
                        id: "simple:anime_uncensored".to_string(),
                        name: "Uncensored".to_string(),
                        score: 150,
                    });
                }
                if parsed.bit_depth == Some(10) {
                    score += 100;
                    matched.push(MatchedFormat {
                        id: "simple:anime_10bit".to_string(),
                        name: "10-bit".to_string(),
                        score: 100,
                    });
                }
            }
            "archival_bd" => {
                if parsed.bit_depth == Some(10) {
                    score += 250;
                    matched.push(MatchedFormat {
                        id: "simple:anime_10bit".to_string(),
                        name: "10-bit".to_string(),
                        score: 250,
                    });
                }
                if parsed.uncensored {
                    score += 200;
                    matched.push(MatchedFormat {
                        id: "simple:anime_uncensored".to_string(),
                        name: "Uncensored".to_string(),
                        score: 200,
                    });
                }
                if parsed.dual_audio {
                    score += 200;
                    matched.push(MatchedFormat {
                        id: "simple:anime_dual_audio".to_string(),
                        name: "Anime Dual Audio".to_string(),
                        score: 200,
                    });
                }
                if parsed
                    .audio_codec
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case("FLAC"))
                {
                    score += 150;
                    matched.push(MatchedFormat {
                        id: "simple:anime_flac".to_string(),
                        name: "FLAC Audio".to_string(),
                        score: 150,
                    });
                }
            }
            _ => {}
        }
    }

    let boost_seadex = cfg.prefer_seadex
        || cfg
            .anime_preset
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("archival_bd"));
    if boost_seadex && let Some(sd) = seadex_match {
        if sd.is_best {
            score += 3000;
            matched.push(MatchedFormat {
                id: "simple:seadex_best".to_string(),
                name: "SeaDex Best".to_string(),
                score: 3000,
            });
        } else {
            score += 1500;
            matched.push(MatchedFormat {
                id: "simple:seadex_alt".to_string(),
                name: "SeaDex Alt".to_string(),
                score: 1500,
            });
        }
    }

    (score, matched, rejections)
}
