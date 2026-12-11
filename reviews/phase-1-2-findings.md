# Independent Code Review Findings — Marquee v2.0 (Phases 1A–2H-2)

- **Reviewer:** 4-Shard Parallel Adversarial Audit (`DB/Core`, `Server/Arr-v3/Domain`, `Integrations Core/Downloads`, `Integrations Indexers/Metadata/QualitySync`)
- **Date:** 2026-12-09
- **Reviewed Commit:** `6dfecb1`
- **Overall Verdict:** `Ready with Fixes`

## Executive Summary
A comprehensive read-only audit across all 6 workspace crates (`marquee-domain`, `marquee-db`, `marquee-integrations`, `marquee-core`, `marquee-arr-v3`, `marquee-server`) at commit `6dfecb1` confirmed strong structural fundamentals: the 6-crate DAG, 100% `rustls` / zero-OpenSSL / zero-`serde_yaml` hygiene, zero mutable `OnceLock` globals, 61-table SQLite/PostgreSQL schema parity, `parser.rs`, `download_state.rs`, `seed.rs`, `pagination.rs`, `plex_discovery.rs`, and `tmdb.rs` are clean. However, 50 actionable findings (14 HIGH, 23 MEDIUM, 13 LOW) remain across lease/lock fencing on PostgreSQL, RBAC/SSE authorization boundaries, secret transplantation & redaction, SSRF/redirect/URL-validation bypasses, recursion/XML-RPC stack overflow guards, and quality-sync/scoring edge cases. Every item below is scheduled for immediate remediation in Phase 2H-3 before Phase 3A begins.

| Severity | Count | Summary |
| :--- | :---: | :--- |
| CRITICAL | 0 | None found |
| HIGH | 14 | Lease/lock races (jobs, outbox, last-admin, sessions), `v2:` AAD fallback, RBAC/SSE bypasses, naming & XML-RPC depth DoS, download/redirect SSRF, GitHub API & manifest path bypasses, Sonarr Remux spec mismatch |
| MEDIUM | 23 | Config downgrade/cache races, PG ReadDb RW pool, library/cancel/outbox edge cases, CF proxy header ordering, `/api/v3/system/status` unauth, scorer/compiled/simple cutoff bugs, notification error redaction, SOCKS5 proxy, session/Deluge races, resilience/Fribb/Profilarr/bad_groups/RSS edge cases |
| LOW | 13 | Error-code substring checks, VARCHAR bounds, `cancel_job` perm check, hygiene `\r`/`\n` trim, release profile backtrack fail-open, OpenAPI path schema types, Discord v10/Debug redaction, `ffprobe` non-UTF8, blackhole byte cap, SAB overflow/mapping root, `formatItems`, AniList empty error, Prowlarr IPv6 `host:port`, `cached_session_invalidate_if_matches` |

---

## Findings

### [REV-001] `JobEngine::recover_stale_leases` Performs Unguarded `ActiveModel::update` and Zombie Workers Lack Lease Fencing
- **Severity:** HIGH
- **Category:** Concurrency
- **Location:** `crates/marquee-core/src/jobs.rs:120-138, 410-458, 634-660, 750-804` (`JobEngine::recover_stale_leases`, `JobEngine::execute_claimed_job`, `JobContext::report_progress`)
- **Evidence & Root Cause:** `recover_stale_leases` selects expired `running` jobs without `FOR UPDATE SKIP LOCKED` on PostgreSQL and executes `active.update(tx)` without filtering on `state = 'running'`, `attempts`, or `leased_until`. Heartbeats ignore `rows_affected == 0` instead of cancelling zombie execution, `report_progress` omits `attempts`, and completion writes update `job_schedules` / publish `DomainEvent`s without checking `rows_affected > 0`.
- **Concrete Trigger / Impact:** Under PostgreSQL `READ COMMITTED`, a concurrent completion or heartbeat renewal can be overwritten back to `queued`/`failed` (or fail `idx_jobs_active_dedup`), and zombie workers corrupt schedules/events.
- **Recommended Fix & Regression Test:** Add PG `LockType::Update` + `LockBehavior::SkipLocked`, switch recovery to guarded `update_many` on `(id, state='running', attempts, leased_until)`, fence `report_progress` on `attempt`, cancel heartbeat loop on `0` rows affected, and gate schedule updates / terminal events on `rows_affected > 0`.

---

### [REV-002] `OutboxDispatcher::recover_stale_processing` Uses Unguarded `ActiveModel::update` and `process_batch` Lacks Lease Renewal / Attempt Fencing
- **Severity:** HIGH
- **Category:** Concurrency
- **Location:** `crates/marquee-core/src/outbox.rs:99-143, 244-356` (`OutboxDispatcher::recover_stale_processing`, `OutboxDispatcher::process_batch`)
- **Evidence & Root Cause:** `recover_stale_processing` calls unguarded `active.update(tx)` without PG row locks or state/attempt/lease predicates; `process_batch` dispatches up to 50 sequential deliveries under a single 120s lease without renewal and omits `attempts`/`leased_until` and `rows_affected > 0` checks on terminal updates.
- **Concrete Trigger / Impact:** Concurrent recovery/dispatch on PG `READ COMMITTED` or slow HTTP batches >120s cause duplicate outbound deliveries and summary counter skew.
- **Recommended Fix & Regression Test:** Guard recovery and terminal `update_many` with `(id, state, attempts, leased_until)`, apply PG `SkipLocked`, extend batch lease mid-batch past half-lease, clamp backoff shift `(next_attempts - 1).clamp(0, 6)`, and gate counters on `rows_affected > 0`.

---

### [REV-003] `ConfigStore::decrypt_entry` Falls Back to Empty AAD for `v2:` Ciphertexts
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-core/src/config_store.rs:66-75` (`ConfigStore::decrypt_entry`)
- **Evidence & Root Cause:** `decrypt_entry` falls back to `b""` AAD whenever `"setting:{key}"` fails, without checking `ciphertext.starts_with("v1:")`. `SecretKey::encrypt()` produces `v2:` ciphertexts with `b""` AAD for other tables.
- **Concrete Trigger / Impact:** A `v2:` ciphertext from another DB table can be transplanted into `settings` and decrypted under any setting key, defeating AEAD context binding.
- **Recommended Fix & Regression Test:** Restrict empty-AAD fallback strictly to `ciphertext.starts_with("v1:")`; test that empty-AAD `v2:` ciphertext fails decryption in `ConfigStore`.

---

### [REV-004] `ensure_not_last_admin` Checks `target_user.disabled` Before Locking `roles(Admin)` on PostgreSQL
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-core/src/auth.rs:874-930` (`ensure_not_last_admin`)
- **Evidence & Root Cause:** `target_user` is queried unlocked and returns `Ok(())` when `disabled == true` before locking `roles(Admin)` on PostgreSQL.
- **Concrete Trigger / Impact:** Under concurrent re-enable of disabled Admin B + disable of Admin A + delete/demote of Admin B on PostgreSQL `READ COMMITTED`, zero active Admins can remain.
- **Recommended Fix & Regression Test:** On PostgreSQL, lock `roles(Admin)` first and then lock `target_user` exclusively before inspecting `disabled` and counting active admins.

---

### [REV-005] Session Cache Resurrection on `logout`/`invalidate_user` and `login_local` TOCTOU Across Argon2 Verification
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-core/src/auth.rs:334-579` (`AuthService::login_local`, `AuthService::logout`, `AuthService::authenticate_session`)
- **Evidence & Root Cause:** `authenticate_session` populates `SessionStore.cache` after querying `ReadDb` without checking whether an invalidation occurred mid-flight; `login_local` uses the pre-Argon2 `users` row inside `write_tx` without re-verifying `!disabled` and matching `password_hash`.
- **Concrete Trigger / Impact:** In-flight requests resurrect logged-out sessions in cache for up to 30s; logins queued across Argon2 can mint 30-day sessions for freshly disabled/password-rotated accounts.
- **Recommended Fix & Regression Test:** Re-fetch/verify `users` inside `login_local`'s `write_tx` and fence `authenticate_session` cache inserts with a monotonic invalidation epoch.

---

### [REV-006] RBAC Bypass on Library & Root-Folder Deletion (`library.manage` Enforced Instead of `library.delete`)
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-server/src/routes/libraries.rs:319-380` (`delete_library`, `delete_root_folder`)
- **Evidence & Root Cause:** Both DELETE handlers check `library.manage` rather than `library.delete`, which `seed.rs` withholds from the standard `User` role.
- **Concrete Trigger / Impact:** Any `User` principal or `library.manage`-scoped API key can delete libraries and root folders.
- **Recommended Fix & Regression Test:** Enforce `principal.require_permission("library.delete")?` in both handlers and add `403`/`204` tests in `vertical_slice.rs`.

---

### [REV-007] Unfiltered SSE Stream Leaks System Job & Download Queue Events to `library.view`-Only Principals
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-server/src/routes/events.rs:32-64` (`sse_events`)
- **Evidence & Root Cause:** `sse_events` only requires `library.view` and broadcasts all `DomainEvent` variants unfiltered, including non-library `Job*` errors, `HealthUpdated`, and `QueueUpdated`/`Download*` events.
- **Concrete Trigger / Impact:** Read-only `Viewer` principals receive system operational errors and download queue details denied by `/api/v1/jobs`.
- **Recommended Fix & Regression Test:** Filter emitted `DomainEvent`s by `system.settings` and `queue.view` captured on connection open.

---

### [REV-008] Unbounded Recursion in `expand_braced_tokens` Allows Stack-Overflow Process Crash
- **Severity:** HIGH
- **Category:** Resource/DoS
- **Location:** `crates/marquee-domain/src/naming.rs:622-687` (`expand_braced_tokens`)
- **Evidence & Root Cause:** Nested `{...}` tokens trigger unbounded recursion (`expand_braced_tokens(inner, ...)`).
- **Concrete Trigger / Impact:** ~15,000 nested braces (`~30 KB`) overflow the 2 MB Tokio worker stack and abort the server.
- **Recommended Fix & Regression Test:** Cap recursion at `MAX_TEMPLATE_NESTING_DEPTH = 16`, emitting deeper blocks literally.

---

### [REV-009] rTorrent XML-RPC Parser `MAX_XMLRPC_DEPTH` Bypass Leads to Stack Overflow Crash (DoS)
- **Severity:** HIGH
- **Category:** Resource/DoS
- **Location:** `crates/marquee-integrations/src/downloads/rtorrent.rs:129-162` (`parse_xmlrpc_response`)
- **Evidence & Root Cause:** Depth is only checked on `<value>`, not `<array>`, `<struct>`, or typed tags; `Event::CData`, `<array/>`, and case-insensitive `</name>` are also mishandled.
- **Concrete Trigger / Impact:** `<array>` repeated 50,000 times (`<1 MiB`) bypasses `MAX_XMLRPC_DEPTH` and overflows the stack on drop.
- **Recommended Fix & Regression Test:** Enforce depth limit on every frame push, handle `Event::CData` + `<array/>`, and match `name` case-insensitively on `Event::End`.

---

### [REV-010] Untrusted `download_url` Forwarded to Download Clients Without Scheme/SSRF/Newline Validation
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-integrations/src/downloads/mod.rs:530-538, 569-587, 645` and all 6 non-blackhole download clients
- **Evidence & Root Cause:** `resolve_torrent_payload` returns non-HTTP schemes (`file://`, raw paths) verbatim and falls back on redirect-limit exhaustion; the 6 HTTP download clients forward `add.download_url` without newline, scheme, or cloud-metadata checks.
- **Concrete Trigger / Impact:** Malicious feeds trigger Transmission/rTorrent local file loading, SABnzbd/NZBGet second-order cloud metadata SSRF, or qBittorrent `\n` multi-URL injection.
- **Recommended Fix & Regression Test:** Add shared `validate_download_url(raw, allow_magnet)` rejecting control chars, enforcing `reject_cloud_metadata_url` for non-magnet URLs, failing closed in `resolve_torrent_payload`, and enforcing in `HttpDownloadClient::add`.

---

### [REV-011] Unvalidated `owner`/`repo`/`branch` Interpolated Into Authenticated GitHub API URLs (`Bearer` Token Path Injection)
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-integrations/src/quality_sync/sync.rs:358-452, 540-576`
- **Evidence & Root Cause:** `owner`, `repo`, and unvalidated `branch` are formatted into `https://api.github.com/repos/{owner}/{repo}/commits/{branch}` with `Bearer <github_token>` *before* `list_github_dir` checks `valid_seg(owner)`/`valid_seg(repo)`, and `branch` is never checked.
- **Concrete Trigger / Impact:** Traversal segments or `?` in `branch`/`repo_url` fire authenticated `api.github.com` requests to unintended API paths.
- **Recommended Fix & Regression Test:** Validate `base` with `validate_base_url`, parse GitHub host cleanly, and validate `owner`, `repo`, and every `branch` segment before any GitHub API call.

---

### [REV-012] Custom Manifest Path-Containment Bypass via Absolute Same-Origin URLs and Percent-Encoded Traversal (`%2e%2e`)
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-integrations/src/quality_sync/sync.rs:578-679` (`resolve_source_files`)
- **Evidence & Root Cause:** Absolute same-origin manifest entries omit `resolved.path().starts_with(&base_path_prefix)`, and relative `%2e%2e` escapes literal `trimmed.contains("..")` checks while `base` isn't passed through `validate_base_url`.
- **Concrete Trigger / Impact:** A malicious custom mirror manifest can read endpoints outside the repository directory on the same origin.
- **Recommended Fix & Regression Test:** Enforce `validate_base_url(base)`, `same_url_origin`, `starts_with(&base_path_prefix)`, and percent-decoded dot-segment checks on both absolute and relative manifest entries.

---

### [REV-013] Cross-Origin Redirect SSRF to Localhost / RFC1918 LAN Services in `TvMazeClient`, `AnimeClient`, and `SeaDexClient`
- **Severity:** HIGH
- **Category:** Security
- **Location:** `crates/marquee-integrations/src/metadata/{tvmaze.rs:99-150, anime.rs:771-951}`, `quality_sync/seadex.rs:140-154`
- **Evidence & Root Cause:** `AnimeClient` and `SeaDexClient` use redirect-following clients (`self.http.build`), and `TvMazeClient` allows cross-origin redirects subject only to `reject_cloud_metadata_url`, which permits loopback/RFC1918 LAN targets.
- **Concrete Trigger / Impact:** External provider or mirror `302 Location: http://127.0.0.1:...` / RFC1918 redirects pivot SSRF into internal LAN/Docker services.
- **Recommended Fix & Regression Test:** Require same-origin (or same-host HTTP->HTTPS upgrade) redirects in `TvMazeClient`, use `get_or_build_no_redirects` for `AnimeClient` API/XEM calls and `SeaDexClient`, and block public->private IP redirects for `sync_fribb_index`.

---

### [REV-014] Sonarr `SourceSpecification` Remux (`7`) & Raw-HD (`2`) TRaSH CFs Never Match Due to `source` vs `quality_modifier` Mismatch
- **Severity:** HIGH
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/quality_sync/sync.rs:1254-1260, 1615-1657` (`convert_trash_cf`, `map_arr_numeric_field`)
- **Evidence & Root Cause:** Sonarr Remux (`7`) and Raw-HD (`2`) emit `condition_type: "source"` instead of `"quality_modifier"`, while `parser.rs` puts `"REMUX"`/`"RAWHD"` in `quality_modifier` and `"BluRay"`/`"HDTV"` in `quality_source`. Radarr `SCREENER`/`TELECINE`/`WORKPRINT` have analogous mismatches.
- **Concrete Trigger / Impact:** Official Sonarr/Anime Remux TRaSH CFs fail to match Remuxes, and negated CFs falsely match every Remux.
- **Recommended Fix & Regression Test:** Map Sonarr `SourceSpecification` `2 | 7` to `"quality_modifier"` and Radarr `SCREENER`/`TELECINE`/`WORKPRINT` to word-boundary `"release_title"` patterns.

---

### [REV-015] `ConfigStore::set_raw` Bypasses Encrypted-Setting Downgrade Protection & Cache Invalidation Race
- **Severity:** MEDIUM
- **Category:** Security
- **Location:** `crates/marquee-core/src/config_store.rs:44-60, 101-109, 179-236`
- **Evidence & Root Cause:** `set_raw` skips the `existing.encrypted` check inside `set_json`, and `load_entry` (`try_get_with`) can repopulate stale values concurrently with `upsert`/`delete`.
- **Concrete Trigger / Impact:** `set_raw` can downgrade secrets to plaintext; concurrent reads can cache stale values for 300s.
- **Recommended Fix & Regression Test:** Enforce the `!encrypted => !existing.encrypted` check inside `upsert`'s `write_tx` and fence cache insertion with an epoch `AtomicU64`.

---

### [REV-016] `ReadDb::conn()` & PostgreSQL Reader Pool Share Read-Write Privileges
- **Severity:** MEDIUM
- **Category:** DB Parity
- **Location:** `crates/marquee-db/src/pools.rs:37-46, 147-176`
- **Evidence & Root Cause:** PostgreSQL `reader` clones the read-write pool without `default_transaction_read_only = on`.
- **Concrete Trigger / Impact:** Accidental writes on `ReadDb` commit silently on PostgreSQL while failing on file-backed SQLite.
- **Recommended Fix & Regression Test:** Configure PostgreSQL `reader` pool with `options=-c default_transaction_read_only=on` and test write rejection on `ReadDb` in `schema_and_pools.rs`.

---

### [REV-017] `LibraryService::update` Skips `Explicit` Invariant; `add_root_folder` Bypasses Cap and Races on Default Toggle
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-core/src/libraries.rs:308-375, 452-517`
- **Evidence & Root Cause:** `update` does not re-check `(Explicit, scan_quality_profile_id)`; `add_root_folder` omits `MAX_ROOT_FOLDERS_PER_LIBRARY` and PG parent row locking when toggling default.
- **Concrete Trigger / Impact:** Invalid `Explicit` configs or >64 root folders can be persisted; concurrent PG default-folder adds misreport conflict errors.
- **Recommended Fix & Regression Test:** Re-validate post-patch `(mode, profile_id)` in `update`; lock parent library row, check folder count, and check duplicate path cleanly in `add_root_folder`.

---

### [REV-018] `JobEngine::pending_cancellations` Leaks `JobId` Entries Indefinitely on Stale or Post-Completion Cancel
- **Severity:** MEDIUM
- **Category:** Resource/DoS
- **Location:** `crates/marquee-core/src/jobs.rs:325-359, 620-687`
- **Evidence & Root Cause:** Cancelling a job whose execution already finished or was stranded on startup inserts into `pending_cancellations` without ever being cleared unless `execute_claimed_job` runs that ID.
- **Concrete Trigger / Impact:** Unbounded memory growth in `pending_cancellations`.
- **Recommended Fix & Regression Test:** Register cancellation tokens before claim handoff and prune `pending_cancellations` during lease recovery.

---

### [REV-019] `OutboxDispatcher::process_batch` Ignores `CancellationToken` Mid-Batch and Under-Drains Coalesced Batches
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-core/src/outbox.rs:244-399`
- **Evidence & Root Cause:** No cancellation check occurs between sequential deliveries in a 50-item batch, and `spawn_loop` checks `claimed >= OUTBOX_BATCH_SIZE` rather than `claimed + coalesced >= OUTBOX_BATCH_SIZE`.
- **Concrete Trigger / Impact:** Shutdown stalls up to 50 deliveries / leaves rows leased for 120s; coalesced bursts wait extra 2s ticks.
- **Recommended Fix & Regression Test:** Check `CancellationToken` before each delivery (releasing remaining claimed rows to `pending` immediately) and fix the drain condition.

---

### [REV-020] Non-Atomic `secret.key` Creation Risks Empty-File Bricking on Crash and Concurrent-Startup Read Failure
- **Severity:** MEDIUM
- **Category:** Security
- **Location:** `crates/marquee-core/src/crypto.rs:74-97, 274-286`
- **Evidence & Root Cause:** `create_new(true)` creates `secret.key` in place before `write_all` without `sync_all()` or atomic link publication.
- **Concrete Trigger / Impact:** Crash or concurrent startup reads 0 bytes and fails startup.
- **Recommended Fix & Regression Test:** Write to a `0o600` temp file, `sync_all()`, publish atomically via `hard_link`, and clean up temp file.

---

### [REV-021] Unserialized `MAX_API_KEYS_PER_USER` Check on PostgreSQL and Untracked `last_used_at` Writes in `authenticate_api_key`
- **Severity:** MEDIUM
- **Category:** Concurrency
- **Location:** `crates/marquee-core/src/auth.rs:645-692, 812-834`
- **Evidence & Root Cause:** Key count isn't serialized via `users` row lock on PG, and `last_used_at` uses non-atomic `get().is_none()` + detached `tokio::spawn`.
- **Concrete Trigger / Impact:** Concurrent calls exceed key cap on PG; cold bursts spawn duplicate writes untracked by `AppRuntime::tasks`.
- **Recommended Fix & Regression Test:** Lock `users` row in `create_api_key_with_audit`; use `entry().or_insert(()).await.is_fresh()` and spawn on `TaskTracker`.

---

### [REV-022] `TRUST_CF_CONNECTING_IP=true` Is Shadowed by `X-Forwarded-For` and IPv4-Mapped CIDRs Aren't Canonicalized
- **Severity:** MEDIUM
- **Category:** Security
- **Location:** `crates/marquee-server/src/proxy.rs:97-102, 285-321`
- **Evidence & Root Cause:** `X-Forwarded-For` takes precedence even when `trust_cf_connecting_ip == true`, and `::ffff:a.b.c.d/128` CIDRs stay IPv6 while peer IPs are canonicalized to IPv4.
- **Concrete Trigger / Impact:** Real client IPs behind Cloudflare collapse to Cloudflare POP IPs in rate limiting & audit logs; IPv4-mapped trusted CIDRs fail to match.
- **Recommended Fix & Regression Test:** Prefer valid `CF-Connecting-IP` when `trust_cf_connecting_ip` is enabled and canonicalize IPv4-mapped IPv6 `IpNet`s.

---

### [REV-023] Unauthenticated `/api/v3/system/status` Across All Arr v3 Compatibility Mounts
- **Severity:** MEDIUM
- **Category:** Security
- **Location:** `crates/marquee-arr-v3/src/lib.rs:48-73`
- **Evidence & Root Cause:** `/api/v3/system/status` serves server metadata with no API-key authentication middleware.
- **Concrete Trigger / Impact:** Unauthenticated fingerprinting and missing fail-closed auth layer before Phase 3 Arr endpoints arrive.
- **Recommended Fix & Regression Test:** Add Arr v3 `X-Api-Key` / `?apikey=` auth middleware on `/api/v3/*` while keeping `/api` discovery public.

---

### [REV-024] `ConditionKind::Source` Falls Back to Matching `raw_title`
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-domain/src/quality/scorer.rs:534-568`
- **Evidence & Root Cause:** Line 539 falls back to `Some(raw_title)` when `parsed.quality_source` is `None`.
- **Concrete Trigger / Impact:** Titles like `"Cam.2018.1080p.x264-GRP"` false-match TRaSH `CAM` source exclusions.
- **Recommended Fix & Regression Test:** Evaluate `ConditionKind::Source` strictly against `parsed.quality_source.as_deref()`.

---

### [REV-025] `CompiledPattern::compile_with_flags` Wraps Raw Patterns in `(?...:{pattern})`
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-domain/src/quality/compiled.rs:44-65`
- **Evidence & Root Cause:** Wrapping `pattern` in `(?i:... )` lets `a)|(b` compile instead of failing closed, and breaks trailing `(?x)` `# comments`.
- **Concrete Trigger / Impact:** Malformed regexes pass validation; valid verbose comments fail to compile.
- **Recommended Fix & Regression Test:** Use top-level inline flag prefix `format!("(?{}{}{}){pattern}", ...)` without wrapping parens.

---

### [REV-026] `QualityProfile::effective_cutoff_format_score` Breaks Seeded `10000`, Default `0`, and `dual_audio` + `prefer_seadex`
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-domain/src/quality/mod.rs:274-308`
- **Evidence & Root Cause:** Simple Mode incorporates stale CF-mode `cutoff_format_score` (`10000` or `0`) and short-circuits `dual_audio` before adding `prefer_seadex`.
- **Concrete Trigger / Impact:** Simple Mode either chases an unreachable `10000` score or stops upgrading before enabled HDR/Surround/Group/SeaDex targets.
- **Recommended Fix & Regression Test:** Compute Simple Mode cutoff purely from enabled `SimpleProfileConfig` preference bonuses.

---

### [REV-027] Global SSE Connection Pool (`MAX_SSE_CONNECTIONS = 256`) Has No Per-User Cap
- **Severity:** MEDIUM
- **Category:** Resource/DoS
- **Location:** `crates/marquee-server/src/routes/events.rs:32-41`
- **Evidence & Root Cause:** A single global semaphore limits all SSE connections server-wide.
- **Concrete Trigger / Impact:** One viewer opening 256 streams starves all other users and admins.
- **Recommended Fix & Regression Test:** Enforce a per-user concurrent stream cap (e.g. 16 per `UserId`) with an RAII drop guard.

---

### [REV-028] `notifications::client::format_http_error` Destroys All Non-URL Provider Error Messages via `redact_url_secrets`
- **Severity:** MEDIUM
- **Category:** Error Handling
- **Location:** `crates/marquee-integrations/src/notifications/client.rs:478-520`, `crates/marquee-integrations/src/http.rs:256-259`
- **Evidence & Root Cause:** `format_http_error` calls URL-only `redact_url_secrets(&raw)` on plain-text provider errors, turning every error string into `"[unparseable URL redacted]"`.
- **Concrete Trigger / Impact:** All provider auth/validation errors lose diagnostic details.
- **Recommended Fix & Regression Test:** Add free-text `redact_urls_in_text` that only redacts embedded `http://`/`https://` URLs while preserving prose and scrubbing literal secrets (including Discord webhook tokens).

---

### [REV-029] Redirect-Blocked SSRF in `HttpClientFactory` Is Not Wrapped as `SsrfBlockedError`
- **Severity:** MEDIUM
- **Category:** Security
- **Location:** `crates/marquee-integrations/src/http.rs:525-535` (`build_fresh`)
- **Evidence & Root Cause:** Redirect policy calls `attempt.error(err)` with plain `anyhow::Error`, so `is_ssrf_blocked_error` returns `false`.
- **Concrete Trigger / Impact:** `send_with_retry` treats blocked redirects as transient failures and retries 3 times.
- **Recommended Fix & Regression Test:** Wrap redirect SSRF blocks in `SsrfBlockedError(err.to_string())`.

---

### [REV-030] `HttpClientFactory` Rejects All `socks5://` / `socks5h://` Proxies and Keys Cache by Raw Proxy String
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/http.rs:503-559`
- **Evidence & Root Cause:** `reject_cloud_metadata_url` rejects `socks5`/`socks5h`; `Proxy::all` omits `.without_url()`; `proxy_clients` stores raw `proxy_str` with credentials as cache key.
- **Concrete Trigger / Impact:** SOCKS5 Gluetun proxies fail validation, and proxy cache/errors expose credentials.
- **Recommended Fix & Regression Test:** Add `reject_cloud_metadata_proxy_url` allowing `http`/`https`/`socks4`/`socks5`/`socks5h`, strip URL on `Proxy::all` error, and hash cache keys via `cache_secret_digest`.

---

### [REV-031] Session Cache Invalidation TOCTOU Race & Unconditional Login Stampede in qBittorrent / Deluge
- **Severity:** MEDIUM
- **Category:** Concurrency
- **Location:** `crates/marquee-integrations/src/http.rs:456-463`, `downloads/{qbittorrent.rs:150-176, deluge.rs:151-175}`
- **Evidence & Root Cause:** `cached_session_invalidate_if_matches` has a two-`.await` TOCTOU gap, and qBittorrent/Deluge unconditionally invalidate & storm logins on 401/403.
- **Concrete Trigger / Impact:** Concurrent requests evict newly refreshed session cookies and stampede auth logins.
- **Recommended Fix & Regression Test:** Use Moka's `entry_by_ref().and_compute_with(...)` for atomic conditional removal and pass the failed cookie in qBittorrent/Deluge (reusing a fresher cached cookie if already updated).

---

### [REV-032] Deluge `rpc_call` Misclassifies Any Error Containing `"401"` or `"403"` as Auth Expiry
- **Severity:** MEDIUM
- **Category:** Error Handling
- **Location:** `crates/marquee-integrations/src/downloads/deluge.rs:136-175`
- **Evidence & Root Cause:** Flattened string matching triggers `auth.login` + RPC replay whenever `"401"` or `"403"` appears anywhere in a Deluge RPC error message.
- **Concrete Trigger / Impact:** Mutating RPCs replay unexpectedly on unrelated tracker/file errors containing `"401"`/`"403"`.
- **Recommended Fix & Regression Test:** Return a typed internal `DelugeRpcError::AuthExpired` strictly for HTTP 401/403 or JSON-RPC `"Not authenticated"`.

---

### [REV-033] `HttpResilience::send_with_retry` Clamps `Retry-After` to 5s and Indexer Retries Bypass `rate_limit_per_min`
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/resilience.rs:202-238`, `indexers/client.rs:148-190`
- **Evidence & Root Cause:** `429 Retry-After: 60` is re-clamped to `retry_max_delay` (5s) and retried; `send_indexer_get` only checks `rate_limit_per_min` once before entering 4-attempt `send_with_retry`.
- **Concrete Trigger / Impact:** Hammers strict private trackers beyond RPM caps and ignores long `Retry-After` delays.
- **Recommended Fix & Regression Test:** Return `429` immediately when `Retry-After` exceeds the inline wait cap, and charge every attempt against `rate_limit_per_min`.

---

### [REV-034] `FribbSeasonMap` Drops Season `0` (Specials/OVAs) and Sentinel Strings Drop Valid Fribb Rows
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/metadata/anime.rs:304-315, 574-646`
- **Evidence & Root Cause:** `FribbSeasonMap` rejects `0` as `None` (mis-correlating OVAs onto Season 1), and sentinel strings like `"thetvdb_id": "unknown"` fail row deserialization.
- **Concrete Trigger / Impact:** OVA `nextAiringEpisode` overwrites Season 1 episodes, and valid Fribb entries are dropped.
- **Recommended Fix & Regression Test:** Allow non-negative `>= 0` on `FribbSeasonMap` and coerce non-numeric optional external ID sentinels to `None`.

---

### [REV-035] `ProfilarrQualityEntry` Accepts Non-Finite/Negative Floats and `convert_profilarr_cf` Drops Unmapped `required: true` Conditions
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/quality_sync/sync.rs:189-200, 1169-1200, 1360-1368`
- **Evidence & Root Cause:** Direct `f64` fields accept `.nan`/`.inf`/negative YAML floats; `convert_profilarr_cf` drops missing-pattern `required: true` conditions instead of failing closed.
- **Concrete Trigger / Impact:** Breaks PG JSONB or silently over-matches releases on unsupported required rules.
- **Recommended Fix & Regression Test:** Filter `v.is_finite() && v >= 0.0` on size rates and fail closed when a `required: true` condition has no pattern.

---

### [REV-036] `fetch_bad_groups_feed` Treats HTTP 200 Parse Failures as Success
- **Severity:** MEDIUM
- **Category:** Error Handling
- **Location:** `crates/marquee-integrations/src/quality_sync/bad_groups.rs:236-261`
- **Evidence & Root Cause:** `succeeded_fetches` increments before checking `parse_warn.is_none()`.
- **Concrete Trigger / Impact:** HTTP 200 HTML outage pages return `Ok(groups: [])`, risking wiping blocklists.
- **Recommended Fix & Regression Test:** Count only clean parses and `bail!` when zero feeds parse cleanly.

---

### [REV-037] `parse_rss_xml` Namespace-Stripping Clobbers RSS Fields and `read_xml_attr` Drops HTML Named Entities
- **Severity:** MEDIUM
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/indexers/client.rs:598-607, 789-805`
- **Evidence & Root Cause:** Direct-child `<slash:comments>` / `<media:title>` match `comments`/`title` via stripped local names; `read_xml_attr` returns `None` on HTML entities like `&eacute;`.
- **Concrete Trigger / Impact:** `<slash:comments>5</slash:comments>` overwrites `info_url` and `<media:title>` overwrites `title`; attributes with HTML entities vanish.
- **Recommended Fix & Regression Test:** Match `ItemTextTag` only on unprefixed RSS elements and add tolerant entity fallback in `read_xml_attr`.

---

### [REV-038] Fragile Bare-Number Substring Matching in `is_unique_violation` and `is_foreign_key_violation`
- **Severity:** LOW
- **Category:** Error Handling
- **Location:** `crates/marquee-core/src/error.rs:59-86`
- **Evidence & Root Cause:** Substring checks match bare `"787"`, `"1555"`, `"2067"`, `"23503"`, `"23505"`.
- **Concrete Trigger / Impact:** Port/timeout strings containing those numbers misclassify `500` DB errors as `400`/`409`.
- **Recommended Fix & Regression Test:** Match exact `"(code: ...)"` / `"sqlstate(...)"` tokens alongside structured `sql_err()`.

---

### [REV-039] Missing Length Validation Against PostgreSQL `VARCHAR(N)` Bounds (`users.email`, `jobs.kind`, `jobs.dedup_key`)
- **Severity:** LOW
- **Category:** DB Parity
- **Location:** `crates/marquee-core/src/auth.rs:220-225`, `jobs.rs:182-192`
- **Evidence & Root Cause:** Missing `<= 255` on `email` and `1..=64` / `<= 128` on `kind` / `dedup_key`.
- **Concrete Trigger / Impact:** Oversized values pass SQLite tests but fail 500 `SQLSTATE 22001` on PostgreSQL.
- **Recommended Fix & Regression Test:** Validate those bounds in `AuthService::initial_setup` and `JobEngine::enqueue`.

---

### [REV-040] `POST /api/v1/jobs/{id}/cancel` Rejects `system.settings` Principals Lacking `library.manage`
- **Severity:** LOW
- **Category:** Correctness
- **Location:** `crates/marquee-server/src/routes/jobs.rs:223-235`
- **Evidence & Root Cause:** `cancel_job` enforces `library.manage` unconditionally instead of `system.settings` for non-library jobs.
- **Concrete Trigger / Impact:** `system.settings` principals can trigger/view system jobs but cannot cancel them.
- **Recommended Fix & Regression Test:** Require `library.manage` for `is_library_job_kind` and `system.settings` otherwise.

---

### [REV-041] `hygiene.rs` Extension Trimming Misses `\r`/`\n` and Control Characters
- **Severity:** LOW
- **Category:** Security
- **Location:** `crates/marquee-domain/src/hygiene.rs:80-97`
- **Evidence & Root Cause:** Only trims `['.', ' ', '\t']`, allowing `"Payload.exe\r"` to bypass `.exe` blocklist.
- **Concrete Trigger / Impact:** Control-suffixed malicious files evaluate as `Clean`.
- **Recommended Fix & Regression Test:** Trim `c == '.' || c.is_whitespace() || c.is_control()`.

---

### [REV-042] `evaluate_release_profiles` Fails Open on `ignored` PCRE Patterns Hitting `FANCY_BACKTRACK_LIMIT`
- **Severity:** LOW
- **Category:** Correctness
- **Location:** `crates/marquee-domain/src/quality/release_profiles.rs:171-178`, `compiled.rs:245-263`
- **Evidence & Root Cause:** `CompiledTerm::is_match` collapses `None` (backtrack limit exceeded) to `false`, allowing `ignored` rules to fail open.
- **Concrete Trigger / Impact:** Adversarial titles hitting backtrack limit bypass `ignored` regex rules.
- **Recommended Fix & Regression Test:** Expose `CompiledTerm::is_match_checked` and treat `None` on `ignored` terms as a rejection.

---

### [REV-043] OpenAPI Path Parameters Use `i64` Instead of Typed String `*Id` Schemas
- **Severity:** LOW
- **Category:** Architecture
- **Location:** `crates/marquee-server/src/routes/{jobs,libraries,security,tags}.rs`
- **Evidence & Root Cause:** Path `params(("id" = i64, ...))` generates `number` in OpenAPI while response DTO `*Id` fields emit `string`.
- **Concrete Trigger / Impact:** Phase 3 frontend OpenAPI TypeScript codegen mismatches `string` vs `number`.
- **Recommended Fix & Regression Test:** Annotate path params with their domain `*Id` schema type.

---

### [REV-044] Secret Redaction & Origin-Guard Gaps (`v10` Discord Webhooks, `Debug` Impl Coverage, Hostless `same_url_origin`)
- **Severity:** LOW
- **Category:** Security
- **Location:** `http.rs:220-282`, `notifications/mod.rs:84-98`, `downloads/mod.rs:82-94`, `metadata/*.rs`, `seadex.rs`
- **Evidence & Root Cause:** `/api/v10/webhooks/...` misses redaction; `ChannelPublicConfig`, `AddDownloadRequest`, and metadata/SeaDex `Debug` print raw URLs; `same_url_origin("file:///a", "file:///b")` returns `true`.
- **Concrete Trigger / Impact:** Webhook/passkey/proxy credential leakage in debug logs and hostless origin confusion.
- **Recommended Fix & Regression Test:** Match `/api/v{N}/webhooks/` in `redact_url_secrets`, redact `Debug` URLs across structs, and require HTTP(S) + `host.is_some()` in `same_url_origin`.

---

### [REV-045] `MediaInfoProber::probe_file` Corrupts Non-UTF-8 Linux Paths via `canonical.display()`
- **Severity:** LOW
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/mediainfo.rs:60-85`
- **Evidence & Root Cause:** `format!("file:{}", canonical.display())` lossily converts non-UTF-8 bytes (and keeps Windows `\\?\`).
- **Concrete Trigger / Impact:** `ffprobe` silently fails on non-UTF-8 media paths.
- **Recommended Fix & Regression Test:** Build `file:<path>` using `OsString` (stripping Windows `\\?\`).

---

### [REV-046] `blackhole::add_download` Truncates Filename Stem by Unicode Scalar Count Instead of UTF-8 Bytes
- **Severity:** LOW
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/downloads/blackhole.rs:104-105`
- **Evidence & Root Cause:** 180 Japanese/CJK characters take 540 bytes > POSIX `NAME_MAX = 255`.
- **Concrete Trigger / Impact:** `ENAMETOOLONG` failure on long CJK anime titles.
- **Recommended Fix & Regression Test:** Truncate `sanitize_filename_stem` at char boundary `<= 180` UTF-8 bytes.

---

### [REV-047] `sabnzbd::parse_sab_timeleft` Overflow Panic & `media_servers::apply_path_mappings` Empty Root String
- **Severity:** LOW
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/downloads/sabnzbd.rs:450-453`, `media_servers/mod.rs:144-162`
- **Evidence & Root Cause:** Unchecked `+` after `saturating_mul` panics on `i64::MAX`; `remote_prefix = "/"` maps exact `local_prefix` match to `""` instead of `"/"`.
- **Concrete Trigger / Impact:** Debug panic on absurd SAB `timeleft`; root-mapped server refresh escalates to full library scan.
- **Recommended Fix & Regression Test:** Use `.saturating_add(...)` and return `"/"` / `"\\"` when `rp.is_empty() && rest.is_empty()`.

---

### [REV-048] `convert_trash_profile` Drops `formatItems` Whenever `formatScores` Has Even One Entry
- **Severity:** LOW
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/quality_sync/sync.rs:1505-1551`
- **Evidence & Root Cause:** `if format_scores.is_empty()` skips `formatItems` resolution if any override exists in `formatScores`.
- **Concrete Trigger / Impact:** Hybrid TRaSH profiles drop remaining `formatItems` scores to `0`.
- **Recommended Fix & Regression Test:** Populate from `format_items` first, then layer `format_scores` overrides on top.

---

### [REV-049] `AnimeClient::search_anilist_by_title` Swallows GraphQL Errors When `data.Page.media` Is Empty
- **Severity:** LOW
- **Category:** Error Handling
- **Location:** `crates/marquee-integrations/src/metadata/anime.rs:848-860`
- **Evidence & Root Cause:** Non-empty `errors` with `media: []` logs a warning and returns `Ok(vec![])`.
- **Concrete Trigger / Impact:** GraphQL errors appear identically to "no search results".
- **Recommended Fix & Regression Test:** Return `Err` when `errors` is non-empty and collected `results.is_empty()`.

---

### [REV-050] `ProwlarrClient` `build_client_url_internal` Breaks on `[::1]:8080` and Allows Query/Fragment Injection
- **Severity:** LOW
- **Category:** Correctness
- **Location:** `crates/marquee-integrations/src/indexers/prowlarr.rs:473-526`
- **Evidence & Root Cause:** Bracketed IPv6 with port gets double-port `:8080:8080`, and `?`/`#`/`@` aren't rejected via `validate_base_url`.
- **Concrete Trigger / Impact:** IPv6 `host:port` clients fail sync; `?` in `urlBase` breaks client path joins.
- **Recommended Fix & Regression Test:** Handle `[...]:port`, reject `@`, and run `validate_base_url` on the built URL.

---

## Cross-Cutting / Phase 3+ Architectural Risks
1. **Peak Raw Buffering in `QualitySyncClient` (`sync.rs`):** Buffering 500×2 MiB CF raw strings concurrently should be streamed/parsed incrementally (fixed in Phase 2H-3d).
2. **Blocking Tokio Worker on Fribb Sync (`anime.rs`):** 50 MiB JSON deserialization should run on `tokio::task::spawn_blocking` (fixed in Phase 2H-3d).
3. **SQL Dialect Branching in `marquee-core`:** Phase 3A+ should extract PG row-lock helpers into `marquee-db` rather than repeating `DatabaseBackend::Postgres` checks across services.
4. **Empty-AAD `SecretKey::encrypt()`:** Phase 3+ credential storage (`DownloadClient`, `Indexer`, `MediaServer`, `NotificationChannel`) should standardize table/column-bound AAD (`"{table}:{column}"`).
5. **Untrusted Torrent `name` in `remote_output_path` & Path Containment:** Phase 3 `ImportService` must canonicalize and confine paths inside configured roots.
6. **SSE Session Revocation & `/healthz` Subpath Probe:** Phase 3+ should invalidate open SSE streams on user/session revocation, keep `/healthz` at root alongside `PUBLIC_URL`, and normalize IPv6 `/64` buckets in `AuthRateLimiter`.

## Verification Commands Run
- Static read-only audit of all 6 workspace crates at commit `6dfecb1` (plus direct source verification in `config_store.rs`, `auth.rs`, `libraries.rs`, `events.rs`, `naming.rs`, `rtorrent.rs`, `sync.rs`, `notifications/client.rs`).
- Prior baseline run at `6dfecb1`: `cargo clippy --workspace --all-targets -- -D warnings` (`0` warnings) and `cargo test --workspace` (`90 passed, 0 failed`; `postgres_parity_when_configured` no-op without `TEST_POSTGRES_URL`).
