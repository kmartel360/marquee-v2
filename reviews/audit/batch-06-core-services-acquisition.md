# Batch 6 — Core Domain Services & Acquisition (`marquee-core`)

- **Status:** Pending
- **Mode:** Report-only (see [README.md](./README.md) for process & severity rubric)
- **Finding ID Prefix:** `AUD-B6-`

## File Inventory

- [ ] `crates/marquee-core/src/acquisition/mod.rs`
- [ ] `crates/marquee-core/src/acquisition/search.rs`
- [ ] `crates/marquee-core/src/acquisition/grab.rs`
- [ ] `crates/marquee-core/src/acquisition/cdh.rs`
- [ ] `crates/marquee-core/src/catalog.rs`
- [ ] `crates/marquee-core/src/libraries.rs`
- [ ] `crates/marquee-core/src/targets.rs`
- [ ] `crates/marquee-core/src/quality.rs`
- [ ] `crates/marquee-core/src/tags.rs`
- [ ] `crates/marquee-core/src/read_models.rs`
- [ ] `crates/marquee-core/src/media_servers.rs`
- [ ] `crates/marquee-core/src/notifications.rs`
- [ ] `crates/marquee-core/src/settings.rs`
- [ ] `crates/marquee-core/src/system.rs`

## Checklist

- Grab / active download claim race conditions (double-grabbing same movie/episode)
- Completed Download Handling (`cdh.rs`): season packs, multi-episode files, failed-import blocklisting loops, remote path mapping prefix edge cases
- N+1 queries, unbounded queries, or missing pagination in `read_models.rs` and `catalog.rs`
- Backup/restore, log tailing, and filesystem browsing confinement/size caps in `system.rs`
- Encrypted secret handling in `settings.rs`, `media_servers.rs`, `notifications.rs` (AAD consistency, never returning plaintext secrets)
- Rollup consistency and cascade deletes across `catalog.rs`, `libraries.rs`, `targets.rs`

---

## Summary Counts

| Critical | High | Medium | Low | Total |
| :---: | :---: | :---: | :---: | :---: |
| - | - | - | - | **-** |

---

## Findings

*(To be completed during Batch 6 review.)*
