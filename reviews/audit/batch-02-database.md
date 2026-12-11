# Batch 2 — Database Layer, Migrations & Concurrency (`marquee-db`)

- **Status:** Completed
- **Mode:** Report-only (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B2-`

## File Inventory

- [x] `crates/marquee-db/src/lib.rs`
- [x] `crates/marquee-db/src/pools.rs`
- [x] `crates/marquee-db/src/migration/mod.rs`
- [x] `crates/marquee-db/src/migration/m20260101_000001_v2_initial.rs`
- [x] `crates/marquee-db/src/rollups.rs`
- [x] `crates/marquee-db/src/pagination.rs`
- [x] `crates/marquee-db/src/seed.rs`
- [x] `crates/marquee-db/src/entities/` (automated column-name & nullability parity verified across all 59 entities against `m20260101_000001_v2_initial.rs` — 0 mismatches; all 57 FKs verified indexed)
- [x] `crates/marquee-db/tests/schema_and_pools.rs`

## Checklist

- SQLite vs PostgreSQL compatibility (column types, `CHECK` constraints, `ON CONFLICT` upserts, partial unique indexes, `down()` drop order) — **Clean**
- Compile-time read/write pool separation (`ReadDb`, SQLite `max_connections(1)` write pool with `BEGIN IMMEDIATE`, read-only pool `max_connections(8)`, PostgreSQL `default_transaction_read_only=on`) — **Clean** (minor API surface note `AUD-B2-004`)
- Entity-to-migration schema parity (nullability, defaults, foreign keys, `ON DELETE CASCADE`, indexes) — **0 column/nullability drift** across all 59 entities (2 unmapped join tables noted in `AUD-B2-003`)
- Atomic rollup maintenance (`rollups.rs`) — **1 Medium logic issue** (`AUD-B2-002`)
- Pagination (`pagination.rs`) — **Clean** (bounds-clamped page/page_size/offset)
- Seed idempotency (`seed.rs`) — **1 Medium cross-module integrity issue** (`AUD-B2-001`)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 0 | 2 | 4 | **6** |

---

## Findings

### AUD-B2-001 [MEDIUM] [Logic / Integrity] Built-in Roles (`Moderator`, `User`, `Viewer`) Seeded with `is_system = false` Can Be Deleted Despite `is_builtin_role` Contract
- **Location:** `crates/marquee-db/src/seed.rs:41-66`, `crates/marquee-domain/src/permissions.rs:14-18`, `crates/marquee-core/src/iam.rs:765-777`
- **Root Cause & Impact:** `seed.rs` seeds `Moderator`, `User`, and `Viewer` with `is_system: false` so admins can customize their permissions and retain revocations across restarts (`seed.rs:514`). However, `IamService::delete_role` only blocks deletion when `existing.is_system == true` and never checks `permissions::is_builtin_role(&existing.name)`. An admin can delete `"Viewer"` or `"User"`, breaking external-auth auto-provisioning and explicit user grants (which default to `"Viewer"`/`"User"`), and `seed_roles_tx` will silently recreate the deleted role on the next server restart.
- **Recommended Fix:** In `IamService::delete_role`, reject deletion whenever `existing.is_system || is_builtin_role(&existing.name)` (and prevent renaming built-in roles in `update_role`).

### AUD-B2-002 [MEDIUM] [Logic / Data Integrity] `recompute_target_rollups_with_options` Counts Unaired Monitored Episodes as Missing & Cutoff-Unmet
- **Location:** `crates/marquee-db/src/rollups.rs:344-361`
- **Root Cause & Impact:** For series/anime targets, `recompute_target_rollups_with_options` iterates over all `version_target_episodes` rows without checking whether each episode's `episodes.air_date_utc` has aired (`<= Utc::now()`). Every future or TBA monitored episode increments `missing_monitored_count` and forces `target.cutoff_met = false`, causing ongoing series with upcoming episodes to permanently appear missing / cutoff-unmet in rollups and dashboard KPIs.
- **Recommended Fix:** Batch-load `episodes.air_date_utc` inside `recompute_target_rollups_with_options` and exclude unaired episodes (`air_date_utc.is_none() || air_date_utc > now`) from `missing_monitored_count` and `all_monitored_met`.

### AUD-B2-003 [LOW] [Dead Schema / Unwired Feature] `indexer_tags` and `download_client_tags` Tables Have No SeaORM Entities or Callers
- **Location:** `crates/marquee-db/src/migration/m20260101_000001_v2_initial.rs:1742-1765`, `crates/marquee-db/src/entities/mod.rs`
- **Root Cause & Impact:** The initial migration creates 61 tables, including `indexer_tags` and `download_client_tags`, but `crates/marquee-db/src/entities/` only defines 59 entities — neither join table has an entity or any query in `marquee-core`. Tag routing for indexers/download clients is either unwired or these are leftover dead tables.
- **Recommended Fix:** Either add `indexer_tags.rs` and `download_client_tags.rs` entities and wire them into `TagService` / acquisition routing, or remove them if not planned for v2.

### AUD-B2-004 [LOW] [Hardening / API Surface] `DbPools::writer_conn()` Is Public, Allowing Bypass of `BEGIN IMMEDIATE` Serialization
- **Location:** `crates/marquee-db/src/pools.rs:65-67`
- **Root Cause & Impact:** `DbPools::writer_conn()` exposes the raw `&DatabaseConnection` writer pool as `pub` (currently only called by `crates/marquee-db/tests/schema_and_pools.rs:126,137`). Any downstream crate calling it directly bypasses `begin_write()` / `write_tx()` and SQLite `BEGIN IMMEDIATE` serialization.
- **Recommended Fix:** Restrict `writer_conn()` to tests (`#[cfg(test)]` or `#[doc(hidden)]`) and migrate `schema_and_pools.rs` raw SQL checks to `write_tx()` / `begin_write()`.

### AUD-B2-005 [LOW] [Edge Case / Portability] `ensure_sqlite_parent_dir` Mishandles `sqlite:file:...` URI Syntax
- **Location:** `crates/marquee-db/src/pools.rs:302-320`
- **Root Cause & Impact:** If `DATABASE_URL` uses SQLite URI form (`sqlite:file:/data/marquee.db?mode=rwc`), `ensure_sqlite_parent_dir` strips only `sqlite:` and passes `"file:/data/marquee.db"` to `Path::new(...)`, creating a bogus `./file:/data` directory in the current working directory.
- **Recommended Fix:** Strip an optional leading `file:` prefix before resolving `Path::new(path_only).parent()`.

### AUD-B2-006 [LOW] [Consistency] Unchunked `IN (...)` Query on `media_file_episodes` in `rollups.rs`
- **Location:** `crates/marquee-db/src/rollups.rs:312-317`
- **Root Cause & Impact:** `rollups.rs:365` chunks `ep_ids` into batches of 500 for `version_target_episodes` updates, whereas line 314 passes all `file_ids` in a single `is_in(file_ids)` query. (Modern SQLite allows up to 32,766 bind variables, so normal libraries won't hit this, but chunking keeps both paths consistent.)
- **Recommended Fix:** Chunk `file_ids` by 500 in `rollups.rs:314` to match line 365.
