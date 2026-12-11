# Batch 9 — Frontend Views & Components (`ui/src/views/` & `ui/src/components/`)

- **Status:** Pending
- **Mode:** Report-only (see [README.md](./README.md) for process & severity rubric)
- **Finding ID Prefix:** `AUD-B9-`

## File Inventory

### Sub-pass 9A — Shell, Auth, Dashboard & Activity
- [ ] `ui/src/components/shell/` (`AppShell.vue`, `SidebarNav.vue`, `GlobalSearch.vue`)
- [ ] `ui/src/views/auth/` (`LoginView.vue`, `OidcCallbackView.vue`, `SetupView.vue`)
- [ ] `ui/src/views/dashboard/DashboardView.vue` & `ui/src/components/dashboard/*`
- [ ] `ui/src/views/activity/` (`QueueView.vue`, `UnmatchedView.vue`, `WantedView.vue`) & `ui/src/components/activity/ManualImportModal.vue`

### Sub-pass 9B — Library, Media Detail, Discover, Calendar, Collections & Search
- [ ] `ui/src/views/library/LibraryView.vue` & `ui/src/components/library/*`
- [ ] `ui/src/views/media/MediaDetailView.vue` & `ui/src/components/media/*`
- [ ] `ui/src/views/discover/DiscoverView.vue`
- [ ] `ui/src/views/calendar/CalendarView.vue`
- [ ] `ui/src/views/collections/CollectionsView.vue`
- [ ] `ui/src/views/search/SearchView.vue`

### Sub-pass 9C — Settings, Quality, Account, Common & Primitives
- [ ] `ui/src/views/settings/*` (all 14 settings views) & `ui/src/components/settings/*`
- [ ] `ui/src/components/quality/*`
- [ ] `ui/src/views/account/*` (`AppearanceSettings.vue`, `ProfileView.vue`)
- [ ] `ui/src/components/common/*`, `ui/src/components/primitives/*`, `ui/src/components/MarqueeLogo.vue`

## Checklist

- XSS vectors (`v-html`, unvalidated `href`/`src` URLs allowing `javascript:`)
- Broken interactions (dead buttons, unawaited async handlers, swallowed errors, stale state after mutations, missing loading/error states)
- Memory leaks (`setInterval`, `setTimeout`, `window.addEventListener`, uncleaned watchers)
- Mobile-first responsive invariants (`390px` & `768px`, zero horizontal overflow, `text-base sm:text-sm` on inputs/selects, `dvh`, no hover-only actions)
- Secret handling in settings forms (never echoing masked placeholders back as real secret values on save)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| - | - | - | - | **-** |

---

## Findings

*(To be completed during Batch 9 review.)*
