# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

- **Primary user — Power homelab administrator:** Self-hosts their media stack (Docker / Unraid / Linux), curates large Movies, TV, and Anime libraries, tunes quality profiles and custom formats, manages indexers and download clients, and checks acquisition health across desktop and phone.
- **Secondary user — Household / read-only member:** Authenticated via RBAC (`Viewer` / `User` roles, local login, OIDC, Plex, Jellyfin/Emby, or Forward-Auth) to browse libraries, discover titles, and check the release calendar without touching system settings or destructive file operations.

## Product Purpose

Marquee unifies Movies, TV, and Anime media management — libraries, virtual libraries, multi-version targets, quality scoring, indexers, download clients, media servers, calendar, discovery, and notifications — inside a single self-contained Rust + Vue 3 binary.

For **Marquee v2**, the goal is to preserve the core media-management product and workflows of v1 while reimagining the frontend into a cohesive, calm, intentional v2 user experience (and locking that design down before v2 implementation begins).

Success means a power homelab admin can inspect, curate, search, and troubleshoot a large multi-version library quickly on both desktop and phone without fighting *arr-style sprawl, while household members get a clean, approachable browsing experience.

## Positioning

One unified home for Movies, TV, Anime, and native Multi-Version management (e.g., 4K Remux + 1080p Streaming side by side on the same title) in a single-binary, zero-external-dependency package — replacing the multi-app Radarr + Sonarr + companion-tool sprawl with cohesive RBAC, reverse-proxy hardening, and both Simple Lifecycle and TRaSH/Profilarr-grade quality control.

## Operating Context

- **Deployment:** Single self-contained Rust binary (`axum` + `sea-orm` + embedded Vue 3 SPA via `rust-embed`), one port (`9898`), SQLite (default) or PostgreSQL, often behind a reverse proxy (Caddy, Traefik, Nginx Proxy Manager, Pangolin, Cloudflare Tunnel, Tailscale Serve) with optional subpath routing (`PUBLIC_URL`).
- **Devices & Viewports:** Regular mobile, tablet, and desktop browsers — explicitly targeting `390×844` phone, `768×1024` portrait tablet, and `1280×800+` desktop.
- **Daily Rituals:** Checking dashboard/overnight activity, browsing physical and virtual libraries, triaging Missing / Cutoff-Unmet / Unmatched items, inspecting Multi-Version files and MediaInfo/Custom Format scores, running manual/interactive searches, monitoring live download queues & delayed grabs, checking the release calendar, and configuring indexers/clients/quality profiles.

## Capabilities and Constraints

- **Core Surfaces (v1 baseline carried into v2):** Dashboard (`/`), Libraries & Virtual Libraries (`/library/:id`, `/virtual-library/:id`), Media Detail (`/media/:id`), Discover (`/discover`), Collections (`/collections`), Wanted (`/wanted`), Unmatched (`/unmatched`), Downloads & Queue (`/queue`), Calendar (`/calendar`), Global Search (`/search`), Account & Appearance (`/account/*`), First-Run Setup (`/setup`), Login (`/login`), and Settings (`/settings/*`).
- **Technical & Engineering Invariants:**
  - Embedded Vue 3 + TypeScript + Pinia + Tailwind CSS v4 frontend served from the Rust binary (no separate Node/Redis runtime).
  - Subpath-safe routing (`PUBLIC_URL`) and CSRF-guarded `/api/v1/*` mutations.
  - Strict RBAC gating across all views and actions, plus Read-Only Safe Mode (`MARQUEE_READ_ONLY` or persisted toggle) that visibly blocks all destructive disk writes/deletes.
  - Full i18n support (`ui/src/i18n/locales/en.json` and `i18n:check`).
  - Large-library scale: server-paginated browsing, fast filtering/sorting, and clean handling of 1,000+ titles and long unbroken filenames/paths.
- **Open / Undecided for v2:**
  - Whether v2 evolves v1's existing visual identity or establishes a fresh visual world (to be decided in `DESIGN.md` / `new-work`).
  - Exact interaction patterns and view modes per surface (to be locked down in per-surface `shape` briefs).

## Brand Commitments

- **Name:** Marquee (`ui/public/favicon.svg`, `MarqueeLogo.vue`).
- **Themes:** Supports user-selectable color modes (dark, light, system), theme presets, and corner-radius preferences persisted per user.

## Evidence on Hand

- Live v1 codebase and documentation: `README.md`, `ARCHITECTURE.md`, `ui/UI_GUIDELINES.md`, `ui/src/views/*`, `ui/src/components/*`.
- Interactive Library View design explorations from this session (reference only, not yet locked).
- **Absences not to fabricate:** No external user testimonials, telemetry benchmarks, or marketing case studies exist in the repo.

## Product Principles

1. **Unified, never fragmented:** Movies, TV, Anime, and Multi-Version targets share one coherent mental model rather than bolted-together per-media-type apps.
2. **Power without clutter:** Hide *arr-level complexity behind calm defaults (Simple Lifecycle, clean visual scanning), while keeping full TRaSH/CF, MediaInfo, and manual override power one click away.
3. **Admin-first precision, household-safe browsing:** Optimize daily triage and operational clarity for the homelab admin while ensuring RBAC-restricted users see a clean, jargon-free browsing surface.
4. **True mobile parity:** Every core view, inspector, filter, and modal must work comfortably at `390px` phone width with zero horizontal overflow and touch-friendly targets.
5. **Operational honesty:** Surface real filesystem health, read-only mode, quality cutoffs, and acquisition status clearly without hiding errors behind hover-only tooltips or silent fallbacks.

## Accessibility & Inclusion

- Zero horizontal overflow at `390px`, `768px`, and `1280px`.
- Mobile form controls `>= 16px` (`text-base sm:text-sm`) to prevent iOS Safari auto-zoom, `dvh` modal/viewport sizing, and `>= 40px` mobile touch targets.
- No hover-only actions or critical hover-only `title` tooltips; explicit `aria-label` on icon buttons and proper `role="tablist"` / `role="tab"` semantics.
- Legible semantic color contrast across both light and dark modes.
- Full localization readiness (all user-facing copy externalized to i18n keys).
