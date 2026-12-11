# Batch 5 — Core Runtime, Jobs, Outbox & Filesystem Pipeline (`marquee-core`)

- **Status:** Fixed
- **Mode:** Report-only → Fixed (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B5-`

## File Inventory

- [x] `crates/marquee-core/src/lib.rs`
- [x] `crates/marquee-core/src/runtime.rs`
- [x] `crates/marquee-core/src/config_store.rs`
- [x] `crates/marquee-core/src/error.rs`
- [x] `crates/marquee-core/src/events.rs`
- [x] `crates/marquee-core/src/jobs.rs`
- [x] `crates/marquee-core/src/outbox.rs`
- [x] `crates/marquee-core/src/media_fs.rs`
- [x] `crates/marquee-core/src/scanner.rs`
- [x] `crates/marquee-core/src/importer.rs`

## Checklist

- Zero DB write transactions held across external HTTP calls, `ffprobe`, or disk I/O — **Clean** (all `ffprobe`, TMDB calls, directory walks, and file transfers run outside `write_tx`)
- Zero mutable process-global state (`OnceLock`, global mutexes/caches) — **Clean** (all caches, semaphores, rate limiters, and task trackers live inside `AppRuntime`)
- Symlink attacks, path traversal outside root folders, atomic transfers & rollback — **Mostly clean** (`ensure_within_root` walks every component with `symlink_metadata`, two-phase organize + rollback, post-commit file retirement; 1 High standalone-target bug `AUD-B5-001`, 1 Medium errno bug `AUD-B5-003`, 1 Medium missing free-space guard `AUD-B5-002`)
- Job engine crash recovery, `CancellationToken` graceful drain, duplicate-job prevention — **Clean** (heartbeat lease renewal, `recover_stale_leases` on startup + 30s reaper, `idx_jobs_active_dedup`, panic catching; minor edge cases in `AUD-B5-006`, `AUD-B5-008`)
- Transactional outbox guarantees — **Clean** (`enqueue_in_tx` inside domain `write_tx`, `(topic, dedup_key)` batch coalescing, lease extension, `catch_unwind`, graceful release on shutdown)
- SSE event bus (`events.rs`) — **Clean** (512-capacity broadcast channel, secret-free payloads)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 1 | 4 | 3 | **8** |

---

## Findings

### AUD-B5-001 [HIGH] [Broken] `ImportService::apply_organize` and `import_file` Fail on Standalone Movie Targets (`folder_path` Is a File)
- **Location:** `crates/marquee-core/src/importer.rs:365-372, 1058-1075`, `crates/marquee-core/src/scanner.rs:235-248, 286-295, 1954-1980`
- **Root Cause & Impact:** `ScannerService` explicitly creates standalone movie targets (for movies placed directly in a root folder or multi-version siblings in a shared folder) where `version_targets.folder_path` is the file's relative path (e.g. `"Movie.2024.mkv"` or `"Collection/Movie.2024.mkv"`) and `media_files.relative_path` is `"Movie.2024.mkv"`. However, `ImportService::apply_organize` and `import_file` assume `resolve_target_dir(&root, &target.folder_path)` is always a directory and join `relative_path` onto it (`target_dir_canon.join(&item.current_relative_path)` → `/root/Movie.2024.mkv/Movie.2024.mkv`). As a result, `symlink_metadata` returns `ENOTDIR`, causing `apply_organize` to silently skip every file and `import_file` to fail when upgrading/importing into a standalone movie target.
- **Recommended Fix:** In `importer.rs`, detect when `target_dir_canon.is_file()` (or resolve `base_dir = if target_dir_canon.is_file() { target_dir_canon.parent() } else { target_dir_canon }`) so standalone movie targets resolve their file paths relative to their containing directory (and update `version_targets.folder_path` when renamed/organized).

### AUD-B5-002 [MEDIUM] [Unwired Setting / Disk Safety] `MediaManagementConfig::minimum_free_space_mb` Is Never Enforced Before Imports
- **Location:** `crates/marquee-domain/src/naming.rs:81, 129`, `crates/marquee-core/src/importer.rs:345-430`
- **Root Cause & Impact:** `MediaManagementConfig` defines `minimum_free_space_mb` (default `100` MB), persists it in settings, and exposes it in Media Management Settings UI, but neither `ImportService::import_file` nor `media_fs::atomic_transfer_file` ever checks available disk space on the destination root folder before copying or cross-device moving multi-gigabyte media files. A full volume will exhaust disk space mid-copy instead of failing fast cleanly.
- **Recommended Fix:** Before `transfer_primary_and_sidecars` (when transfer mode can consume disk space, i.e. `Copy` or cross-device `Move` / `HardlinkOrCopy` fallback), check available bytes on `dest_abs.parent()` (via `sysinfo` or `statvfs`) and reject the import if `available_bytes < cfg.minimum_free_space_mb * 1024 * 1024 + required_bytes`.

### AUD-B5-003 [MEDIUM] [Logic / Platform Bug] `is_cross_device_error` Misclassifies Linux `EEXIST` (`17`) as a Cross-Device Move Error
- **Location:** `crates/marquee-core/src/media_fs.rs:474-476`
- **Root Cause & Impact:** `is_cross_device_error` checks `matches!(err.raw_os_error(), Some(18) | Some(17))` unconditionally on all platforms. While `17` is `ERROR_NOT_SAME_DEVICE` on Windows, on Linux/Unix `errno 17` is `EEXIST` (File exists) and `EXDEV` is `18`. When `std::fs::rename(src, dest)` returns `EEXIST` on Linux (e.g. destination is a non-empty directory), `atomic_transfer_file` misclassifies it as a cross-device move and performs an unnecessary full file copy before failing.
- **Recommended Fix:** Gate `Some(18)` behind `#[cfg(unix)]` and `Some(17)` behind `#[cfg(windows)]` (alongside `err.kind() == ErrorKind::CrossesDevices`).

### AUD-B5-004 [MEDIUM] [Performance / Bloat] `LibraryScanJobHandler` Stores Full Unmatched File Lists (Up to 10,000 Entries) in `jobs.result_json`
- **Location:** `crates/marquee-core/src/scanner.rs:1915-1960`
- **Root Cause & Impact:** `LibraryScanJobHandler` embeds the full `LibraryScanReport` (which includes `unmatched_files: Vec<UnmatchedFile>` up to `MAX_UNMATCHED_FILES = 10_000` plus all `warnings` — and for `library_scan_all`, an array of all library reports) directly into `jobs.result_json`. Every `GET /api/v1/jobs` list call deserializes and returns `result` for every job row, causing multi-megabyte DB rows and slow Jobs UI polling on large libraries with unmatched files.
- **Recommended Fix:** Store a compact summary in `jobs.result_json` (counts + a capped preview of e.g. 50 warnings/unmatched paths) instead of all 10,000 `UnmatchedFile` objects.

### AUD-B5-005 [MEDIUM] [Performance] Per-File Write Transactions When Pruning Missing Target Folders & N+1 Updates in `apply_unmonitor_deleted`
- **Location:** `crates/marquee-core/src/scanner.rs:395-416, 1836-1850`
- **Root Cause & Impact:**
  1. When a target's folder disappears (`!target_exists`), `scan_target` calls `self.targets.remove_media_file()` in a loop, executing a separate `write_tx` and full `recompute_target_rollups` per file (for a 500-episode series, 500 sequential write transactions and 500 rollup recomputations).
  2. `apply_unmonitor_deleted` loops over each `ep_id` issuing individual `SELECT` + `UPDATE` queries inside `write_tx` (whereas `scan_target`'s inline prune path at line 779 batches them cleanly in chunks of 250).
- **Recommended Fix:** Batch-delete all `existing_files` for a missing target in a single `write_tx` + one `recompute_target_rollups` call, and batch `version_target_episodes` unmonitor updates in chunks of `SCAN_DB_BATCH_CHUNK`.

### AUD-B5-006 [LOW] [Consistency] `OrganizeApplyJobHandler` Only Accepts Integer `target_id` in Payload
- **Location:** `crates/marquee-core/src/importer.rs:1918-1922`
- **Root Cause & Impact:** `OrganizeApplyJobHandler` parses `target_id` with `Value::as_i64` only, whereas `RecomputeProfileCutoffsHandler` (`runtime.rs:73`) and `LibraryScanJobHandler` (`scanner.rs:1891`) accept either an integer or a stringified ID (consistent with `VersionTargetId` serializing as a JSON string in v1).
- **Recommended Fix:** Use `.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok()))`.

### AUD-B5-007 [LOW] [Consistency] Unchunked `media_file_episodes` `IN (...)` Queries
- **Location:** `crates/marquee-core/src/scanner.rs:334, 766, 1828`, `crates/marquee-core/src/importer.rs:1374`
- **Root Cause & Impact:** These four queries pass all `file_ids` in a single `is_in(...)` clause while surrounding queries in `scanner.rs` chunk at `SCAN_DB_BATCH_CHUNK = 250`.
- **Recommended Fix:** Chunk `is_in` queries at 250–500 items for consistency.

### AUD-B5-008 [LOW] [Edge Case] `JobEngine::cancel` Clears Entire `pending_cancellations` Set at 1,024 Entries
- **Location:** `crates/marquee-core/src/jobs.rs:413-418`
- **Root Cause & Impact:** When `pending.len() >= 1024`, `pending.clear()` drops all previously queued cancellation markers rather than evicting stale entries.
- **Recommended Fix:** Keep `pending_cancellations` bounded with a TTL cache (like `moka::future::Cache` with a short TTL) or prune non-running IDs instead of clearing all entries.
