# Batch 8 — Frontend Plumbing (API, Stores, Router & Composables)

- **Status:** Fixed
- **Mode:** Report-only → Fixed (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B8-`

## File Inventory

- [x] `ui/src/main.ts`
- [x] `ui/src/App.vue`
- [x] `ui/src/router/index.ts`
- [x] `ui/src/lib/` (`api.ts`, `http.ts`, `navigation.ts`, `format.ts`, `quality.ts`, `themes.ts`, `clipboard.ts`)
- [x] `ui/src/api/` (all 16 handwritten modules verified against `schema.d.ts`)
- [x] `ui/src/stores/` (`auth.ts`, `appearance.ts`, `dashboard.ts`, `jobs.ts`, `preferences.ts`, `shell.ts`)
- [x] `ui/src/composables/` (`useMetadataSettingsForm.ts`, `useSseEvent.ts`)
- [x] `ui/public/theme-init.js`

## Checklist

- `PUBLIC_URL` subpath safety — **Clean** (every API call, `EventSource`, backup download URL, and iCal feed URL goes through `apiUrl()` / `resolveBasePath()`; router history uses `resolveBasePath() || '/'`)
- `X-Requested-With: Marquee` CSRF header & 401 session-expiry handling — **Clean** (centralized in `lib/api.ts`)
- Router guards for setup, auth, and RBAC — **Clean** (minor repeated telemetry init note in `AUD-B8-004`)
- SSE connection lifecycle (`useSseEvent.ts`, `stores/shell.ts`, `api/events.ts`) — **Clean** (`onScopeDispose` unsubscribes component listeners; minor logout/reset hygiene in `AUD-B8-003` & `AUD-B8-004`)
- Type-safety & API contracts — **Clean** (all 16 API modules use typed `api.get/post/put/patch/delete` against `schema.d.ts` with `encodeURIComponent` in `fillPath`)
- Pre-paint theme script (`ui/public/theme-init.js`) — **Clean** (strict allowlist for preset/mode/radius; `lib/themes.ts` type-guard drift logged in `AUD-B8-001`)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 0 | 2 | 2 | **4** |

---

## Findings

### AUD-B8-001 [MEDIUM] [Logic / Type Guard] `isThemePresetId()` Omits the Default `'ink'` Preset
- **Location:** `ui/src/lib/themes.ts:206-208`
- **Root Cause & Impact:** `ThemePresetId` includes `'ink'` (and `DEFAULT_APPEARANCE.preset` is `'ink'`, matching `ui/public/theme-init.js:8`), but `isThemePresetId(value)` only checks `'indigo' | 'cobalt' | 'gallery' | 'brass' | 'teal'`. Any caller using `isThemePresetId('ink')` gets `false` (`normalizeAppearance` only passes by accident because it falls back to `DEFAULT_APPEARANCE.preset === 'ink'`).
- **Recommended Fix:** Add `value === 'ink'` to `isThemePresetId(value)` in `ui/src/lib/themes.ts:207`.

### AUD-B8-002 [MEDIUM] [Memory / Promise Leak] `usePreferencesStore().setSection()` Leaves Superseded Debounced Promises Permanently Unresolved
- **Location:** `ui/src/stores/preferences.ts:75-89`
- **Root Cause & Impact:** When `setSection(key, value)` is called with `immediate = false` (the default) multiple times within `PUT_DEBOUNCE_MS` (450ms), `if (timer) clearTimeout(timer)` cancels the previous timer without resolving the earlier returned `Promise<boolean>`. Any caller awaiting an earlier `setSection()` call hangs forever, and its closure stays retained in memory.
- **Recommended Fix:** Track an array of pending resolvers (`pendingResolvers: Array<(ok: boolean) => void>`) and resolve all queued callers with the outcome of `flush()` (and resolve `false` in `reset()`).

### AUD-B8-003 [LOW] [State Bug] `teardownShellTelemetry()` Does Not Reset `*EndpointSupported` Flags or Clear `useJobsStore()`
- **Location:** `ui/src/stores/shell.ts:322-332`, `ui/src/stores/jobs.ts:31`
- **Root Cause & Impact:** `teardownShellTelemetry()` leaves `queueEndpointSupported`, `unmatchedEndpointSupported`, and `healthEndpointSupported` at whatever value they had from the previous session (e.g. `false` after a 403/404), and `useJobsStore().jobs` is never cleared on logout/session expiry, so switching accounts in the same browser tab can show stale job entries or suppress telemetry badges.
- **Recommended Fix:** Reset all three `*EndpointSupported` refs to `true` in `teardownShellTelemetry()`, add a `reset()` method to `useJobsStore()`, and call it on logout / session expiry.

### AUD-B8-004 [LOW] [Reliability] `auth.logout()` Relies on External Callers for Telemetry Teardown & `router.beforeEach` Re-Inits Telemetry on Every Route When Empty + SSE Offline
- **Location:** `ui/src/stores/auth.ts:154-162`, `ui/src/router/index.ts:200-202`
- **Root Cause & Impact:**
  1. `auth.logout()` does not call `useShellStore().teardownShellTelemetry()`, relying on `AppShell.vue` to remember to do so before calling `logout()`.
  2. `router.beforeEach` calls `shell.initShellTelemetry()` whenever `shell.libraries.length === 0 && !shell.sseConnected && !shell.sseConnecting`. On a fresh install with 0 libraries where SSE is disconnected, every route navigation re-runs `initShellTelemetry()`.
- **Recommended Fix:** Call `useShellStore().teardownShellTelemetry()` inside `auth.logout()`, and guard `initShellTelemetry()` in `shell.ts` with a `telemetryInitialized` ref (reset in `teardownShellTelemetry()`).
