# Batch 10 — Deployment, Docker, Config & Prior Review Continuity

- **Status:** Pending
- **Mode:** Report-only (see [README.md](./README.md) for process & severity rubric)
- **Finding ID Prefix:** `AUD-B10-`

## File Inventory

- [ ] `Dockerfile`
- [ ] `docker/Dockerfile.ci`
- [ ] `docker/entrypoint.sh`
- [ ] `docker-compose.unraid.yml`
- [ ] `Cargo.toml`
- [ ] `deny.toml`
- [ ] `ui/package.json` & `ui/vite.config.ts`
- [ ] Prior audits cross-check: `reviews/phase-1-2-findings.md`, `reviews/phase-3-findings.md`, `reviews/phase-4-findings.md`

## Checklist

- Container user / privilege dropping (`PUID`/`PGID` vs running as root), file permissions on `CONFIG_DIR` / `secret.key` / SQLite DB
- `PID 1` signal forwarding (`exec` in `entrypoint.sh`) for graceful shutdown & job draining
- Shell quoting / injection bugs in `docker/entrypoint.sh`
- Healthcheck compatibility (including `AUD-B1-009` subpath `/healthz` issue)
- Base image pinning, multi-stage build hygiene, runtime dependencies (`ffmpeg`/`ffprobe`, `ca-certificates`, `curl`)
- Workspace `Cargo.toml` & `deny.toml` invariant compliance (zero OpenSSL, centralized versions)
- Regression check against open/fixed items in `reviews/phase-*-findings.md`

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| - | - | - | - | **-** |

---

## Findings

*(To be completed during Batch 10 review.)*
