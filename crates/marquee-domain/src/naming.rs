use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::parser::parse_release_name;

static RE_MULTI_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s{2,}").unwrap());
static RE_EMPTY_BRACKETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\s*\]|\(\s*\)|\{\s*\}").unwrap());
static RE_EMPTY_PREFIX_WRAPPER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{[A-Za-z0-9_-]+-\s*\}|\[[A-Za-z0-9_-]+-\s*\]").unwrap());
static RE_SEASON_EP_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)S\{Season(?::(0+))?\}E\{Episode(?::(0+))?\}").unwrap()
});
static RE_GENERIC_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([A-Za-z0-9 _:-]+)\}").unwrap());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ColonReplacement {
    Delete,
    Dash,
    SpaceDash,
    SpaceDashSpace,
    #[default]
    Smart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MultiEpisodeStyle {
    /// S01E01-02-03
    Extend,
    /// S01E01.S01E02
    Duplicate,
    /// S01E01E02E03
    Repeat,
    /// S01E01-E02-E03
    Scene,
    /// S01E01-03
    Range,
    /// S01E01-E03 (TRaSH / Plex / Jellyfin recommended)
    #[default]
    PrefixedRange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct MediaManagementConfig {
    // Naming toggles & sanitization
    pub rename_movies: bool,
    pub rename_episodes: bool,
    pub replace_illegal_characters: bool,
    pub colon_replacement: ColonReplacement,
    pub multi_episode_style: MultiEpisodeStyle,

    // Movie templates
    pub movie_folder_format: String,
    pub movie_file_format: String,

    // TV / Anime templates
    pub series_folder_format: String,
    pub season_folder_format: String,
    pub specials_folder_format: String,
    pub standard_episode_format: String,
    pub daily_episode_format: String,
    pub anime_episode_format: String,

    // File handling & import hygiene
    pub use_hardlinks: bool,
    pub import_extra_files: bool,
    pub extra_file_extensions: Vec<String>,
    pub recycle_bin_path: Option<String>,
    pub recycle_bin_cleanup_days: u32,
    pub use_ffprobe: bool,
    pub set_permissions: bool,
    pub chmod_folder: String,
    pub chmod_file: String,
    pub create_empty_folders: bool,
    pub delete_empty_folders: bool,
    pub minimum_free_space_mb: u64,
    pub unmonitor_deleted_media: bool,
    /// App-level Read-Only Safe Mode: blocks all disk writes, moves, renames, imports, and deletions.
    pub read_only_mode: bool,
}

impl Default for MediaManagementConfig {
    fn default() -> Self {
        Self::preset_trash()
    }
}

impl MediaManagementConfig {
    /// TRaSH Guides recommended Plex/Jellyfin-friendly defaults.
    pub fn preset_trash() -> Self {
        Self {
            rename_movies: true,
            rename_episodes: true,
            replace_illegal_characters: true,
            colon_replacement: ColonReplacement::Smart,
            multi_episode_style: MultiEpisodeStyle::PrefixedRange,
            movie_folder_format: "{Movie Title} ({Release Year}) {tmdb-{TmdbId}}".to_string(),
            movie_file_format: "{Movie Title} ({Release Year}) {edition-{Edition}} [{Quality Full}][{MediaInfo VideoDynamicRangeType}][{MediaInfo AudioCodec} {MediaInfo AudioChannels}][{MediaInfo VideoCodec}]-{Release Group}".to_string(),
            series_folder_format: "{Series Title} ({Series Year}) {tmdb-{TmdbId}}".to_string(),
            season_folder_format: "Season {Season:00}".to_string(),
            specials_folder_format: "Specials".to_string(),
            standard_episode_format: "{Series Title} - S{Season:00}E{Episode:00} - {Episode Title} [{Quality Full}][{MediaInfo VideoDynamicRangeType}][{MediaInfo AudioCodec} {MediaInfo AudioChannels}][{MediaInfo VideoCodec}]-{Release Group}".to_string(),
            daily_episode_format: "{Series Title} - {Air-Date} - {Episode Title} [{Quality Full}]-{Release Group}".to_string(),
            anime_episode_format: "{Series Title} - S{Season:00}E{Episode:00} - {Absolute:000} - {Episode Title} [{Quality Full}][{MediaInfo VideoCodec}]-{Release Group}".to_string(),
            use_hardlinks: true,
            import_extra_files: true,
            extra_file_extensions: vec![
                "srt".into(),
                "ass".into(),
                "ssa".into(),
                "sub".into(),
                "idx".into(),
                "vtt".into(),
                "nfo".into(),
            ],
            recycle_bin_path: None,
            recycle_bin_cleanup_days: 7,
            use_ffprobe: true,
            set_permissions: false,
            chmod_folder: "755".to_string(),
            chmod_file: "644".to_string(),
            create_empty_folders: false,
            delete_empty_folders: true,
            minimum_free_space_mb: 100,
            unmonitor_deleted_media: false,
            read_only_mode: false,
        }
    }

    /// Clean Plex standard naming.
    pub fn preset_plex() -> Self {
        Self {
            movie_folder_format: "{Movie Title} ({Release Year}) {tmdb-{TmdbId}}".to_string(),
            movie_file_format: "{Movie Title} ({Release Year}) {edition-{Edition}}".to_string(),
            series_folder_format: "{Series Title} ({Series Year}) {tmdb-{TmdbId}}".to_string(),
            season_folder_format: "Season {Season:00}".to_string(),
            specials_folder_format: "Specials".to_string(),
            standard_episode_format: "{Series Title} - S{Season:00}E{Episode:00} - {Episode Title}"
                .to_string(),
            daily_episode_format: "{Series Title} - {Air-Date} - {Episode Title}".to_string(),
            anime_episode_format:
                "{Series Title} - S{Season:00}E{Episode:00} - {Absolute:000} - {Episode Title}"
                    .to_string(),
            ..Self::preset_trash()
        }
    }

    /// Clean Jellyfin / Emby standard naming (uses `[tmdbid-...]` folder tags).
    pub fn preset_jellyfin() -> Self {
        Self {
            movie_folder_format: "{Movie Title} ({Release Year}) [tmdbid-{TmdbId}]".to_string(),
            movie_file_format:
                "{Movie Title} ({Release Year}) [{Quality Full}][{MediaInfo VideoCodec}]"
                    .to_string(),
            series_folder_format: "{Series Title} ({Series Year}) [tmdbid-{TmdbId}]".to_string(),
            season_folder_format: "Season {Season:00}".to_string(),
            specials_folder_format: "Season 00".to_string(),
            standard_episode_format:
                "{Series Title} S{Season:00}E{Episode:00} {Episode Title} [{Quality Full}]"
                    .to_string(),
            daily_episode_format: "{Series Title} {Air-Date} {Episode Title}".to_string(),
            anime_episode_format:
                "{Series Title} S{Season:00}E{Episode:00} - {Absolute:000} {Episode Title}"
                    .to_string(),
            ..Self::preset_trash()
        }
    }

    /// Normalize user-submitted config values before saving.
    pub fn normalize(&mut self) {
        self.movie_folder_format = self.movie_folder_format.trim().to_string();
        self.movie_file_format = self.movie_file_format.trim().to_string();
        self.series_folder_format = self.series_folder_format.trim().to_string();
        self.season_folder_format = self.season_folder_format.trim().to_string();
        self.specials_folder_format = self.specials_folder_format.trim().to_string();
        self.standard_episode_format = self.standard_episode_format.trim().to_string();
        self.daily_episode_format = self.daily_episode_format.trim().to_string();
        self.anime_episode_format = self.anime_episode_format.trim().to_string();

        self.extra_file_extensions = self
            .extra_file_extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        self.extra_file_extensions.sort();
        self.extra_file_extensions.dedup();

        self.recycle_bin_path = self
            .recycle_bin_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        self.chmod_folder = normalize_octal(&self.chmod_folder, "755");
        self.chmod_file = normalize_octal(&self.chmod_file, "644");
    }
}

fn normalize_octal(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if (3..=4).contains(&trimmed.len()) && trimmed.chars().all(|c| matches!(c, '0'..='7')) {
        trimmed.to_string()
    } else {
        fallback.to_string()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct NamingContext {
    // Common
    pub title: String,
    pub year: Option<i32>,
    pub tmdb_id: Option<i32>,
    pub tvdb_id: Option<i32>,
    pub imdb_id: Option<String>,
    pub edition: Option<String>,

    // TV / Anime
    pub season: Option<i32>,
    /// Primary episode number (or first episode of a multi-episode file).
    pub episode: Option<i32>,
    /// Additional episode numbers for multi-episode files (including primary or extra).
    pub episodes: Vec<i32>,
    pub absolute_episode: Option<i32>,
    pub episode_title: Option<String>,
    pub air_date: Option<String>,

    // Technical / Release metadata
    pub quality_source: Option<String>,
    pub resolution: Option<String>,
    pub video_codec: Option<String>,
    #[serde(default)]
    pub video_bit_depth: Option<u8>,
    pub hdr_format: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<String>,
    #[serde(default)]
    pub audio_languages: Vec<String>,
    pub release_group: Option<String>,
    pub custom_formats: Vec<String>,
    pub original_filename: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TokenDoc {
    pub token: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub example: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NamingPreviewSet {
    pub movie_folder: String,
    pub movie_file: String,
    pub series_folder: String,
    pub season_folder: String,
    pub specials_folder: String,
    pub standard_episode: String,
    pub multi_episode: String,
    pub daily_episode: String,
    pub anime_episode: String,
}

pub fn token_reference() -> Vec<TokenDoc> {
    vec![
        TokenDoc { token: "{Movie Title}", category: "movie", description: "Movie title", example: "Dune - Part Two" },
        TokenDoc { token: "{Movie CleanTitle}", category: "movie", description: "Movie title without punctuation", example: "Dune Part Two" },
        TokenDoc { token: "{Movie TitleThe}", category: "movie", description: "Movie title with leading article moved", example: "Matrix, The" },
        TokenDoc { token: "{Release Year}", category: "movie", description: "Release year", example: "2024" },
        TokenDoc { token: "{Edition}", category: "movie", description: "Movie edition tag", example: "Director's Cut" },
        TokenDoc { token: "{edition-{Edition}}", category: "movie", description: "Plex/Jellyfin edition block (omitted if empty)", example: "{edition-IMAX}" },
        TokenDoc { token: "{tmdb-{TmdbId}}", category: "common", description: "Plex TMDB ID block (omitted if empty)", example: "{tmdb-693134}" },
        TokenDoc { token: "{imdb-{ImdbId}}", category: "common", description: "Plex IMDb ID block (omitted if empty)", example: "{imdb-tt15239678}" },
        TokenDoc { token: "{tvdb-{TvdbId}}", category: "tv", description: "Plex TVDB ID block (omitted if empty)", example: "{tvdb-81189}" },
        TokenDoc { token: "{Series Title}", category: "tv", description: "Series title", example: "Breaking Bad" },
        TokenDoc { token: "{Series Year}", category: "tv", description: "Series premiere year", example: "2008" },
        TokenDoc { token: "{Season:00}", category: "tv", description: "Zero-padded season number", example: "01" },
        TokenDoc { token: "{Episode:00}", category: "tv", description: "Zero-padded episode number", example: "05" },
        TokenDoc { token: "{Absolute:000}", category: "tv", description: "Zero-padded anime absolute number", example: "012" },
        TokenDoc { token: "{Episode Title}", category: "tv", description: "Episode title", example: "Ozymandias" },
        TokenDoc { token: "{Air-Date}", category: "tv", description: "Episode air date (YYYY-MM-DD)", example: "2013-09-15" },
        TokenDoc { token: "{Quality Full}", category: "media", description: "Quality source + resolution", example: "Bluray-2160p Remux" },
        TokenDoc { token: "{MediaInfo VideoDynamicRangeType}", category: "media", description: "HDR/DV format (DV, HDR10, HDR10+)", example: "DV HDR10" },
        TokenDoc { token: "{MediaInfo AudioCodec}", category: "media", description: "Audio codec", example: "TrueHD Atmos" },
        TokenDoc { token: "{MediaInfo AudioChannels}", category: "media", description: "Audio channel layout", example: "7.1" },
        TokenDoc { token: "{MediaInfo VideoCodec}", category: "media", description: "Video codec", example: "HEVC" },
        TokenDoc { token: "{Release Group}", category: "media", description: "Release group name", example: "FraMeSToR" },
        TokenDoc { token: "{Custom Formats}", category: "media", description: "Matched Custom Formats marked for renaming", example: "IMAX Enhanced" },
        TokenDoc { token: "{Original Title}", category: "media", description: "Original release/file stem (without extension)", example: "Dune.Part.Two.2024.2160p.UHD.BluRay.REMUX" },
        TokenDoc { token: "{Original Filename}", category: "media", description: "Original release/file name (with extension)", example: "Dune.Part.Two.2024.2160p.UHD.BluRay.REMUX.mkv" },
    ]
}

/// Render a movie folder name (single path segment).
pub fn render_movie_folder(config: &MediaManagementConfig, ctx: &NamingContext) -> String {
    let rendered = render_template(&config.movie_folder_format, config, ctx);
    let sanitized = sanitize_segment(&rendered, config);
    if sanitized.is_empty() {
        fallback_title_year(&ctx.title, ctx.year, config)
    } else {
        sanitized
    }
}

/// Render a movie file name (including `.ext`).
pub fn render_movie_filename(
    config: &MediaManagementConfig,
    ctx: &NamingContext,
    extension: &str,
) -> String {
    let ext = extension.trim_start_matches('.');
    let stem = if config.rename_movies {
        let rendered = render_template(&config.movie_file_format, config, ctx);
        let sanitized = sanitize_segment(&rendered, config);
        if sanitized.is_empty() {
            fallback_title_year(&ctx.title, ctx.year, config)
        } else {
            sanitized
        }
    } else {
        ctx.original_filename
            .as_deref()
            .and_then(|f| std::path::Path::new(f).file_stem().and_then(|s| s.to_str()))
            .map(|s| sanitize_segment(s, config))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback_title_year(&ctx.title, ctx.year, config))
    };

    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

/// Render a series root folder name.
pub fn render_series_folder(config: &MediaManagementConfig, ctx: &NamingContext) -> String {
    let rendered = render_template(&config.series_folder_format, config, ctx);
    let sanitized = sanitize_segment(&rendered, config);
    if sanitized.is_empty() {
        fallback_title_year(&ctx.title, ctx.year, config)
    } else {
        sanitized
    }
}

/// Render a season subfolder name (handles Season 0 -> Specials).
pub fn render_season_folder(config: &MediaManagementConfig, season_number: i32) -> String {
    let template = if season_number == 0 {
        &config.specials_folder_format
    } else {
        &config.season_folder_format
    };
    let ctx = NamingContext {
        season: Some(season_number),
        ..Default::default()
    };
    let rendered = render_template(template, config, &ctx);
    let sanitized = sanitize_segment(&rendered, config);
    if sanitized.is_empty() {
        if season_number == 0 {
            "Specials".to_string()
        } else {
            format!("Season {:02}", season_number)
        }
    } else {
        sanitized
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeFormatKind {
    Standard,
    Daily,
    Anime,
}

/// Render an episode filename (including `.ext`).
pub fn render_episode_filename(
    config: &MediaManagementConfig,
    ctx: &NamingContext,
    kind: EpisodeFormatKind,
    extension: &str,
) -> String {
    let ext = extension.trim_start_matches('.');
    let stem = if config.rename_episodes {
        let template = match kind {
            EpisodeFormatKind::Standard => &config.standard_episode_format,
            EpisodeFormatKind::Daily => &config.daily_episode_format,
            EpisodeFormatKind::Anime => &config.anime_episode_format,
        };
        let rendered = render_template(template, config, ctx);
        let sanitized = sanitize_segment(&rendered, config);
        if sanitized.is_empty() {
            fallback_episode_name(ctx, config)
        } else {
            sanitized
        }
    } else {
        ctx.original_filename
            .as_deref()
            .and_then(|f| std::path::Path::new(f).file_stem().and_then(|s| s.to_str()))
            .map(|s| sanitize_segment(s, config))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback_episode_name(ctx, config))
    };

    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

/// Generate live previews for all templates using realistic sample fixtures.
pub fn generate_previews(config: &MediaManagementConfig) -> NamingPreviewSet {
    let movie_ctx = NamingContext {
        title: "Dune: Part Two".to_string(),
        year: Some(2024),
        tmdb_id: Some(693134),
        imdb_id: Some("tt15239678".to_string()),
        edition: Some("IMAX".to_string()),
        quality_source: Some("REMUX".to_string()),
        resolution: Some("2160p".to_string()),
        video_codec: Some("HEVC".to_string()),
        hdr_format: Some("DV HDR10".to_string()),
        audio_codec: Some("TrueHD Atmos".to_string()),
        audio_channels: Some("7.1".to_string()),
        release_group: Some("FraMeSToR".to_string()),
        custom_formats: vec!["IMAX Enhanced".to_string()],
        original_filename: Some("Dune.Part.Two.2024.2160p.UHD.BluRay.REMUX.mkv".to_string()),
        ..Default::default()
    };

    let tv_ctx = NamingContext {
        title: "Breaking Bad".to_string(),
        year: Some(2008),
        tmdb_id: Some(1396),
        tvdb_id: Some(81189),
        imdb_id: Some("tt0903747".to_string()),
        season: Some(5),
        episode: Some(14),
        episodes: vec![14],
        episode_title: Some("Ozymandias".to_string()),
        air_date: Some("2013-09-15".to_string()),
        quality_source: Some("BluRay".to_string()),
        resolution: Some("1080p".to_string()),
        video_codec: Some("HEVC".to_string()),
        hdr_format: None,
        audio_codec: Some("DTS-HD MA".to_string()),
        audio_channels: Some("5.1".to_string()),
        release_group: Some("NTb".to_string()),
        original_filename: Some("Breaking.Bad.S05E14.1080p.BluRay.mkv".to_string()),
        ..Default::default()
    };

    let multi_ctx = NamingContext {
        episode: Some(1),
        episodes: vec![1, 2],
        episode_title: Some("Pilot (Part 1 & 2)".to_string()),
        season: Some(1),
        ..tv_ctx.clone()
    };

    let daily_ctx = NamingContext {
        title: "The Daily Show".to_string(),
        year: Some(1996),
        tmdb_id: Some(2224),
        season: Some(29),
        episode: Some(42),
        episode_title: Some("Guest Interview".to_string()),
        air_date: Some("2024-05-14".to_string()),
        quality_source: Some("WEB-DL".to_string()),
        resolution: Some("1080p".to_string()),
        release_group: Some("NTb".to_string()),
        ..Default::default()
    };

    let anime_ctx = NamingContext {
        title: "Frieren: Beyond Journey's End".to_string(),
        year: Some(2023),
        tmdb_id: Some(209867),
        season: Some(1),
        episode: Some(12),
        episodes: vec![12],
        absolute_episode: Some(12),
        episode_title: Some("A Real Hero".to_string()),
        quality_source: Some("WEB-DL".to_string()),
        resolution: Some("1080p".to_string()),
        video_codec: Some("HEVC".to_string()),
        release_group: Some("SubsPlease".to_string()),
        ..Default::default()
    };

    NamingPreviewSet {
        movie_folder: render_movie_folder(config, &movie_ctx),
        movie_file: render_movie_filename(config, &movie_ctx, "mkv"),
        series_folder: render_series_folder(config, &tv_ctx),
        season_folder: render_season_folder(config, 1),
        specials_folder: render_season_folder(config, 0),
        standard_episode: render_episode_filename(
            config,
            &tv_ctx,
            EpisodeFormatKind::Standard,
            "mkv",
        ),
        multi_episode: render_episode_filename(
            config,
            &multi_ctx,
            EpisodeFormatKind::Standard,
            "mkv",
        ),
        daily_episode: render_episode_filename(
            config,
            &daily_ctx,
            EpisodeFormatKind::Daily,
            "mkv",
        ),
        anime_episode: render_episode_filename(
            config,
            &anime_ctx,
            EpisodeFormatKind::Anime,
            "mkv",
        ),
    }
}

/// Core template expander.
pub fn render_template(
    template: &str,
    config: &MediaManagementConfig,
    ctx: &NamingContext,
) -> String {
    let mut out = template.to_string();

    // 1. Handle combined S{Season:00}E{Episode:00} for multi-episode formatting.
    let ep_list = normalized_episodes(ctx);
    if let Some(season) = ctx.season
        && !ep_list.is_empty()
    {
        out = RE_SEASON_EP_TOKEN
            .replace_all(&out, |caps: &regex::Captures| {
                let s_width = caps.get(1).map(|m| m.as_str().len()).unwrap_or(1);
                let e_width = caps.get(2).map(|m| m.as_str().len()).unwrap_or(1);
                format_season_episodes(
                    season,
                    &ep_list,
                    s_width,
                    e_width,
                    config.multi_episode_style,
                )
            })
            .into_owned();
    }

    // 2. Build token map (case-insensitive lookup).
    let tokens = build_token_map(ctx);

    // 3. Expand inner tokens (run up to 2 passes to handle nested wrappers like `{edition-{Edition}}`).
    for _ in 0..2 {
        let next = RE_GENERIC_TOKEN
            .replace_all(&out, |caps: &regex::Captures| {
                let raw = caps[1].trim();
                let key = raw.to_ascii_lowercase();
                if let Some(val) = tokens.get(&key) {
                    return val.clone();
                }

                // Handle padded numeric tokens like `Season:00`, `Episode:00`, `Absolute:000`
                if let Some((name, pad)) = key.split_once(':') {
                    let width = pad.len();
                    let num = match name.trim() {
                        "season" => ctx.season,
                        "episode" => ctx.episode.or_else(|| ep_list.first().copied()),
                        "absolute" => ctx.absolute_episode,
                        _ => None,
                    };
                    if let Some(n) = num {
                        return format!("{n:0>width$}");
                    }
                    return String::new();
                }

                // Preserve Plex/Jellyfin literal tag wrappers like `{tmdb-693134}` or `{edition-IMAX}`
                if raw.contains('-') {
                    return format!("{{{raw}}}");
                }

                String::new()
            })
            .into_owned();
        if next == out {
            break;
        }
        out = next;
    }

    // 4. Clean up empty wrappers: `{edition-}`, `{tmdb-}`, `[tmdbid-]`, `[]`, `()`, `{}`.
    out = RE_EMPTY_PREFIX_WRAPPER.replace_all(&out, "").into_owned();
    for _ in 0..3 {
        let cleaned = RE_EMPTY_BRACKETS.replace_all(&out, "").into_owned();
        if cleaned == out {
            break;
        }
        out = cleaned;
    }

    // 5. Collapse whitespace & trim dangling separators like trailing `-` when Release Group is empty.
    out = RE_MULTI_SPACE.replace_all(&out, " ").into_owned();
    out = out.trim().to_string();
    while out.ends_with('-') || out.ends_with('.') {
        // Keep trailing dot only if it's part of something meaningful; filenames shouldn't end with `-` or `.`
        out = out.trim_end_matches(['-', '.', ' ']).to_string();
    }
    while out.starts_with('-') {
        out = out.trim_start_matches(['-', ' ']).to_string();
    }
    // Fix ` - - ` artifacts when an optional middle token (like Episode Title) is missing.
    while out.contains(" - - ") {
        out = out.replace(" - - ", " - ");
    }

    out
}

fn normalized_episodes(ctx: &NamingContext) -> Vec<i32> {
    let mut eps = ctx.episodes.clone();
    if let Some(ep) = ctx.episode
        && !eps.contains(&ep)
    {
        eps.push(ep);
    }
    eps.sort_unstable();
    eps.dedup();
    eps
}

fn format_season_episodes(
    season: i32,
    episodes: &[i32],
    s_width: usize,
    e_width: usize,
    style: MultiEpisodeStyle,
) -> String {
    let s = format!("{season:0>s_width$}");
    if episodes.len() <= 1 {
        let e = format!("{:0>e_width$}", episodes[0]);
        return format!("S{s}E{e}");
    }

    let first = format!("{:0>e_width$}", episodes[0]);
    let last = format!("{:0>e_width$}", episodes[episodes.len() - 1]);

    match style {
        MultiEpisodeStyle::PrefixedRange => format!("S{s}E{first}-E{last}"),
        MultiEpisodeStyle::Range => format!("S{s}E{first}-{last}"),
        MultiEpisodeStyle::Extend => {
            let mut out = format!("S{s}E{first}");
            for ep in &episodes[1..] {
                out.push_str(&format!("-{:0>e_width$}", ep));
            }
            out
        }
        MultiEpisodeStyle::Scene => {
            let mut out = format!("S{s}E{first}");
            for ep in &episodes[1..] {
                out.push_str(&format!("-E{:0>e_width$}", ep));
            }
            out
        }
        MultiEpisodeStyle::Repeat => {
            let mut out = format!("S{s}");
            for ep in episodes {
                out.push_str(&format!("E{:0>e_width$}", ep));
            }
            out
        }
        MultiEpisodeStyle::Duplicate => episodes
            .iter()
            .map(|ep| format!("S{s}E{:0>e_width$}", ep))
            .collect::<Vec<_>>()
            .join("."),
    }
}

fn build_token_map(ctx: &NamingContext) -> HashMap<String, String> {
    let mut map = HashMap::new();

    let clean_title = make_clean_title(&ctx.title);
    let title_the = make_title_the(&ctx.title);
    let year_str = ctx.year.map(|y| y.to_string()).unwrap_or_default();
    let quality_full =
        format_quality_full(ctx.quality_source.as_deref(), ctx.resolution.as_deref());
    let hdr_type = ctx.hdr_format.clone().unwrap_or_default();
    let hdr_basic = if hdr_type.is_empty() {
        String::new()
    } else {
        "HDR".to_string()
    };
    let ep_title = ctx.episode_title.clone().unwrap_or_default();
    let ep_clean = make_clean_title(&ep_title);
    let orig_name = ctx.original_filename.clone().unwrap_or_default();
    let orig_stem = std::path::Path::new(&orig_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&orig_name)
        .to_string();

    let entries: &[(&str, String)] = &[
        // Movie
        ("movie title", ctx.title.clone()),
        ("movie cleantitle", clean_title.clone()),
        ("movie titlethe", title_the.clone()),
        ("release year", year_str.clone()),
        ("edition", ctx.edition.clone().unwrap_or_default()),
        // Series / TV
        ("series title", ctx.title.clone()),
        ("series cleantitle", clean_title),
        ("series titlethe", title_the),
        ("series year", year_str),
        ("episode title", ep_title),
        ("episode cleantitle", ep_clean),
        ("air-date", ctx.air_date.clone().unwrap_or_default()),
        ("season", ctx.season.map(|s| s.to_string()).unwrap_or_default()),
        (
            "episode",
            ctx.episode.map(|e| e.to_string()).unwrap_or_default(),
        ),
        (
            "absolute",
            ctx.absolute_episode
                .map(|a| a.to_string())
                .unwrap_or_default(),
        ),
        // External IDs
        (
            "tmdbid",
            ctx.tmdb_id.map(|id| id.to_string()).unwrap_or_default(),
        ),
        (
            "tvdbid",
            ctx.tvdb_id.map(|id| id.to_string()).unwrap_or_default(),
        ),
        ("imdbid", ctx.imdb_id.clone().unwrap_or_default()),
        // Quality & MediaInfo
        ("quality full", quality_full.clone()),
        ("quality title", quality_full),
        (
            "quality proper",
            parse_release_name(&orig_name)
                .revision
                .label()
                .unwrap_or("")
                .to_string(),
        ),
        (
            "mediainfo videocodec",
            ctx.video_codec.clone().unwrap_or_default(),
        ),
        (
            "mediainfo videobitdepth",
            ctx.video_bit_depth
                .map(|b| b.to_string())
                .unwrap_or_default(),
        ),
        ("mediainfo videodynamicrange", hdr_basic),
        ("mediainfo videodynamicrangetype", hdr_type),
        (
            "mediainfo audiocodec",
            ctx.audio_codec.clone().unwrap_or_default(),
        ),
        (
            "mediainfo audiochannels",
            ctx.audio_channels.clone().unwrap_or_default(),
        ),
        (
            "mediainfo audiolanguages",
            ctx.audio_languages
                .iter()
                .map(|l| l.trim().to_ascii_uppercase())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("+"),
        ),
        (
            "mediainfo simple",
            [
                ctx.video_codec.as_deref().unwrap_or(""),
                ctx.audio_codec.as_deref().unwrap_or(""),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        ),
        (
            "mediainfo full",
            [
                ctx.video_codec.as_deref().unwrap_or("").to_string(),
                ctx.video_bit_depth
                    .map(|b| format!("{b}bit"))
                    .unwrap_or_default(),
                ctx.hdr_format.as_deref().unwrap_or("").to_string(),
                ctx.audio_codec.as_deref().unwrap_or("").to_string(),
                ctx.audio_channels.as_deref().unwrap_or("").to_string(),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        ),
        ("release group", ctx.release_group.clone().unwrap_or_default()),
        ("custom formats", ctx.custom_formats.join(" ")),
        ("original title", orig_stem),
        ("original filename", orig_name),
    ];

    for (k, v) in entries {
        map.insert((*k).to_string(), v.clone());
    }
    map
}

fn format_quality_full(source: Option<&str>, resolution: Option<&str>) -> String {
    match (source, resolution) {
        (Some(src), Some(res)) if src.eq_ignore_ascii_case("REMUX") => {
            format!("Remux-{res}")
        }
        (Some(src), Some(res)) => format!("{src}-{res}"),
        (Some(src), None) => src.to_string(),
        (None, Some(res)) => res.to_string(),
        (None, None) => String::new(),
    }
}

fn make_clean_title(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect();
    RE_MULTI_SPACE
        .replace_all(cleaned.trim(), " ")
        .into_owned()
}

fn make_title_the(title: &str) -> String {
    let trimmed = title.trim();
    for article in ["The ", "An ", "A "] {
        if let Some(rest) = trimmed.strip_prefix(article) {
            return format!("{}, {}", rest.trim(), article.trim());
        }
    }
    trimmed.to_string()
}

/// Sanitize a single directory or filename segment for safe cross-platform SMB/Windows/Linux use.
pub fn sanitize_segment(raw: &str, config: &MediaManagementConfig) -> String {
    let mut s = raw.trim().to_string();

    // Always strip path separators & NUL to guarantee single path segment safety.
    s = s.replace(['/', '\\', '\0'], " ");

    if config.replace_illegal_characters {
        s = replace_colons(&s, config.colon_replacement);
        // Remove remaining Windows/SMB illegal chars: < > " | ? * and ASCII control chars.
        s = s
            .chars()
            .filter(|&c| {
                !matches!(c, '<' | '>' | '"' | '|' | '?' | '*') && !c.is_control()
            })
            .collect();
    } else {
        s = s.chars().filter(|&c| !c.is_control()).collect();
    }

    s = RE_MULTI_SPACE.replace_all(&s, " ").into_owned();
    // Trim leading/trailing spaces and trailing dots (Windows/SMB forbids trailing dots/spaces).
    s = s.trim().trim_end_matches(['.', ' ']).to_string();

    // Cap segment byte length to <= 220 bytes on a UTF-8 char boundary so extensions,
    // disambiguation suffixes, sidecar extensions, and recycle prefixes stay <= 255 bytes.
    const MAX_SEGMENT_BYTES: usize = 220;
    if s.len() > MAX_SEGMENT_BYTES {
        let mut end = MAX_SEGMENT_BYTES;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s = s.trim_end_matches(['.', ' ']).to_string();
    }

    // Guard against `.` / `..` and Windows reserved device names.
    if s == "." || s == ".." {
        return String::new();
    }
    if is_windows_reserved_name(&s) {
        s.push('_');
    }

    s
}

fn replace_colons(input: &str, mode: ColonReplacement) -> String {
    if !input.contains(':') {
        return input.to_string();
    }
    match mode {
        ColonReplacement::Delete => input.replace(':', ""),
        ColonReplacement::Dash => input.replace(':', "-"),
        ColonReplacement::SpaceDash => input.replace(": ", " -").replace(':', " -"),
        ColonReplacement::SpaceDashSpace => input.replace(": ", " - ").replace(':', " - "),
        ColonReplacement::Smart => {
            // TRaSH / Sonarr / Radarr "Smart Replace":
            // "Title: Subtitle" -> "Title - Subtitle"
            // "12:30" or "S:T" -> "12-30"
            input.replace(": ", " - ").replace(':', "-")
        }
    }
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn fallback_title_year(title: &str, year: Option<i32>, config: &MediaManagementConfig) -> String {
    let raw = match year {
        Some(y) => format!("{title} ({y})"),
        None => title.to_string(),
    };
    let clean = sanitize_segment(&raw, config);
    if clean.is_empty() {
        "Untitled".to_string()
    } else {
        clean
    }
}

fn fallback_episode_name(ctx: &NamingContext, config: &MediaManagementConfig) -> String {
    let raw = match (ctx.season, ctx.episode) {
        (Some(s), Some(e)) => format!("{} - S{s:02}E{e:02}", ctx.title),
        _ => ctx.title.clone(),
    };
    let clean = sanitize_segment(&raw, config);
    if clean.is_empty() {
        "Episode".to_string()
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_trash_movie_with_smart_colon_and_omits_empty_tokens() {
        let cfg = MediaManagementConfig::preset_trash();
        let ctx = NamingContext {
            title: "Dune: Part Two".into(),
            year: Some(2024),
            tmdb_id: Some(693134),
            edition: None, // Should omit `{edition-}` cleanly
            quality_source: Some("REMUX".into()),
            resolution: Some("2160p".into()),
            video_codec: Some("HEVC".into()),
            hdr_format: Some("DV HDR10".into()),
            audio_codec: Some("TrueHD Atmos".into()),
            audio_channels: Some("7.1".into()),
            release_group: Some("FraMeSToR".into()),
            ..Default::default()
        };

        assert_eq!(
            render_movie_folder(&cfg, &ctx),
            "Dune - Part Two (2024) {tmdb-693134}"
        );
        assert_eq!(
            render_movie_filename(&cfg, &ctx, "mkv"),
            "Dune - Part Two (2024) [Remux-2160p][DV HDR10][TrueHD Atmos 7.1][HEVC]-FraMeSToR.mkv"
        );
    }

    #[test]
    fn omits_empty_release_group_and_empty_brackets() {
        let cfg = MediaManagementConfig::preset_trash();
        let ctx = NamingContext {
            title: "Inception".into(),
            year: Some(2010),
            quality_source: Some("BluRay".into()),
            resolution: Some("1080p".into()),
            ..Default::default()
        };

        assert_eq!(
            render_movie_filename(&cfg, &ctx, "mkv"),
            "Inception (2010) [BluRay-1080p].mkv"
        );
    }

    #[test]
    fn formats_multi_episode_styles() {
        let mut cfg = MediaManagementConfig::preset_plex();
        let ctx = NamingContext {
            title: "Breaking Bad".into(),
            season: Some(1),
            episode: Some(1),
            episodes: vec![1, 2, 3],
            episode_title: Some("Pilot".into()),
            ..Default::default()
        };

        cfg.multi_episode_style = MultiEpisodeStyle::PrefixedRange;
        assert_eq!(
            render_episode_filename(&cfg, &ctx, EpisodeFormatKind::Standard, "mkv"),
            "Breaking Bad - S01E01-E03 - Pilot.mkv"
        );

        cfg.multi_episode_style = MultiEpisodeStyle::Range;
        assert_eq!(
            render_episode_filename(&cfg, &ctx, EpisodeFormatKind::Standard, "mkv"),
            "Breaking Bad - S01E01-03 - Pilot.mkv"
        );

        cfg.multi_episode_style = MultiEpisodeStyle::Repeat;
        assert_eq!(
            render_episode_filename(&cfg, &ctx, EpisodeFormatKind::Standard, "mkv"),
            "Breaking Bad - S01E01E02E03 - Pilot.mkv"
        );

        cfg.multi_episode_style = MultiEpisodeStyle::Scene;
        assert_eq!(
            render_episode_filename(&cfg, &ctx, EpisodeFormatKind::Standard, "mkv"),
            "Breaking Bad - S01E01-E02-E03 - Pilot.mkv"
        );
    }

    #[test]
    fn sanitizes_illegal_characters_and_colon_modes() {
        let mut cfg = MediaManagementConfig::preset_trash();
        assert_eq!(
            sanitize_segment("What If...?: Part 1* <HD>", &cfg),
            "What If... - Part 1 HD"
        );

        cfg.colon_replacement = ColonReplacement::Delete;
        assert_eq!(sanitize_segment("Dune: Part Two", &cfg), "Dune Part Two");

        cfg.colon_replacement = ColonReplacement::Dash;
        assert_eq!(sanitize_segment("12:30", &cfg), "12-30");

        assert_eq!(sanitize_segment("CON", &cfg), "CON_");
        assert_eq!(sanitize_segment("..", &cfg), "");
    }

    #[test]
    fn renders_season_and_specials_folders() {
        let cfg = MediaManagementConfig::preset_trash();
        assert_eq!(render_season_folder(&cfg, 1), "Season 01");
        assert_eq!(render_season_folder(&cfg, 12), "Season 12");
        assert_eq!(render_season_folder(&cfg, 0), "Specials");
    }

    #[test]
    fn generates_complete_preview_set() {
        let cfg = MediaManagementConfig::preset_trash();
        let p = generate_previews(&cfg);
        assert!(p.movie_folder.contains("Dune - Part Two (2024)"));
        assert!(p.movie_file.ends_with(".mkv"));
        assert!(p.multi_episode.contains("S01E01-E02"));
        assert!(p.daily_episode.contains("2024-05-14"));
        assert!(p.anime_episode.contains("012"));
    }
}
