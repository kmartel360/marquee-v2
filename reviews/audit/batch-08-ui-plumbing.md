# Batch 8 — Frontend Plumbing (API, Stores, Router & Composables)

- **Status:** Pending
- **Mode:** Report-only (see [README.md](./README.md) for process & severity rubric)
- **Finding ID Prefix:** `AUD-B8-`

## File Inventory

- [ ] `ui/src/main.ts`
- [ ] `ui/src/App.vue`
- [ ] `ui/src/router/index.ts`
- [ ] `ui/src/lib/` (`api.ts`, `http.ts`, `navigation.ts`, `format.ts`, `quality.ts`, `themes.ts`, `clipboard.ts`)
- [ ] `ui/src/api/` (all 16 handwritten modules; cross-check against `schema.d.ts`)
- [ ] `ui/src/stores/` (`auth.ts`, `appearance.ts`, `dashboard.ts`, `jobs.ts`, `preferences.ts`, `shell.ts`)
- [ ] `ui/src/composables/` (`useMetadataSettingsForm.ts`, `useSseEvent.ts`)
- [ ] `ui/public/theme-init.js`

## Checklist

- `PUBLIC_URL` subpath safety (no hardcoded `/api/...` or root-relative navigation bypassing `<base href>` / `api.ts`)
- `X-Requested-With: Marquee` sent on all mutations; clean 401/session-expiry handling without infinite redirect loops
- Router guards for uninitialized setup, unauthenticated redirect (`?redirect=...` open-redirect check), and RBAC permission gating
- SSE connection lifecycle in `useSseEvent.ts` / `api/events.ts` (backoff, cleanup on unmount/logout, no listener leaks)
- Type-safety drift or unsafe `as any` casts masking mismatched backend contracts
- LocalStorage / theme script XSS or hydration issues in `ui/public/theme-init.js`

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| - | - | - | - | **-** |

---

## Findings

*(To be completed during Batch 8 review.)*
