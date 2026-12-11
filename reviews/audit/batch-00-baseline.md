# Batch 0 — Automated Baseline

- **Status:** Completed
- **Mode:** Report-only
- **Date:** 2026-12-11

## Objective & Commands

Run all automated static analysis, test, dependency, and schema-drift checks before manual code reading so mechanical failures are captured up front:

1. `cargo clippy --workspace --all-targets -- -D warnings`
2. `cargo test --workspace --no-fail-fast`
3. `cargo deny check` (or fallback: `cargo tree --workspace -e features | grep -E "openssl|native-tls|serde_yaml|serde_yml"`)
4. `cd ui && npm run typecheck && npm test -- --run && npm run build && node scripts/i18n-check.mjs`
5. OpenAPI export & TypeScript schema drift check:
   - `cargo run --locked -q -p marquee-server --bin marquee -- openapi -o /tmp/marquee-openapi.json && diff -u ui/openapi.json /tmp/marquee-openapi.json`
   - `cd ui && npx --no-install openapi-typescript ./openapi.json -o /tmp/marquee-schema.d.ts && diff -u src/api/schema.d.ts /tmp/marquee-schema.d.ts`

---

## Gate Results

| Check | Result | Notes |
| :--- | :---: | :--- |
| `cargo clippy --workspace --all-targets -- -D warnings` | **FAIL** | 1 warning (`clippy::unnecessary-sort-by` in `crates/marquee-core/src/catalog.rs:1663`) |
| `cargo test --workspace --no-fail-fast` | **FAIL** | 1 failing unit test in `marquee-domain` (`quality_groups_share_rank_and_let_score_decide_upgrades`); all other crates & integration suites passed |
| `cargo deny check` / banned crates check | **WARN** | `cargo-deny` binary not installed in environment; `cargo tree` confirmed **zero** `openssl-sys`, `native-tls`, `serde_yaml`, or `serde_yml` (only pure-Rust `openssl-probe v0.2.2`) |
| `ui` `typecheck` (`vue-tsc --noEmit`) | **PASS** | 0 errors |
| `ui` `vitest run` | **PASS** | 10 test files, 45/45 tests passed |
| `ui` `npm run build` | **PASS** | Built cleanly (`vite v8.4.2`); non-fatal Vite warning on `<script src="./theme-init.js">` (expected for pre-hydration theme script) |
| `ui` `i18n-check.mjs` | **PASS** | 222 keys verified across 108 source files |
| OpenAPI (`ui/openapi.json` & `ui/src/api/schema.d.ts`) | **PASS** | Zero diff against live `marquee openapi` export and `openapi-typescript` |

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 1 | 1 | 2 | **4** |

---

## Findings

### AUD-B0-001 [HIGH] [Broken / Logic] Failing Unit Test in `marquee-domain` Quality Group Upgrade Scorer
- **Location:** `crates/marquee-domain/src/quality/scorer.rs:809` (`quality::scorer::tests::quality_groups_share_rank_and_let_score_decide_upgrades`)
- **Observed Error:**
  `expected upgrade: Current CF score (100) already meets cutoff (0)`
- **Root Cause & Impact:** The quality scorer test expects a same-tier/quality-group release with a higher Custom Format score to trigger an upgrade, but the scorer rejects it because the current CF score (`100`) already meets `cutoff_format_score` (`0`). Either the scorer's upgrade-cutoff logic regressed or the test fixture's `cutoff_format_score` is stale. Needs investigation in Batch 3 (`marquee-domain`) before fixing.
- **Recommended Fix:** Inspect `evaluate_upgrade` and the test fixture in `crates/marquee-domain/src/quality/scorer.rs` to determine whether `cutoff_format_score = 0` should mean "stop upgrading at 0" vs. whether the test should configure a higher cutoff (e.g. `200`).

### AUD-B0-002 [MEDIUM] [Supply Chain / Build Reproducibility] Unpinned `"latest"` Versions in `ui/package.json`
- **Location:** `ui/package.json:15-36`
- **Root Cause & Impact:** Nearly every runtime dependency and devDependency in `ui/package.json` (`vue`, `pinia`, `vue-router`, `vite`, `vitest`, `openapi-typescript`, `@vueuse/core`, `tailwindcss`, etc.) is declared as `"latest"` rather than a semver range. While `package-lock.json` currently locks installs when using `npm ci`, any `npm install` or lockfile refresh can pull breaking major versions or compromised releases without notice.
- **Recommended Fix:** Pin all dependencies in `ui/package.json` to explicit caret/tilde semver ranges matching the tested versions in `ui/package-lock.json` (keeping `typescript` pinned at `~6.0.0` per `AGENTS.md`).

### AUD-B0-003 [LOW] [Code Quality] Clippy Failure Under `-D warnings` in `catalog.rs`
- **Location:** `crates/marquee-core/src/catalog.rs:1663`
- **Root Cause & Impact:** `unmatched_items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()))` triggers `clippy::unnecessary_sort_by`, breaking strict CI clippy gates (`-D warnings`). (It also allocates two `String`s per comparison; `sort_by_cached_key` avoids O(N log N) allocations.)
- **Recommended Fix:** Replace with `unmatched_items.sort_by_cached_key(|a| a.title.to_lowercase());`.

### AUD-B0-004 [LOW] [Tooling] `cargo-deny` Not Installed Locally
- **Location:** `deny.toml`
- **Root Cause & Impact:** `cargo-deny` is not present in the local toolchain, so license/advisory/duplicate checks in `deny.toml` could not be executed locally (banned-crate checks were verified manually via `cargo tree`).
- **Recommended Fix:** Install `cargo-deny` in dev/CI environments and run `cargo deny check` as part of release verification.
