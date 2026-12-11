# Batch 3 — Pure Domain Logic (`marquee-domain`)

- **Status:** Completed
- **Mode:** Report-only (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B3-`

## File Inventory

- [x] `crates/marquee-domain/Cargo.toml`
- [x] `crates/marquee-domain/src/lib.rs`
- [x] `crates/marquee-domain/src/ids.rs`
- [x] `crates/marquee-domain/src/enums.rs`
- [x] `crates/marquee-domain/src/error.rs`
- [x] `crates/marquee-domain/src/parser.rs`
- [x] `crates/marquee-domain/src/naming.rs`
- [x] `crates/marquee-domain/src/hygiene.rs`
- [x] `crates/marquee-domain/src/download_state.rs`
- [x] `crates/marquee-domain/src/quality/mod.rs`
- [x] `crates/marquee-domain/src/quality/compiled.rs`
- [x] `crates/marquee-domain/src/quality/release_profiles.rs`
- [x] `crates/marquee-domain/src/quality/scorer.rs` *(Root-caused `AUD-B0-001`)*
- [x] `crates/marquee-domain/src/quality/simple.rs`

*(Note: `permissions.rs` was already audited in Batch 1.)*

## Checklist

- Zero `sqlx`/`sea-orm`/`axum`/`tokio`/HTTP dependencies (DAG invariant) — **Clean** (`regex`, `fancy-regex`, `serde`, `serde_json`, `thiserror`, `uuid`, `utoipa` only)
- Regex ReDoS / catastrophic backtracking or UTF-8 slicing panics — **Clean** (`regex` DFA + `fancy-regex` `backtrack_limit = 25_000`, `size_limit = 2 MiB`, fail-closed on invalid/limit-exceeded patterns, safe UTF-8 boundary handling in `parser.rs` and `naming.rs`, nesting cap `MAX_TEMPLATE_NESTING_DEPTH = 16`)
- Path traversal, reserved filenames, or illegal characters in `naming.rs` / `hygiene.rs` — **Clean** (`/` / `\` / `\0` stripped, `.` / `..` rejected, Windows reserved names neutralized, 220-byte UTF-8 truncation, trailing dot/space/control char stripping in `hygiene.rs`)
- Quality scoring & upgrade cutoff logic — **1 High** (`AUD-B3-001`, root cause of `AUD-B0-001`), **1 Medium** (`AUD-B3-003`), **1 Low** (`AUD-B3-006`)
- Parser & naming logic edge cases — **2 Medium** (`AUD-B3-002`, `AUD-B3-004`), **1 Low** (`AUD-B3-005`)
- Download state machine (`download_state.rs`) — **Clean** (terminal states locked, `ImportedSeeding` releases active claims and finalizes to `Imported` on `RemovedFromClient`)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 1 | 3 | 2 | **6** |

---

## Findings

### AUD-B3-001 [HIGH] [Broken Test / Logic] Simple Mode `effective_cutoff_format_score()` Breaks Quality-Group Upgrades & Blocks SeaDex Upgrades
- **Location:** `crates/marquee-domain/src/quality/mod.rs:287-305`, `crates/marquee-domain/src/quality/scorer.rs:245-256, 762-810`
- **Root Cause & Impact:** `QualityProfile::effective_cutoff_format_score()` unconditionally returns `0` for all Simple Lifecycle Mode profiles except `anime_preset == "dual_audio"` (which returns `2000`), ignoring `cutoff_format_score`. This causes two concrete failures:
  1. **Failing test (`AUD-B0-001`):** `quality_groups_share_rank_and_let_score_decide_upgrades` (`scorer.rs:762-810`) configures a Simple Mode profile with `cutoff_format_score: 500` and expects a higher-scoring `WEBRip-1080p` (`+650`) to upgrade a plain `WEBDL-1080p` (`+100`) in the same `"WEB 1080p"` quality group, but `is_upgrade` rejects it because `100 >= effective_cutoff_format_score() (0)`.
  2. **Broken SeaDex / `archival_bd` upgrades:** Both `archival_bd` (`prefer_seadex: true`, awarding `+3000` for SeaDex Best / `+1500` for SeaDex Alt) and any Simple Mode profile with `prefer_seadex: true` also get `effective_cutoff_format_score() == 0`. Once a regular `Bluray-1080p` release (`score >= 0`) is acquired, Marquee considers it cutoff-met and will **never** upgrade it to a SeaDex Best release.
- **Recommended Fix:**
  1. In `effective_cutoff_format_score()`, return `3000` when `simple_cfg.prefer_seadex` or `anime_preset == "archival_bd"` (or `2000` for `dual_audio` when not SeaDex-first), keeping `0` for standard non-SeaDex Simple profiles so stale `10_000` TRaSH cutoffs don't cause endless upgrades.
  2. Update `quality_groups_share_rank_and_let_score_decide_upgrades` to test quality-group score upgrades with an Advanced (Custom Format) profile (or a SeaDex/Dual-Audio Simple profile) where `effective_cutoff_format_score()` is non-zero, matching the documented Simple Mode tier-cutoff contract in `quality/mod.rs:1079-1114`.

### AUD-B3-002 [MEDIUM] [Logic] `parse_release_name` Falls Back to `metadata_start = 0`, Causing False Positives on Yearless Filenames
- **Location:** `crates/marquee-domain/src/parser.rs:318-323`
- **Root Cause & Impact:** `parse_release_name` computes `metadata_start` to gate ambiguous short tokens (`CAM`, `TS`, `TC`, `SCR`, `WP`, `BD`, `WEB`, `DVD`, `REAL`, and 3-letter ISO language codes like `CHI`, `DAN`, `FIN`, `NOR`) so they don't false-match inside movie/series titles. However, when a filename has no year, season, air date, or tech token (e.g. `"The Chi.mkv"`, `"Real Steel.mkv"`, `"The Cam.mkv"`, `"Web of Lies.mkv"`), `.unwrap_or(post_group_start)` sets `metadata_start = 0`, treating the entire title as metadata:
  - `"The Chi.mkv"` → `languages = ["Chinese"]`
  - `"Real Steel.mkv"` → `revision.real = 1` (`is_proper() == true`)
  - `"The Cam.mkv"` → `quality_source = Some("CAM")` (`quality = "CAM"`)
  - `"Web of Lies.mkv"` → `quality_source = Some("WEB-DL")` (`quality = "WEBDL-1080p"`)
- **Recommended Fix:** Change `.unwrap_or(post_group_start)` to `.unwrap_or(upper.len())` so ambiguous short tokens only match after an established structural/technical boundary.

### AUD-B3-003 [MEDIUM] [Logic] Unknown Custom Format `ConditionKind::Other(_)` Matches Against `raw_title` Instead of Failing Closed
- **Location:** `crates/marquee-domain/src/quality/scorer.rs:519-540`
- **Root Cause & Impact:** When a Custom Format contains an unknown or unsupported `condition_type` (e.g. a future Radarr/Sonarr/TRaSH specification type synced from a community feed), `evaluate_condition` maps `ConditionKind::Other(_)` to `target = Some(raw_title)` and runs the pattern against the raw release title. If the unsupported spec's pattern is a short enum value (e.g. `"2"` or `"1"`), it will match unrelated substrings in `raw_title` (`2024`, `1080p`, `x264`), corrupting Custom Format scores and potentially falsely accepting or rejecting releases.
- **Recommended Fix:** Fail closed (`return false`) for `ConditionKind::Other(_)` (just like invalid regexes) so unknown specification types never produce spurious matches, even when `negate == true`.

### AUD-B3-004 [MEDIUM] [Logic] `{Original Title}` and Unrenamed Filenames Truncate Dotted Release Titles via `Path::file_stem()`
- **Location:** `crates/marquee-domain/src/naming.rs:367-372, 444-449, 883-890`
- **Root Cause & Impact:** Both `{Original Title}` token resolution and the `rename_movies = false` / `rename_episodes = false` paths use `std::path::Path::new(orig_name).file_stem()`. When `original_filename` is a dotted scene release title without a video extension (e.g. `"Dune.Part.Two.2024.2160p.UHD.BluRay.REMUX-FraMeSToR"`), `file_stem()` strips everything after the last dot (`.REMUX-FraMeSToR`), corrupting the filename/title. On Linux, `Path::new` also does not split Windows `\` separators from remote torrent clients.
- **Recommended Fix:** Expose `parser::strip_known_extension` (or a shared helper in `marquee-domain`) and use it instead of `Path::file_stem()` in `naming.rs:369, 446, 885`.

### AUD-B3-005 [LOW] [Logic / Edge Case] Hardcoded Year Range (`1920..=2035`) and Unvalidated Calendar Dates in `parser.rs`
- **Location:** `crates/marquee-domain/src/parser.rs:1179-1182, 1372, 1397`
- **Root Cause & Impact:** `extract_year_with_pos` rejects valid film years before `1920` (silent-era classics like *A Trip to the Moon (1902)* or *Intolerance (1916)*) and has a fixed upper bound of `2035`. `extract_air_date_with_pos` accepts impossible calendar dates like `2024-02-31` or `2024-04-31`.
- **Recommended Fix:** Widen the year floor to `1888` (or `1900`) and validate month-specific max day counts (including leap years) in `extract_air_date_with_pos`.

### AUD-B3-006 [LOW] [Consistency] `resolve_quality_name` Defaults Resolutionless `WEBRip`/`HDTV` to `SD`
- **Location:** `crates/marquee-domain/src/quality/mod.rs:1018-1022`
- **Root Cause & Impact:** When a release has a recognized source but no resolution token, `resolve_quality_name` maps `(_, "BluRay") => "Bluray-1080p"` and `(_, "WEB-DL") => "WEBDL-1080p"`, while `(_, "WEBRip")` and `(_, "HDTV")` fall through to `"SD"`.
- **Recommended Fix:** Add explicit fallback arms for `(_, "WEBRip")` and `(_, "HDTV")` (e.g. `"WEBRip-1080p"` / `"HDTV-720p"` or consistent tier mapping) if resolutionless releases should not downgrade to `SD`.
