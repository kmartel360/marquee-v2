# Batch 7 — HTTP API (`/api/v1/*`) & Arr v3 Bridge

- **Status:** Pending
- **Mode:** Report-only (see [README.md](./README.md) for process & severity rubric)
- **Finding ID Prefix:** `AUD-B7-`

## File Inventory

### `marquee-server` (remaining routes & entry point)
- [ ] `crates/marquee-server/src/main.rs`
- [ ] `crates/marquee-server/src/lib.rs`
- [ ] `crates/marquee-server/src/error.rs`
- [ ] `crates/marquee-server/src/routes/mod.rs`
- [ ] `crates/marquee-server/src/routes/acquisition.rs`
- [ ] `crates/marquee-server/src/routes/dashboard.rs`
- [ ] `crates/marquee-server/src/routes/events.rs`
- [ ] `crates/marquee-server/src/routes/integrations.rs`
- [ ] `crates/marquee-server/src/routes/jobs.rs`
- [ ] `crates/marquee-server/src/routes/libraries.rs`
- [ ] `crates/marquee-server/src/routes/media.rs`
- [ ] `crates/marquee-server/src/routes/media_management.rs`
- [ ] `crates/marquee-server/src/routes/quality.rs`
- [ ] `crates/marquee-server/src/routes/settings.rs`
- [ ] `crates/marquee-server/src/routes/system.rs`
- [ ] `crates/marquee-server/src/routes/tags.rs`

### `marquee-arr-v3`
- [ ] `crates/marquee-arr-v3/src/lib.rs`
- [ ] `crates/marquee-arr-v3/src/activity.rs`
- [ ] `crates/marquee-arr-v3/src/media.rs`
- [ ] `crates/marquee-arr-v3/src/quality.rs`
- [ ] `crates/marquee-arr-v3/src/system.rs`

*(Note: `routes/auth.rs`, `routes/iam.rs`, `routes/security.rs`, `router.rs`, `middleware.rs`, `proxy.rs`, `logging.rs`, `spa.rs` were already audited in Batch 1.)*

## Checklist

- Every route enforces the right RBAC permission (`library.view`, `library.manage`, `library.delete`, `queue.*`, `system.settings`, etc.)
- `GET` handlers never perform DB writes
- Long-running actions enqueue jobs and return `202 Accepted` with `{ job_id }`
- Input validation, error redaction (no internal stack/DB leaks), and `utoipa` schema accuracy
- SSE (`routes/events.rs`): semaphore/per-user limit cleanup on disconnect, lagged receiver handling, auth enforcement
- `marquee-arr-v3`: zero direct SeaORM queries (DAG invariant), scope isolation (`/radarr`, `/sonarr`, `/arr/library/{id}`), API key auth & scoping, Radarr/Sonarr DTO parity

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| - | - | - | - | **-** |

---

## Findings

*(To be completed during Batch 7 review.)*
