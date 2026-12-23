# Volumes (Linux)

The Linux arm of the `volumes` seam: location discovery, plus live mount/unmount watching. Publishes the model in
`../../mod.rs`; the seam and the macOS arm: `../../CLAUDE.md`.

## Key files

Same filenames as the macOS arm. `mod.rs` holds the orchestrators (`list_locations`, `get_favorites`,
`get_main_volume`, `resolve_path_volume_fast`) and re-exports what the seam reaches: `mounts.rs`
(`get_mounted_volumes`, and which `/proc/mounts` rows are user-facing), `fs_type.rs` (trash support,
`VIRTUAL_FS_TYPES`, `is_smb_fs_type` / `is_network_fs_type`, `get_mount_point`), `ids.rs` (`volume_id_for_mount` and its `/dev/disk/by-uuid` lookup), `cloud.rs`
(cloud-sync dirs), `network_mounts.rs` (the GVFS share rows), `smb.rs` (CIFS mount-source and GVFS dirname parsing,
plus `enrich_from_volume_registry`; keep it in step with the macOS twin, the frontend doesn't branch on platform),
`watcher.rs` (the mount-table watch; diffs known state, registers with `VolumeManager`, emits `volume-mounted` /
`volume-unmounted`), `gvfs_watcher.rs` (the same for GVFS shares, over D-Bus), `gvfs_shares.rs` (which GVFS shares are
mounted), `gvfs_tracker.rs`.

## Must-knows

- **❌ Never derive a volume ID yourself; call `volume_id_for_mount`.** It's the twin of the macOS arm's `ids.rs` and owns
  the same ladder: CIFS and GVFS SMB key on `(server, port, share)`, everything else on its filesystem UUID
  (`/dev/disk/by-uuid`, matched against the `/proc/mounts` device), falling back to the mount path. A share is ONE
  segment, so `//server/share/sub` is a mount INSIDE the share, on the share's own ID (`volumes/DETAILS.md` § "A mount
  can sit inside its share"). A lossy ID sends reads and deletes to the wrong disk. Mint IDs only through `cmdr_fs::volume::ids`; the rationale lives in macOS `volumes/DETAILS.md` § "A
  volume ID is derived from the volume's IDENTITY".
- **One volume ID publishes ONE location, at ONE canonical root.** `get_mounted_volumes` collapses double mounts
  (`cmdr_fs::volume::canonical_root::collapse_by_volume_id`, shared with macOS: ❌ never copy the rule back in here),
  and `list_locations` dedupes on ID, ❌ never on path alone, and a favorite on ID only (shared
  `published_locations::dedupe_locations`). `is_submount` doesn't cover this (nested bind mounts only). Collapsing is display-only. DETAILS § "One volume ID publishes one mount root".
- **The mount table is watched by `poll()` on `/proc/self/mounts` (`POLLPRI`); ❌ never inotify on `/proc/mounts`**:
  every open raises an event there, the handler's own read included, so it feeds itself. DETAILS § "Watching the mount
  table".
- **GVFS shares never reach the table, and inotify can't see them**: GVFS's mount tracker (D-Bus) says when to look.
  DETAILS § "Watching GVFS shares".
- **❌ Never read the GVFS folder, or `stat` a share in it, outside `gvfs_shares.rs`**: a frozen `gvfsd-fuse` or a dead
  server never answers. `smb_mounts` reads neither. DETAILS § "Who may read the GVFS folder".
- **An unreadable mount table or GVFS folder is `None`, ❌ never empty**: read as empty, it unmounts every volume.
- **The watchers register with `register_if_absent`**, ❌ never `register`, which would put the slow mount back over a
  share's direct session.
- **Virtual filesystems are filtered by an explicit fstype allowlist, NOT by mount path.** The list is duplicated in
  `VIRTUAL_FS_TYPES` (`fs_type.rs`) and `real_mounts` (`watcher.rs`); keep both in sync, or the watcher emits spurious
  mount/unmount events for the type added to only one.
- **Hidden mounts (`/snap/`, `/boot/`, `/run/user/`) are filtered by path prefix, not fstype**, because snap loopback
  mounts are `squashfs` and EFI is `vfat`, real types you can't exclude without hiding a mounted ISO.
- **Another account's FUSE mount (`user_id=` not ours, no `allow_other`) gets no row, registration, or watcher event**,
  yet stays in `mount_rows`. DETAILS § "Another account's FUSE mounts".
- **GVFS network mounts: `supports_trash: false`, `is_ejectable: true`.** DETAILS § "Decisions".
- **Removable detection is path-based** (`/run/media/$USER/` or `/media/$USER/` → `is_ejectable`). `get_username()`
  falls back `$USER` → `$LOGNAME` → empty; empty makes everything non-ejectable, the safe default.
- **`is_submount()` hides bind mounts nested under a real mount** (dev `node_modules`).
More: `DETAILS.md`.
