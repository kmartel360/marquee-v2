# Batch 1 — Security Perimeter, Auth, Crypto & RBAC

- **Status:** Fixed & Verified (13/13 findings resolved)
- **Mode:** Fixed
- **Date:** 2026-12-11

## File Inventory

- [x] `crates/marquee-server/src/proxy.rs`
- [x] `crates/marquee-server/src/middleware.rs`
- [x] `crates/marquee-server/src/router.rs`
- [x] `crates/marquee-server/src/logging.rs`
- [x] `crates/marquee-server/src/spa.rs`
- [x] `crates/marquee-core/src/crypto.rs`
- [x] `crates/marquee-core/src/auth.rs`
- [x] `crates/marquee-core/src/external_auth.rs`
- [x] `crates/marquee-core/src/iam.rs`
- [x] `crates/marquee-domain/src/permissions.rs`
- [x] `crates/marquee-server/src/routes/auth.rs`
- [x] `crates/marquee-server/src/routes/iam.rs`
- [x] `crates/marquee-server/src/routes/security.rs`

## Checklist

- `X-Forwarded-*` / Forward-Auth trust confined strictly to `TRUSTED_PROXIES`
- CSRF protection on cookie-authenticated mutations (`X-Requested-With: Marquee` + `Origin`/`Referer`)
- AEAD encryption (`XChaCha20Poly1305`), Argon2id password hashing, key file permissions, secret redaction
- OIDC PKCE/state/nonce/JWKS verification, Plex PIN flow, Jellyfin & Forward-Auth flows
- RBAC enforcement, scoped API keys, session revocation, last-Admin lockout protection, audit logging

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 2 | 7 | 4 | **13** |

*(Note: Prior Phase 4 criticals `REV4-001` through `REV4-006` were verified as fixed in the current code: OIDC JWKS/nonce/state-cookie verification is in place, auto-email-linking is removed, Plex server-access checks are implemented, `local_auth_enabled` is enforced, and `plex_start` no longer accepts caller-supplied `api_base_url`.)*

---

## Findings

### AUD-B1-001 [HIGH] [Security] [FIXED] Plex PIN Login Lacks Browser-Bound Cookie (Session Hijacking & Login CSRF)
- **Location:** `crates/marquee-server/src/routes/auth.rs:514-560`, `crates/marquee-core/src/external_auth.rs:584-785`
- **Root Cause & Impact:** Unlike OIDC (which binds `state` to an `HttpOnly; SameSite=Lax` cookie `marquee_oidc_state`), `POST /api/v1/auth/plex/start` returns a raw numeric `pin_id` without binding it to the initiating browser, and `POST /api/v1/auth/plex/poll` accepts any `pin_id` in the JSON body.
  1. **Account hijacking:** If an attacker guesses or observes an in-flight Plex `pin_id` (or tricks a victim into approving a crafted `app.plex.tv/auth#?code=...` link), the attacker can poll `POST /api/v1/auth/plex/poll` and receive a valid Marquee session cookie for the victim's account.
  2. **Login CSRF / session fixation:** An attacker can authorize their own Plex account on a PIN and coerce a victim's browser to poll that `pin_id`.
- **Recommended Fix:** In `plex_start`, bind `pin_id` (or a random opaque nonce paired with `pin_id`) into a short-lived `HttpOnly; SameSite=Lax` cookie (`marquee_plex_pin`), require an exact cookie match in `plex_poll`, and clear the cookie once authorized.
- **Resolution:** Bound `pin_id` to a 10-minute `HttpOnly; SameSite=Lax` `marquee_plex_pin` cookie in `plex_start`, enforced exact match in `plex_poll`, and cleared it on authorization. Covered by `batch1_security_auth_rbac_regressions`.

### AUD-B1-002 [HIGH] [Security] [FIXED] Revoking External User Access Does Not Revoke Active Sessions
- **Location:** `crates/marquee-core/src/external_auth.rs:1466-1509`
- **Root Cause & Impact:** `revoke_external_user_access` deletes the `user_identities` row for a Plex or Jellyfin user, but neither deletes rows from `sessions` nor calls `self.auth.sessions().invalidate_user(uid)`. A user whose Plex/Jellyfin access was explicitly revoked by an admin retains full authenticated access until their session expires (default 30 days). Similarly, reassigning an existing `(provider, external_id)` to a different user in `grant_external_user_access` (`external_auth.rs:1402-1411`) does not invalidate sessions of the previously linked user.
- **Recommended Fix:** Inside `revoke_external_user_access` (and on identity reassignment in `grant_external_user_access`), delete active `sessions` for the affected user when they have no remaining login method (or always revoke sessions for the unlinked user) and call `self.auth.sessions().invalidate_user(uid)`.
- **Resolution:** Deleted active `sessions` rows inside `write_tx` and called `self.auth.sessions().invalidate_user(uid)` in both `revoke_external_user_access` and on identity reassignment in `grant_external_user_access`. Covered by `iam_last_admin_guard_roles_and_external_auth_flows`.

### AUD-B1-003 [MEDIUM] [Security / Audit] [FIXED] Corrupted Audit Log Arguments in External Access Grant & Revoke
- **Location:** `crates/marquee-core/src/external_auth.rs:1431-1439` and `crates/marquee-core/src/external_auth.rs:1495-1503`
- **Root Cause & Impact:** `record_audit_tx` has signature `(tx, user_id, event_type, provider, ip_address, user_agent, details)` (`auth.rs:1244-1251`), but both `grant_external_user_access` and `revoke_external_user_access` call it as:
  ```rust
  record_audit_tx(tx, None, &format!("auth.{provider}_access_granted"), Some("user"), Some(&target_user.id), None, ...)
  ```
  This writes `user_id = NULL`, `provider = "user"`, and stores the **target user's UUID in the `ip_address` column**. Audit log searches filtered by `user_id` miss these events completely, and `ip_address` contains corrupted data.
- **Recommended Fix:** Pass the acting admin's `actor_id` as `user_id`, `Some(provider)` as `provider`, real client IP/UA (or `None`), and include `target_user_id` in the `details` JSON object.
- **Resolution:** Threaded `actor_id`, `ip_address`, and `user_agent` from `routes/settings.rs` into `grant_external_user_access` and `revoke_external_user_access`, passed `Some(provider)`, and recorded `target_user_id` in `details`. Covered by `iam_last_admin_guard_roles_and_external_auth_flows`.

### AUD-B1-004 [MEDIUM] [Logic] [FIXED] `IamService::list_users` Diverges from `compute_effective_permissions`
- **Location:** `crates/marquee-core/src/iam.rs:254-301`
- **Root Cause & Impact:** `list_users` manually aggregates `role_permissions` and applies `overrides` in DB iteration order instead of delegating to `marquee_domain::permissions::compute_effective_permissions`:
  - Does not expand system `Admin` (`is_system && name == ROLE_ADMIN`) or `"*"` wildcards to `ALL_PERMISSIONS`.
  - Does not enforce system `Admin` immunity to `Deny` overrides.
  - Applies `Grant` and `Deny` overrides in arbitrary DB order instead of Grants-then-Denies.
  - Does not filter unknown/invalid permission strings via `is_valid_permission`.
  As a result, `GET /api/v1/iam/users` can report different effective permissions than `GET /api/v1/iam/users/{id}` and actual runtime RBAC checks.
- **Recommended Fix:** Build `Vec<RolePolicy>` and `Vec<PermissionOverride>` per user in `list_users` and call `compute_effective_permissions(&role_policies, &overrides)`.
- **Resolution:** Refactored `IamService::list_users` to build `RolePolicy` and `PermissionOverride` slices per user and delegate to `compute_effective_permissions`. Covered by `iam_last_admin_guard_roles_and_external_auth_flows`.

### AUD-B1-005 [MEDIUM] [Security] [FIXED] `POST /api/v1/auth/change-password` Not Rate-Limited & Minor TOCTOU
- **Location:** `crates/marquee-server/src/routes/auth.rs:655-680`, `crates/marquee-core/src/auth.rs:629-699`
- **Root Cause & Impact:** `change_password` is mounted outside `auth_rate_limit_middleware`. Anyone holding a stolen session cookie can brute-force `current_password` without rate limiting and can saturate the 4-permit `password_semaphore` (degrading local logins for other users). Additionally, unlike `login_local_with_ttl`, `change_password` does not re-verify `row.password_hash` inside `write_tx`.
- **Recommended Fix:** Move `change_password` into the `auth_rate_limit_middleware`-protected router group, and re-verify `row.password_hash` matches the verified hash inside `write_tx`.
- **Resolution:** Moved `change_password` into the `auth_rate_limit_middleware` group and added a `row.password_hash == verified_hash` check inside `write_tx`. Covered by `batch1_security_auth_rbac_regressions`.

### AUD-B1-006 [MEDIUM] [Security] [FIXED] `oidc_callback` Allows `userinfo`-Only Login Without `id_token` (Bypasses Nonce/Signature Check)
- **Location:** `crates/marquee-core/src/external_auth.rs:480-544`
- **Root Cause & Impact:** When `token.id_token` is `None` and `userinfo_endpoint` is present, `oidc_callback` succeeds using only `userinfo_endpoint`, skipping `nonce`, `iss`, `aud`, `exp`, and JWKS signature verification. Per OpenID Connect Core 1.0 §3.1.3.3, an `id_token` is required in OIDC Authorization Code flow.
- **Recommended Fix:** Require `token.id_token` to be present and cryptographically verified via `verify_oidc_id_token` on every OIDC login before consulting `userinfo_endpoint`.
- **Resolution:** Required `token.id_token` to be present and verified via `verify_oidc_id_token` on every OIDC login before optional `userinfo_endpoint` enrichment. Covered by `iam_last_admin_guard_roles_and_external_auth_flows`.

### AUD-B1-007 [MEDIUM] [Logic / Error Handling] [FIXED] Duplicate Email / Username Exhaustion Causes `500` in External User Provisioning
- **Location:** `crates/marquee-core/src/external_auth.rs:1360-1391` and `crates/marquee-core/src/external_auth.rs:1555-1595`
- **Root Cause & Impact:**
  1. In `grant_external_user_access` (`mode == "create"`), if all 20 numeric username suffixes (`_1`..`_20`) are taken, there is no random UUID fallback (unlike `resolve_or_provision_identity`), and neither method maps `is_unique_violation` on `users::ActiveModel::insert` (e.g., if `email` collides with an existing local user) to `CoreError::Conflict`, resulting in a `500 Internal Server Error`.
  2. `grant_external_user_access` also uses `Uuid::new_v4()` instead of `UserId::new_v7()` and leaves `preferences_json` as `NotSet` (`..Default::default()`).
- **Recommended Fix:** Add UUID fallback in `grant_external_user_access`, map `is_unique_violation` to `CoreError::Conflict`, use `UserId::new_v7()`, and explicitly set `preferences_json: Set("{}".to_string())`.
- **Resolution:** Added random UUID suffix fallback, mapped `is_unique_violation` to `CoreError::Conflict` in both `grant_external_user_access` and `resolve_or_provision_identity`, switched to `UserId::new_v7()`, and set `preferences_json: Set("{}".to_string())`. Covered by `iam_last_admin_guard_roles_and_external_auth_flows`.

### AUD-B1-008 [MEDIUM] [Security / Audit] [FIXED] Missing Audit Logs for Role CRUD & Session Revocation; Missing `SecretString` / Email Length Checks in IAM
- **Location:** `crates/marquee-core/src/iam.rs:321-334, 488-496, 648-778, 978-1046`; `crates/marquee-server/src/routes/iam.rs:112-145`; `crates/marquee-server/src/routes/auth.rs:607-623`
- **Root Cause & Impact:**
  - `create_role`, `update_role`, `delete_role`, `revoke_session`, and `revoke_other_sessions` record no audit log entries, leaving privilege-definition changes and admin session revocations unlogged.
  - `UpdateUserBody` (`routes/iam.rs:135-143`) and `ChangePasswordBody` (`routes/auth.rs:607-611`) store plaintext passwords in `String` instead of `SecretString`, and `UpdateUserBody` lacks a custom redacted `Debug` impl.
  - `IamService::create_user` and `update_user` do not enforce `email.len() <= 254/255` (unlike `setup`).
- **Recommended Fix:** Add `record_audit_tx` calls for role CRUD and session revocations; use `SecretString` on `CreateUserBody`, `UpdateUserBody`, and `ChangePasswordBody`; enforce email length bounds in `IamService`.
- **Resolution:** Added `record_audit_tx` calls for `iam.role_created`, `iam.role_updated`, `iam.role_deleted`, `auth.session_revoked`, and `auth.sessions_revoked_others`; switched password fields on `CreateUserBody`, `UpdateUserBody` (with redacted `Debug`), and `ChangePasswordBody` to `SecretString`; enforced `email.len() <= 254` in `create_user` and `update_user`. Covered by `iam_last_admin_guard_roles_and_external_auth_flows`.

### AUD-B1-009 [MEDIUM] [Broken / Operational] [FIXED] Subpath `PUBLIC_URL` Moves `/healthz` to `{base_path}/healthz`, Breaking Docker `HEALTHCHECK`
- **Location:** `crates/marquee-server/src/router.rs:274, 314-318`, `Dockerfile:84-85`
- **Root Cause & Impact:** `Dockerfile:85` probes `http://127.0.0.1:${MARQUEE_BIND##*:}/healthz`. However, when `PUBLIC_URL` contains a subpath (e.g. `https://example.com/marquee`), `router.rs:317` nests the entire `core_app` (including `/healthz`) under `proxy_arc.base_path`, so `GET /healthz` returns `404 Not Found` and Docker marks the container unhealthy.
- **Recommended Fix:** Keep `/healthz` mounted at the root router level even when `base_path` is non-empty (in addition to `{base_path}/healthz`).
- **Resolution:** Mounted `.route("/healthz", get(healthz))` at root alongside `.nest(&proxy_arc.base_path, core_app)` when `base_path` is non-empty. Covered by `batch1_security_auth_rbac_regressions`.

### AUD-B1-010 [LOW] [Security / Hardening] [FIXED] `TRUST_CF_CONNECTING_IP` IP Spoofing Footgun Behind Mixed-Traffic Local Proxies
- **Location:** `crates/marquee-server/src/proxy.rs:288-296`
- **Root Cause & Impact:** When `TRUST_CF_CONNECTING_IP=true`, any peer in `TRUSTED_PROXIES` is trusted to provide `CF-Connecting-IP`, taking precedence over `X-Forwarded-For`. If a local reverse proxy in `TRUSTED_PROXIES` also accepts direct LAN/non-Cloudflare traffic without stripping `CF-Connecting-IP`, clients can spoof arbitrary IPs to bypass `auth_rate_limit_middleware` and forge audit log IPs.
- **Recommended Fix:** Document the requirement to strip `CF-Connecting-IP` on non-Cloudflare listeners (or restrict `CF-Connecting-IP` trust to a dedicated Cloudflare CIDR list).
- **Resolution:** Added explicit security note in `resolve_trusted_client_ip` documenting the requirement to strip `CF-Connecting-IP` on non-Cloudflare listeners.

### AUD-B1-011 [LOW] [Logic / Protocol] [FIXED] `error_request_id_middleware` Drops Body on >64 KiB JSON Errors Without Clearing `Content-Length`
- **Location:** `crates/marquee-server/src/router.rs:171-180`
- **Root Cause & Impact:** If an error JSON response exceeds `64 * 1024` bytes, `axum::body::to_bytes` fails and returns `Body::empty()` while preserving the original `Content-Length` header, producing a malformed HTTP response.
- **Recommended Fix:** Remove `header::CONTENT_LENGTH` before returning an empty fallback body (or avoid buffering responses whose `Content-Length` exceeds 64 KiB).
- **Resolution:** Skipped buffering when `Content-Length > 64 KiB` and removed `header::CONTENT_LENGTH` before returning an empty fallback body if `to_bytes` fails.

### AUD-B1-012 [LOW] [Portability / Operational] [FIXED] `SecretKey` Creation Uses `std::fs::hard_link`
- **Location:** `crates/marquee-core/src/crypto.rs:282-284`
- **Root Cause & Impact:** `create_secret_file_exclusive` atomically places `secret.key` via `std::fs::hard_link(&tmp_path, path)`. Filesystems that do not support hard links (some SMB/CIFS/FUSE/Unraid mounts) will fail first-boot key generation with `EPERM`/`ENOTSUP`.
- **Recommended Fix:** Fall back to `OpenOptions::new().create_new(true).mode(0o600)` directly on `path` when `hard_link` returns `Unsupported`/`PermissionDenied`.
- **Resolution:** Added fallback to atomic `OpenOptions::new().create_new(true).write(true)` (`0o600` on Unix) directly on `path` when `hard_link` returns `Unsupported` or `PermissionDenied`.

### AUD-B1-013 [LOW] [Code Quality / Minor Notes] [FIXED] Unauthenticated `openapi.json`, `OnceLock` in `logging.rs`, & Minor Consistency Items
- **Location:** `crates/marquee-server/src/logging.rs:16`, `crates/marquee-server/src/router.rs:230-265`, `crates/marquee-core/src/auth.rs:1032-1041`
- **Root Cause & Impact:**
  - `GET /api/v1/openapi.json` is unauthenticated (intentional for codegen/docs, but exposes full internal API surface; consider an opt-in flag or keeping documented).
  - `logging.rs:16` uses a process-global `OnceLock` for `RELOAD_HANDLE` (inherent to `tracing`'s global subscriber, but worth noting against Invariant #4).
  - `router.rs:265` comment says "30-second HTTP request timeout layer" while line 256 sets 120 seconds.
  - `auth.rs:1032-1041` (`issue_session_for_user`) does not warm `SessionStore` cache (unlike `login_local_with_ttl`), causing one extra DB read on the first authenticated request.
- **Recommended Fix:** Fix stale comment in `router.rs`, warm `SessionStore` in `issue_session_for_user` if desired, and keep `openapi.json` exposure documented.
- **Resolution:** Fixed the stale timeout comment in `router.rs` to 120 seconds and warmed `SessionStore` cache in `issue_session_for_user`. Kept `openapi.json` unauthenticated and `RELOAD_HANDLE` as-is by design.
