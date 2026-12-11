# Marquee v2 UI — Design Handoff & Future Implementation Blueprint

> **Purpose:** Locked frontend design specification and phased build blueprint for `marquee-v2`.
> **Status:** Design 100% Locked — **Frontend Implementation Deferred Until v2 Backend Is Finalized.**
> **Important for Agents:** Do **NOT** start implementing frontend views or modifying `ui/` unless the user explicitly says the v2 backend is ready and asks to begin frontend implementation. Use `PRODUCT.md`, `DESIGN.md`, and `docs/MARQUEE_V2_DESIGN.md` as reference while designing v2 backend API contracts so the backend cleanly supports every specified UI capability.

---

## 1. Locked Design Artifacts (Read First — Do Not Re-Litigate)

All visual, typographic, layout, and feature-parity decisions have been reviewed with the user and locked in this repository:

1. **`PRODUCT.md`** (repo root) — Product truth, personas, visitor modes (`Operate`), and non-negotiable constraints.
2. **`DESIGN.md`** (repo root) — Locked **"Modernist Obi"** design system:
   - **Constant Architecture:** Flat `1px` architectural hairlines, zero drop shadows, sharp `2px` default corner radius (honoring user preference: `Sharp 2px` / `Subtle 6px` / `Soft 10px`), committed tinted sidebar rail (`--rail`), unobstructed `2:3` poster artwork with `2px` bottom lifecycle hairline, docked `--obi` strip below posters, and Signal-Chain version target bars.
   - **Typography:** Self-hosted variable **`Geist`** (`@fontsource-variable/geist`) + **`Geist Mono`** (`@fontsource-variable/geist-mono`) bundled into `ui/dist/` (zero Google Fonts CDN runtime dependency), `font-variant-numeric: tabular-nums` on all metrics/dates/scores/sizes, `text-wrap: balance` on headings, `text-wrap: pretty` on body copy.
   - **5 User-Selectable Theme Presets (Dark & Light pairs):**
     1. **Indigo + Vermilion** *(v2 Default)*
     2. **Midnight Cobalt**
     3. **Gallery Vermilion**
     4. **Projection Brass**
     5. **Theater Teal**
3. **`docs/MARQUEE_V2_DESIGN.md`** — Complete 8-section surface specification grounded in Marquee's real `/api/v1/*` contracts:
   - Section 1: Visual Architecture
   - Section 2: App Shell & Navigation (`AppShell.vue`, `GlobalSearch.vue`, dual-mode Settings rail, `390px` mobile drawer, Read-Only Safe Mode banner)
   - Section 3: Library Views (*Obi Shelf*, *Split Studio*, *Ledger*, Quick Inspector, Edge Scrubber, full `GET /api/v1/library/browse` filter/sort/bulk parity)
   - Section 4: Media Detail (`/media/:id` — Hero, Signal-Chain multi-version targets, MediaInfo file ledger, collapsible Seasons & Episodes matrix, Anime/SeaDex rail, Interactive Release Picker modal, Organize/Rename diff, Fix Match)
   - Section 5: Dashboard (`/` — 100% parity with `stores/dashboard.ts`: all 10 widgets, 4 presets, Customize Mode, Setup Checklist, SSE scan progress)
   - Section 6: Queue, Wanted & Unmatched (`/queue`, `/wanted`, `/unmatched`)
   - Section 7: Discover, Collections & Calendar (`/discover`, `/collections`, `/calendar`)
   - Section 8: Settings (`/settings/*` — all 14 pages) & Account (`/account/profile`, `/account/appearance`)
4. **Interactive Visual Reference Mockups (`docs/mockups/`):**
   - `docs/mockups/v2-modernist-obi.html` — Core visual system & Library views
   - `docs/mockups/v2-app-shell.html` — Desktop expanded/collapsed, Settings rail, Global Search, Read-Only banner, Mobile `390px` drawer
   - `docs/mockups/v2-media-detail.html` — Movie multi-version, Anime/TV seasons matrix, Interactive Release Picker modal
   - `docs/mockups/v2-dashboard.html` — All 10 widgets, 4 presets, working Customize Mode
   - `docs/mockups/v2-operations.html` — Queue (4 tabs + Manual Import modal), Wanted (batch search), Unmatched (inline TMDB matcher + episode assignment)
   - `docs/mockups/v2-font-specimens.html` — Typography specimen reference (`Geist` + `Geist Mono`)

---

## 2. Key Product & UX Decisions Already Approved by the User

- **Single-Source Topbar Context:** The `52px` sticky Topbar owns `SECTION / Page Title` (e.g., `LIBRARIES / Movies`, `OVERVIEW / Dashboard`, `SETTINGS · SYSTEM / Network & URLs`). Standard pages do **not** repeat a duplicate oversized `H1` inside the canvas — content/command bars start immediately.
- **Activity Rail Order (Operational Priority):** `Queue` → `Wanted` → `Unmatched` → `Calendar` → `Collections` → `Discover`.
- **Unobstructed Artwork:** Never place corner badges, ribbons, or hover-only action buttons over poster art. All status/quality/version metadata lives in the `2px` bottom hairline and docked `--obi` band.
- **No Giant Monolith Files:** Break up v1's large views (e.g. `MediaDetailView.vue` was 3,507 lines) into focused, testable child components (< 600 lines each).
- **Zero Feature Loss:** Every v1 `/api/v1/*` capability, RBAC gate (`library.manage`, `queue.manage`, `calendar.view`, `system.settings`, `system.users`), Read-Only Safe Mode guard, and i18n key must be preserved.

---

## 3. Recommended 5-Phase Implementation Plan

### Phase 0 — Token Engine & Signature Primitives *(Start Here)*
1. Install `@fontsource-variable/geist` and `@fontsource-variable/geist-mono` in `ui/` and wire them in `ui/src/main.ts` + CSS tokens.
2. Implement the semantic CSS token engine (`ui/src/lib/themes.ts` + global stylesheet) for all 5 Dark/Light presets + corner radius scale (`2px` / `6px` / `10px`), applying saved preferences before first paint.
3. Build the 6 reusable architectural primitives:
   - `ObiPosterPlate.vue`
   - `SignalChainCard.vue`
   - `CommandBar.vue`
   - `SlideOverInspector.vue` (`90dvh` sheet on `< xl`, docked rail on `xl+`)
   - `PageTabs.vue` (updated to flat architectural `2px` bottom accent bar)
   - `ArchitecturalModal.vue` (explicit close via Cancel / `X` / `Escape` only — never backdrop-click dismiss)

### Phase 1 — App Shell + Appearance Picker *(Build Together with Phase 0)*
1. Implement v2 `AppShell.vue` + `GlobalSearch.vue` per Section 2 of `docs/MARQUEE_V2_DESIGN.md`.
2. Update `/account/appearance` (`AppearanceSettings.vue`) immediately so all 5 Dark/Light presets and radius options can be toggled live while building every remaining view.

### Phase 2 — Core Media Loop
1. **Library Views** (`/library/:libraryId`, `/virtual-library/:virtualLibraryId`) — *Obi Shelf*, *Split Studio*, *Ledger*, Quick Inspector, Edge Scrubber, full filter/sort/bulk parity.
2. **Media Detail** (`/media/:id`) — modularized into `MediaHero`, `VersionTargetStrip`, `OwnedFilesLedger`, `SeasonEpisodeAccordion`, `MediaMetadataRail`, `InteractiveReleasePickerModal`, and `OrganizeRenameDrawer`.

### Phase 3 — Operational Command Center
1. **Dashboard** (`/`) — wired to `stores/dashboard.ts` with all 10 widgets, 4 presets, Customize Mode, Setup Checklist, and live SSE scan progress strip.
2. **Queue, Wanted & Unmatched** (`/queue`, `/wanted`, `/unmatched`).

### Phase 4 — Discovery, Scheduling & Settings
1. **Discover, Collections & Calendar** (`/discover`, `/collections`, `/calendar`).
2. **Settings (`/settings/*`) & Account Profile (`/account/profile`)** — all 14 settings pages migrated onto the flat architectural card/tab layout.

### Phase 5 — Verification & Polish Gate
1. Responsive visual audit at `390px` (phone), `768px` (tablet), and `1280px` (desktop) across Dark & Light modes and theme presets (zero horizontal overflow, `text-base sm:text-sm` mobile inputs, `>= 40px` mobile touch targets, `dvh` heights, no hover-only actions).
2. Full build & test verification:
   - `npm --prefix ui run i18n:check`
   - `npm --prefix ui run typecheck`
   - `npm --prefix ui test`
   - `npm --prefix ui run build`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`

---

## 4. Non-Negotiable Engineering Invariants

- Follow `AGENTS.md` and `ui/UI_GUIDELINES.md` at all times.
- All frontend API calls go through `ui/src/lib/api.ts` (respecting `PUBLIC_URL` subpath routing and `X-Requested-With: Marquee`).
- Never pass Vue reactive proxies to `structuredClone()`.
- Keep `lucide-vue-next` and `reka-ui` imports compatible with `ui/vite.config.ts`.
- Read Impeccable's `craft-floor.md` before making production UI edits.
