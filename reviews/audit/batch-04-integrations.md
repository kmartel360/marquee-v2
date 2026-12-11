# Batch 4 — External Integrations & Resilience (`marquee-integrations`)

- **Status:** Fixed
- **Mode:** Report-only → Fixed (see [README.md](./README.md) for process & severity rubric)
- **Date:** 2026-12-11
- **Finding ID Prefix:** `AUD-B4-`

## File Inventory

- [x] `crates/marquee-integrations/Cargo.toml`
- [x] `crates/marquee-integrations/src/lib.rs`
- [x] `crates/marquee-integrations/src/http.rs`
- [x] `crates/marquee-integrations/src/resilience.rs`
- [x] `crates/marquee-integrations/src/mediainfo.rs`
- [x] `crates/marquee-integrations/src/downloads/mod.rs`
- [x] `crates/marquee-integrations/src/downloads/blackhole.rs`
- [x] `crates/marquee-integrations/src/downloads/deluge.rs`
- [x] `crates/marquee-integrations/src/downloads/nzbget.rs`
- [x] `crates/marquee-integrations/src/downloads/qbittorrent.rs`
- [x] `crates/marquee-integrations/src/downloads/rtorrent.rs`
- [x] `crates/marquee-integrations/src/downloads/sabnzbd.rs`
- [x] `crates/marquee-integrations/src/downloads/transmission.rs`
- [x] `crates/marquee-integrations/src/indexers/mod.rs`
- [x] `crates/marquee-integrations/src/indexers/client.rs`
- [x] `crates/marquee-integrations/src/indexers/prowlarr.rs`
- [x] `crates/marquee-integrations/src/metadata/mod.rs`
- [x] `crates/marquee-integrations/src/metadata/anime.rs`
- [x] `crates/marquee-integrations/src/metadata/tmdb.rs`
- [x] `crates/marquee-integrations/src/metadata/tvdb.rs`
- [x] `crates/marquee-integrations/src/metadata/tvmaze.rs`
- [x] `crates/marquee-integrations/src/media_servers/mod.rs`
- [x] `crates/marquee-integrations/src/media_servers/client.rs`
- [x] `crates/marquee-integrations/src/media_servers/plex_discovery.rs`
- [x] `crates/marquee-integrations/src/notifications/mod.rs`
- [x] `crates/marquee-integrations/src/notifications/client.rs`
- [x] `crates/marquee-integrations/src/quality_sync/mod.rs`
- [x] `crates/marquee-integrations/src/quality_sync/bad_groups.rs`
- [x] `crates/marquee-integrations/src/quality_sync/seadex.rs`
- [x] `crates/marquee-integrations/src/quality_sync/sync.rs`

## Checklist

- SSRF protection on user-supplied URLs — **Clean** (`MetadataSafeDnsResolver` blocks cloud metadata/link-local/NAT64 IPs on resolved DNS, no-redirect clients for credentialed calls, manual SSRF-checked redirects in `resolve_torrent_payload`/`tvmaze`/`fribb`, same-origin manifest checks in `quality_sync`)
- Response body size caps & request timeouts — **Clean** (`read_limited_bytes/text/json` used consistently across all adapters)
- Command/argument injection & subprocess safety in `mediainfo.rs` — **Clean** (`-protocol_whitelist file`, `file:` prefix, 15s timeout, 8 MiB stdout cap; minor timeout omission on `is_available` logged as `AUD-B4-004`)
- Secret/API-key redaction in errors and URLs — **Clean** (`without_url()`, `redact_url_secrets`, `redact_urls_in_text`, `format_http_error`, GitHub token restricted to HTTPS GitHub hosts)
- Protocol handling & session re-auth — **Clean** (atomic compare-and-invalidate session refresh in qBittorrent/Deluge/TVDB, Transmission 409 session retry, rTorrent XML-RPC depth cap & category validation; 3 Medium issues logged below)
- Circuit breaker / retry correctness — **Clean** (`send_with_retry` only wraps GETs and idempotent auth/GraphQL reads; never wraps download/notification mutations)

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| 0 | 0 | 3 | 4 | **7** |

---

## Findings

### AUD-B4-001 [MEDIUM] [Security / Symlink] `blackhole::fetch_queue` Advertises Unchecked Symlinks Inside `completed_path`
- **Location:** `crates/marquee-integrations/src/downloads/blackhole.rs:311-355`
- **Root Cause & Impact:** While `blackhole::remove_download` (`blackhole.rs:380-405`) carefully checks `symlink_metadata` and canonical confinement inside `completed_path`, `fetch_queue` enumerates `completed_dir` with `read_dir` and emits `remote_output_path: Some(path.to_string_lossy().to_string())` without checking whether the entry is a symlink or resolves outside `completed_dir`. A symlink placed in the completed folder pointing to a sensitive host directory (e.g. `/config` or another root folder) will be handed directly to Completed Download Handling / Importer.
- **Recommended Fix:** Canonicalize `completed_dir` once at the start of `fetch_queue`, check `tokio::fs::symlink_metadata(&path)` for each entry, and skip symlinks (or verify `canonicalize(&path)` starts with `completed_canonical`).

### AUD-B4-002 [MEDIUM] [Security / Token Scope] `PlexDiscoveryStore::resolve_token` Falls Back to Full Account Token on Unknown `machine_id`
- **Location:** `crates/marquee-integrations/src/media_servers/plex_discovery.rs:58-72`
- **Root Cause & Impact:** When a caller explicitly passes `machine_id = Some(mid)` to `resolve_token`, if `mid` is not present in `session.server_tokens`, the method silently falls back to returning `session.account_auth_token` (the user's full `plex.tv` account token rather than a server-scoped `access_token`). A mismatched or spoofed `machine_id` can cause the broader account token to be persisted or sent to an unintended server URL.
- **Recommended Fix:** When `machine_id` is `Some(non_empty)`, require a match in `session.server_tokens` and return `None` if absent; only return `account_auth_token` when `machine_id` is `None`.

### AUD-B4-003 [MEDIUM] [Logic / Stuck Downloads] Hardcoded 30-Item History Limit in SABnzbd & NZBGet Drops Bulk Completed Downloads
- **Location:** `crates/marquee-integrations/src/downloads/sabnzbd.rs:222`, `crates/marquee-integrations/src/downloads/nzbget.rs:212`
- **Root Cause & Impact:** Both `sabnzbd::fetch_queue` (`("limit", "30")`) and `nzbget::fetch_queue` (`hist.iter().take(30)`) cap history retrieval at 30 items. When a user grabs a large season/series backlog (>30 episodes) and more than 30 NZBs finish between 60-second CDH poll ticks, older completed/failed jobs fall off the 30-item window and are never observed by Completed Download Handling, leaving `tracked_downloads` stuck until manual intervention.
- **Recommended Fix:** Increase the default history fetch window (e.g. `100`–`200` items, still well within `DEFAULT_MAX_RESPONSE_BYTES`), or allow callers to request specific `external_id`s when reconciling active tracked Usenet downloads.

### AUD-B4-004 [LOW] [Reliability] `MediaInfoProber::is_available` Lacks Timeout & `kill_on_drop(true)`
- **Location:** `crates/marquee-integrations/src/mediainfo.rs:58-67`
- **Root Cause & Impact:** Unlike the standalone `ffprobe_available()` helper (`mediainfo.rs:170-175`), `MediaInfoProber::is_available(&self)` runs `Command::new("ffprobe").arg("-version").status().await` with no timeout and no `kill_on_drop(true)`. If `ffprobe` hangs on startup, the async task blocks indefinitely.
- **Recommended Fix:** Delegate `is_available(&self)` to `ffprobe_available().await` (or apply the same 3-second timeout and `kill_on_drop(true)`).

### AUD-B4-005 [LOW] [Resilience / Performance] `fetch_bad_groups_feed` Allocates a Fresh `HttpResilience::new()` on Every Call
- **Location:** `crates/marquee-integrations/src/quality_sync/bad_groups.rs:208`
- **Root Cause & Impact:** `fetch_bad_groups_feed` constructs a new `HttpResilience::new()` internally instead of accepting `&HttpResilience` from the caller, discarding any instance-level retry/rate-limit configuration and forcing full backoff sleeps in tests.
- **Recommended Fix:** Accept an `Option<&HttpResilience>` or `&HttpResilience` parameter (or expose a `fetch_bad_groups_feed_with_resilience` helper).

### AUD-B4-006 [LOW] [Consistency] `qbittorrent::add_download` and `deluge::add_download` Send Untrimmed `download_url`
- **Location:** `crates/marquee-integrations/src/downloads/qbittorrent.rs:202, 229`, `crates/marquee-integrations/src/downloads/deluge.rs:260, 285-289`
- **Root Cause & Impact:** `validate_download_url` returns the trimmed `&str`, which `transmission.rs`, `rtorrent.rs`, `sabnzbd.rs`, and `nzbget.rs` pass to the client, whereas `qbittorrent.rs` and `deluge.rs` discard the return value and forward the raw `add.download_url`.
- **Recommended Fix:** Capture and forward the trimmed `&str` returned by `validate_download_url` in both adapters.

### AUD-B4-007 [LOW] [Edge Case] Dropped Prowlarr Download-Client Tags & Plex Scan Path Helper Edge Case
- **Location:** `crates/marquee-integrations/src/indexers/prowlarr.rs:88, 286-346`, `crates/marquee-integrations/src/media_servers/client.rs:256-267`
- **Root Cause & Impact:**
  - `ProwlarrDownloadClientRaw` deserializes `tags: Vec<i64>` (`prowlarr.rs:88`) but `SyncedProwlarrDownloadClient` never exposes them (related to `AUD-B2-003`).
  - `is_media_or_sidecar_filename` (`media_servers/client.rs:256`) uses `parser::is_video_file`, which returns `false` for `sample.mkv` / `*-trailer.mkv` / `NCOP01.mkv`, causing `directory_for_plex_scan` to pass the file path instead of its parent folder to Plex if such a path is ever refreshed.
- **Recommended Fix:** Check raw video extensions directly in `is_media_or_sidecar_filename`, and decide whether to wire or drop Prowlarr download-client tags alongside `AUD-B2-003`.
