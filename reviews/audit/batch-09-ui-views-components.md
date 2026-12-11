# Batch 9 — Frontend Views & Components (`ui/src/views/` & `ui/src/components/`)

- **Status:** Fixed
- **Mode:** Report-only → Fixed (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B9-`

## File Inventory

### Sub-pass 9A — Shell, Auth, Dashboard & Activity
- [x] `ui/src/components/shell/` (`AppShell.vue`, `SidebarNav.vue`, `GlobalSearch.vue`)
- [x] `ui/src/views/auth/` (`LoginView.vue`, `OidcCallbackView.vue`, `SetupView.vue`)
- [x] `ui/src/views/dashboard/DashboardView.vue` & `ui/src/components/dashboard/*`
- [x] `ui/src/views/activity/` (`QueueView.vue`, `UnmatchedView.vue`, `WantedView.vue`) & `ui/src/components/activity/ManualImportModal.vue`

### Sub-pass 9B — Library, Media Detail, Discover, Calendar, Collections & Search
- [x] `ui/src/views/library/LibraryView.vue` & `ui/src/components/library/*`
- [x] `ui/src/views/media/MediaDetailView.vue` & `ui/src/components/media/*`
- [x] `ui/src/views/discover/DiscoverView.vue`
- [x] `ui/src/views/calendar/CalendarView.vue`
- [x] `ui/src/views/collections/CollectionsView.vue`
- [x] `ui/src/views/search/SearchView.vue`

### Sub-pass 9C — Settings, Quality, Account, Common & Primitives
- [x] `ui/src/views/settings/*` (all 14 settings views) & `ui/src/components/settings/*`
- [x] `ui/src/components/quality/*`
- [x] `ui/src/views/account/*` (`AppearanceSettings.vue`, `ProfileView.vue`)
- [x] `ui/src/components/common/*`, `ui/src/components/primitives/*`, `ui/src/components/MarqueeLogo.vue`

## Checklist

- XSS vectors (`v-html`, unvalidated `href`/`src` URLs) — **1 High** (`AUD-B9-002` unvalidated `rel.info_url` scheme)
- `PUBLIC_URL` subpath compatibility — **1 High** (`AUD-B9-001` OIDC callback URL drops base path)
- Broken interactions & unhandled promise rejections — **2 Medium** (`AUD-B9-003`, `AUD-B9-004`)
- Memory / timer leaks on unmount — **2 Medium** (`AUD-B9-005`, `AUD-B9-006`), **2 Low** (`AUD-B9-007`, `AUD-B9-008`)
- Secret handling in settings forms — **Clean** (no masked placeholders echoed back as real secrets)
- Open redirect in login flow — **Clean** (uses Vue Router internal navigation)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 2 | 4 | 2 | **8** |

---

## Findings

### AUD-B9-001 [HIGH] [Subpath / Broken] OIDC Callback URL in `LoginView.vue` Omits `PUBLIC_URL` Base Path
- **Location:** `ui/src/views/auth/LoginView.vue:143`
- **Root Cause & Impact:** `beginOidcLogin()` builds `callbackUrl` as `` `${window.location.origin}/auth/oidc/callback` `` instead of incorporating `resolveBasePath()` (via `apiUrl('/auth/oidc/callback')`). On any `PUBLIC_URL` subpath reverse-proxy install (e.g. `https://example.com/marquee`), the identity provider redirects to `/auth/oidc/callback` (404 outside the subpath), breaking OIDC SSO completely.
- **Recommended Fix:** Build `callbackUrl` using `${window.location.origin}${apiUrl('/auth/oidc/callback')}` (or `new URL(apiUrl('/auth/oidc/callback'), window.location.origin).toString()`).

### AUD-B9-002 [HIGH] [Security / XSS] Unvalidated `rel.info_url` Bound Directly to `<a :href>` in `InteractiveReleasePickerModal.vue`
- **Location:** `ui/src/components/media/InteractiveReleasePickerModal.vue:355-358`
- **Root Cause & Impact:** `rel.info_url` comes from external Torznab/Newznab/RSS indexer XML `<comments>` and is bound directly to `:href="rel.info_url"` without checking the URL scheme. A malicious or compromised indexer returning `javascript:...` will execute script in the Marquee origin when a user clicks "Open release page".
- **Recommended Fix:** Add a `safeExternalUrl(raw)` helper that parses with `new URL(raw)` and returns `raw` only when `protocol === 'http:' || protocol === 'https:'` (otherwise `null`), and bind `v-if="safeExternalUrl(rel.info_url)" :href="safeExternalUrl(rel.info_url)!"`.

### AUD-B9-003 [MEDIUM] [Logic / Error Handling] Unhandled Promise Rejection in `DashboardActivityWidgets.vue::triggerSchedule`
- **Location:** `ui/src/components/dashboard/DashboardActivityWidgets.vue:52-59`
- **Root Cause & Impact:** `triggerSchedule` wraps `await runSchedule(taskKey)` in `try { ... } finally { ... }` with no `catch` block. If triggering a scheduled task fails, the promise rejects unhandled and the user sees no error feedback.
- **Recommended Fix:** Catch the error and display a visible error message (using `errorMessage(err)`), keeping the `finally` cleanup.

### AUD-B9-004 [MEDIUM] [Broken / Error Handling] Unhandled Promise Rejections in Monitoring Toggles (`SeasonEpisodeAccordion.vue` & `VersionTargetStrip.vue`)
- **Location:** `ui/src/components/media/SeasonEpisodeAccordion.vue:149-179`, `ui/src/components/media/VersionTargetStrip.vue:258-268`
- **Root Cause & Impact:** Season/episode and target monitoring toggle handlers use `try / finally` without `catch`, causing unhandled rejections and silent failures with no user-facing error feedback when the API call fails.
- **Recommended Fix:** Add `catch (err)` blocks and surface a visible error banner/toast (or emit an `error` event handled by `MediaDetailView.vue`).

### AUD-B9-005 [MEDIUM] [Memory Leak] Post-`await` Plex PIN Polling Timer Race in `MediaServerFormModal.vue`
- **Location:** `ui/src/components/settings/MediaServerFormModal.vue:176`
- **Root Cause & Impact:** `beginPlexSignIn()` awaits `startPlexPin()` before assigning `plexTimer = setInterval(...)`. If the modal closes or unmounts while `startPlexPin()` is in flight, `onBeforeUnmount` runs before `plexTimer` exists and the resumed function leaks an active polling interval indefinitely.
- **Recommended Fix:** Track an `isDisposed` / `isMounted` flag (set in `onBeforeUnmount` and on modal close) and check it after `await startPlexPin()` before starting the interval.

### AUD-B9-006 [MEDIUM] [Memory Leak] Post-`await` Plex PIN Polling Timer Race in `AuthSettingsView.vue`
- **Location:** `ui/src/views/settings/AuthSettingsView.vue:183`
- **Root Cause & Impact:** Same post-`await` race as `AUD-B9-005`: if the user navigates away while `startPlexPin()` is pending, `onBeforeUnmount` runs before the polling interval is created, leaving an orphaned polling loop running in the background.
- **Recommended Fix:** Track a disposal flag set in `onBeforeUnmount` and abort before starting the polling interval after `await`.

### AUD-B9-007 [LOW] [Memory Leak] Uncleaned Autofocus `setTimeout` in `GlobalSearch.vue`
- **Location:** `ui/src/components/shell/GlobalSearch.vue:285-290`
- **Root Cause & Impact:** The autofocus watcher starts a `setTimeout` without saving or clearing its handle on unmount.
- **Recommended Fix:** Store the timer ID, clear any prior timer before scheduling a new one, and clear it in `onBeforeUnmount`.

### AUD-B9-008 [LOW] [Memory Leak] Uncleaned Copy-Feedback `setTimeout` in `CalendarView.vue`
- **Location:** `ui/src/views/calendar/CalendarView.vue:177`
- **Root Cause & Impact:** The copy-feedback `setTimeout` handle is not retained or cleared on unmount (or before scheduling a repeat copy).
- **Recommended Fix:** Store the timer ID, clear it before rescheduling, and clear it in `onBeforeUnmount`.
