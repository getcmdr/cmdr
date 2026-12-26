# Volumes (Linux): details

Decision rationale for the Linux arm. The mount watchers: `volume_lifecycle/DETAILS.md` § "Linux: the two mount
watchers". `CLAUDE.md` holds the must-knows; the seam: `../../DETAILS.md` § "The seam".

## What each location category covers

`Favorite` (user-editable, from the `favorites/` store, existence-checked), `MainVolume` (root `/`), `AttachedVolume`
(real filesystems from `/proc/mounts`), `CloudDrive` (`~/Dropbox`, `~/Google Drive`, `~/.local/share/Nextcloud`,
`~/OneDrive`), `Network` (GVFS SMB shares under `/run/user/<uid>/gvfs/smb-share:*`).

## Dependencies

`linux_mounts` (`/proc/mounts` parsing + fstype lookup), `dirs`, `cmdr_local::space::get_volume_space` (free space, the
reading `volumes::get_volume_space` re-exports on every OS; `crates/cmdr-local/DETAILS.md` § "Local volume space"),
`zbus` (GVFS's mount tracker), and `crate::volume_registry::get_volume_manager`, and
`crate::file_system::volume::LocalPosixVolume`.

## Who may read the GVFS folder

`gvfsd-fuse` serves `/run/user/<uid>/gvfs`, so listing it blocks for as long as that daemon is frozen, and a `stat` on a
share folder blocks for as long as the share's server is silent. `gvfs_shares.rs` owns every read of the folder:

- **The watch** (`volume_lifecycle/platform/linux/gvfs_watcher.rs`) reads it with no limit (`read`), on a blocking
  thread of its own.
- **Someone acting on a share** (an eject, a mount, a server's Disconnect) reads it fresh under a 1 s limit
  (`is_mounted`, `mounted`). While an abandoned read is still stuck, the next one answers "couldn't tell" at once, so a
  frozen daemon costs one second and one thread, however often someone asks.
- **The volume list and the startup sweep** (`network_mounts.rs`) do the same, falling back to what the watch last saw,
  and probe no share: a restored tab waits for the sweep, and one dead server used to hold up the whole list.
- **Anyone who can't wait at all** reads nothing: `last_listed` is what the watch saw last, and `smb_mounts` answers
  from it beside `/proc/mounts`. Startup asks it, and so does a pane each time it opens a folder.

So at launch `smb_mounts` knows no GVFS share yet. What startup does with every mounted share (its server joins the
Servers list, and the share gets the direct connection) runs again through `once_late_shares_are_known` when the first
read is done, however long that takes. A share Cmdr itself unmounted leaves `last_listed` at once (`note_unmounted`):
whoever waited for it asks right after whether its server still has a share mounted.

Reading means LISTING the folder. ❌ Never `stat` a share's path to learn whether it's mounted: the kernel goes on
answering for it for about a second after it's gone (gvfs 1.54.4, 2026-12-23).

## Choosing what counts as a volume

**Decision**: filter virtual filesystems by an explicit fstype allowlist (proc, sysfs, devpts, tmpfs, cgroup/cgroup2,
devtmpfs, and similar), not by mount-path patterns. **Why**: filtering by path (skip `/proc`, `/sys`) misses virtual
filesystems mounted at unusual locations (bind mounts, containers) and is fragile across distros. Filtering by `fstype`
is definitive: `tmpfs` is always `tmpfs` regardless of mount point.

**Decision**: read `/proc/mounts` (parsed by `linux_mounts`) for fstype detection and network-mount classification, not
`statfs()`. **Why**: `statfs()` collapses all FUSE mounts to a single `FUSE_SUPER_MAGIC`, so it can't distinguish
`sshfs` from `ntfs-3g`. It also blocks for minutes on hung NFS mounts and triggers automounts as a side effect. A
`/proc/mounts` read correctly identifies FUSE-based network mounts (`fuse.sshfs`, `fuse.rclone`) via fstype substrings,
never blocks, and doesn't trigger automounts. Reused by both volume discovery and copy strategy (network FS → chunked
copy). Unknown `fuse.*` subtypes are treated as network conservatively (chunked copy is the safe default).

**Decision**: detect removable volumes by mount path (`/run/media/$USER/` or `/media/$USER/`), not by querying udev.
**Why**: udev queries need the `udev` crate or shelling out to `udevadm`, adding a dependency. The FreeDesktop standard
has `udisks2` mount removable media under `/run/media/$USER/`, so path-based detection is reliable on modern distros and
simpler.

**Decision**: GVFS network mounts have `supports_trash: false` and `is_ejectable: true`. **Why**: GVFS FUSE mounts don't
implement the FreeDesktop trash spec (`gio trash` silently fails), so the UI must offer "delete" instead of "move to
trash". They're ejectable because users expect to disconnect from an SMB share (GVFS unmounts via `gio mount -u`).

**Decision**: `is_submount()` filters bind mounts nested under another real mount. **Why**: dev setups commonly
bind-mount `node_modules` or build dirs as separate partitions for performance. Without the filter, every bind mount
shows as a separate "volume" in the sidebar, cluttering it with build-system internals.

## Another account's FUSE mounts

**Decision**: a FUSE mount (`fuse`, `fuse.*`, `fuseblk`) whose options carry a `user_id=` other than this process's uid
and no `allow_other` is another account's own, and hidden: `mounts::is_private_to_another_user`. `get_mounted_volumes`
gives it no row, `registrable_mount_roots` keeps it out of the registry sweep, and the watcher's `real_mounts` leaves it
out of the diff, so it never fires `volume-mounted` or `volume-unmounted`. `mount_rows` still lists it, because the
index cuts its boot scan at every mount, one it can't enter included.

**Why**: the twin of macOS `discovery/DETAILS.md` § "Another account's mounts", which has the report behind it (a second
account's cloud drive got a row nobody on this account could open) and what each consumer does. The signal differs:
`/proc/mounts` has no owner column, but a FUSE row prints `user_id=` and `allow_other` in its options, and those two ARE
the kernel's access rule: `allow_other` "overrides the security measure restricting file access to the user mounting the
filesystem", and that measure covers root's processes too unless the `allow_sys_admin_access` module option is set (read
from the kernel's [FUSE overview](https://docs.kernel.org/filesystems/fuse/fuse.html), 2026-09-30; not reproduced on a
two-account machine). So there's no disk exception and no root exception here, unlike macOS: a `fuseblk` NTFS disk that
every account can use is one mounted with `allow_other`, and that's what the rule reads. One known miss: Cmdr run as
root on a machine with `allow_sys_admin_access` could enter a mount this hides.

**What it leaves alone**: every non-FUSE mount. A CIFS `uid=` names who owns the files, which says nothing about who may
enter, and a kernel filesystem's access is ordinary permissions on its root.

## A CIFS mount source can name a directory inside the share

`mount -t cifs //server/share/sub /mnt/x` records the whole path in the `/proc/mounts` device field, exactly as macOS
records a DFS sub-mount, so `parse_smb_mount_source` here splits it the same way its macOS twin does: `share` is the
first segment, `SmbMountInfo::subpath` is everything below it. Same field, same meaning, so a share reached this way
derives the share's own volume ID and the backend addresses it through the same anchor. The rule and the incident behind
it live once, in `discovery/DETAILS.md` § "A mount can sit inside its share".

The authority (`user:password@host:port`, a bracketed IPv6 host) goes through the twin's own splitter,
`cmdr_fs::volume::smb_mount_source::split_authority`, so the two platforms can't disagree about a host, a port, or a
username (`discovery/DETAILS.md` § "SMB mount sources are percent-escaped").

Two differences from the macOS twin, both pre-existing: the segments are taken verbatim (percent-decoding is a macOS
mount-source concern, `discovery/DETAILS.md` § "SMB mount sources are percent-escaped"), and GVFS shares don't come
through this parser at all but through `parse_gvfs_smb_dirname`, which carries no subpath. That one reads the server,
share, port, and account off the folder name and URI-decodes each (GVFS's naming: `crates/cmdr-network/DETAILS.md` §
"Linux GVFS folder names"); `get_smb_mount_info` asks it first, for a share folder only, so every SMB identity read on
Linux takes the same door.

## A path inside a GVFS share resolves to the share

GVFS serves every share through ONE FUSE mount at `/run/user/<uid>/gvfs`, each share a subdirectory, so the
longest-prefix walk over `/proc/mounts` in `resolve_path_volume_fast` lands on that FUSE root for every share: a volume
with no row and no registration. A path under `/run/user/<uid>/gvfs/smb-share:…` (`smb::gvfs_share_root`, pure, no
syscall) answers the share's own row instead, built by the same `smb::gvfs_share_location` discovery lists it with, so
the two can't name one share two ways. ❗ This is what lets a favorite on a GVFS share remember the share's id (the add
gate resolves through here); before, it stored the FUSE root's path id and read "unplugged drive" from the first listing
(caught by `test/e2e-playwright/favorites-offline-smb.spec.ts`, Linux Docker lane, 2026-10-10). `network_mount_under`,
the gate's no-round-trip shortcut, answers the share's folder the same way; reading the table alone, it named the FUSE
root and brought "unplugged" back (same spec, 2026-10-13).

## One volume ID publishes one mount root

**Decision**: `get_mounted_volumes` collapses mounts that share a volume ID through
`cmdr_fs::volume::canonical_root::collapse_by_volume_id`, and `list_locations` dedupes on ID as well as path (favorites
on ID only) through the shared `cmdr_fs::volume::published_locations::dedupe_locations`. macOS calls the same function
from `get_attached_volumes`; the rationale for the rule (and for the shortest-path tie-break) lives once, in
`discovery/DETAILS.md` § "One volume ID publishes one mount root".

**Why here too**: `is_submount()` only catches a bind mount NESTED under another volume, so a share mounted twice at
unrelated paths (`/mnt/data` and `/srv/data`), a CIFS share mounted twice, or a container mount all reach the list as
separate rows deriving one ID. The frontend's `dedupeById` net then drops one of them by arrival order, which is
alphabetical by display name and says nothing about which root is canonical.

**Why a shared function instead of a Linux copy**: the rule is a pure list transform over `(volume id, mount root)`
pairs, not platform knowledge. What IS platform-specific is deriving the ID from a mount (`/proc/mounts` plus
`/dev/disk/by-uuid` here, `getfsstat` plus the filesystem UUID on macOS), and that stays in each platform's module. The
collapse asks for the two fields it needs through `MountRootCandidate`, which `LocationInfo` implements.

**What it does NOT do**: it never moves a pane and never makes a root unfindable. Collapsing only decides what the
switcher lists; the registry keeps every mount root it learns about (`crates/cmdr-volumes/src/registry/DETAILS.md` § "A
volume ID owns a set of mount roots"), and the mount watchers' `register_if_absent` records a second mount as a fallback
root when it arrives at runtime. The gap it leaves, same as macOS: mounts that already existed at launch are collapsed
BEFORE `register_discovered_volumes` sees them, so only the canonical root is registered at startup.

**Testability seam**: `get_mounted_volumes_with` takes the ID derivation as a parameter because `volume_id_for_mount`
reads the LIVE `/proc/mounts` and `/dev/disk/by-uuid`, which a `mounts` fixture can't stand in for. A test that needs
two mounts to share an ID has to say so directly.
