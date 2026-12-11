# Independent Code Review Findings — Marquee v2.0 (Phases 3A–3C)

- **Reviewer:** 3-Shard Parallel Adversarial Audit (`Phase 3A DB/Quality/Catalog/Targets/Tags`, `Phase 3B media_fs/ScannerService/ImportService`, `Phase 3C AcquisitionService/grab/search/cdh/AppRuntime`)
- **Date:** 2026-12-10
- **Reviewed Commit:** `366061d`
- **Overall Verdict:** `Fixes Required Before Phase 4`

## Executive Summary
A comprehensive read-only adversarial audit across Phases 3A–3C (`crates/marquee-db/src/rollups.rs`, all Phase 3A–3C SeaORM entities vs `m20260101_000001_v2_initial.rs`, `quality.rs`, `catalog.rs`, `targets.rs`, `tags.rs`, `media_fs.rs`, `scanner.rs`, `importer.rs`, `acquisition/*`, and `runtime.rs`) verified that all SeaORM entity column names/types/PKs match the schema migration, `write_tx` is never held across HTTP or filesystem I/O, there are zero `read()`-inside-`write_tx()` deadlocks in Phase 3B, `scanner.rs` performs zero disk writes, and string truncations in `importer.rs` are UTF-8 safe.

However, **52 concrete findings** (`5 CRITICAL`, `27 HIGH`, `16 MEDIUM`, `4 LOW`) were identified across move/rollback data-loss edge cases, symlink & path-containment boundaries, crash recovery & CAS fencing on tracked downloads, secret AAD & URL redaction, quality/cutoff evaluation, RSS/CDH/sweep correctness, and SQLite write-lock contention.

| Severity | Count | Summary |
| :--- | :---: | :--- |
| CRITICAL | 5 | `Move` rollback data loss (`importer.rs`), false case-only rename classifying same-file paths as `Moved` (`media_fs.rs`), missing crash recovery for `Submitting`/`Importing` claims, orphaned `external_id == None` downloads, unvalidated `manual_import_tracked_download` path & hygiene bypass in `discover_output_files` |
| HIGH | 27 | Rollup CF cutoff skip & stale scores, Simple->Advanced sticky `simple_config`, pre-tx/None profile corrupting `cutoff_met = true`, `TagService::delete` promoting Release Profiles global, `delete_profile` orphaned cutoffs, `targets.rs` path validation & SQLite `BEGIN IMMEDIATE` N+1/starvation; symlink/recycle-bin/mtime/`EXDEV`/case-mismatch/`outbox.dedup_key` >255B/scene-double-match/rescan overwrite bugs; static AAD/origin-change secret retention, plaintext URLs in search/params/redaction prose destruction, unscheduled/downgrading delayed grabs, non-atomic CDH CAS, seeding torrent Move loss, unbounded `rss_sync`, broken RSS watermark, multi-ep upgrade rejection, TV-as-movie RSS grabs, sweep starvation |
| MEDIUM | 16 | LIKE wildcard/non-ASCII PG search, `hdr_rank` DV HDR10, `apply_sync_bundle` VARCHAR/custom overwrite, `cutoff_quality` validation, PG `READ COMMITTED` unique-500s, `CatalogService` date/media_type/collection bugs, preset clamping, infinite `ffprobe` retry loop, Tokio blocking `std::fs`, `apply_organize` chain/rollback/ghost bugs, `scan_library` abort & $O(N^2)$ rollups, empty-mount pruning, Unix `chmod` hardening, Usenet SSRF, blocking `stat()` in `cdh.rs`, ignored `use_proxy` & rate-limit backoff mismatch |
| LOW | 4 | Missing high-frequency DB indexes, `remove_media_file` stale episodes & `compiled_ruleset` torn read, in-place re-import false upgrade event, silent recycle-bin failure leak |

---

## Critical Findings

### [REV3-001] Permanent Data Loss on `write_tx` Failure After `TransferMode::Move`
- **Severity:** CRITICAL
- **Category:** Data Integrity / Atomicity
- **Location:** `crates/marquee-core/src/importer.rs:373-402`, `607-630`, `1211`, `1279-1287`
- **Evidence & Root Cause:** When `req.mode == ImportMode::Move` (or `Auto` with `use_hardlinks == false`), `transfer_primary_and_sidecars` moves the primary file (`src -> dest_abs`) and matching sidecars, removing the source files. If the subsequent `write_tx` fails (e.g., transient DB error, deleted target, or PostgreSQL `outbox_events.dedup_key` overflow), the rollback block unlinks `dest_rollback` and every file in `extra_rollback` instead of moving them back. Furthermore, sidecar transfer discards `TransferOutcome`, so even `AlreadyInPlace` or overwritten sidecars get unlinked.
- **Concrete Trigger / Impact:** A failed DB commit after moving a Usenet download permanently destroys the only copy of the media file and all sidecars.
- **Recommended Fix:** Track `(src_path, dest_path, outcome)` for the primary file and every sidecar (plus backups for any overwritten sidecar). On `write_tx` failure, move `Moved` files back via `atomic_transfer_file(..., TransferMode::Move, None)` before restoring backups, unlink `Copied`/`Hardlinked` files, and leave `AlreadyInPlace` untouched.

### [REV3-002] False Case-Only Rename in `atomic_transfer_file` Misclassifies In-Place Files as `Moved`
- **Severity:** CRITICAL
- **Category:** Data Integrity / Filesystem
- **Location:** `crates/marquee-core/src/media_fs.rs:364-392`, `crates/marquee-core/src/importer.rs:615-617`
- **Evidence & Root Cause:** `atomic_transfer_file` checks `canonicalize(src) == canonicalize(dest)` and only returns `TransferOutcome::AlreadyInPlace` when `src == dest` lexically. Whenever the exact same file is referred to with different path spellings (e.g., Windows `\\?\` prefix vs normal path, symlinked mount, `./`, `//`), it executes two `rename` calls regardless of `mode` and returns `TransferOutcome::Moved`.
- **Concrete Trigger / Impact:** Combined with `[REV3-001]` (`if rollback_outcome != AlreadyInPlace`), any `write_tx` failure during an in-place import unlinks and destroys the user's existing library file.
- **Recommended Fix:** Compare canonicalized parent directories AND `src_c.file_name()` vs `dest.file_name()`. If the filename casing already matches (or `mode != TransferMode::Move`), return `TransferOutcome::AlreadyInPlace` without touching disk.

### [REV3-003] Zero Crash Recovery for Stuck `Submitting` and `Importing` Tracked Downloads (Permanent Claim Deadlock)
- **Severity:** CRITICAL
- **Category:** Concurrency / Recovery
- **Location:** `crates/marquee-core/src/acquisition/grab.rs:266-356`, `365-440`; `crates/marquee-core/src/acquisition/cdh.rs:367-369`, `524-534`, `761-770`; `crates/marquee-core/src/runtime.rs:88-191`
- **Evidence & Root Cause:** `grab_release` Step A commits `state = 'submitting'` + `active_download_claims`, then submits over HTTP outside tx. Similarly, `cdh.rs` commits `state = 'importing'` before disk I/O. On crash/restart/Step-C write failure, `runtime.rs` runs no recovery pass, `cdh.rs` explicitly skips `Submitting`, and CDH only imports `Queued | Downloading | Relocating` (never `Importing`).
- **Concrete Trigger / Impact:** Both `Submitting` and `Importing` hold `active_download_claims`, permanently blocking all future grabs for affected movies/episodes with `CoreError::Conflict`.
- **Recommended Fix:** Add startup recovery (and stale-age recovery in CDH based on `updated_at` threshold): reconcile stale `submitting` rows against live queues by title/category (or transition `SubmitFailed -> Failed` and delete claims), and recover stale `importing` rows to `NeedsManualImport` (or `Queued`) so they can be retried.

### [REV3-004] `external_id == None` Tracked Downloads Are Permanently Orphaned & Deadlock Claims
- **Severity:** CRITICAL
- **Category:** Correctness / State Machine
- **Location:** `crates/marquee-core/src/acquisition/grab.rs:384-388`, `865`, `978-984`; `crates/marquee-core/src/acquisition/cdh.rs:88-94`, `161-164`, `371-374`
- **Evidence & Root Cause:** When `submit_to_client` receives `external_id: None` (e.g., qBittorrent HTTP `.torrent` fallback to URL without pre-computed `info_hash`, or `grab_delayed_now` dropping `info_hash`), Step C transitions `tracked_downloads` to `Queued` with `external_id = None` while keeping `active_download_claims`. CDH, `list_queue`, and `remove_queue_item` all skip rows with `external_id == None`.
- **Concrete Trigger / Impact:** The download completes in the client but is never imported, removed, or failed, deadlocking `active_download_claims` indefinitely.
- **Recommended Fix:** Add fallback title/category matching in `cdh.rs` for unclaimed live `QueueItem`s on the same `client_id` to backfill `external_id`; add a grace timeout after `grabbed_at` to fail unmatched `external_id == None` downloads and release claims; store `info_hash` on `pending_delayed_grabs`.

### [REV3-005] Arbitrary Host File Read/Move via `manual_import_tracked_download`, `discover_output_files` Traversal, and Hygiene Bypass
- **Severity:** CRITICAL
- **Category:** Security / Path Confinement
- **Location:** `crates/marquee-core/src/acquisition/cdh.rs:744-790`, `1172-1254`; `crates/marquee-core/src/acquisition/mod.rs:1167-1184`, `1203-1212`
- **Evidence & Root Cause:**
  1. `manual_import_tracked_download` passes an unvalidated caller-supplied `file_path` straight to `importer.import_file` (which uses `TransferMode::Move` when `use_hardlinks == false`), without checking containment inside the download's mapped path or allowed download roots, rejecting `..`/symlink ancestors, or enforcing `is_video_file`.
  2. `discover_output_files` checks `symlink_metadata` only on the leaf `output_path` (ignoring `..` and symlink ancestors) and prunes `is_ignored_dir_name` (`Sample`, `.hidden`, `Extras`, `Featurettes`) *before* collecting `all_paths` for `CompiledHygienePolicy`.
  3. `validate_required_path_string` (`remote_path_mappings`) permits `..`, and `validate_client_url` (Blackhole) allows relative paths.
- **Concrete Trigger / Impact:** A `queue.manage` caller can move arbitrary host files into a media library, malicious torrents can hide `.exe`/`.lnk` malware inside `Sample/` or `.hidden/`, and crafted paths/mappings can traverse host directories.
- **Recommended Fix:** Confine `manual_import_tracked_download` `file_path` to the tracked download's canonical mapped output path (or configured remote mapping local paths / download roots) with no symlinks and `is_video_file`; reject `..` and ancestor symlinks in `discover_output_files` and inspect *all* non-symlink files inside `output_path` for malware before filtering `Sample`/extras from `video_files`; reject `..` and require absolute paths in path mapping / Blackhole validators.

---

## High Findings

### [REV3-006] `file_meets_cutoff` Skips Custom Format Score Cutoff Whenever `file_rank < cutoff_rank`
- **Severity:** HIGH
- **Location:** `crates/marquee-db/src/rollups.rs:107-136`
- **Root Cause & Impact:** Returning `true` unconditionally when `file_rank < cutoff_rank` skips `file_score >= profile.effective_cutoff_format_score()`, disagreeing with `scorer::is_upgrade` and causing higher-tier low-CF files (e.g., SDR `Bluray-2160p` scoring `0` below `cutoff_format_score = 1000`) to falsely report `cutoff_met = true`.
- **Recommended Fix:** Return `false` when `file_rank > cutoff_rank`, and evaluate `file_score >= profile.effective_cutoff_format_score()` for all `file_rank <= cutoff_rank`.

### [REV3-007] Stale `media_files.custom_format_score` Defeats Cutoff Recomputation on Profile/CF Edits
- **Severity:** HIGH
- **Location:** `crates/marquee-db/src/rollups.rs:114-136`; `crates/marquee-core/src/targets.rs:1299-1333`
- **Root Cause & Impact:** `file_meets_cutoff` uses `file.custom_format_score` verbatim whenever `Some(...)`, and scan/import always populate `Some(...)`. Changing profile format scores, deleting/editing CFs, syncing TRaSH, or reassigning a target's profile runs `recompute_target_rollups` without rescoring `media_files`, leaving stale `custom_format_score` and `cutoff_met`.
- **Recommended Fix:** Add explicit rescoring (`rescore_files: bool` or always when profile+ruleset passed during recompute/profile change), updating `media_files.custom_format_score` before updating cutoffs.

### [REV3-008] Switching `Simple -> Advanced` (or Syncing Over Simple) Leaves `simple_config.enabled = true`
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/quality.rs:1379-1391`, `1495-1511`, `1862-1866`
- **Root Cause & Impact:** `validate_profile_input` does not disable/clear `simple_config` when `mode == ProfileMode::Advanced`; `profile_view_to_domain` ignores `view.mode`; `apply_sync_bundle` overwrites matching names without setting `mode = "advanced"` or clearing `simple_config_json`. Scorer checks only `simple_config.enabled`, silently running Simple Lifecycle rules instead of Advanced CF rules.
- **Recommended Fix:** Clear/disable `simple_config` in `validate_profile_input` for `Advanced`, gate `profile_view_to_domain` on `view.mode == ProfileMode::Simple`, and reset `mode` + `simple_config_json` in `apply_sync_bundle`.

### [REV3-009] `sync_seasons_and_episodes(..., None)` & Pre-Tx Profile Reads Corrupt `cutoff_met` to `true`
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/catalog.rs:662-686`, `849-858`; `crates/marquee-core/src/targets.rs:505-513`, `614`, `711-719`, `805-813`, `913-928`, `1032`, `1081-1092`, `1229-1251`
- **Root Cause & Impact:** Calling `sync_seasons_and_episodes` with `quality: None` passes `None` profile to `recompute_target_rollups`, making `file_meets_cutoff` return `true` unconditionally. Additionally, reading `target.quality_profile_id` outside `write_tx` risks missing or stale profile IDs under concurrent profile updates.
- **Recommended Fix:** Require `&QualityService` (or load active profile inside `tx` via `target.quality_profile_id`) and resolve profile inside `write_tx` so `cutoff_met` never flips to `true` spuriously.

### [REV3-010] `TagService::delete` Leaves `CompiledRuleset` Stale and Promotes Tag-Scoped Release Profiles to Global
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/tags.rs:201-213`; `crates/marquee-db/src/migration/m20260101_000001_v2_initial.rs:1746-1757`
- **Root Cause & Impact:** `ON DELETE CASCADE` on `release_profile_tags` empties `tag_ids` when a tag is deleted, turning an `"Anime Only"` Release Profile into a global rule across all movies/TV. `TagService::delete` also never invalidates `QualityService`'s `CompiledRuleset` cache.
- **Recommended Fix:** Reject (409 Conflict) deleting a tag that is the sole tag on any enabled Release Profile (or disable those profiles atomically in `tx`), and invalidate `QualityService`'s ruleset cache on tag deletion.

### [REV3-011] `QualityService::delete_profile` Leaves Orphaned `cutoff_met = false` Rollups
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/quality.rs:602-620`
- **Root Cause & Impact:** `version_targets.quality_profile_id` has `ON DELETE SET NULL`, but `delete_profile` never recomputes affected targets, leaving `cutoff_met = false` permanently on targets now lacking a profile.
- **Recommended Fix:** Query target IDs referencing `id` inside `delete_profile`'s `write_tx`, delete the profile, and call `recompute_target_rollups(tx, target_id, None, None)` for each.

### [REV3-012] Path Validation Bypasses in `validate_relative_file_path` & Missing `root_folder` Containment on `folder_path`
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/targets.rs:273-307`, `538-568`, `943-998`, `1448-1492`
- **Root Cause & Impact:** `validate_relative_file_path` allows Windows drive prefixes (`C:foo`), `.` segments, trailing slashes, and backslashes (creating duplicate `media_files` rows bypassing `uq_media_files_target_path`). Target creation/update/bulk endpoints also never check that `folder_path` stays within `root_folder.path`.
- **Recommended Fix:** Enforce `Component::Normal(_)`-only relative paths normalized with `/` and reject `:` in the first segment; validate `folder_path` confinement inside `root_folder.path` on create, update, and bulk `root_folder_id` changes.

### [REV3-013] SQLite Write-Lock Starvation, Unbounded Batch `IN` Lists, and N+1 Loops Inside Single `write_tx`
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/targets.rs:763-782`, `894-1045`, `1299-1333`; `crates/marquee-db/src/rollups.rs:253-266`; `crates/marquee-core/src/catalog.rs:715-860`, `1369-1409`; `crates/marquee-core/src/quality.rs:1234-1445`
- **Root Cause & Impact:** Single `BEGIN IMMEDIATE` write transactions hold SQLite's sole write lock for thousands of queries (`recompute_cutoffs_for_profile` over all profile targets, per-episode `UPDATE` loops in `rollups.rs`/`apply_monitor_preset`, 2N+ queries in `sync_seasons_and_episodes`, 35k row delete/insert in `replace_fribb_mappings`, redundant CF queries in `apply_sync_bundle`), and unbounded `target_ids`/`episode_ids`/`tag_ids` risk `SQLITE_MAX_VARIABLE_NUMBER` overflows.
- **Recommended Fix:** Chunk `recompute_cutoffs_for_profile` (and large bulk operations) into small transactions; enforce batch size limits (`<= 500`); collapse `version_target_episodes` updates into grouped `update_many` queries; preload episode maps + `insert_many`; reuse `existing_cfs` in `apply_sync_bundle`.

### [REV3-014] Symlink & Path-Containment Gaps in `media_fs.rs` (`ensure_within_root`, Recycle Bin, Empty Dir Pruning)
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/media_fs.rs:85-111`, `199-278`, `513-638`
- **Root Cause & Impact:**
  1. `ensure_within_root` uses `while !existing.exists()` (treating dangling symlinks as non-existent ancestors so `root/dangling_link/file.mkv` passes).
  2. In-root symlinks (`link -> root/other`) resolve to `link_canon` instead of being rejected for mutating targets.
  3. `move_to_recycle_bin_as` never confines `dest` inside `recycle_bin_path`.
  4. `save_media_management_config` accepts relative paths, filesystem roots (`/`), and symlinked recycle bins; `cleanup_expired_recycle_bin` follows top-level symlinks via `canonicalize` without checking `symlink_metadata`.
  5. `prune_empty_dirs_up_to` follows symlinked subdirectories inside `stop_at_root`.
- **Recommended Fix:** Check `symlink_metadata` at every ancestor/leaf, reject dangling/destination symlinks, validate `dest` in `move_to_recycle_bin_as` with `ensure_within_root`, require absolute non-root non-symlink `recycle_bin_path`, and stop `prune_empty_dirs_up_to` on any symlink.

### [REV3-015] Sidecar Import Skips `ensure_within_root`, Overwrites Existing Files, and Leaves Names Unsanitized/Unbounded
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/importer.rs:1277-1288`
- **Root Cause & Impact:** `dest_extra` bypasses `ensure_within_root` / `symlink_metadata`, silently overwrites existing sidecars, and inherits illegal filename chars (`:`, `*`, `<`, etc.) and >255-byte component lengths (`ENAMETOOLONG`) from download filenames.
- **Recommended Fix:** Sanitize/cap sidecar suffixes (<= 255 bytes on UTF-8 boundary), validate `dest_extra` via `ensure_within_root` rejecting symlinks, and avoid overwriting unrelated existing sidecars without backup/disambiguation.

### [REV3-016] `outbox_events.dedup_key` (`VARCHAR(255)`) Overflow Breaks Imports & Organizes on PostgreSQL
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/importer.rs:414-418`, `572`, `864-868`, `927`; `crates/marquee-db/src/migration/m20260101_000001_v2_initial.rs:2350`
- **Root Cause & Impact:** `format!("refresh:{dest_parent_str}")` easily exceeds 255 characters for deep paths, throwing PostgreSQL `22001` inside `write_tx` (and triggering `[REV3-001]` rollback).
- **Recommended Fix:** Hash the path into a fixed-length key `format!("refresh:{}", sha256_hex(dest_parent_str))` (72 bytes).

### [REV3-017] Recycled Files Retain Original `mtime`, Causing Immediate Purge on Cleanup
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/media_fs.rs:541-561`, `618-627`
- **Root Cause & Impact:** `std::fs::rename` preserves the old library file's historical `mtime`, so `cleanup_expired_recycle_bin` immediately deletes freshly recycled upgrades.
- **Recommended Fix:** Update `mtime` to `SystemTime::now()` after moving a file into the recycle bin.

### [REV3-018] `TransferMode::Move` Catches All `rename` Errors and Orphans Copied Files if `remove_file(src)` Fails
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/media_fs.rs:424-437`; `crates/marquee-core/src/importer.rs:1211-1221`
- **Root Cause & Impact:** Catching all `Err(_)` instead of cross-device `EXDEV` copies the file even on `PermissionDenied`, fails removing `src`, leaves `dest` behind, and breaks `same_path_backup` restore.
- **Recommended Fix:** Fall back to copy+delete only on `CrossesDevices`/`EXDEV`, and unlink `dest` if `remove_file(src)` fails.

### [REV3-019] Case-Only Destination Mismatch During Upgrade on Case-Insensitive FS Desynchronizes Disk & DB
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/importer.rs:1307-1318`
- **Root Cause & Impact:** `canonicalize` returns the existing file's old casing while `relative_path` stores `proposed_rel`'s new casing, causing the next scan to prune and re-add the file.
- **Recommended Fix:** Construct `dest_abs` from `target_dir_canon.join(&proposed_rel)` so disk casing matches `relative_path` (triggering safe case-only rename).

### [REV3-020] Scene & Absolute Double-Match in `scanner.rs` Maps Single Files to Two Episodes
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/scanner.rs:939-981`
- **Root Cause & Impact:** Matching canonical and scene episode/absolute numbers in a single OR loop inserts two distinct episodes whenever a scene numbering offset exists; also `season.is_none()` prevents absolute fallback inside `Season XX/` folders for `series`-typed items.
- **Recommended Fix:** Prefer canonical match per episode token first, falling back to scene match only if canonical finds nothing (and vice versa when item uses scene/absolute ordering); check `parsed.season.is_none()`.

### [REV3-021] `library_rescan` Fails/Overwrites Manual Episode Mappings & Wipes `media_info_json`
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/scanner.rs:292-358`
- **Root Cause & Impact:** Rescan parses only `original_filename` without falling back to on-disk `file_name`, overwrites manually assigned `episode_ids`, and sets `media_info_json = None` whenever `use_ffprobe` is false or `ffprobe` fails.
- **Recommended Fix:** Preserve existing `media_file_episodes` links when `existing_ep_ids` is non-empty (or fall back to `file_name`), and preserve previous `media_info_json` when `probed` is `None`.

### [REV3-022] Static Table-Wide AEAD AAD & Origin-Change Secret Retention Enable Credential Exfiltration
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/mod.rs:53-55`, `297`, `354-403`, `641`, `733-795`, `1028`, `1056`; `crates/marquee-core/src/acquisition/grab.rs:607`, `845`
- **Root Cause & Impact:** Shared table-level AAD allows DB ciphertext swapping across rows, and `update_download_client` / `update_indexer` keep old secrets when changing `base_url` origin (`same_url_origin` not checked), forwarding existing credentials to attacker-controlled endpoints.
- **Recommended Fix:** Clear or reject preserved secrets when origin changes (`!same_url_origin`), and bind AEAD AAD per row ID / origin.

### [REV3-023] Plaintext Secret Exposure in `EvaluatedReleaseView`, `IndexerView.additional_params`, `base_url`, & Unvalidated `api_path`
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/search.rs:38`, `423`; `crates/marquee-core/src/acquisition/mod.rs:645-664`, `749-768`, `1160-1165`, `1302`
- **Root Cause & Impact:** `EvaluatedReleaseView.download_url` leaks tracker passkeys/apikeys; `additional_params` is unencrypted and unredacted in `IndexerView`; `validate_http_url` allows `user:pass@` and query/fragment strings; `api_path` allows `/../../` path traversal.
- **Recommended Fix:** Redact or replace `EvaluatedReleaseView.download_url` with an opaque server-side grab reference (or redacted display URL + server-side cache), redact/validate `additional_params`, use `validate_base_url` (for non-RSS endpoints), and reject `..`/`?`/`#`/control chars in `api_path`.

### [REV3-024] Misuse of `redact_url_secrets` on Error Prose Destroys All Acquisition Error Diagnostics (While Other Sites Omit Redaction)
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/mod.rs:473`, `477`, `866`; `grab.rs:449`, `974`; `search.rs:278`, `601`, `805`, `846`, `874`; `cdh.rs:145`, `326`, `400-403`, `581`, `707`, `814`
- **Root Cause & Impact:** `redact_url_secrets` parses its whole input as a `Url` and returns `"[unparseable URL redacted]"` for prose errors, wiping out 100% of error diagnostics at 8 call sites while 8 other sites omit `redact_urls_in_text`.
- **Recommended Fix:** Use `redact_urls_in_text` consistently at all error-persisting and error-returning call sites.

### [REV3-025] Delayed Grabs: Unscheduled Job, Silent Quality Downgrades, TOCTOU Races, Overlap Misses, & Retry Storms
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/grab.rs:515-735`, `815-919`; `crates/marquee-db/src/seed.rs:107-121`; `crates/marquee-core/src/runtime.rs:150-153`
- **Root Cause & Impact:** `"process_delayed_grabs"` is missing from `DEFAULT_SCHEDULES` (never runs automatically); highest-quality bypasses never supersede pending holds and `grab_delayed_now` never re-checks `is_upgrade` against existing files (causing silent downgrades on later import); `grab_delayed_now` lacks CAS `WHERE state = 'pending'` and ignores `let _ =` DB commit errors; episode overlap uses exact `!=` instead of intersection; invalid/unfetchable delayed grabs retry forever.
- **Recommended Fix:** Schedule `process_delayed_grabs` in `DEFAULT_SCHEDULES` (and/or run inside `CdhJobHandler`); supersede overlapping holds when grabbing/bypassing; re-check `is_upgrade` in `grab_delayed_now`; enforce CAS `WHERE state = 'pending'` and propagate update errors; validate URL before holding; intersect episode sets; mark permanently failing delayed grabs cancelled/failed instead of retrying infinitely.

### [REV3-026] Non-Atomic State Transitions in CDH, `manual_import_tracked_download`, & `remove_queue_item`
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/cdh.rs:151-246`, `264-735`, `751-822`, `906-944`
- **Root Cause & Impact:** `transition_simple` and `fail_and_blocklist_tracked` update by `id` without `WHERE state = expected_state`, allowing concurrent `manual_import_tracked_download`, `remove_queue_item`, and overlapping CDH ticks to double-import or resurrect terminal rows without claims.
- **Recommended Fix:** Enforce atomic `UPDATE ... WHERE id = ? AND state = ?` CAS checks (checking `rows_affected == 1`) before and after every state transition.

### [REV3-027] Seeding Torrent Data Loss (`ImportMode::Auto`), Multi-File Pack Partial Failure, `remove_completed` Orphans, & Read-Only Mode Poisoning
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/cdh.rs:474`, `491-495`, `524-534`, `631`, `672-734`, `744-822`
- **Root Cause & Impact:**
  1. When `use_hardlinks == false`, `ImportMode::Auto` moves files out of actively seeding torrents, causing tracker H&R violations.
  2. Multi-file season pack partial failure flips the whole download to `NeedsManualImport`, while `manual_import_tracked_download` only imports 1 file and closes the whole download as `Imported`.
  3. `remove_completed` calls `adapter.remove(ext_id, false)` (no-op on Blackhole; leaves leftover files on Usenet/completed Torrents).
  4. Read-Only Safe Mode transitions completed downloads into `NeedsManualImport` instead of deferring cleanly.
- **Recommended Fix:** Never `Move` seeding/torrent files (use `HardlinkOrCopy` if `use_hardlinks`, else `Copy`); check `read_only_mode` before transitioning into `Importing` in CDH and `manual_import_tracked_download`; pass `delete_files = true` on `remove_completed` after final import/seeding completion; continue remaining pack files or prevent single-file manual import from closing multi-episode tracked downloads prematurely.

### [REV3-028] Unbounded Full-Table Loads & Quadratic Scans on Every `rss_sync` Tick
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/search.rs:510-559`, `660-688`
- **Root Cause & Impact:** Unconditionally loads all rows from 8 tables (`media_items`, `media_aliases`, `episodes`, `media_files`, `media_file_episodes`, `version_target_tags`, `version_target_episodes`, `download_blocklist`) even when idle, then linearly scans `targets` and `blocklist_rows` per release.
- **Recommended Fix:** Early-exit if indexers/targets are empty; scope DB queries to monitored wanted items, index targets by `media_item_id`, use `HashSet` blocklist lookups, and load episodes/files only for title/ID matches.

### [REV3-029] Broken `last_rss_guid` Watermark Logic
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/search.rs:609-637`, `644-808`
- **Root Cause & Impact:** Commits `last_rss_guid` before iterating releases (crash/cancel drops remaining items); blindly picks index 0 assuming newest-first ordering; ignores `last_rss_pub_date` if saved GUID vanishes; omits `cancel.is_cancelled()` check in inner loop.
- **Recommended Fix:** Select watermark by max `published_at` (fallback index 0), honor `last_rss_pub_date` cutoff when GUID is missing, check cancellation in loop, and persist watermark after batch completes.

### [REV3-030] Multi-Episode & Season-Pack Upgrade Logic Rejects Valid Upgrades/Missing Episodes
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/search.rs:379-415`, `759-781`, `973-1009`
- **Root Cause & Impact:** Evaluating `is_upgrade` against `pick_best_existing_file_refs` rejects a season pack or multi-episode release if *any one* covered episode is already at cutoff, even when the rest are missing or below cutoff.
- **Recommended Fix:** Evaluate upgrade/missing eligibility per covered monitored episode (accept if any matched monitored episode is missing or upgradable and none would be downgraded).

### [REV3-031] `rss_sync` & `search_target` Grab TV Episodes as Movies and Ignore Structured External IDs
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/search.rs:346-361`, `654-671`, `720-721`
- **Root Cause & Impact:** `rss_sync` (and movie searches) match by title without rejecting releases containing `season`/`episode`/`air_date` or TV categories, and never compare `RawRelease` `imdb_id`/`tmdb_id`/`tvdb_id` against `media_external_ids`.
- **Recommended Fix:** Reject episodic/daily/TV-category releases when matching movies, enforce year/ID checks when available, and match/verify structured external IDs.

### [REV3-032] `missing_upgrade_sweep` Permanently Starves Targets Beyond `max_targets`
- **Severity:** HIGH
- **Location:** `crates/marquee-core/src/acquisition/search.rs:814-880`
- **Root Cause & Impact:** Orders strictly by `version_targets.updated_at ASC`, which never updates on missed/delayed/conflicting sweeps, permanently starving targets `#26+`. Also stops trying accepted releases for a target on the first `Conflict`.
- **Recommended Fix:** Add `last_searched_at` (or rotate by timestamp/`ConfigStore` cursor) and update it per swept target; keep trying subsequent accepted releases when one hits `Conflict`.

---

## Medium Findings

- **[REV3-033] `CatalogService::list_items` Search & PostgreSQL Unicode Case Bug** (`crates/marquee-core/src/catalog.rs:1037-1089`, `1504-1508`, `1539`): `sanitize_like_literal` strips `%`/`_` instead of escaping with `ESCAPE '\'` (empty pattern matches all rows), and `.to_ascii_lowercase()` disagrees with PG SQL `LOWER(...)` on non-ASCII titles/genres.
- **[REV3-034] `hdr_rank` Misranks `"DV HDR10"` and `"DV HDR10+"`** (`crates/marquee-db/src/rollups.rs:43-58`): `"dv hdr10"` misses the `"dv"` exact match and ranks below plain `"DV"` and `"HDR10+"`.
- **[REV3-035] `apply_sync_bundle` PostgreSQL `VARCHAR` Bounds, Name-Fallback Overwrite, & Missed CF Cutoffs** (`crates/marquee-core/src/quality.rs:1249-1454`, `1913-1937`): Missing truncation to `VARCHAR(32/64/128)` risks PG `22001`; matching by name regardless of `source` overwrites `custom` CFs/profiles; updated CFs don't trigger recompute on user profiles using them.
- **[REV3-036] `validate_profile_input` Doesn't Validate `cutoff_quality` Against `qualities`** (`crates/marquee-core/src/quality.rs:1788-1869`; `crates/marquee-db/src/rollups.rs:103-105`): Missing `cutoff_quality` in tiers yields `cutoff_met = true` in rollups vs `cutoff_rank = None` (upgrade forever) in `scorer.rs`.
- **[REV3-037] PostgreSQL `READ COMMITTED` Unique-500s in `upsert_media_file` & Delay Profiles** (`crates/marquee-core/src/targets.rs:1137-1188`; `crates/marquee-core/src/quality.rs:991-1011`, `1057-1074`): Concurrent calls race on `uq_media_files_target_path` / `uq_delay_profiles_single_default` without `ON CONFLICT` / `is_unique_violation`.
- **[REV3-038] `CatalogService` Date, Anime-Downgrade, & Collection Consistency Bugs** (`crates/marquee-core/src/catalog.rs:338-350`, `568-570`, `1209-1243`, `1312-1367`): `MonitorPreset::Future` misses same-day/non-ISO dates; `upsert_series` can flip `anime <-> series` despite attached targets; `upsert_collection` leaves stale `media_items.collection_id`; `update_collection` omits movie-library/root-folder validation.
- **[REV3-039] `apply_size_limit_preset` Silent `"trash"` Fallback & Unclamped `preferred_mb_per_min`** (`crates/marquee-core/src/quality.rs:416-454`): Unknown preset names overwrite definitions with TRaSH instead of returning Validation error, and `preferred_mb_per_min` isn't clamped to `[min, max]`.
- **[REV3-040] Infinite `ffprobe` Re-Probe Loop When `ffprobe` Is Missing or Fails on Corrupt Files** (`crates/marquee-core/src/scanner.rs:281-358`): `media_info_json == None` causes full re-probe + rollup rewrite on every incremental scan. Check `ffprobe_available()` and record a probe sentinel.
- **[REV3-041] Blocking `std::fs` Calls on Tokio Worker Threads in `scanner.rs` & `importer.rs`** (`crates/marquee-core/src/scanner.rs:225`, `232`, `444`, `477`; `crates/marquee-core/src/importer.rs:339-371`, `814-846`): Synchronous `canonicalize`/`exists`/`metadata` on network mounts should run inside `spawn_blocking` or `tokio::fs`.
- **[REV3-042] `apply_organize` Chain/Swap Skips, Broken Rollback, Ghost Rename, & TOCTOU Overwrite** (`crates/marquee-core/src/importer.rs:819-979`): Sequential renames skip swaps/chains, raw `fs::rename` rollback fails on case-only/EXDEV, missing DB row returns `Ok(())` without rolling back disk, and pre-check `exists()` misses dangling symlinks / races.
- **[REV3-043] `scan_library` Fail-Fast Abort & $O(N^2)$ Rollup Amplification in `scan_target`** (`crates/marquee-core/src/scanner.rs:225`, `336-358`, `452-454`, `701-705`): One inaccessible target or >512-char path aborts the whole library scan, and `upsert_media_file` per file runs $N$ serialized rollups on initial scan.
- **[REV3-044] Unmounted/Empty Root Mountpoint Causes Mass Pruning & Permanent Unmonitoring** (`crates/marquee-core/src/scanner.rs:232-255`): An empty disconnected mount dir deletes all `media_files` and unmonitors the whole library when `unmonitor_deleted_media` is enabled.
- **[REV3-045] Unix `chmod` Hardening Gaps** (`crates/marquee-core/src/media_fs.rs:472-503`; `crates/marquee-domain/src/naming.rs:206-213`): `normalize_octal` permits SUID/SGID/`0000` modes, and `create_dir_all_with_perms` chmods only leaf dirs while unconditionally altering existing parent dirs / symlinks.
- **[REV3-046] Usenet `download_url` Bypasses Server-Side DNS/Redirect SSRF Checks & Claims Created Before URL Check** (`crates/marquee-core/src/acquisition/grab.rs:134-140`, `266-356`, `935-956`): Validate URLs up front before Step A and resolve DNS/redirects (or prefetch bounded NZB) on Marquee before forwarding Usenet URLs.
- **[REV3-047] Blocking `std::fs::metadata` in `plan_import_files` on Async Tokio Worker** (`crates/marquee-core/src/acquisition/cdh.rs:843-848`): Capture file sizes inside `discover_output_files`'s `spawn_blocking` task.
- **[REV3-048] Indexer `use_proxy` Ignored, Single Broken Indexer Aborts Whole Search/RSS, & Rate-Limit Backoff Mismatch** (`crates/marquee-core/src/acquisition/mod.rs:1050-1139`; `crates/marquee-core/src/acquisition/search.rs:265-282`, `588-605`): Wire proxy fail-closed when `use_proxy == true`, isolate broken indexers per iteration, don't penalize local governor throttles as upstream errors, and honor HTTP 429 `Retry-After` on first 429.

---

## Low Findings

- **[REV3-049] Missing Secondary Indexes on `collection_parts(tmdb_movie_id)`, `anime_id_mappings(source/imdb_id)`, `custom_formats/quality_profiles(source, external_id)`** (`crates/marquee-db/src/migration/m20260101_000001_v2_initial.rs:481-569`, `900-941`, `1216-1241`).
- **[REV3-050] `remove_media_file` Returns Pre-Tx `episode_ids` & `compiled_ruleset` Reads 3 Tables Outside Snapshot Tx** (`crates/marquee-core/src/targets.rs:1241-1247`; `crates/marquee-core/src/quality.rs:281-291`).
- **[REV3-051] Re-Importing Existing File In-Place with `replace_existing: true` Falsely Reports Upgrade** (`crates/marquee-core/src/importer.rs:342-363`, `589`, `677`).
- **[REV3-052] Silent Leak of `.marquee-bak-*` and Stale Files When Recycle Bin Move Fails** (`crates/marquee-core/src/importer.rs:640-663`): Emit `tracing::warn!` on failure.
