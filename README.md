# Marquee v2.0

A self-contained, single-binary media management platform built in Rust (`axum`, `sea-orm` 2.0, `tokio`, `rustls`-only) with an embedded Vue 3 + TypeScript UI, supporting both **SQLite** and **PostgreSQL**.

Marquee v2.0 is a clean-slate architectural successor to Marquee v1—taking every lesson and domain edge case learned in v1 (multi-version targets, anime cross-IDs and scene ordering, Simple + Advanced quality profiles, delay profiles, autonomous queue hygiene, and full Radarr/Sonarr v3 ecosystem compatibility) and rebuilding the core around strict crate boundaries, normalized schemas, SQL-level rollups, persistent jobs, and a transactional outbox.

---

## Documentation

- [`docs/V2_DESIGN.md`](./docs/V2_DESIGN.md) — Authoritative v2.0 architecture, workspace DAG, database schema spec (61 tables across Groups A–G), `marquee-core` service boundaries, `/api/v1` + `/api/v3` contracts, port-vs-rewrite inventory, and phased implementation roadmap.
- [`AGENTS.md`](./AGENTS.md) — Hard engineering invariants and contributor rules enforced from commit #1.

---

## Status

**Phase 0 — Design & Repository Foundation.** Refer to [`docs/V2_DESIGN.md`](./docs/V2_DESIGN.md) for the Phase 1–5 implementation roadmap.
