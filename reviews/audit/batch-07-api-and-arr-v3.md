# Batch 7 — HTTP API (`/api/v1/*`) & Arr v3 Bridge

- **Status:** Fixed
- **Mode:** Report-only → Fixed (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B7-`

## File Inventory

### `marquee-server` (remaining routes & entry point)
- [x] `crates/marquee-server/src/main.rs`
- [x] `crates/marquee-server/src/lib.rs`
- [x] `crates/marquee-server/src/error.rs`
- [x] `crates/marquee-server/src/routes/mod.rs`
- [x] `crates/marquee-server/src/routes/acquisition.rs`
- [x] `crates/marquee-server/src/routes/dashboard.rs`
- [x] `crates/marquee-server/src/routes/events.rs`
- [x] `crates/marquee-server/src/routes/integrations.rs`
- [x] `crates/marquee-server/src/routes/jobs.rs`
- [x] `crates/marquee-server/src/routes/libraries.rs`
- [x] `crates/marquee-server/src/routes/media.rs`
- [x] `crates/marquee-server/src/routes/media_management.rs`
- [x] `crates/marquee-server/src/routes/quality.rs`
- [x] `crates/marquee-server/src/routes/settings.rs`
- [x] `crates/marquee-server/src/routes/system.rs`
- [x] `crates/marquee-server/src/routes/tags.rs`

### `marquee-arr-v3`
- [x] `crates/marquee-arr-v3/src/lib.rs`
- [x] `crates/marquee-arr-v3/src/activity.rs`
- [x] `crates/marquee-arr-v3/src/media.rs`
- [x] `crates/marquee-arr-v3/src/quality.rs`
- [x] `crates/marquee-arr-v3/src/system.rs`

*(Note: `routes/auth.rs`, `routes/iam.rs`, `routes/security.rs`, `router.rs`, `middleware.rs`, `proxy.rs`, `logging.rs`, `spa.rs` were already audited in Batch 1.)*

## Checklist

- Every route enforces the right RBAC permission — **Clean** (minor info-disclosure note on `system/status` in `AUD-B7-004`)
- `GET` handlers never perform DB writes — **Clean** across both `marquee-server` and `marquee-arr-v3`
- Long-running actions enqueue jobs and return `202 Accepted` `{ job_id }` — **1 Medium** (`AUD-B7-003` inline Prowlarr sync)
- Error redaction, input validation, and `utoipa` schemas — **Clean** (`ApiError` masks internal errors, `utoipa` synced in Batch 0)
- SSE (`routes/events.rs`) — **Clean** (`SseUserGuard` RAII cleanup, semaphore permit held in stream, RBAC event filtering, `Lagged` -> `system.resync`, shutdown termination)
- `marquee-arr-v3` DAG & scope isolation — **Zero direct SeaORM queries**, **1 Medium** scope-isolation gap on quality profiles (`AUD-B7-002`)
- Server startup wiring (`main.rs`) — **1 Medium** unwired custom CA loader (`AUD-B7-001`)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 0 | 3 | 1 | **4** |

---

## Findings

### AUD-B7-001 [MEDIUM] [Broken Feature] `main.rs` Uses `HttpClientFactory::new_default()` Instead of `from_config_dir(&config_dir)`
- **Location:** `crates/marquee-server/src/main.rs:78`
- **Root Cause & Impact:** `HttpClientFactory::from_config_dir(&config_dir)` (`crates/marquee-integrations/src/http.rs:469`) implements automatic loading of custom CA certificates (`.pem`/`.crt`/`.cer`) from `$CONFIG_DIR/certs/`, but `main.rs:78` constructs `HttpClientFactory::new_default()` instead. As a result, `from_config_dir` has zero callers in the workspace and custom homelab CA certificates placed in `$CONFIG_DIR/certs/` are silently ignored at runtime.
- **Recommended Fix:** Replace `HttpClientFactory::new_default()` with `HttpClientFactory::from_config_dir(&config_dir)` in `crates/marquee-server/src/main.rs:78`.

### AUD-B7-002 [MEDIUM] [Security / Scope Isolation] `marquee-arr-v3` Quality Profile Handlers Do Not Enforce `ArrScope`
- **Location:** `crates/marquee-arr-v3/src/quality.rs:710-722, 764-817`
- **Root Cause & Impact:** `list_quality_profiles`, `get_quality_profile`, `update_quality_profile`, and `delete_quality_profile` do not filter or validate profiles against the active `ArrScope` (`Radarr` vs `Sonarr` vs `Library`). A Radarr-scoped client hitting `/radarr/api/v3/qualityprofile` sees Sonarr/Anime-specific profiles and can overwrite or delete them by ID (and vice versa for `/sonarr/api/v3`).
- **Recommended Fix:** Extract `ArrScopeExt(scope)` in `list_quality_profiles`, `get_quality_profile`, and `delete_quality_profile`; filter `list_quality_profiles` to profiles compatible with `scope` (matching `"any"` or the scope's media types), and reject out-of-scope IDs with `404 Not Found` before returning, updating, or deleting.

### AUD-B7-003 [MEDIUM] [Invariant / Reliability] `POST /api/v1/indexers/prowlarr/sync` Runs Synchronously Inline Instead of Enqueuing `JOB_PROWLARR_SYNC`
- **Location:** `crates/marquee-server/src/routes/acquisition.rs:1792-1818`
- **Root Cause & Impact:** Unlike other sync endpoints (and despite `JOB_PROWLARR_SYNC` already being registered in `AppRuntime`), `POST /api/v1/indexers/prowlarr/sync` executes `sync_prowlarr(...)` inline and returns `200 OK`. A slow or unreachable Prowlarr instance holds the HTTP request open across multiple outbound requests instead of returning `202 Accepted` `{ job_id }`. *(Note: switching the HTTP response to `202 Accepted` requires updating the frontend caller in `ui/src/api/acquisition.ts` and `ui/src/views/settings/IndexersSettingsView.vue` + regenerating OpenAPI schema.)*
- **Recommended Fix:** Decide whether to keep inline sync (with strict timeout) for instant UI feedback when overriding `base_url`/`api_key` in the settings modal, or enqueue `JOB_PROWLARR_SYNC` and return `202 Accepted` `{ job_id }` when syncing the saved Prowlarr configuration.

### AUD-B7-004 [LOW] [Hardening] `GET /api/v1/system/status` Exposes Host `config_dir` to `library.view` Users & `validate_safe_filename` Allows Control Chars
- **Location:** `crates/marquee-server/src/routes/system.rs:297-309, 463`, `crates/marquee-core/src/system.rs:508-524`
- **Root Cause & Impact:**
  1. `GET /api/v1/system/status` only requires `library.view`, exposing the host filesystem `config_dir` path and `secret_key_source` to read-only `Viewer` accounts.
  2. `SystemService::validate_safe_filename` does not reject ASCII control characters (`\r`/`\n`), which could cause `download_backup`'s `Content-Disposition` header construction (`routes/system.rs:463`) to fail with `500` instead of `400`.
- **Recommended Fix:** Redact `config_dir` / `secret_key_source` in `system_status` when `!principal.has_permission("system.settings")` (or gate those fields), and reject `trimmed.chars().any(char::is_control)` in `SystemService::validate_safe_filename`.
