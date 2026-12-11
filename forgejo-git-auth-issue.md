# Forgejo Git Push Authentication Failure (`marquee-v2`)

**Date:** 2026-12-09 (19:28:02 `-05:00`)  
**Repository:** `x:\home\kevin\projects\marquee-v2` (WSL path: `/home/kevin/projects/marquee-v2`)  
**Remote (`origin`):** `http://192.168.0.19:3000/kmartel/marquee-v2.git`  
**Branch:** `main`  

---

## 1. Summary of Problem

`git push origin main` worked earlier the same day from Windows Git, then started failing ~84 minutes later with an invalid/expired credential error returned directly by Forgejo. No secrets have been modified locally, and local commits on `main` (Phase 2H and Phase 2B-2) are waiting to be pushed.

---

## 2. Exact Command & Error

**Command executed (Windows Git):**
```powershell
git -C x:\home\kevin\projects\marquee-v2 push origin main
```

**Verbatim output:**
```text
remote: Credentials are incorrect or have expired. Retry your command or see https://codeberg.org/forgejo/forgejo/issues/2809 for more information
fatal: Authentication failed for 'http://192.168.0.19:3000/kmartel/marquee-v2.git/'
```

---

## 3. Observed Timeline

- **2026-12-09 18:04:20 (`-05:00`):** `git -C x:\home\kevin\projects\marquee-v2 push` **succeeded** (`93ba699..87b672f  main -> main`).
- **2026-12-09 19:28:02 (`-05:00`):** `git -C x:\home\kevin\projects\marquee-v2 push origin main` **failed** with `Authentication failed` (`Credentials are incorrect or have expired`).

---

## 4. Current Local Git Configuration (Sanitized)

### Windows Git
- `C:/Program Files/Git/etc/gitconfig`
  - `credential.helper = manager` (Git Credential Manager)
  - `credential.https://dev.azure.com.usehttppath = true`
- `C:/Users/kevin/.gitconfig`
  - `credential.http://192.168.0.19:3000.provider = generic`
- `x:\home\kevin\projects\marquee-v2\.git\config`
  - `remote.origin.url = http://192.168.0.19:3000/kmartel/marquee-v2.git`
  - `remote.origin.fetch = +refs/heads/*:refs/remotes/origin/*`

### WSL Git (`/home/kevin/.gitconfig`)
- Only GitHub CLI credential helpers are configured:
  - `credential.https://github.com.helper = !/usr/bin/gh auth git-credential`
  - `credential.https://gist.github.com.helper = !/usr/bin/gh auth git-credential`
- No credential helper or stored credential is configured in WSL for `http://192.168.0.19:3000`.

---

## 5. Likely Causes & How to Fix

Forgejo returns `"Credentials are incorrect or have expired"` (referencing Forgejo issue `#2809`) when the cached password/token sent by Git Credential Manager is rejected—typically because:
1. A short-lived/expired Personal Access Token (PAT) was cached, or its token expiration/revocation occurred between 18:04 and 19:28.
2. Password auth over HTTP was disabled or affected by account/2FA settings, or an expired PAT lacks `write:repository`.

### Option A: Refresh the HTTP Personal Access Token (PAT)
1. Sign into Forgejo at `http://192.168.0.19:3000` as `kmartel`.
2. Go to **Settings → Applications → Generate New Token** and create a token with **`write:repository`** scope (and set no expiration, or an appropriate long expiration).
3. On Windows, clear the stale cached entry for Forgejo in **Windows Credential Manager** (or via Git Credential Manager):
   ```powershell
   "protocol=http`nhost=192.168.0.19:3000`n" | git credential-manager erase
   ```
   *(Or delete `git:http://192.168.0.19:3000` in **Control Panel → Credential Manager → Windows Credentials**).*
4. Push once interactively from PowerShell and enter username `kmartel` and the new PAT as the password so Git Credential Manager caches it:
   ```powershell
   git -C x:\home\kevin\projects\marquee-v2 push origin main
   ```
5. *(Optional for WSL)* If pushes are also needed directly inside WSL, configure a credential helper or store for `http://192.168.0.19:3000` in `/home/kevin/.gitconfig`.

### Option B: Switch `origin` to SSH (Recommended if Forgejo SSH is enabled)
Using an SSH key registered in Forgejo (**Settings → SSH / GPG Keys**) avoids HTTP token expiration and Windows/WSL credential-manager discrepancies:
```powershell
# Example if Forgejo SSH runs on port 22 (adjust port if non-standard, e.g. ssh://git@192.168.0.19:2222/kmartel/marquee-v2.git)
git -C x:\home\kevin\projects\marquee-v2 remote set-url origin git@192.168.0.19:kmartel/marquee-v2.git
git -C x:\home\kevin\projects\marquee-v2 push origin main
```

---

## 6. Verification Check After Fix

Run either from PowerShell:
```powershell
git -C x:\home\kevin\projects\marquee-v2 push origin main
git -C x:\home\kevin\projects\marquee-v2 status -sb
```
Expected result: `main -> main` succeeds without prompting for expired credentials, and `status -sb` shows `## main...origin/main` with `0` ahead commits.
