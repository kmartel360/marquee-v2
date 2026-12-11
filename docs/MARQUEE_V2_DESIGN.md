# Marquee v2 — Frontend Design Specification

> **Status:** Locked — Ready for v2 Implementation
> **Product Truth:** [`PRODUCT.md`](../PRODUCT.md)
> **Visual System & Tokens:** [`DESIGN.md`](../DESIGN.md)

This document locks down the UX, information architecture, states, and component contracts for **Marquee v2** before v2 frontend implementation begins. Every surface spec is grounded in Marquee's real `/api/v1/*` capabilities so zero v1 power is lost during the redesign.

---

## 1. Visual Architecture ("Modernist Obi")

Marquee v2 separates **locked architecture** from **user-selectable color themes**:

- **Constant Architecture:** Flat `1px` architectural hairlines, zero drop shadows, sharp `2px` default corner radius (honoring user radius preference: `Sharp 2px` / `Subtle 6px` / `Soft 10px`), committed tinted sidebar rail (`--rail`), unobstructed poster artwork with a `2px` bottom lifecycle hairline, docked **Obi-Strip** beneath posters, and **Signal-Chain** version target bars in inspectors and detail views.
- **User-Selectable Theme Presets (Dark & Light):** Persisted per user in *Account → Appearance* using semantic CSS tokens (`--bg`, `--rail`, `--card`, `--obi`, `--chip`, `--border`, `--accent`, `--ok`, `--warn`, `--err`):
  1. **Indigo + Vermilion** *(v2 default)*
  2. **Midnight Cobalt**
  3. **Gallery Vermilion**
  4. **Projection Brass**
  5. **Theater Teal**

---

## 2. App Shell & Navigation (`AppShell.vue` & `GlobalSearch.vue`)

**Visitor Mode:** `Operate` (persistent, zero-friction navigation across libraries, live acquisition telemetry, global search, and dual-mode settings).

### 2.1 Layout & Structural Geometry
- **Committed Sidebar Rail (`--rail`):** Fixed `240px` (`w-60`) expanded / `64px` (`w-16`) collapsed on `md+`, bounded by a `1px solid --border` right hairline (zero drop shadow).
- **Sticky Topbar (`52px`):** Bounded by a `1px solid --border` bottom hairline, keeping page context, search, and account controls pinned without crowding the workspace:
  - **Left:** Mobile menu button (with live queue dot on `< md`) + **Single-Source Context Breadcrumb** (`SECTION / Page Title`, e.g. `LIBRARIES / Movies`, `SETTINGS · SYSTEM / Network & URLs`). Because the Topbar owns persistent page identity, standard views (like Libraries) do **not** repeat a redundant large `H1` inside the page canvas — reclaiming vertical space and letting content start immediately.
  - **Center:** **Unified Command Search** (`GlobalSearch`, triggered by `/` or `⌘K`/`Ctrl+K`), hitting `GET /api/v1/search` with a flat architectural popover split into **IN LIBRARY** (up to 5 matches with lifecycle status dot + quality summary) and **DISCOVER · TMDB** (up to 6 matches with direct `+ Add` when `library.manage` is granted), plus keyboard navigation (`↑`/`↓`/`↵`/`Esc`) and `View all →` (`/search?q=...`).
  - **Right:** Quick Dark/Light toggle + **User Menu** button (`2px` square initials monogram + username on `md+`), opening a flat architectural popover with username, email, RBAC role badges, `Profile` (`/account/profile`), `Appearance & Theme` (`/account/appearance`), and `Sign out`.
- **Global Read-Only Safe Mode Banner:** When `auth.readOnlyMode` is active, a `1px`-bordered amber architectural strip renders directly beneath the sticky Topbar (`READ-ONLY` mono tag + concise explanation + either `Media Management →` link or `MARQUEE_READ_ONLY` env-lock notice).

### 2.2 Dual-Mode Sidebar Navigation
1. **Main App Mode (all non-`/settings/*` routes):**
   - **Header (`52px`):** Geometric `M` accent mark + `MARQUEE` mono wordmark + collapse toggle (`w-60` ↔ `w-16`, persisted in `localStorage`).
   - **Active Indicator:** `2px` left `--accent` bar + `--obi` row tint + semibold primary ink.
   - **Operational Group Hierarchy:**
     - **Overview:** `Dashboard` (`/`)
     - **`LIBRARIES`:** Physical libraries (`/library/:id`) with media-type icon (`movies`, `tv`, `anime`, `music`, `audiobooks`, `books`) + right-aligned tabular item count.
     - **`VIRTUAL`:** Virtual libraries (`/virtual-library/:id`, omitted when empty).
     - **`ACTIVITY` (ordered operationally, live/actionable first):**
       1. `Queue` (`/queue`) — live SSE + 15s-polled mono count pill (pulsing emerald dot while downloading, red when failed)
       2. `Wanted` (`/wanted`)
       3. `Unmatched` (`/unmatched`) — amber mono count badge when `> 0`
       4. `Calendar` (`/calendar`, gated by `calendar.view`)
       5. `Collections` (`/collections`)
       6. `Discover` (`/discover`)
   - **Pinned Footer:** `Settings` (`/settings`) with aggregate health mono badge (red when errors > 0, amber when warnings > 0).
   - **Collapsed Rail (`64px`):** Centered icons, `1px` horizontal hairlines between groups, compact status dots (`Queue`, `Unmatched`, `Settings`), native tooltips.

2. **Settings Mode (`/settings/*`):**
   - **Header (`52px`):** Swaps to `← Back to Marquee` (returning to the last non-settings route or `/`) + `SETTINGS` micro-label.
   - **Inline Filter (`settingsFilterQuery`):** Architectural search input directly below the header filtering `SETTINGS_NAV_GROUPS` live by label, description, and keywords.
   - **5 RBAC-Gated Groups (14 pages):** `MEDIA & LIBRARIES`, `ACQUISITION`, `INTEGRATIONS`, `ACCESS & IDENTITY`, `SYSTEM` — with per-section health badges mapped from `/api/v1/system/health` `action_url`.
   - **Pinned Footer:** Compact version + `SSE LIVE` connection indicator.

### 2.3 Mobile (`390px`) & Accessibility Contract
- **Sticky `52px` Mobile Topbar:** `40×40px` hamburger trigger (with live emerald queue dot), compact two-line `SECTION / Title` (`min-w-0 truncate`), `40×40px` search toggle, and `40×40px` user avatar trigger.
- **Expandable Mobile Search:** Tapping search reveals a full-width `text-base` (`16px`) search bar directly under the header (preventing iOS Safari auto-zoom).
- **Slide-Over Drawer:** `288px` (`w-72 max-w-[85vw]`), `100dvh` height, dimmed backdrop, `min-h-[40px]` touch rows, identical Main ↔ Settings mode switching, zero horizontal overflow.

### 2.4 Realtime & State Persistence
- Subscribes to `/api/v1/events` SSE (`queue_updated`, `download_imported`, `download_failed`, `scan_completed`, `media_updated`) with visibility-aware fallback polling (`15s` queue, `60s` health).

---

## 3. Library Views (`/library/:libraryId` & `/virtual-library/:virtualLibraryId`)

**Visitor Mode:** `Operate` (balanced visual scanning + fast operational triage without losing scroll position).

### 3.1 Feature Parity & Real Data Contract
Grounded in `GET /api/v1/library/browse` (`PAGE_SIZE = 60`, infinite scroll, module-scoped cache, server-computed facets & scrubber buckets):

| Capability | v2 Specification |
| :--- | :--- |
| **Command Bar & Metrics** | No duplicate page `H1` (the Topbar breadcrumb already owns `LIBRARIES / <Name>`). The page starts directly with a compact **Library Command Bar** carrying tabular mono metrics (`total_items`, `library_total_size_bytes`, `library_missing_count` when > 0), live **SSE Scan Progress** inline bar (`processed / total` + `current_title`), and post-scan **Unmatched** callout link to `/unmatched`. |
| **Primary Actions (`library.manage`)** | `+ Add Title` (`AddMediaModal`), `Scan` button, and `Select` toggle (enters bulk selection mode for `MassEditModal`, including *Select All Matching* via `ids_only=true`). Hidden cleanly for read-only household `Viewer` roles. |
| **Search** | Debounced instant search (`140ms`) matching title, year, genre, and collection name. |
| **Quick Status Filters** | Inline architectural filter tabs right in the command bar: `All`, `Available`, `Upgrades` (`cutoff_unmet`), `Missing`, `Unmonitored`. |
| **Secondary Filters (Popover / Drawer)** | Collapsible filter bar/drawer with active-count badge + 1-click Reset: **Quality** (`4K`, `1080p`, `HDR`), **Genre** (server `available_genres`), **Content Rating** (server `available_content_ratings`), **Multi-Version Only** toggle, and **Series Status** (when `has_tv_items` is true). |
| **Sort & Direction** | All 7 server sort keys (`Title`, `Year`, `Content Rating`, `Date Added`, `Disk Size`, `Runtime`, `Episode Progress` for TV/Anime) + `Asc` / `Desc` toggle. |
| **Display Preferences (`localStorage`)** | Density (`1` Compact / `2` Balanced / `3` Spacious), `Group Headers` toggle, `Version Chips` toggle, `Monitored Indicator` toggle, and `Edge Scrubber` toggle. |
| **Edge Scrubber** | Right-edge jump scrubber (`LibraryScrubber`) adapting to the active sort key (A–Z, Decades, Ratings, Added buckets, Size buckets, Runtime, Progress) using server `scrubber_buckets`. |

### 3.2 View Modes (3-Way Switcher)
Replaces v1's 4 modes (`poster`, `overview`, `table`, `compact`) with 3 cohesive architectural views (with `density: 1` inside Obi Shelf covering compact poster browsing):

1. **Obi Shelf *(Default)*:**
   - Responsive poster grid (`density 1/2/3`) with optional sticky architectural group headers (`A`, `2024`, `100GB+`, etc.).
   - Each item is an **Obi-Strip Poster Plate**:
     - `aspect-[2/3]` poster art — **100% unobstructed** (zero badges or hover buttons over artwork).
     - `2px` bottom lifecycle hairline (`--ok` Cutoff Met, `--warn` Upgrade Wanted, `--err` Missing, `--muted` Unmonitored).
     - Docked `--obi` band underneath: Title + Year (tabular mono), plus Version Chips (`2160p DV`, `1080p`, `Wanted`) and episode progress (`18/24`) for TV/Anime.
   - **Click behavior:**
     - Normal click opens the **Quick Inspector** (docked right rail on `xl:` or slide-over `90dvh` drawer on `< xl`) so the user can inspect Signal-Chain version targets, MediaInfo, CF scores, or trigger Auto/Interactive Search **without losing scroll position**. Includes a clear `Open Full Details →` link to `/media/:id`.
     - In `Select` mode, clicking toggles selection (with `1px` accent outline + checkbox inside the Obi-Strip, never over the poster).

2. **Split Studio *(Replaces v1 Overview)*:**
   - Master-detail split pane (`lg:grid-cols-12`): compact scrollable title list on the left (mini poster, Title, Year, Type, Version chips, Disk Size, `2px` left lifecycle bar) + live sticky **Quick Inspector** on the right.
   - Keyboard navigable (`↑`/`↓`) for rapid upgrade/missing triage.
   - On `< lg`, collapses to the compact list and opens the Inspector as a slide-over sheet on tap.

3. **Ledger *(Table)*:**
   - High-density operations table (`--obi` sticky mono header, `1px` row dividers): Checkbox (in Select mode), Mini Poster + Title/Year/Type, Version Target chips, MediaInfo summary (`Resolution · HDR · Codec`), Disk Size (tabular right-aligned), Episode Progress (TV/Anime), Lifecycle Status badge, and `Inspect` action.
   - Stacks cleanly into mobile cards on `< md` (`zero horizontal page overflow`).

### 3.3 States & Edge Cases
- **Loading:** Structured architectural skeleton plates matching the active view mode and density (no empty spinner jump).
- **Empty Library (0 total items):** Actionable empty state with `+ Add Title` and `Scan Library` CTAs (or a calm "Library is empty" message for `Viewer` roles).
- **Empty Filter Result (0 matching items, > 0 total):** Clearly states no titles match the active search/filters with a 1-click `Reset Filters` button.
- **Read-Only Safe Mode:** Clearly disables destructive bulk actions while keeping browse, inspect, and filter workflows 100% active.
- **Long Titles / Paths:** `min-w-0` + `truncate` in Obi-Strips and table rows; full untruncated title + `break-all` paths inside the Quick Inspector.

### 3.4 Explicit Anti-Goals
- No floating corner badges, ribbons, or hover-only action buttons covering poster artwork.
- No forced full-page navigation just to check a file's resolution/codec/CF score or trigger a search.
- No horizontal page overflow at `390px` or `768px`.

---

## 4. Media Detail (`/media/:id`)

**Visitor Mode:** `Operate` (immediate technical inspection of multi-version targets, files, episodes, and scored releases without burying actions in nested tabs).

### 4.1 Hero Band & Action Bar
- **Topbar Context:** Single-source breadcrumb (`<Library Name> / <Title>`) with back navigation to the source library.
- **Restrained Architectural Hero:** Muted atmospheric radial backdrop wash fading into `--canvas` (zero heavy gradients obscuring text), framing:
  - Unobstructed `2:3` **Poster Plate** (`120px` mobile / `144px` desktop) with a `3px` bottom lifecycle hairline (zero corner overlays).
  - Media Type tag (`MOVIE`, `SERIES`, `ANIME · SERIES`), Lifecycle Status pill, optional clickable **Collection** link (`collection_name`), `H1` Title, tabular mono metadata line (`Year · Runtime · Rating · Genres · Network`), and concise overview.
- **Primary Action Bar (`library.manage` gated):** Flat architectural button row:
  - `Auto Search` *(Primary accent)*
  - `Interactive Search` *(Opens scored Release Picker modal)*
  - `Refresh` *(Metadata sync)*
  - `Organize / Rename` *(Opens dry-run diff drawer showing current → target paths, sidecars, conflicts, and warnings)*
  - `Edit` *(Opens inline drawer for series type, episode ordering, season folders, minimum availability, aliases, tags)*
  - `Fix Match` *(Opens TMDB search & re-identify drawer)*
  - `Delete` *(Right-aligned danger action; respects `recycle_bin_path` and Read-Only Safe Mode)*

### 4.2 Two-Column Workspace (`xl:grid-cols-12`)
- **Left / Main Column (`8 cols`):**
  1. **Signal-Chain Multi-Version Targets:**
     - All configured `VersionTarget`s render as scannable **Signal-Chain cards** (`grid-cols-1 sm:grid-cols-2`) with a `3px` left lifecycle border (`--ok` Cutoff Met, `--warn` Upgrade Wanted, `--err` Missing, `--muted` Unmonitored), Version Label, Quality Profile name, Monitored state, CF Score, Disk Size, and `+ Add Version Target`.
     - Selecting a card switches the **Active Version Panel** underneath:
       - Target Folder path (`break-all` monospace), `Search Target`, `Edit Target`, and `Remove Version` (preserving disk files with confirmation modal).
       - **Owned Files Ledger:** Two-tier rows — Row 1: `break-all` relative filename + CF Score pill + tabular Disk Size + inline actions (`Match to Episode` for TV/Anime, `Delete File` respecting Recycle Bin & Read-Only Mode); Row 2: monospace **Spec Chip Strip** (`Resolution`, `Source`, `HDR`, `Video Codec`, `Audio Codec + Channels`, `Release Group`, `Edition`).
  2. **Collapsible Seasons & Episodes *(TV / Anime)*:**
     - Season accordion header: Season name, air year, tabular owned progress badge (`27 / 28`), season monitor toggle, `Auto Search Season`, and `Interactive Search Season`.
     - Episode rows: Monitored indicator + tabular `E01` (plus `#Abs` for Anime), Episode Title, inline owned MediaInfo spec line (or Missing / Unaired status), **Per-Episode Multi-Version Status Matrix** (compact chips per target, e.g. `1080p` / `4K`), right-aligned tabular **Air Date**, and inline `Auto` / `Interactive` episode search triggers.
- **Right Metadata Rail (`4 cols`, stacks cleanly below on `< xl`):**
  - Modular `1px`-bordered key-value blocks with `--obi` micro-label headers:
    - **Movies:** `RELEASE WINDOWS` (In Cinemas, Digital, Physical, Min Availability).
    - **TV / Anime:** `SERIES & ORDERING` (Series Type, Episode Ordering, Season Folders, Network/Broadcast) + `ANIME METADATA & SEADEX` (`AnimeMetadataPanel`: AniList, MAL, AniDB, Aliases, SeaDex best release).
    - **All Types:** `STORAGE & FOOTPRINT` (Total size across all versions, version/file counts, Recycle Bin path) and `IDENTIFIERS & LINKS` (TMDB, IMDb, TVDB external links, last metadata sync timestamp).

### 4.3 Interactive Release Picker Modal
- Full-height (`max-h-[88dvh]`) architectural dialog triggered at Title, Version Target, Season, or Episode scope:
  - **Indexer Status Telemetry Strip:** Per-indexer status dot, protocol, result count, and `elapsed_ms`.
  - **Pinned Filter & Sort Bar:** `ALL` / `ACCEPTED` / `REJECTED` tabs, protocol filter, quick search input, and sort controls (`Score`, `Size`, `Seeders`, `Age`).
  - **Release Ledger:** Desktop table (`Source`, `Age`, `Release Title + SeaDex Best/Dual badges + Matched Custom Format chips + Rejection Reason`, `Size`, `Quality`, `CF Score`, `Grab / Override`) that stacks into clean mobile cards on `< md` (`zero horizontal overflow`).

### 4.4 States & Edge Cases
- **Read-Only Safe Mode:** Clearly disables file deletion, rename/organize execution, and destructive title deletion while keeping inspection, metadata refresh, and interactive search active.
- **Long Release Names & Paths:** `min-w-0` + `break-all` monospace on filenames, folder paths, and release titles so nothing breaks the `390px` or `768px` layout.

---

## 5. Dashboard (`/`)

**Visitor Mode:** `Operate` (live homelab command center carrying over 100% of Marquee's customizable 10-widget engine, 4 layout presets, and per-user server-synced preferences).

### 5.1 Topbar & Command Controls
- **Single-Source Identity:** Topbar owns `OVERVIEW / Dashboard` (no duplicate page `H1`).
- **Header Controls:** `Scan All` (triggers live inline SSE scan progress strip showing library name, `current_title`, and `processed / total` bar), `+ Add Title` (`AddMediaModal`, gated by `library.manage`), and `Customize` toggle.
- **Dismissible Setup Checklist (`system.settings` gated):** Renders as a compact 6-column architectural strip above the widget grid until all 6 items (`TMDB Metadata`, `Libraries`, `Download Clients`, `Indexers`, `Media Servers`, `Notifications`) are complete or dismissed (`PATCH /api/v1/auth/onboarding`).

### 5.2 Complete 10-Widget Parity (`stores/dashboard.ts`)
Rendered inside a responsive 2-column architectural grid (`grid-cols-1 lg:grid-cols-2`, where `full` spans `lg:col-span-2` and `half` spans `lg:col-span-1`), using flat `1px`-bordered containers with `--obi` micro-label headers:

| Widget ID | Title | Default Width | Data & Interactive Behavior |
| :--- | :--- | :--- | :--- |
| `kpi` | **Library Summary** | `full` | 5-cell tabular hairline strip: Movies (`on_disk / total`, `wanted`), TV & Anime (`shows`, `eps_on_disk / eps_total`), Active Queue (`count`, live speed), Storage (`total_size_bytes` + proportional usage bar + free/total), and Health (`errors`, `warnings`). |
| `discover` | **Discover** | `full` *(off in Balanced)* | 5-tab Obi-Strip poster rail (`For You (Plex)`, `Digital`, `Theaters`, `4K Disc`, `New TV`) with quick `+ Add` (`AddMediaModal`) or `In Library` indicator. |
| `recent` | **Recently Added** | `full` | Obi-Strip poster shelf (`All`, `Movies`, `TV` tabs) with unobstructed `2:3` poster plates and `2px` bottom lifecycle hairlines. |
| `overnight` | **Overnight Activity** | `half` | Compact event ledger of recent grabs, hardlink imports (`transfer_method`), upgrades, and failures with source title, quality/CF, indexer/client, and relative time. |
| `upcoming` | **Upcoming Releases (14d)** | `half` | Monitored movies and episodes releasing over the next 14 days with episode code / release kind, network, date badge, and `Calendar →` link. |
| `triage` | **Needs Attention** | `half` | 3-tab actionable triage list (`Missing`, `Upgrades`, `Unmatched`) with server totals and direct `Inspect →` links. |
| `storage` | **Storage & Libraries** | `half` | Per-library proportional disk usage bars, percentage share, item counts, and file counts. |
| `queue` | **Active Downloads & Queue** | `half` | Live download & unpacking progress bars with client name, speed, remaining bytes, and `Full Queue →` link. |
| `services` | **Services & Health** | `half` | 3-column subsystem summary (`Clients`, `Indexers` with backoff count, `Media Servers`) + clickable health issue rows linking to each issue's `action_url`. |
| `activity` | **Background Tasks** | `half` *(off in Balanced)* | Scheduled task list with interval, last run status/time, and manual `▶ Run` trigger. |

### 5.3 Layout Presets & Customization Persistence
- **4 Presets:** `Balanced` *(default)*, `Focused` (ops-first), `Discover` (media-forward), and `Complete` (all 10 widgets).
- **Customize Mode:** Enables dashed architectural borders on widgets with inline header controls (`↑` / `↓` reorder + desktop drag-and-drop, `1/2` ↔ `FULL` width toggle, `Hide`), a top **Hidden Widgets** tray to re-add disabled widgets with 1 click, and `Reset Defaults`.
- **Persistence:** Saved immediately to `localStorage` (`marquee.dashboard.v1`) and debounced (`450ms`) to `PATCH /api/v1/auth/preferences`.

---

## 6. Queue, Wanted & Unmatched (`/queue`, `/wanted`, `/unmatched`)

**Visitor Mode:** `Operate` (high-signal operational triage using architectural ledgers, inline resolution drawers, and `Geist Mono` telemetry).

### 6.1 Queue (`/queue`)
- **Topbar & Controls:** `ACTIVITY / Queue`, live `AUTO-REFRESH` indicator (`5s` polling + SSE updates), and manual `Refresh`. Mutation actions gated by `queue.manage`.
- **4-Tab Surface (`PageTabs`):**
  1. **`Active`:**
     - **Client Telemetry Strip:** Per-client health dot, active item count, live speed (or inline error callout linking to `/settings/downloads` when unhealthy), plus search & client filters.
     - **Live Downloads Ledger:** Progress bar, percentage, speed, ETA, protocol/client, output path, and `Remove` (opens confirmation modal with optional *Add to Blocklist* and *Delete Files from Client* checkboxes).
     - **Import-Blocked / Failed Tracked Rows:** `3px` left `--warn` / `--err` bar, explicit error/status reason, `Retry` / `Fallback`, and **`Manual Import` modal** (candidate file picker, version target selector, episode selector for TV/Anime, and transfer mode: `hardlink_or_copy | move | copy`).
     - **Pending Delayed Grabs:** Shows delayed releases waiting on Delay Profile windows (`grab_after_at`, quality, CF score, reason) with `Grab Now` and `Cancel`.
  2. **`Completed`:** Recently completed/imported tracked downloads.
  3. **`History`:** Activity log (`grabbed`, `imported`, `upgraded`, `failed`, `deleted`) with quality, CF score, indexer/client, transfer method, and relative timestamp.
  4. **`Blocklist`:** Blocklisted releases with protocol, reason, timestamp, and confirmed 1-click removal.

### 6.2 Wanted (`/wanted`)
- **Topbar & Controls:** `ACTIVITY / Wanted`, primary `Search Selected (N)` batch auto-search trigger (with live progress indicator `Searching X / N...`), and `Refresh`.
- **2-Tab Paginated Surface (`25/page`):**
  - **`Missing`** (`/api/v1/wanted/missing`) & **`Cutoff Unmet`** (`/api/v1/wanted/cutoff`).
  - Inline filters for **Media Type** (`All / Movies / TV / Anime`) and **Library**.
  - **Multi-Select Ledger:** `Select All on Page` checkbox, per-row checkboxes, clickable title → `/media/:id`, episode/profile subtitle, air date or file count, and per-row `Auto Search`.

### 6.3 Unmatched (`/unmatched`)
- **Topbar & Controls:** `ACTIVITY / Unmatched`, **Library filter** dropdown, and `Refresh`. Mutations gated by `library.manage`.
- **2-Tab Inline Resolution Surface:**
  - **`Unmatched Titles`:** Shows folder path, sample file, file count, and total size; clicking `Match on TMDB` expands an **inline TMDB Matcher drawer** directly beneath the row (pre-filled sanitized query + TMDB candidate cards with year, overview, ID, and 1-click `Match`).
  - **`Unmatched Episode Files`:** Shows parent series, version target, file specs, and `break-all` relative path alongside an inline lazy-loaded **Episode Dropdown** (`S01E05 — Title (Date)`), `Assign`, and confirmed `Delete` (respecting Read-Only Safe Mode).

---

## 7. Discover, Collections & Calendar (`/discover`, `/collections`, `/calendar`)

**Visitor Mode:** `Operate` + curated visual scanning (unobstructed Obi-Strip artwork for browsing paired with fast, RBAC-gated library actions).

### 7.1 Discover (`/discover`)
- **Topbar & Controls:** `ACTIVITY / Discover`, instant title filter input, `Hide Owned` toggle, `Customize Shelves` popover (toggling the 6 real shelves: `For You (Plex)`, `Digital / Streaming`, `4K Blu-ray / Physical`, `In Theaters`, `Upcoming`, `New TV` — persisted in `marquee.discover.shelves.v1`), and `Refresh`.
- **Shelf Architecture:** Each enabled shelf renders a flat `--obi` micro-label header with item count and a horizontal/responsive grid of **Obi-Strip Poster Plates**:
  - Unobstructed `2:3` poster art + `2px` bottom hairline (`--ok` if `has_file`, `--warn` if `in_library && !has_file`, `--accent` if not in library).
  - Docked `--obi` band: Title, Year, TMDB rating (`★ 7.8`), optional Plex recommendation `reason`, and either an `In Library →` link or `+ Add` trigger (`AddMediaModal`, gated by `library.manage`).
- **Empty / Unconfigured State:** Clear architectural callout linking to `/settings/metadata` when `tmdb_configured` is false.

### 7.2 Collections (`/collections`)
- **Topbar & Controls:** `ACTIVITY / Collections`, tabular summary (`total_collections`, `monitored_count`, `total_missing_movies`), `All / Monitored / Missing` filter tabs, debounced search (matches collection or part title), and `Sync All`.
- **Server-Paginated Franchise Cards (`24/page`, `IntersectionObserver` infinite scroll):**
  - Each collection renders as a flat `1px`-bordered architectural card:
    - **Header Strip:** Collection title, tabular ownership progress (`owned / total` + missing badge), `Monitored` toggle, `Sync`, and `Settings` drawer toggle.
    - **Inline Settings Drawer (expandable):** Target Movie Library, Root Folder, Quality Profile, Minimum Availability, and `Search on Add`.
    - **Parts Rail:** Horizontal Obi-Strip shelf of every `CollectionPart` showing owned (`--ok`), monitored/missing (`--warn`/`--err`), or excluded (`--muted`) status hairlines, direct link to `/media/:id` when in library, or 1-click `+ Add` / `Exclude` action (`library.manage`).

### 7.3 Calendar (`/calendar`, gated by `calendar.view`)
- **Topbar & Controls:** `ACTIVITY / Calendar`, 3-way view switcher (`Month` | `Week` | `Agenda` [-7d to +35d]), `Prev / Today / Next` navigation, Media Type (`All / Movies / TV / Anime`), Library filter, `Include Unmonitored` toggle, search input, and **Copy iCal Feed URL** button (`copyToClipboard`).
- **Architectural Schedule Views:**
  - **Month / Week Grid:** Hairline-bordered day cells (today highlighted with `2px` top `--accent` bar) containing compact event chips with `2px` left lifecycle bars (`downloaded` `--ok`, `downloading` `--dl`, `missing` `--err`, `upcoming` `--warn`, `unmonitored` `--muted`), `Geist Mono` episode codes (`S02E09`) or movie release kind (`CINEMAS`, `DIGITAL`, `4K DISC`), and title.
  - **Agenda View:** Chronological day-grouped ledger ideal for phones (`390px`) and rapid upcoming triage.
- **Event Inspector:** Clicking any calendar event opens a slide-over/docked inspector showing poster, release kind & timestamp, network, episode overview, live status, and `Open in Library →`.

---

## 8. Settings (`/settings/*`) & Account (`/account/*`)

**Visitor Mode:** `Operate` (calm, structured architectural forms with zero visual clutter, clear validation, and strict RBAC & Read-Only enforcement).

### 8.1 Settings Architectural Shell (`/settings/*`)
- **Navigation:** Powered by the dual-mode Settings Sidebar Rail locked in Section 2 (`← Back to Marquee`, live keyword filter across `SETTINGS_NAV_GROUPS`, 5 RBAC-gated groups, 14 pages, per-section health badges).
- **Page Structure:**
  - Topbar owns `SETTINGS · <GROUP> / <Page Title>` (no duplicate oversized `H1`).
  - Page opens with a concise 1-line description (plus `PageTabs` for multi-tab settings pages like *Quality & Profiles*, *Download Clients*, *External Apps*, *Authentication*, and *System & Health*).
  - Configuration sections use flat `1px`-bordered `--card` plates with `--obi` micro-label headers, generous vertical rhythm, `text-base sm:text-sm` inputs (no iOS zoom), `min-w-0` + `break-all` on URLs/paths/tokens, and inline alerts (never `title="..."` tooltips for errors).
  - Secret fields remain write-only/masked and encrypted server-side via `ChaCha20-Poly1305`.
  - **Full 14-Page Parity:**
    - **Media & Libraries:** Libraries & Roots (`/settings/libraries`), Media Management (`/settings/media-management`), Quality & Profiles (`/settings/quality`, including Community Bad Groups Feed).
    - **Acquisition:** Indexers & Profiles (`/settings/indexers`), Download Clients (`/settings/downloads`).
    - **Integrations:** Media Servers (`/settings/media-servers`), External Apps (`/settings/integrations`, including Cross-Seed Webhook), Metadata (`/settings/metadata`), Notifications (`/settings/notifications`).
    - **Access & Identity:** Authentication (`/settings/auth`), Users & Roles (`/settings/iam`), Security & API Keys (`/settings/security`).
    - **System:** Network & URLs (`/settings/general`, consolidated proxy diagnostics & callbacks), System & Health (`/settings/system`, runtime, storage, diskspace, SSE test, logs, backups, tasks).

### 8.2 Account (`/account/profile` & `/account/appearance`)
- **Profile (`/account/profile`):** User details, password update, active sessions, and role summary.
- **Appearance (`/account/appearance`):**
  - **Language:** `Auto` + `SUPPORTED_LOCALES` selector with active locale status pill.
  - **Color Mode:** 3-way architectural selector (`Dark`, `Light`, `System`).
  - **Theme Preset Picker (5 Modernist Obi Palettes):** Interactive architectural swatch cards displaying mini `--rail`, `--canvas`, `--obi`, and `--accent` previews for:
    1. **Indigo + Vermilion** *(v2 Default)*
    2. **Midnight Cobalt**
    3. **Gallery Vermilion**
    4. **Projection Brass**
    5. **Theater Teal**
  - **Corner Radius:** 3-way selector (`Sharp 2px` default, `Subtle 6px`, `Soft 10px`) + `Reset Defaults`.
  - All preferences persist per user via `PATCH /api/v1/auth/preferences` with instant live CSS variable application.

---

## 9. Specification Status

- [x] **Visual System & Typography (`DESIGN.md`):** Modernist Obi + 5 Dark/Light presets + self-hosted `Geist` & `Geist Mono`
- [x] **App Shell & Navigation** *(Section 2)*
- [x] **Library Views** *(Section 3)*
- [x] **Media Detail (`/media/:id`)** *(Section 4)*
- [x] **Dashboard (`/`)** *(Section 5)*
- [x] **Queue, Wanted & Unmatched** *(Section 6)*
- [x] **Discover, Collections & Calendar** *(Section 7)*
- [x] **Settings & Account** *(Section 8)*

> **Design Lock Complete:** All Marquee v2 frontend surfaces are specified and ready for v2 implementation.
