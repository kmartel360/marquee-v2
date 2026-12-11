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

---

## Data Sources & Attributions

- **TMDB:** This product uses the [TMDB](https://www.themoviedb.org/) API but is not endorsed or certified by TMDB.
- **TheTVDB:** Metadata provided by [TheTVDB](https://thetvdb.com/). Please consider adding missing information or subscribing.
- **TVMaze:** Show schedule and network data is provided by [TVMaze](https://www.tvmaze.com/) under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
- **Anime & Community Datasets:** Anime metadata, cross-ID mappings, and release recommendations use [AniList](https://anilist.co/), [Fribb/anime-lists](https://github.com/Fribb/anime-lists), [TheXEM](https://thexem.info/), and [SeaDex](https://releases.moe/).
- **Quality & Naming Guides:** Default quality definitions, naming presets, and optional profile/bad-group syncs credit [TRaSH Guides](https://github.com/TRaSH-Guides/Guides) (MIT) and [Dictionarry / Profilarr](https://github.com/Dictionarry-Hub/database) (MIT).

Marquee is an independent project and is not affiliated with, endorsed by, or sponsored by Radarr, Sonarr, Servarr, Prowlarr, Plex, Jellyfin, Emby, or any supported download client or notification provider. See [`THIRD_PARTY_NOTICES.md`](./THIRD_PARTY_NOTICES.md) for full license notices, bundled font licenses (Geist / SIL OFL-1.1), and dependency details.

---

## License

Marquee v2 is free software licensed under the **GNU Affero General Public License v3.0 or later (`AGPL-3.0-or-later`)**. See [`LICENSE`](./LICENSE) for the full license text.
