# Marquee v2 — Full File-by-File / Module-by-Module Audit

This directory contains self-contained batch review files designed to be executed sequentially (or handed off independently) across the entire Marquee v2 codebase (~183 Rust files, ~121 UI files, and deployment/build config).

## Review Rules & Handoff Process

1. **Report-only during discovery:** Do **not** modify application source code while auditing a batch unless explicitly instructed to switch to fix mode.
2. **Read every file end-to-end:** Never sample or skim. Check off each file in the batch's **File Inventory** once completely read.
3. **Verify every finding:** Cite exact `file:line` locations, root cause, real-world impact, and a concrete fix. Do not log speculative issues without verifying in code.
4. **Update status:** When finishing a batch, fill in the **Summary Counts** and **Findings** sections in that batch file and update the **Batch Tracker** table below.

### Severity Rubric

| Severity | Definition |
| :--- | :--- |
| **CRITICAL** | Directly exploitable auth bypass, RCE, account takeover, data loss/corruption, or complete breakage of a core flow. |
| **HIGH** | Significant security weakness (session fixation, CSRF, SSRF, privilege/audit bypass, unrevoked sessions) or broken core functionality / failing tests. |
| **MEDIUM** | Logic divergence, edge-case breakage, missing validation/rate-limiting/audit trails, or operational bugs (e.g. broken healthchecks under subpath). |
| **LOW** | Hardening footguns, minor protocol/portability edge cases, clippy warnings, or code quality / invariant drift. |

### Finding ID Convention

Use `AUD-B{batch}-{seq}` (e.g. `AUD-B0-001`, `AUD-B1-001`) so findings are uniquely addressable across handoffs and fix PRs.

---

## Batch Tracker

| Batch | Scope | File | Status | Crit | High | Med | Low |
| :---: | :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **0** | Automated Baseline (Clippy, Tests, Deps, UI, OpenAPI) | [batch-00-baseline.md](./batch-00-baseline.md) | **Done** | 0 | 1 | 1 | 2 |
| **1** | Security Perimeter, Auth, Crypto & RBAC | [batch-01-security-auth-rbac.md](./batch-01-security-auth-rbac.md) | **Fixed** | 0 | 2 | 7 | 4 |
| **2** | Database Layer, Migrations & Concurrency (`marquee-db`) | [batch-02-database.md](./batch-02-database.md) | **Fixed** | 0 | 0 | 2 | 4 |
| **3** | Pure Domain Logic (`marquee-domain`) | [batch-03-domain.md](./batch-03-domain.md) | **Fixed** | 0 | 1 | 3 | 2 |
| **4** | External Integrations & Resilience (`marquee-integrations`) | [batch-04-integrations.md](./batch-04-integrations.md) | **Fixed** | 0 | 0 | 3 | 4 |
| **5** | Core Runtime, Jobs, Outbox & Filesystem Pipeline | [batch-05-core-runtime-fs.md](./batch-05-core-runtime-fs.md) | **Fixed** | 0 | 1 | 4 | 3 |
| **6** | Core Domain Services & Acquisition | [batch-06-core-services-acquisition.md](./batch-06-core-services-acquisition.md) | **Fixed** | 0 | 2 | 6 | 1 |
| **7** | HTTP API (`/api/v1/*`) & Arr v3 Bridge | [batch-07-api-and-arr-v3.md](./batch-07-api-and-arr-v3.md) | **Fixed** | 0 | 0 | 3 | 1 |
| **8** | Frontend Plumbing (API, Stores, Router, Composables) | [batch-08-ui-plumbing.md](./batch-08-ui-plumbing.md) | **Fixed** | 0 | 0 | 2 | 2 |
| **9** | Frontend Views & Components | [batch-09-ui-views-components.md](./batch-09-ui-views-components.md) | **Fixed** | 0 | 2 | 4 | 2 |
| **10** | Deployment, Docker, Config & Prior Review Continuity | [batch-10-deployment-config.md](./batch-10-deployment-config.md) | **Fixed** | 0 | 0 | 2 | 3 |
