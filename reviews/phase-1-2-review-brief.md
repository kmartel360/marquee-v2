# Independent Code Review Brief — Marquee v2.0 (Phases 1A through 2H-2)

**Target Repository:** `marquee-v2` (WSL/Linux: `/home/kevin/projects/marquee-v2` | Windows: `x:\home\kevin\projects\marquee-v2`)  
**Audited Commit Range:** `c891692..6dfecb1` (16 commits, Phases 1A–2H-2; `HEAD` at `6dfecb1`)  
**Deliverable Output Path:** `reviews/phase-1-2-findings.md` (relative to `marquee-v2` repo root)

---

## 1. Mission & Ground Rules

You are performing an **independent, adversarial Principal Systems & Security Engineer code review** of **Marquee v2.0** across everything implemented in **Phases 1A through 2H-2**, before **Phase 3A** begins.

Follow these strict rules:
1. **Strictly Read-Only Audit of Code & Git State:**
   - Do **NOT** edit, format, delete, or stage any source file, test file, Cargo manifest, lockfile, `.gitignore`, or documentation file.
   - Do **NOT** run `git commit`, `git checkout`, `git reset`, or modify git remotes/branches.
   - The **only** file you may create or overwrite is **`reviews/phase-1-2-findings.md`** (untracked under `reviews/`).
2. **Evidence-Based Findings Only:**
   - Every finding must be grounded in exact file paths, line ranges, and symbol names you directly read in the workspace.
   - Do **NOT** invent bugs, report speculative issues without reading the implementation, or flag intentional v2 architectural decisions documented in Section 3.
3. **Prioritize Real Failures Over Style Nitpicks:**
   - Focus on security boundaries, SSRF/credential/PII leakage, concurrency races, SQLite/PostgreSQL divergence, data corruption, protocol/parser edge cases, unbounded resource/memory DoS, error masking, and workspace DAG violations.
   - Assume the author wants blunt, actionable findings — including anything earlier hardening commits (`21fbd76`, `278d2d9`, `7bacc22`, `b2a649b`, `2234592`, `2df8963`, `6dfecb1`) missed or regressed.

---

## 2. Repository Scope & Inventory

### Reference Docs to Read First
- `AGENTS.md` — 6-crate DAG & non-negotiable engineering invariants
- `Cargo.toml` — workspace dependencies (`edition = "2024"`, `rust-version = "1.94"`, `sea-orm` 2.0, `axum` 0.8, `utoipa` 6.0, `reqwest` 0.13)
- `deny.toml` — dependency & license policy
- `docs/V2_DESIGN.md` — v2 architecture, schema, and phased roadmap
- `.forgejo/workflows/ci.yml` — CI verification setup (including PostgreSQL parity)

### Commit History in Scope (`c891692..6dfecb1`)
- `c891692` — docs: initialize Marquee v2.0 architecture and schema blueprint
- `2fb74a6` — feat(phase-1a): scaffold 6-crate workspace, domain primitives, 61-table v2 schema, DbPools, and OpenAPI server
- `af041d5` — feat(phase-1b): implement core services, JobEngine, OutboxDispatcher, security middleware, and vertical-slice /api/v1 routes
- `b4643e0` — ci: use postgres service hostname in Forgejo postgres-parity job
- `93ba699` — feat(phase-2a): port pure domain leaves (parser, naming, hygiene, permissions, quality) with CompiledRuleset
- `87b672f` — feat(phase-2b-1): port HTTP resilience, mediainfo, media servers, notifications, and all 7 download clients
- `21fbd76` — fix(phase-2h-1): harden DB pools, schema, crypto, auth, jobs, and outbox
- `278d2d9` — fix(phase-2h-2): harden server auth, rate limiting, proxy parsing, SSE, and routing
- `7bacc22` — fix(phase-2h-3): harden HTTP pooling, SSRF, ffprobe, rTorrent, and integration adapters
- `b2a649b` — fix(phase-2h-4): harden parser accuracy/perf, PCRE custom formats, scorer, naming, hygiene, and state machine
- `ceb4ee2` — feat(phase-2b-2a): port hardened Torznab/Newznab/RSS indexer and Prowlarr clients
- `2dead75` — feat(phase-2b-2b): port hardened TMDB, TVDB, TVMaze, and Anime (AniList/Fribb/TheXEM) metadata clients
- `28e4b51` — feat(phase-2b-2c): port hardened SeaDex, TRaSH Guides, Profilarr (serde-saphyr), and Bad Groups sync clients
- `2234592` — fix(phase-2h-2a): harden resilience, indexers, and Prowlarr adapters
- `2df8963` — fix(phase-2h-2b): harden TMDB, TVDB, TVMaze, and Anime metadata clients
- `6dfecb1` — fix(phase-2h-2c): harden SeaDex, TRaSH/Profilarr sync, and Bad Groups clients

### Tracked Files In Scope (by Crate)

1. **`crates/marquee-domain`** (`crates/marquee-domain/Cargo.toml`)
   - `src/lib.rs`, `src/ids.rs`, `src/enums.rs`, `src/error.rs`, `src/permissions.rs`, `src/download_state.rs`, `src/parser.rs`, `src/naming.rs`, `src/hygiene.rs`
   - `src/quality/`: `mod.rs`, `compiled.rs`, `release_profiles.rs`, `scorer.rs`, `simple.rs`

2. **`crates/marquee-db`** (`crates/marquee-db/Cargo.toml`)
   - `src/lib.rs`, `src/pools.rs`, `src/pagination.rs`, `src/seed.rs`
   - `src/migration/`: `mod.rs`, `m20260101_000001_v2_initial.rs`
   - `src/entities/`: `mod.rs`, `api_keys.rs`, `audit_logs.rs`, `delay_profiles.rs`, `job_schedules.rs`, `jobs.rs`, `libraries.rs`, `library_default_tags.rs`, `outbox_events.rs`, `quality_definitions.rs`, `role_permissions.rs`, `roles.rs`, `root_folders.rs`, `sessions.rs`, `settings.rs`, `tags.rs`, `user_permission_overrides.rs`, `user_roles.rs`, `users.rs`
   - `tests/schema_and_pools.rs`

3. **`crates/marquee-integrations`** (`crates/marquee-integrations/Cargo.toml`)
   - `src/lib.rs`, `src/http.rs`, `src/resilience.rs`, `src/mediainfo.rs`
   - `src/downloads/`: `mod.rs`, `blackhole.rs`, `deluge.rs`, `nzbget.rs`, `qbittorrent.rs`, `rtorrent.rs`, `sabnzbd.rs`, `transmission.rs`
   - `src/indexers/`: `mod.rs`, `client.rs`, `prowlarr.rs`
   - `src/media_servers/`: `mod.rs`, `client.rs`, `plex_discovery.rs`
   - `src/metadata/`: `mod.rs`, `anime.rs`, `tmdb.rs`, `tvdb.rs`, `tvmaze.rs`
   - `src/notifications/`: `mod.rs`, `client.rs`
   - `src/quality_sync/`: `mod.rs`, `bad_groups.rs`, `seadex.rs`, `sync.rs`
   - `tests/`: `adapters.rs`, `indexers.rs`, `metadata.rs`, `quality_sync.rs`

4. **`crates/marquee-core`** (`crates/marquee-core/Cargo.toml`)
   - `src/lib.rs`, `src/auth.rs`, `src/config_store.rs`, `src/crypto.rs`, `src/error.rs`, `src/events.rs`, `src/jobs.rs`, `src/libraries.rs`, `src/outbox.rs`, `src/runtime.rs`, `src/tags.rs`
   - `tests/jobs_and_outbox.rs`

5. **`crates/marquee-arr-v3`** (`crates/marquee-arr-v3/Cargo.toml`)
   - `src/lib.rs` (Phase 1A discovery/stub bridge; full Arr v3 routes arrive in later phases)

6. **`crates/marquee-server`** (`crates/marquee-server/Cargo.toml`)
   - `src/lib.rs`, `src/main.rs`, `src/error.rs`, `src/middleware.rs`, `src/proxy.rs`, `src/router.rs`
   - `src/routes/`: `mod.rs`, `auth.rs`, `events.rs`, `jobs.rs`, `libraries.rs`, `security.rs`, `tags.rs`
   - `tests/`: `smoke.rs`, `vertical_slice.rs`

### Explicitly Out of Scope (Do Not Flag as Missing)
- **Phase 3+ unbuilt services/routes:** `CatalogService`, `TargetService`, `QualityService`, `ScannerService`, `ImportService`, `AcquisitionService`, `IntegrationService`, `HealthService`, full `/api/v3/*` handlers, and SeaORM entity wrappers for tables beyond the vertical slice — only their migrations/planned hooks exist in Phases 1–2.
- **Frontend (`ui/`):** Not built or integrated yet.
- **Untracked local workspace docs/notes** (if present): `DESIGN.md`, `PRODUCT.md`, `forgejo-git-auth-issue.md`, etc.
- **Sibling v1 repo:** `x:\home\kevin\projects\marquee` (do not read or modify v1 as part of v2 review unless checking nothing; review v2 cleanly on its own merits).

---

## 3. Hard Engineering Invariants & Intentional v2 Design Decisions

Keep these documented rules in mind so you evaluate compliance accurately without flagging intentional architectural choices:

1. **6-Crate One-Way DAG (`AGENTS.md` §1):**
   - `marquee-domain` must stay pure Rust (no `sqlx`/`sea-orm`, `axum`, `tokio`, or HTTP clients).
   - `marquee-integrations` must not directly own core domain DB tables.
   - `marquee-core` owns transactions and business rules; `marquee-arr-v3` and `marquee-server` must delegate to `marquee-core`.
2. **100% `rustls` & Zero Banned YAML/TLS Crates (`AGENTS.md` §2.1, §2.9 & `deny.toml`):**
   - Zero `openssl-sys`, `openssl`, `native-tls`.
   - Zero `serde_yaml` or `serde_yml`; YAML parsing must use `serde-saphyr` (3.x).
3. **Dual SQLite + PostgreSQL Parity (`AGENTS.md` §2.2):**
   - Every migration, table, index, `CHECK` constraint, and query/upsert must work identically on SQLite and PostgreSQL, with dialect differences confined inside `marquee-db`.
4. **Compile-Time Read/Write DB Separation & SQLite Locking (`AGENTS.md` §2.3):**
   - HTTP `GET` handlers use `ReadDb`; SQLite writes serialize through `max_connections(1)` using `BEGIN IMMEDIATE` while reads use a separate pool (`max_connections(8)`).
   - Never hold DB write transactions open across outbound HTTP calls or disk/process I/O.
5. **Zero Mutable `OnceLock` Globals (`AGENTS.md` §2.4):**
   - Runtime state, pools, caches, rate limiters, and cooldowns belong in instance-owned state (`AppRuntime`, client structs, etc.) for test isolation — never process-global mutable caches.
6. **Transactional Outbox & Persistent Jobs (`AGENTS.md` §2.6):**
   - Long-running tasks use `jobs` + `CancellationToken` graceful drain; post-commit side effects use `outbox_events` inside the write transaction.
7. **Reverse Proxy, Auth, CSRF & Crypto (`AGENTS.md` §2.7):**
   - Trust `X-Forwarded-*` / Forward-Auth headers **only** when the TCP peer matches `TRUSTED_PROXIES`.
   - Enforce `csrf_guard_middleware` on cookie-authenticated `/api/v1/*` mutations; preserve RBAC + last-Admin lockout protection.
   - Secrets stored in DB use ChaCha20-Poly1305 (`marquee-core/src/crypto.rs`); plaintext secrets/API keys/tokens must never be logged or leaked in `Debug` impls or error messages.
8. **Typed IDs (`marquee-domain/src/ids.rs`):**
   - `BIGINT` (`i64`) IDs are intentional: `/api/v1/*` serializes entity IDs cleanly for JS safety (check exact `ApiId` / `ArrId` rules in `ids.rs`).
9. **SSRF & Self-Hosted Service Policy (`marquee-integrations/src/http.rs`):**
   - Notice the intentional split between **self-hosted LAN/Docker integrations** (e.g., local download clients, indexers, Prowlarr, Plex/Jellyfin on RFC1918/LAN IPs are intentionally allowed while cloud metadata IPs/DNS endpoints like `169.254.169.254` must be blocked) vs **public/external or redirect/follow-up URLs** (e.g., custom mirrors, redirect targets, magnet/torrent URLs, image URLs). Verify whether the current SSRF checks, redirect policies, DNS rebinding protections, and URL parsers match the threat model cleanly without bypasses!

---

## 4. High-Risk Audit Focus Areas by Crate

Probe these areas adversarially when inspecting the files:

### `marquee-db`
- **Migration (`m20260101_000001_v2_initial.rs`):** Verify all 61 tables, foreign keys (`ON DELETE CASCADE`/`SET NULL`/`RESTRICT`), `CHECK` constraints, indexes, and SQLite vs PostgreSQL type/DDL parity (e.g., autoincrement/identity, timestamps, booleans, JSON columns, case-sensitivity, partial/unique indexes, reserved words).
- **`DbPools` (`pools.rs`):** Check SQLite `BEGIN IMMEDIATE` behavior under SeaORM 2.0 transactions, WAL mode/busy_timeout/foreign_keys PRAGMAs on both read and write connections, Postgres pool sizing, shutdown/close semantics, and whether `ReadDb` truly prevents accidental writes.
- **`seed.rs` & `pagination.rs`:** Verify idempotency across restarts (including preserving revoked permissions), keyset/cursor edge cases, integer overflow, and SQL injection resistance.

### `marquee-core`
- **`crypto.rs` & `config_store.rs`:** Check ChaCha20-Poly1305 key derivation, nonce uniqueness/CSPRNG, AAD binding (can ciphertext from one key/row be transplanted to another?), legacy compat edge cases, cache invalidation vs DB transactions, and zeroize/Debug hygiene.
- **`auth.rs`:** Check password hashing (`argon2`), session token generation/hashing, timing-safe comparisons, RBAC permission evaluation, role grant/deny overrides, last-Admin race conditions under concurrent requests, API key scoping, and audit logging.
- **`jobs.rs` & `outbox.rs`:** Check lease acquisition & stale lease recovery races (multiple workers or SQLite vs Postgres contention), `next_run_at` / retry backoff arithmetic overflow, panic isolation (`catch_unwind` or `JoinHandle`), dead-lettering thresholds, `CancellationToken` drain behavior, and transactional outbox ordering/coalescing guarantees.
- **`libraries.rs`, `tags.rs`, `events.rs`, `runtime.rs`:** Check path validation/traversal, unique constraint mapping to clean domain errors, transaction boundaries, and SSE broadcast lag/drop handling.

### `marquee-server`
- **`proxy.rs` & `middleware.rs`:** Check `TRUSTED_PROXIES` CIDR matching, spoofing via multiple `X-Forwarded-For` / `Forwarded` headers, CSRF bypass vectors (Content-Type, `Origin`/`Referer` normalization, `Sec-Fetch-*`, auth scheme confusion between cookie vs API key), rate-limit key extraction, memory bounds on rate limiter / state maps, and security response headers.
- **`routes/*`, `router.rs`, `error.rs`, `main.rs`:** Check permission guards on every route, `utoipa` schema completeness vs actual handlers, double-option patch semantics, `events.rs` SSE auth/permissions/disconnect cleanup, and graceful shutdown (`CancellationToken` + DB pool drain).

### `marquee-domain`
- **`parser.rs` & `naming.rs`:** Check panics on malformed/UTF-8/empty/adversarial release titles, pathological backtracking, Windows/POSIX path sanitization & traversal in `naming.rs` (`.`, `..`, reserved names like `CON`/`NUL`, trailing dots/spaces).
- **`quality/*` (`compiled.rs`, `scorer.rs`, `release_profiles.rs`, `simple.rs`):** Check `fancy-regex` ReDoS / backtracking limits, invalid-regex fail-closed semantics, score tie-breaking & cutoff logic, custom format negation + grouped condition evaluation, and overflow in score sums.
- **`hygiene.rs`, `permissions.rs`, `download_state.rs`, `ids.rs`, `enums.rs`:** Check path-traversal or archive/sample bypasses in `hygiene.rs`, invalid state transitions in `download_state.rs`, and serialization/deserialization edge cases in `ids.rs`.

### `marquee-integrations`
- **`http.rs`, `resilience.rs`, `mediainfo.rs`:** Check DNS rebinding / IPv4-mapped IPv6 (`::ffff:169.254.169.254`) / integer or octal IP forms in SSRF guards, response body size caps (`read_limited_*`), `Retry-After` clamping & overflow, `reqwest` client caching / redirect policies, and `ffprobe` process spawning / timeout / output size bounds / argument injection (`--` before paths).
- **`downloads/*` (all 7 clients):** Check credential leakage in errors/`Debug`/URLs, session re-auth races (qBittorrent/Deluge/Transmission 409 session ID), XML-RPC injection/entity/depth limits (rTorrent), SABnzbd/NZBGet/Blackhole path traversal (`join` with untrusted release names!), and magnet infohash normalization.
- **`indexers/*` (`client.rs`, `prowlarr.rs`):** Check Torznab/Newznab query URL construction, API key leakage in logs/errors, rate limit ordering vs retries, XML parser edge cases (CDATAs, namespaces, nested tags, entities, malformed numbers), Prowlarr SSRF on synced client/indexer URLs, and fallback category logic.
- **`metadata/*` (`tmdb.rs`, `tvdb.rs`, `tvmaze.rs`, `anime.rs`):** Check token/API key placement & redaction, TVDB `login_lock` & 401 invalidation races, pagination infinite-loop/memory caps, TVMaze redirect/SSRF handling & false-positive matching, AniList/Fribb/TheXEM GraphQL error handling, memory usage when syncing Fribb, and season/episode `0`/negative mapping edge cases.
- **`media_servers/*` & `notifications/*`:** Check path-mapping edge cases, HMAC/signing correctness, webhook SSRF/redirect risks, and error message secret redaction.
- **`quality_sync/*` (`seadex.rs`, `bad_groups.rs`, `sync.rs`):** Check GitHub token scoping (`allow_github_auth`) & redirect stripping so tokens are **never** sent to attacker hosts, ETag/`304 Not Modified` handling vs redirects, YAML parsing safety (`serde-saphyr` quirks, huge/deeply nested YAML, NaN/infinity/type coercion), path traversal in repo file resolution, `moka` negative-error caching, and partial-failure handling.

### `marquee-arr-v3`
- Check crate boundary compliance and verify current stub DTOs/routes do not expose unintended data or bypass auth design.

---

## 5. Optional Read-Only Verification Commands

If you have shell access (in WSL/Linux under `/home/kevin/projects/marquee-v2`), you may optionally run these read-only checks to verify build/test health yourself (do **not** trust cached claims without verifying):

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo tree --workspace -e normal | grep -E 'openssl-sys|openssl v|native-tls|serde_yaml|serde_yml' || echo TREE_CLEAN
```

Note: `postgres_parity_when_configured` in `marquee-db/tests/schema_and_pools.rs` passes cleanly as a no-op when `TEST_POSTGRES_URL` is unset; note explicitly in your report whether PostgreSQL parity was executed live or only inspected statically.

---

## 6. Mandatory Output Contract (`reviews/phase-1-2-findings.md`)

Save your complete review to **`reviews/phase-1-2-findings.md`** using **exact** Markdown formatting below so the implementing agent can verify and resolve every item systematically:

```markdown
# Independent Code Review Findings — Marquee v2.0 (Phases 1A–2H-2)

- **Reviewer:** <agent/model identifier>
- **Date:** <YYYY-MM-DD>
- **Reviewed Commit:** `6dfecb1`
- **Overall Verdict:** `Ready` | `Ready with Fixes` | `Blocked Before Phase 3A`

## Executive Summary
<2–4 sentences summarizing overall engineering quality, strongest invariants, and biggest risks.>

| Severity | Count | Summary |
| :--- | :---: | :--- |
| CRITICAL | 0 | ... |
| HIGH | 0 | ... |
| MEDIUM | 0 | ... |
| LOW | 0 | ... |

## Findings

<!-- Sort strictly CRITICAL -> HIGH -> MEDIUM -> LOW. Use sequential IDs REV-001, REV-002, ... -->
### [REV-001] <Short Title>
- **Severity:** CRITICAL | HIGH | MEDIUM | LOW
- **Category:** Security | Concurrency | DB Parity | Correctness | Resource/DoS | Architecture | Error Handling
- **Location:** `<relative/path/from/repo/root>:<start_line>-<end_line>` (`<symbol_name>`)
- **Evidence & Root Cause:**
  <Exact code behavior observed, referencing exact symbols/lines.>
- **Concrete Trigger / Impact:**
  <Realistic input, race condition, or deployment scenario and what breaks.>
- **Recommended Fix & Regression Test:**
  <Specific minimal fix respecting Marquee v2 invariants + exact test case to add.>

---

## Cross-Cutting / Phase 3+ Architectural Risks
<Systemic observations or design debt to watch out for when starting Phase 3A (e.g., entity coverage, trait gaps, transaction boundaries).>

## Verification Commands Run
- `<exact command>` -> `<exit status / exact observed counts or "Not run (no shell / static audit only)">`
```

If a crate or module looks solid with zero actionable findings, say so briefly — do **not** pad the report with speculative or cosmetic issues.
