use regex::{Regex, RegexBuilder};

use super::release_profiles::{ReleaseProfileRule, parse_regex_literal};
use super::{CustomFormat, FormatCondition};

#[derive(Debug, Clone)]
pub enum CompiledPattern {
    Regex(Regex),
    LiteralLower(String),
}

impl CompiledPattern {
    /// Compile a case-insensitive regex (with a 1 MiB compiled-size limit), falling back
    /// to lowercase literal substring matching when the regex is invalid or oversized.
    pub fn compile_case_insensitive(pattern: &str) -> Self {
        match RegexBuilder::new(pattern)
            .case_insensitive(true)
            .size_limit(1 << 20)
            .build()
        {
            Ok(re) => Self::Regex(re),
            Err(_) => Self::LiteralLower(pattern.to_ascii_lowercase()),
        }
    }

    pub fn is_match(&self, text: &str) -> bool {
        match self {
            Self::Regex(re) => re.is_match(text),
            Self::LiteralLower(lower) => text.to_ascii_lowercase().contains(lower),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionKind {
    ReleaseTitle,
    ReleaseGroup,
    Resolution,
    Source,
    QualityModifier,
    Hdr,
    AudioCodec,
    VideoCodec,
    Edition,
    Language,
    Size,
    IndexerFlag,
    Other(String),
}

impl ConditionKind {
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "release_title" | "releasetitlespecification" => Self::ReleaseTitle,
            "release_group" | "releasegroupspecification" => Self::ReleaseGroup,
            "resolution" | "resolutionspecification" => Self::Resolution,
            "source" | "sourcespecification" => Self::Source,
            "quality_modifier" | "qualitymodifierspecification" => Self::QualityModifier,
            "hdr" | "hdr_format" => Self::Hdr,
            "audio_codec" => Self::AudioCodec,
            "video_codec" => Self::VideoCodec,
            "edition" | "editionspecification" => Self::Edition,
            "language" | "languagespecification" => Self::Language,
            "size" | "sizespecification" => Self::Size,
            "indexer_flag" | "indexerflagspecification" => Self::IndexerFlag,
            other => Self::Other(other.to_string()),
        }
    }

    /// Grouping key used by Radarr/Sonarr v3 semantics to OR optional conditions within
    /// the same specification type and AND across different specification types.
    pub fn group_key(&self) -> &str {
        match self {
            Self::ReleaseTitle => "release_title",
            Self::ReleaseGroup => "release_group",
            Self::Resolution => "resolution",
            Self::Source => "source",
            Self::QualityModifier => "quality_modifier",
            Self::Hdr => "hdr",
            Self::AudioCodec => "audio_codec",
            Self::VideoCodec => "video_codec",
            Self::Edition => "edition",
            Self::Language => "language",
            Self::Size => "size",
            Self::IndexerFlag => "indexer_flag",
            Self::Other(other) => other.as_str(),
        }
    }

    pub fn is_source_like(&self) -> bool {
        matches!(self, Self::Source | Self::QualityModifier)
    }
}

#[derive(Debug, Clone)]
pub struct CompiledCondition {
    pub condition: FormatCondition,
    pub kind: ConditionKind,
    pub compiled_pattern: CompiledPattern,
}

impl CompiledCondition {
    pub fn compile(condition: FormatCondition) -> Self {
        let kind = ConditionKind::from_str_lossy(&condition.condition_type);
        let compiled_pattern = CompiledPattern::compile_case_insensitive(&condition.pattern);
        Self {
            condition,
            kind,
            compiled_pattern,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompiledCustomFormat {
    pub format: CustomFormat,
    pub conditions: Vec<CompiledCondition>,
}

impl CompiledCustomFormat {
    pub fn compile(format: CustomFormat) -> Self {
        let conditions = format
            .conditions
            .iter()
            .cloned()
            .map(CompiledCondition::compile)
            .collect();
        Self { format, conditions }
    }
}

#[derive(Debug, Clone)]
pub enum CompiledTerm {
    Empty,
    PlainLower(String),
    Regex(Option<Regex>),
}

impl CompiledTerm {
    pub fn compile(raw_term: &str) -> Self {
        let trimmed = raw_term.trim();
        if trimmed.is_empty() {
            return Self::Empty;
        }
        if let Some((pattern, case_sensitive)) = parse_regex_literal(trimmed) {
            let full = if case_sensitive {
                pattern.to_string()
            } else {
                format!("(?i){pattern}")
            };
            let compiled = RegexBuilder::new(&full).size_limit(1 << 20).build().ok();
            return Self::Regex(compiled);
        }
        Self::PlainLower(trimmed.to_lowercase())
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub fn is_match(&self, title: &str, title_lower: &str) -> bool {
        match self {
            Self::Empty => false,
            Self::PlainLower(needle) => title_lower.contains(needle),
            Self::Regex(re) => re.as_ref().is_some_and(|r| r.is_match(title)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompiledReleaseProfile {
    pub rule: ReleaseProfileRule,
    pub required: Vec<CompiledTerm>,
    pub ignored: Vec<CompiledTerm>,
}

impl CompiledReleaseProfile {
    pub fn compile(rule: ReleaseProfileRule) -> Self {
        let required = rule
            .required
            .iter()
            .map(|t| CompiledTerm::compile(t))
            .filter(|t| !t.is_empty())
            .collect();
        let ignored = rule
            .ignored
            .iter()
            .map(|t| CompiledTerm::compile(t))
            .filter(|t| !t.is_empty())
            .collect();
        Self {
            rule,
            required,
            ignored,
        }
    }
}

/// Pre-compiled ruleset of Custom Formats and Release Profiles.
///
/// Replaces v1's global `OnceLock` regex caches with an explicit value that services
/// compile when rules change and pass into scoring & release-profile evaluation.
#[derive(Debug, Clone, Default)]
pub struct CompiledRuleset {
    pub custom_formats: Vec<CompiledCustomFormat>,
    pub release_profiles: Vec<CompiledReleaseProfile>,
}

impl CompiledRuleset {
    pub fn compile(
        custom_formats: &[CustomFormat],
        release_profiles: &[ReleaseProfileRule],
    ) -> Self {
        Self {
            custom_formats: custom_formats
                .iter()
                .cloned()
                .map(CompiledCustomFormat::compile)
                .collect(),
            release_profiles: release_profiles
                .iter()
                .cloned()
                .map(CompiledReleaseProfile::compile)
                .collect(),
        }
    }

    pub fn from_custom_formats(custom_formats: &[CustomFormat]) -> Self {
        Self::compile(custom_formats, &[])
    }

    pub fn from_release_profiles(release_profiles: &[ReleaseProfileRule]) -> Self {
        Self::compile(&[], release_profiles)
    }
}
