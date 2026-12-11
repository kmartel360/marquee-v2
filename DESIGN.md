---
name: Marquee v2
description: Modernist Obi visual system for unified Movies, TV, Anime, and Multi-Version media management.
colors:
  bg-dark: "#121316"
  rail-dark: "#151B28"
  rail-border-dark: "#242E42"
  card-dark: "#181A1F"
  obi-dark: "#171E2C"
  border-dark: "#282C36"
  fg-dark: "#F2F0EC"
  muted-dark: "#959AA6"
  accent-dark: "#DC4C3E"
  accent-fg-dark: "#FFFFFF"
  chip-dark: "#222B3E"
  ok-dark: "#38B27E"
  warn-dark: "#E09F3E"
  err-dark: "#E05246"
  bg-light: "#F4F2EC"
  rail-light: "#171F30"
  rail-border-light: "#25314A"
  card-light: "#FDFCF9"
  obi-light: "#EAE9E4"
  border-light: "#DAD6CC"
  fg-light: "#16171A"
  muted-light: "#64676F"
  accent-light: "#BD372A"
  accent-fg-light: "#FFFFFF"
  chip-light: "#DFDDD6"
  ok-light: "#1F8055"
  warn-light: "#B37114"
  err-light: "#BD372A"
typography:
  page-title:
    fontFamily: "Geist, ui-sans-serif, system-ui, -apple-system, sans-serif"
    fontSize: "1.25rem"
    fontWeight: 700
    lineHeight: 1.25
    letterSpacing: "-0.02em"
  section-heading:
    fontFamily: "Geist, ui-sans-serif, system-ui, -apple-system, sans-serif"
    fontSize: "0.9375rem"
    fontWeight: 600
    lineHeight: 1.35
    letterSpacing: "-0.01em"
  body:
    fontFamily: "Geist, ui-sans-serif, system-ui, -apple-system, sans-serif"
    fontSize: "0.875rem"
    fontWeight: 400
    lineHeight: 1.5
    letterSpacing: "0em"
  meta-label:
    fontFamily: "Geist Mono, ui-monospace, SFMono-Regular, Menlo, monospace"
    fontSize: "0.6875rem"
    fontWeight: 600
    lineHeight: 1.3
    letterSpacing: "0.06em"
  spec-mono:
    fontFamily: "Geist Mono, ui-monospace, SFMono-Regular, Menlo, monospace"
    fontSize: "0.75rem"
    fontWeight: 500
    lineHeight: 1.4
    letterSpacing: "0em"
rounded:
  default: "2px"
  subtle: "6px"
  soft: "10px"
  chip: "2px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "16px"
  lg: "20px"
  xl: "24px"
components:
  button-primary:
    backgroundColor: "{colors.accent-dark}"
    textColor: "{colors.accent-fg-dark}"
    rounded: "{rounded.default}"
    height: "36px"
    padding: "0 14px"
  button-outline:
    backgroundColor: "transparent"
    textColor: "{colors.fg-dark}"
    rounded: "{rounded.default}"
    height: "36px"
    padding: "0 12px"
  obi-strip:
    backgroundColor: "{colors.obi-dark}"
    textColor: "{colors.fg-dark}"
    padding: "10px"
  version-chip:
    backgroundColor: "{colors.chip-dark}"
    textColor: "{colors.fg-dark}"
    typography: "{typography.meta-label}"
    rounded: "{rounded.chip}"
    padding: "2px 6px"
---

# Marquee v2 — Design System ("Modernist Obi")

## Overview

Marquee v2 uses an architectural, flat, high-clarity visual system called **Modernist Obi**. It pairs the structural discipline of a modernist exhibition catalog (1px hairlines, zero drop shadows, sharp geometry, generous breathing room around media artwork) with the docked **Obi-Strip** structural band and **Signal-Chain** technical bars built specifically for multi-version media management.

The **architecture** (layout rhythm, surface hierarchy, Obi-Strip poster plates, signal-chain version bars, sharp default geometry) is constant across the application. The **color palette** is user-selectable through semantic theme presets persisted per user in *Account → Appearance*, each shipping paired Dark and Light modes.

## Colors

All UI surfaces and controls must reference semantic CSS custom properties — never raw hex values inside components.

### Surface Hierarchy
1. **`--bg` (Canvas):** Primary workspace ground.
2. **`--rail` (Committed Navigation Rail):** Distinctly tinted sidebar rail separating navigation from workspace content (`--rail-border`, `--rail-fg`, `--rail-muted`).
3. **`--card` (Plate / Container):** Flat 1px-bordered panels, tables, and inspector surfaces.
4. **`--obi` (Structural Band):** Slightly contrasted surface used for docked poster Obi-Strips, table headers, and active split-pane rows.
5. **`--chip` (Micro-Spec Surface):** Technical pills (`2160p DV`, `1080p`, `HEVC 10b`, tags).

### Semantic Lifecycle States
Lifecycle states carry strict meaning and never double as decorative accents:
- **`--ok` (Cutoff Met / Healthy):** Emerald/jade (`#38B27E` dark / `#1F8055` light).
- **`--warn` (Upgrade Wanted / Degraded / Read-Only):** Warm amber (`#E09F3E` dark / `#B37114` light).
- **`--err` (Missing / Failed / Destructive):** Crimson/vermilion (`#E05246` dark / `#BD372A` light).
- **`--muted` (Unmonitored / Inactive):** Neutral slate.

### User-Selectable Theme Presets
- **Indigo + Vermilion *(v2 Default)*:** Deep midnight-indigo rail & Obi bands (`#151B28` / `#171E2C`), warm charcoal/stone ground (`#121316` / `#F4F2EC`), vermilion active accent (`#DC4C3E` / `#BD372A`).
- **Midnight Cobalt:** Midnight ink (`#0E1117` / `#F6F7FA`), indigo rail (`#141A26`), cobalt active accent (`#5B8DEF` / `#3064E0`).
- **Gallery Vermilion:** Warm charcoal / gallery stone (`#131312` / `#F4F2EC`), matching exhibition rail, vermilion accent (`#D9483B` / `#B83428`).
- **Projection Brass:** Warm cinema slate (`#111315` / `#F6F5F1`), Prussian-ink rail (`#161D24`), projection brass accent (`#D49A3A` / `#B57B1E`).
- **Theater Teal:** Smoked charcoal (`#121416` / `#F1F2F0`), deep teal-slate rail (`#0E2226`), calm jade accent (`#2FB37D` / `#18865A`).

## Typography

- **UI & Titles:** Self-hosted variable **`Geist`** (`@fontsource-variable/geist`, fallback `ui-sans-serif, system-ui, -apple-system, sans-serif`) with tight negative tracking (`-0.02em`) on titles and `text-wrap: balance` on headings / `text-wrap: pretty` on body copy.
- **Technical Specs & Metadata:** Self-hosted variable **`Geist Mono`** (`@fontsource-variable/geist-mono`, fallback `ui-monospace, SFMono-Regular, Menlo, monospace`) sharing `Geist`'s exact x-height, with `font-variant-numeric: tabular-nums` reserved for years, resolutions, codecs, release groups, Custom Format scores, episode ratios (`18/24`), air dates, transfer speeds, and disk sizes.
- **Zero External CDN Dependency:** Both variable fonts bundle directly into `ui/dist/` (`rust-embed`) so air-gapped / LAN-only homelab installs render identically with zero layout shift.
- **Dark-Mode Compensation:** Apply slightly looser line height and crisp contrast on dark surfaces to avoid light-on-dark halation.
- **Mobile Input Floor:** Every `<input>`, `<select>`, and `<textarea>` must be `>= 16px` (`text-base sm:text-sm`) on phones to prevent iOS Safari auto-zoom.

## Layout

- **Shell:** Committed collapsible left sidebar rail (`w-60` expanded / `w-16` collapsed on `md:`+), slide-over navigation drawer on `< md`.
- **Breakpoints:** Mobile-first targeting `390×844` phone, `768×1024` portrait tablet, and `1280×800+` desktop. Zero horizontal page overflow at all viewports.
- **Command Bar:** Every operational view opens with a single architectural bottom-bordered command strip (Title + live count/footprint badge, filter/search controls, and view-mode switcher). Secondary filters collapse cleanly behind a filter drawer/popover on phones.
- **Viewport Units:** Use `dvh` (`min-h-dvh`, `max-h-[90dvh]`) instead of `vh`.

## Elevation & Depth

- **Flat Architectural Discipline:** Separation comes from **1px hairline borders** (`--border`) and **deliberate surface tonal steps** (`--bg` → `--card` → `--obi`), not heavy drop shadows or frosted glass blur.
- **Selection & Focus:** Active cards and rows use a crisp `1px` accent border + `2px` accent left-edge or outline, never glowing neon halos.
- **Overlays Only:** Only true floating layers (modals, slide-over drawers, command palettes) use a dim backdrop (`bg-black/55`) and subtle edge border.

## Shapes

- **v2 Default Radius:** `2px` sharp architectural corners (`--radius-default: 2px`), keeping poster frames, buttons, inputs, and chips crisp and aligned.
- **User Radius Preference:** Respects user-selected corner radius (`Sharp 2px` default, `Subtle 6px`, `Soft 10px`) via CSS variable scaling.
- **Status Hairlines:** `2px` solid edge bars (bottom of posters, left edge of version cards and split-pane rows) encode lifecycle state cleanly without rounded pill clutter.

## Components

### 1. Obi-Strip Poster Plate (Signature Component)
- **Artwork Zone (`aspect-[2/3]`):** 100% untouched poster art. Zero floating badges, ribbons, or status icons covering the image.
- **Lifecycle Hairline:** A razor-sharp `2px` bar flush along the bottom edge of the poster (`--ok`, `--warn`, `--err`, or `--muted`).
- **Docked Obi-Strip:** A `border-t` band (`--obi` surface) directly beneath the poster carrying:
  1. Title (single-line truncate) + Year (tabular mono, right-aligned).
  2. Version Chips (`2160p DV`, `1080p`, or `Wanted`) each with a `6×6px` status square, plus episode progress (`18/24`) for TV/Anime.

### 2. Signal-Chain Version Target Card (Signature Component)
- Used inside the Quick Inspector and Media Detail to display each multi-version target (`4K Remux`, `1080p Stream`, `Anime Dual-Audio`).
- Left `2px` lifecycle border + target name + disk size + single monospace MediaInfo line (`HEVC 10b · DV · TrueHD Atmos · FraMeSToR`) + Custom Format score (`+2450 / 1800`) over a crisp `4px` progress bar.

### 3. Live Quick Inspector (Docked / Slide-Over)
- Clicking a title in Shelf or Ledger opens the Inspector without navigating away or losing scroll position.
- Desktop `xl:` can dock it inline or slide over; `< lg` opens as a `90dvh` sheet/drawer with pinned header and explicit Close button.

### 4. Interactive Controls & Modals
- Minimum `40px` (`h-10`) touch targets on phones, relaxing to `32px–36px` (`sm:h-8` / `sm:h-9`) on desktop.
- Modals never close on outside backdrop click; they require explicit `Cancel`, `X`, `Escape`, or submit.

## Do's and Don'ts

- **Do** keep poster artwork completely unobstructed — all metadata, version chips, and status indicators dock in the Obi-Strip or hairline edge.
- **Do** use `tabular-nums` and `font-mono` for all numeric operational metrics (sizes, scores, episode counts, bitrates).
- **Do** preserve full functionality for power admins (bulk edit, filters, manual search, version targets) while keeping RBAC-restricted household views clean.
- **Don't** plaster badges, corner ribbons, or hover-only action buttons over poster images.
- **Don't** rely on `title="..."` tooltips for errors, disabled reasons, or icon button labels — render visible text and explicit `aria-label`s.
- **Don't** use glowing neon borders, heavy drop shadows, or bare light-on-dark color classes without light-mode pairs.
