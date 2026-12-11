# Batch 6 — Core Domain Services & Acquisition (`marquee-core`)

- **Status:** Fixed
- **Mode:** Report-only → Fixed (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B6-`

## File Inventory

- [x] `crates/marquee-core/src/acquisition/mod.rs`
- [x] `crates/marquee-core/src/acquisition/search.rs`
- [x] `crates/marquee-core/src/acquisition/grab.rs`
- [x] `crates/marquee-core/src/acquisition/cdh.rs`
- [x] `crates/marquee-core/src/catalog.rs`
- [x] `crates/marquee-core/src/libraries.rs`
- [x] `crates/marquee-core/src/targets.rs`
- [x] `crates/marquee-core/src/quality.rs`
- [x] `crates/marquee-core/src/tags.rs`
- [x] `crates/marquee-core/src/read_models.rs`
- [x] `crates/marquee-core/src/media_servers.rs`
- [x] `crates/marquee-core/src/notifications.rs`
- [x] `crates/marquee-core/src/settings.rs`
- [x] `crates/marquee-core/src/system.rs`

## Checklist

- Grab / active download claim & delayed-grab race conditions — **2 Medium** (`AUD-B6-003`, `AUD-B6-004`)
- Completed Download Handling (`cdh.rs`) & Prowlarr/RSS/Sweep pipelines — **Clean**
- N+1 / unbounded queries in `read_models.rs` — **2 Medium** (`AUD-B6-007`, `AUD-B6-008`)
- Backup/restore, log tailing, and filesystem browsing confinement/size caps in `system.rs` — **Clean** (`resolve_confined_regular_file`, `MAX_BACKUP_BYTES`, `MAX_LOG_TAIL_BYTES`, `redact_urls_in_text`; minor blocking I/O note `AUD-B6-009`)
- Encrypted secret handling & SSRF/origin checks in `settings.rs`, `media_servers.rs`, `notifications.rs` — **2 High** (`AUD-B6-001`, `AUD-B6-002`), **1 Medium** (`AUD-B6-006`)
- Rollup consistency & cascade deletes in `catalog.rs`, `libraries.rs`, `targets.rs`, `tags.rs`, `quality.rs` — **1 Medium** (`AUD-B6-005`)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 2 | 6 | 1 | **9** |

---

## Findings

### AUD-B6-001 [HIGH] [Security / Secret Exfiltration] `test_tmdb_with_url` & `test_tvdb_with_url` Send Stored Secrets to Unverified `override_base_url`
- **Location:** `crates/marquee-core/src/settings.rs:861-925`
- **Root Cause & Impact:** When `override_api_key` (or `override_pin`) is `None`, `test_tmdb_with_url` and `test_tvdb_with_url` fall back to the stored encrypted `tmdb_api_key` / `tvdb_api_key` / `tvdb_pin` while accepting an arbitrary `override_base_url` without verifying `same_url_origin` against the saved base URL (or default TMDB/TVDB origin). A caller with `system.settings` permission can pass `override_base_url = "https://attacker.example"` with `override_api_key = None` and exfiltrate the decrypted TMDB/TVDB API key and subscriber PIN.
- **Recommended Fix:** Whenever falling back to a stored secret and `override_base_url` is provided, require `same_url_origin(effective_override_url, effective_saved_url)` (returning `CoreError::validation` if the origin differs unless a fresh `override_api_key` is explicitly provided).

### AUD-B6-002 [HIGH] [Broken / Crypto AAD Mismatch] `list_jellyfin_auth_users` Fails to Decrypt Media Server Tokens Created by `MediaServerService`
- **Location:** `crates/marquee-core/src/external_auth.rs:1244`, `crates/marquee-core/src/media_servers.rs:206-230`
- **Root Cause & Impact:** `MediaServerService::encrypt_token_for_id` encrypts `media_servers.api_token_enc` using per-row AAD `format!("media_servers:{id}:api_token")`, falling back to legacy static AAD `b"marquee:media_server:api_token"` only on decrypt. However, `ExternalAuthService::list_jellyfin_auth_users` (`external_auth.rs:1244`) decrypts `server.api_token_enc` using **only** the legacy static `MEDIA_SERVER_TOKEN_AAD`. Every newly created or updated Jellyfin/Emby media server therefore fails AEAD decryption when listing users for explicit Jellyfin auth grants.
- **Recommended Fix:** Try per-row AAD `format!("media_servers:{}:api_token", server.id)` first in `list_jellyfin_auth_users` and fall back to legacy `MEDIA_SERVER_TOKEN_AAD` (or delegate token decryption to a shared helper on `MediaServerService`).

### AUD-B6-003 [MEDIUM] [Logic] `auto_search_and_grab` Bypasses Delay Profiles
- **Location:** `crates/marquee-core/src/acquisition/search.rs:1112`
- **Root Cause & Impact:** `auto_search_and_grab` submits accepted releases directly via `grab_release` instead of `hold_or_grab_release`, completely bypassing configured Delay Profiles during automatic searches.
- **Recommended Fix:** Route automatic search grabs through `hold_or_grab_release` and handle both `Grabbed` and `Delayed` outcomes.

### AUD-B6-004 [MEDIUM] [Concurrency] Race Condition in Delayed-Grab Overlap Detection
- **Location:** `crates/marquee-core/src/acquisition/grab.rs:767`
- **Root Cause & Impact:** Delayed-grab overlap detection reads existing pending rows and then supersedes/inserts within a transaction without locking the target row (on PostgreSQL) or enforcing a uniqueness constraint on overlapping pending grabs. Concurrent requests can both observe no competing hold and insert overlapping pending grabs, allowing an inferior release to grab first depending on processing order.
- **Recommended Fix:** Lock the target row (`lock_exclusive()` on PostgreSQL, serialized by `BEGIN IMMEDIATE` on SQLite) inside the `write_tx` before evaluating and inserting/superseding pending delayed grabs.

### AUD-B6-005 [MEDIUM] [Data Integrity] `delete_media_item` and `delete_target` Delete Disk Files Before Committing DB Deletion
- **Location:** `crates/marquee-core/src/targets.rs:754-759, 800-805`
- **Root Cause & Impact:** Both `delete_media_item` and `delete_target` remove/recycle files on disk before executing the DB `write_tx` that deletes the corresponding rows. If the DB transaction fails, the files are already gone while the DB rows remain.
- **Recommended Fix:** Commit the DB deletion transaction first (capturing the verified file paths to delete/recycle), then perform post-commit disk deletion/recycling (matching `ImportService::import_file`'s post-commit retirement pattern) and log/report any filesystem cleanup errors cleanly.

### AUD-B6-006 [MEDIUM] [Validation / Atomicity] `update_metadata` Skips Base URL Validation & Non-Atomic Secret Updates
- **Location:** `crates/marquee-core/src/settings.rs:730-755, 810-845`
- **Root Cause & Impact:** `SettingsService::update_metadata` does not validate `tmdb_base_url` or `tvdb_base_url` with `validate_base_url` before persisting (allowing malformed or cloud-metadata URLs to be saved), and both `update_metadata` and `update_automation_with_secrets` write public settings and encrypted secrets in two separate transactions instead of atomically via `ConfigStore::set_json_and_secret_json`.
- **Recommended Fix:** Validate non-empty `tmdb_base_url`/`tvdb_base_url` with `validate_base_url` in `update_metadata`, and use `set_json_and_secret_json` in both `update_metadata` and `update_automation_with_secrets` when secrets change.

### AUD-B6-007 [MEDIUM] [Performance] `ReadModelService::dashboard()` Loads All `media_items` and `version_targets` Into Memory
- **Location:** `crates/marquee-core/src/read_models.rs:324, 340`
- **Root Cause & Impact:** `dashboard()` fetches every row from `media_items` and `version_targets` into memory just to compute KPI counts and sums. On large libraries (10k+ items), every dashboard load performs unbounded full-table reads and allocations.
- **Recommended Fix:** Replace full-table `.all()` loads with SQL `COUNT`/`SUM` aggregate queries and fetch only the bounded rows needed for recent activity and upcoming calendar cards.

### AUD-B6-008 [MEDIUM] [Performance] `ReadModelService::browse()` Paginates Only After Building & Sorting All Cards In Memory
- **Location:** `crates/marquee-core/src/read_models.rs:698, 924`
- **Root Cause & Impact:** `browse()` loads all matching targets, constructs all `BrowseTargetCard`s, sorts the entire list in memory, and only then slices the requested page. Query cost, memory usage, and CPU scale with total library size rather than `page_size`.
- **Recommended Fix:** Push standard filtering, ordering, and `LIMIT`/`OFFSET` pagination into SQL for common browse queries, computing facets only when requested.

### AUD-B6-009 [LOW] [Reliability] Blocking Filesystem Calls on Async Tokio Thread in `SystemService::health()`
- **Location:** `crates/marquee-core/src/system.rs:265-272`
- **Root Cause & Impact:** `SystemService::health()` calls synchronous `p.exists() || !p.is_dir()` on every root folder directly on the async runtime thread. If a root folder is on a stalled NFS/SMB mount, it blocks a Tokio worker thread.
- **Recommended Fix:** Offload root-folder existence checks in `health()` to `tokio::task::spawn_blocking` (matching `diskspace()` and `browse_fs()`).
