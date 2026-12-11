# Batch 10 — Deployment, Docker, Config & Prior Review Continuity

- **Status:** Fixed
- **Mode:** Report-only → Fixed (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B10-`

## File Inventory

- [x] `Dockerfile`
- [x] `docker/Dockerfile.ci`
- [x] `docker/entrypoint.sh`
- [x] `docker-compose.unraid.yml`
- [x] `Cargo.toml`
- [x] `deny.toml`
- [x] `ui/package.json` & `ui/vite.config.ts`
- [x] `.github/workflows/ci-docker.yml`, `ci-image.yml`, `security-dast.yml`
- [x] Prior audits & full workspace verification (`cargo test --workspace` + `cargo clippy --workspace --all-targets -- -D warnings`)

## Checklist

- Container user / privilege dropping (`PUID`/`PGID`, `gosu`) & `PID 1` signal forwarding (`exec`) — **`exec gosu` is clean**, 1 Medium `chown` / validation gap (`AUD-B10-001`)
- Reproducible builds (`--locked`, dependency pinning) — **1 Medium** (`AUD-B10-002`)
- Healthcheck compatibility — **Verified fixed** (Batch 1 `AUD-B1-009` fixed root `/healthz` under subpath `PUBLIC_URL`)
- Workspace `Cargo.toml` & `deny.toml` invariant compliance (zero OpenSSL, centralized versions) — **Clean** (minor LAN IP metadata note `AUD-B10-005`)
- CI/CD workflows & `Dockerfile.ci` — **2 Low** (`AUD-B10-003`, `AUD-B10-004`)
- Full workspace continuity check:
  - `cargo test --workspace`: **151/151 Rust tests passed, 0 failed** (Batch 0's `AUD-B0-001` is resolved!)
  - `ui`: **47/47 Vitest tests passed**, `typecheck`, `vite build`, `i18n:check`, and OpenAPI sync all **PASS**
  - Remaining open carry-overs from Batch 0: `AUD-B0-003` (`crates/marquee-core/src/catalog.rs:1786` `clippy::unnecessary-sort-by`, currently blocking `-D warnings` CI) and `AUD-B0-002` (`ui/package.json` `"latest"` dependencies).

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 0 | 2 | 3 | **5** |

---

## Findings

### AUD-B10-001 [MEDIUM] [Operational / Permissions] `docker/entrypoint.sh` Uses Non-Recursive `chown` on `$CONFIG_DIR` & Does Not Validate `PUID`/`PGID`
- **Location:** `docker/entrypoint.sh:4-22`
- **Root Cause & Impact:**
  1. `chown "$PUID:$PGID" "$CONFIG_DIR"` only updates the top-level `/config` directory. If a user migrates `PUID`/`PGID` (e.g. from default `1000:1000` to Unraid `99:100`), existing files inside `/config` (`marquee.sqlite`, `secret.key`, `logs/`, `backups/`) remain owned by the old UID/GID and `marquee` fails to start after `gosu` drops privileges.
  2. `PUID` and `PGID` are passed directly to `groupmod`/`usermod`/`chown` without validating that they are non-negative integers.
- **Recommended Fix:** Validate `PUID`/`PGID` match `^[0-9]+$` and recursively `chown -R "$PUID:$PGID" "$CONFIG_DIR"` (scoped strictly to `$CONFIG_DIR`, never `/data`), or chown any entries whose UID/GID differ from `$PUID:$PGID`.

### AUD-B10-002 [MEDIUM] [Build Reproducibility] `Dockerfile` Omits `--locked` on `cargo chef cook` and `cargo build`
- **Location:** `Dockerfile:37, 45`
- **Root Cause & Impact:** Both `cargo chef cook --release --bin marquee` and `cargo build --release --bin marquee` omit `--locked`. If `Cargo.lock` drifts from `Cargo.toml`, Docker builds silently re-resolve newer crates instead of failing fast, breaking reproducible builds and potentially bypassing audited `Cargo.lock` versions.
- **Recommended Fix:** Pass `--locked` to both `cargo chef cook` and `cargo build` in `Dockerfile`.

### AUD-B10-003 [LOW] [CI / Supply Chain] `ci-docker.yml` Skips `cargo deny check licenses` & `Dockerfile.ci` Uses Unpinned `curl | sh` Installers
- **Location:** `.github/workflows/ci-docker.yml:71`, `docker/Dockerfile.ci:50-58`
- **Root Cause & Impact:**
  1. `ci-docker.yml:71` runs `cargo deny check bans advisories sources`, omitting `licenses` despite `deny.toml` configuring an explicit `[licenses]` allowlist.
  2. `docker/Dockerfile.ci` installs `cargo-binstall` and `trivy` via unpinned `curl ... | bash`/`sh` from `main` branches without version pinning or checksum verification.
- **Recommended Fix:** Run `cargo deny check` (including `licenses`) in `ci-docker.yml`, and pin `trivy` and `cargo-binstall` release versions in `docker/Dockerfile.ci`.

### AUD-B10-004 [LOW] [Metadata / Licensing] `Dockerfile.ci` License Label Mismatch
- **Location:** `docker/Dockerfile.ci:16`
- **Root Cause & Impact:** `docker/Dockerfile.ci` sets `org.opencontainers.image.licenses="MIT"`, whereas the repository (`LICENSE`, `Cargo.toml`, `Dockerfile`) is licensed `AGPL-3.0-or-later`.
- **Recommended Fix:** Align the OCI license label to `AGPL-3.0-or-later` (or document if the CI image is intentionally dual/MIT-licensed).

### AUD-B10-005 [LOW] [Metadata] Private LAN IP in Root `Cargo.toml` `repository` Field
- **Location:** `Cargo.toml:15`
- **Root Cause & Impact:** `[workspace.package]` sets `repository = "http://192.168.0.19:3000/kmartel/marquee-v2"`, exposing an internal RFC1918 LAN address in workspace metadata instead of the public GitHub repository URL (`https://github.com/kmartel360/marquee-v2`).
- **Recommended Fix:** Update `repository` in `Cargo.toml` to `https://github.com/kmartel360/marquee-v2`.
