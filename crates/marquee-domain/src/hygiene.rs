use std::path::Path;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::parser::is_video_file;

pub fn default_blocked_extensions() -> Vec<String> {
    [
        ".lnk", ".exe", ".scr", ".bat", ".cmd", ".com", ".pif", ".vbs", ".vbe", ".js", ".jse",
        ".msi", ".msp", ".ps1", ".hta", ".arj", ".zipx", ".url", ".wsf", ".wsh", ".reg", ".dll",
        ".jar", ".cpl", ".inf", ".dmg", ".pkg",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct HygienePolicy {
    pub blocked_extensions: Vec<String>,
    pub block_no_video_torrents: bool,
}

impl Default for HygienePolicy {
    fn default() -> Self {
        Self {
            blocked_extensions: default_blocked_extensions(),
            block_no_video_torrents: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HygieneVerdict {
    Clean,
    PackedArchiveOnly,
    Blocked {
        reason: String,
        offending_file: String,
    },
}

#[derive(Debug, Clone)]
pub struct CompiledHygienePolicy {
    blocked_exts_no_dot: Vec<String>,
    block_no_video_torrents: bool,
}

impl CompiledHygienePolicy {
    pub fn compile(policy: &HygienePolicy) -> Self {
        let mut blocked_exts_no_dot = Vec::with_capacity(policy.blocked_extensions.len());
        for raw in &policy.blocked_extensions {
            let clean = raw
                .trim()
                .trim_start_matches('.')
                .trim_end_matches(['.', ' ', '\t'])
                .to_ascii_lowercase();
            if !clean.is_empty() && !blocked_exts_no_dot.contains(&clean) {
                blocked_exts_no_dot.push(clean);
            }
        }
        Self {
            blocked_exts_no_dot,
            block_no_video_torrents: policy.block_no_video_torrents,
        }
    }

    pub fn inspect(&self, paths: &[&str]) -> HygieneVerdict {
        if paths.is_empty() {
            // Magnet metadata not loaded yet — treat as clean and let caller retry next tick.
            return HygieneVerdict::Clean;
        }

        let mut video_count = 0usize;
        let mut archive_count = 0usize;

        for raw in paths {
            let filename_raw = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
            let filename_trimmed =
                filename_raw.trim_end_matches(|c: char| c == '.' || c.is_whitespace() || c.is_control());
            if let Some(ext) = extract_filename_extension(filename_trimmed) {
                if self
                    .blocked_exts_no_dot
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(ext))
                {
                    return HygieneVerdict::Blocked {
                        reason: format!("blocked_file_extension:.{}", ext.to_ascii_lowercase()),
                        offending_file: (*raw).to_string(),
                    };
                }
                if is_archive_extension(ext) {
                    archive_count += 1;
                }
            }

            if is_video_file(Path::new(filename_trimmed)) && !is_in_extra_subdir(raw) {
                video_count += 1;
            }
        }

        if video_count == 0 && archive_count > 0 {
            return HygieneVerdict::PackedArchiveOnly;
        }

        if video_count == 0 && archive_count == 0 && self.block_no_video_torrents {
            return HygieneVerdict::Blocked {
                reason: "no_video_files".to_string(),
                offending_file: paths[0].to_string(),
            };
        }

        HygieneVerdict::Clean
    }
}

/// Inspect a list of relative or absolute file paths (from a torrent client's file-list API
/// or discovered on disk before import) against malware/blocked-extension and archive rules.
pub fn inspect_file_paths(paths: &[&str], policy: &HygienePolicy) -> HygieneVerdict {
    if paths.is_empty() {
        return HygieneVerdict::Clean;
    }
    CompiledHygienePolicy::compile(policy).inspect(paths)
}

fn extract_filename_extension(filename: &str) -> Option<&str> {
    let dot_idx = filename.rfind('.')?;
    if dot_idx == 0 {
        return None;
    }
    let ext = &filename[dot_idx + 1..];
    (!ext.is_empty()).then_some(ext)
}

fn is_in_extra_subdir(raw: &str) -> bool {
    let mut parts = raw.split(['/', '\\']).filter(|s| !s.is_empty()).peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            // Skip final filename component.
            break;
        }
        if part.eq_ignore_ascii_case("sample")
            || part.eq_ignore_ascii_case("samples")
            || part.eq_ignore_ascii_case("extras")
            || part.eq_ignore_ascii_case("featurettes")
        {
            return true;
        }
    }
    false
}

pub fn is_archive_extension(ext: &str) -> bool {
    let clean = ext.trim().trim_start_matches('.');
    if clean.eq_ignore_ascii_case("rar")
        || clean.eq_ignore_ascii_case("zip")
        || clean.eq_ignore_ascii_case("7z")
        || clean.eq_ignore_ascii_case("tar")
        || clean.eq_ignore_ascii_case("iso")
        || clean.eq_ignore_ascii_case("001")
    {
        return true;
    }
    // Split RAR volumes: .r00 .. .r99 and .s00 .. .s99
    let b = clean.as_bytes();
    b.len() == 3
        && matches!(b[0], b'r' | b'R' | b's' | b'S')
        && b[1].is_ascii_digit()
        && b[2].is_ascii_digit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_lnk_and_exe_malware() {
        let policy = HygienePolicy::default();
        let verdict = inspect_file_paths(&["Movie.2026.1080p.mkv.lnk"], &policy);
        assert_eq!(
            verdict,
            HygieneVerdict::Blocked {
                reason: "blocked_file_extension:.lnk".to_string(),
                offending_file: "Movie.2026.1080p.mkv.lnk".to_string(),
            }
        );

        let verdict2 = inspect_file_paths(&["Movie.2026/Movie.mkv", "Movie.2026/Codec.EXE"], &policy);
        assert_eq!(
            verdict2,
            HygieneVerdict::Blocked {
                reason: "blocked_file_extension:.exe".to_string(),
                offending_file: "Movie.2026/Codec.EXE".to_string(),
            }
        );

        // Trailing dot/space bypass attempts and new defaults (.url) are blocked cleanly.
        assert!(matches!(
            inspect_file_paths(&["Movie.2026/Codec.exe."], &policy),
            HygieneVerdict::Blocked { ref reason, .. } if reason == "blocked_file_extension:.exe"
        ));
        assert!(matches!(
            inspect_file_paths(&["Movie.2026/Codec.exe "], &policy),
            HygieneVerdict::Blocked { ref reason, .. } if reason == "blocked_file_extension:.exe"
        ));
        assert!(matches!(
            inspect_file_paths(&["Movie.2026/link.url"], &policy),
            HygieneVerdict::Blocked { ref reason, .. } if reason == "blocked_file_extension:.url"
        ));
    }

    #[test]
    fn allows_scene_rar_archives_without_blocking() {
        let policy = HygienePolicy::default();
        let verdict = inspect_file_paths(
            &[
                "Show.S01E01/show.s01e01.rar",
                "Show.S01E01/show.s01e01.r00",
                "Show.S01E01/show.nfo",
            ],
            &policy,
        );
        assert_eq!(verdict, HygieneVerdict::PackedArchiveOnly);
    }

    #[test]
    fn blocks_no_video_torrents_when_enabled() {
        let policy = HygienePolicy::default();
        let verdict = inspect_file_paths(&["Readme.txt", "Poster.jpg"], &policy);
        assert_eq!(
            verdict,
            HygieneVerdict::Blocked {
                reason: "no_video_files".to_string(),
                offending_file: "Readme.txt".to_string(),
            }
        );
    }

    #[test]
    fn empty_file_list_stays_clean_for_unloaded_magnet() {
        let policy = HygienePolicy::default();
        assert_eq!(inspect_file_paths(&[], &policy), HygieneVerdict::Clean);
    }

    #[test]
    fn sample_subdir_videos_do_not_count_as_main_video() {
        let policy = HygienePolicy::default();
        let verdict = inspect_file_paths(&["Movie.2026/Sample/preview.mkv"], &policy);
        assert_eq!(
            verdict,
            HygieneVerdict::Blocked {
                reason: "no_video_files".to_string(),
                offending_file: "Movie.2026/Sample/preview.mkv".to_string(),
            }
        );
        // Backslash Windows paths from torrent clients must also match Sample subdirs on Linux.
        let win_verdict = inspect_file_paths(&[r"Movie.2026\Sample\preview.mkv"], &policy);
        assert_eq!(
            win_verdict,
            HygieneVerdict::Blocked {
                reason: "no_video_files".to_string(),
                offending_file: r"Movie.2026\Sample\preview.mkv".to_string(),
            }
        );
        assert!(is_archive_extension("RAR"));
        assert!(is_archive_extension(".R05"));
    }

    #[test]
    fn dotless_blocked_extension_is_normalized() {
        let policy = HygienePolicy {
            blocked_extensions: vec!["iso".to_string()],
            block_no_video_torrents: true,
        };
        let verdict = inspect_file_paths(&["Movie.2026/disc.ISO"], &policy);
        assert_eq!(
            verdict,
            HygieneVerdict::Blocked {
                reason: "blocked_file_extension:.iso".to_string(),
                offending_file: "Movie.2026/disc.ISO".to_string(),
            }
        );

        let cr_verdict = inspect_file_paths(&["Movie.2026/Movie.mkv", "Movie.2026/Payload.exe\r"], &HygienePolicy::default());
        assert_eq!(
            cr_verdict,
            HygieneVerdict::Blocked {
                reason: "blocked_file_extension:.exe".to_string(),
                offending_file: "Movie.2026/Payload.exe\r".to_string(),
            }
        );
    }
}
