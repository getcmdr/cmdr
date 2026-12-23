# Volumes (Linux): details

Decision rationale for the Linux arm. `CLAUDE.md` holds the must-knows; the seam: `../../DETAILS.md` § "The seam".

## What each location category covers

`Favorite` (user-editable, from the `favorites/` store, existence-checked), `MainVolume` (root `/`), `AttachedVolume`
(real filesystems from `/proc/mounts`), `CloudDrive` (`~/Dropbox`, `~/Google Drive`, `~/.local/share/Nextcloud`,
`~/OneDrive`), `Network` (GVFS SMB shares under `/run/user/<uid>/gvfs/smb-share:*`).

## Dependencies

`linux_mounts` (`/proc/mounts` parsing + fstype lookup), `dirs`, `libc` (`poll`), `cmdr_local::space::get_volume_space` (free space, the reading `volumes::get_volume_space` re-exports on every OS;
`crates/cmdr-local/DETAILS.md` § "Local volume space"), `zbus` (GVFS's mount
tracker), and `crate::file_system::volume::{manager::get_volume_manager, LocalPosixVolume}`.

## Decisions

**Decision**: two watchers, one on the mount table (§ "Watching the mount table"), one on GVFS's mount tracker
(§ "Watching GVFS shares").
**Why**: GVFS SMB shares don't appear in `/proc/mounts`. GVFS uses a single FUSE mount for the whole `gvfs/` directory;
individual SMB shares are subdirectories of that FUSE mount, so one coming or going leaves the table as it was.
Watching both sources is the only way to detect all volume changes.

**Decision**: both watchers register a mount with `register_if_absent`, as the macOS arm does.
**Why**: they hear about Cmdr's own mounts too, and by then the share's direct `SmbVolume` may be serving. `register`
replaces a volume at the same root, so a late event would drop the direct session for the slow mount.

## Watching the mount table

A dedicated `mount-table-watch` thread blocks in `poll()` on an open `/proc/self/mounts`, asking for `POLLPRI`. The
kernel reports `POLLPRI | POLLERR` once per change to the process's mount namespace and nothing in between, so the
thread re-reads `/proc/mounts` and diffs it (`check_for_mount_changes`) only when something mounted or unmounted. The
change signal is per namespace, so the watch sees the same table every `/proc/mounts` read does.

The second descriptor in that `poll()` is one end of a `UnixStream` pair, and it's the stop signal: dropping
`MountTableWatch` closes the other end, the thread wakes on the hang-up and returns, and the drop joins it.
`stop_volume_watcher` does that from `app_lifecycle::stop_background_services`. The thread also returns, logged, when
`poll` fails with anything but `EINTR` or the table descriptor reports `POLLHUP` / `POLLNVAL`: both descriptors are owned
for the thread's whole life, so neither is transient, and retrying would spin.

**❌ Don't go back to inotify on `/proc/mounts`.** A mount raises no inotify event there, so that watch only woke on
`IN_OPEN` (which `notify` subscribes to), and the handler's own read is an open: each check queued the next. It woke
19,246 times in 500 ms with no mount change (verified in the `rust:latest` container the Linux Rust lane uses, running
`watching_the_mount_table_doesnt_wake_itself` against the inotify version, 2026-09-12). In the app that meant reading the
table about a thousand times a second, all the time. When a stray descriptor close in the Linux E2E run made those reads
fail, each failure unregistered every volume and re-registered it on the next good read, and that churn kept the
bad descriptor number in circulation until glibc aborted on a netlink socket.

**An unreadable table is `None`, never empty.** `linux_mounts::parse_proc_mounts` returns `Option`, and
`check_mount_table` skips the diff on `None`, so a failed read can't report `/` as unmounted. `list_locations` lists no
attached volumes for that call, and the lookups (`get_mount_point`, `volume_uuid_for_mount`, `get_smb_mount_info`,
`is_mount_point`) answer `None`.

`a_real_mount_wakes_the_watch` covers the wake side by mounting a tmpfs, which needs `CAP_SYS_ADMIN`, so it's
`#[ignore]`d: run it with `--run-ignored=ignored-only` from a `docker exec --privileged` into the Linux test container.

## Watching GVFS shares

`gvfs_watcher.rs` subscribes on the session bus to `Mounted` and `Unmounted` from GVFS's mount tracker
(`org.gtk.vfs.Daemon`, `/org/gtk/vfs/mounttracker`, `org.gtk.vfs.MountTracker`). A signal only means "look again": the
folder names under `/run/user/<uid>/gvfs/` stay the one source of what's mounted, diffed against the last read. That
covers a share anyone mounts or unmounts, Cmdr included. `gvfs_tracker.rs` holds that address, and asks the same tracker
which process serves a share, for the look at who has files open there (`file_system/volume/DETAILS.md` § "Eject").

- **❌ Don't go back to inotify on that folder.** The share folders come and go inside `gvfsd-fuse`, not through the
  kernel, so inotify reports only the opens and reads of whoever lists the folder, and no create or delete (verified on
  gvfs 1.54.4, `inotifywait -m` across four `gio mount` / `gio mount -u` pairs, 2026-12-23).
- **`gvfsd` coming or going counts as a signal too.** A `gvfsd` that crashes takes every share with it and sends no
  `Unmounted`; only its bus name goes (same setup, `kill -9`).
- **Each signal gets three reads** (`LOOKS`: at once, 250 ms on, and 1 s after that), restarted by the next signal.
  `gvfsd-fuse` updates its folder on the signal we hear, so the first read could be early. In the runs above it never
  was, which makes the later two a net, not the usual path.
- **The first read happens before the subscription, and a round follows it**, so a share that goes in between isn't
  missed.
- **A share that mounts gets Cmdr's direct connection**, as a share Finder mounts does on macOS (`lifecycle.rs`), with
  the same limits: session credentials only, and the per-share switch holds. An unmount ends the direct session,
  whoever unmounts, so a copy over it waits ("Waiting for public to come back…") and carries on only once a direct
  session serves the share again (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Waiting out a volume that went
  away"). Without the connection on mount, a share remounted in the file manager would stay on the slow mount, and the
  copy would wait out its 15 minutes. `let_go_if_unmounted` lets go of a connection that lands after its share
  unmounted, whichever automatic path made it.
- **Its server joins the Servers list**, as a CIFS share's does (`network/DETAILS.md` § "Servers behind mounted
  shares").
- **A session bus that closes gets a last round, then new subscriptions are tried for a minute.** `gvfsd` leaves with
  the bus and takes every share along, with nothing left to send a signal (gvfs 1.54.4, `dbus-daemon` killed and
  started again: the folder emptied, and the next `gio mount` started a new `gvfsd`, 2026-12-23).
- **Reads run on the blocking pool, one at a time**: a hung `gvfsd-fuse` can hold one, and then only this watch waits.
  A dead server alone doesn't: the folder names come from `gvfsd-fuse`'s own table.
- **The subscription doesn't start `gvfsd` and doesn't need it running**, since it often starts with the first mount. With
  no session bus, there's no GVFS: that's one line in the log. Connecting has a deadline, because a
  half-configured bus never answers.

The D-Bus half runs against a real `dbus-daemon` in
`the_mount_tracker_and_its_daemon_are_heard_on_a_real_bus`, `#[ignore]`d because the Rust test containers have none. The
whole path is `test/e2e-playwright/favorites-offline-smb.spec.ts` in the Linux Docker lane.

## Who may read the GVFS folder

`gvfsd-fuse` serves `/run/user/<uid>/gvfs`, so listing it blocks for as long as that daemon is frozen, and a `stat` on a
share folder blocks for as long as the share's server is silent. `gvfs_shares.rs` owns every read of the folder:

- **The watch** reads it with no limit (`read`), on a blocking thread of its own.
- **Someone acting on a share** (an eject, a mount, a server's Disconnect) reads it fresh under a 1 s limit
  (`is_mounted`, `mounted`). While an abandoned read is still stuck, the next one answers "couldn't tell" at once, so a
  frozen daemon costs one second and one thread, however often someone asks.
- **The volume list and the startup sweep** (`network_mounts.rs`) do the same, falling back to what the watch last saw,
  and probe no share: a restored tab waits for the sweep, and one dead server used to hold up the whole list.
- **Anyone who can't wait at all** reads nothing: `last_listed` is what the watch saw last, and `smb_mounts` answers from
  it beside `/proc/mounts`. Startup asks it, and so does a pane each time it opens a folder.

So at launch `smb_mounts` knows no GVFS share yet. What startup does with every mounted share (its server joins the
Servers list, and the share gets the direct connection) runs again through `once_late_shares_are_known` when the first
read is done, however long that takes. A share Cmdr itself unmounted leaves `last_listed` at once (`note_unmounted`):
whoever waited for it asks right after whether its server still has a share mounted.

Reading means LISTING the folder. ❌ Never `stat` a share's path to learn whether it's mounted: the kernel goes on
answering for it for about a second after it's gone (gvfs 1.54.4, 2026-12-23).

## Choosing what counts as a volume

**Decision**: filter virtual filesystems by an explicit fstype allowlist (proc, sysfs, devpts, tmpfs, cgroup/cgroup2,
devtmpfs, and similar), not by mount-path patterns.
**Why**: filtering by path (skip `/proc`, `/sys`) misses virtual filesystems mounted at unusual locations (bind mounts,
containers) and is fragile across distros. Filtering by `fstype` is definitive: `tmpfs` is always `tmpfs` regardless of
mount point.

**Decision**: read `/proc/mounts` (parsed by `linux_mounts`) for fstype detection and network-mount classification, not
`statfs()`.
**Why**: `statfs()` collapses all FUSE mounts to a single `FUSE_SUPER_MAGIC`, so it can't distinguish `sshfs` from
`ntfs-3g`. It also blocks for minutes on hung NFS mounts and triggers automounts as a side effect. A `/proc/mounts` read
correctly identifies FUSE-based network mounts (`fuse.sshfs`, `fuse.rclone`) via fstype substrings, never blocks, and
doesn't trigger automounts. Reused by both volume discovery and copy strategy (network FS → chunked copy). Unknown
`fuse.*` subtypes are treated as network conservatively (chunked copy is the safe default).

**Decision**: detect removable volumes by mount path (`/run/media/$USER/` or `/media/$USER/`), not by querying udev.
**Why**: udev queries need the `udev` crate or shelling out to `udevadm`, adding a dependency. The FreeDesktop standard
has `udisks2` mount removable media under `/run/media/$USER/`, so path-based detection is reliable on modern distros and
simpler.

**Decision**: GVFS network mounts have `supports_trash: false` and `is_ejectable: true`.
**Why**: GVFS FUSE mounts don't implement the FreeDesktop trash spec (`gio trash` silently fails), so the UI must offer
"delete" instead of "move to trash". They're ejectable because users expect to disconnect from an SMB share (GVFS
unmounts via `gio mount -u`).

**Decision**: `is_submount()` filters bind mounts nested under another real mount.
**Why**: dev setups commonly bind-mount `node_modules` or build dirs as separate partitions for performance. Without the
filter, every bind mount shows as a separate "volume" in the sidebar, cluttering it with build-system internals.

## Another account's FUSE mounts

**Decision**: a FUSE mount (`fuse`, `fuse.*`, `fuseblk`) whose options carry a `user_id=` other than this process's uid
and no `allow_other` is another account's own, and hidden: `mounts::is_private_to_another_user`. `get_mounted_volumes`
gives it no row, `registrable_mount_roots` keeps it out of the registry sweep, and the watcher's `real_mounts` leaves
it out of the diff, so it never fires `volume-mounted` or `volume-unmounted`. `mount_rows` still lists it, because
the index cuts its boot scan at every mount, one it can't enter included.

**Why**: the twin of macOS `volumes/DETAILS.md` § "Another account's mounts", which has the report behind it (a second
account's cloud drive got a row nobody on this account could open) and what each consumer does. The signal differs:
`/proc/mounts` has no owner column, but a FUSE row prints `user_id=` and `allow_other` in its options, and those two
ARE the kernel's access rule: `allow_other` "overrides the security measure restricting file access to the user
mounting the filesystem", and that measure covers root's processes too unless the `allow_sys_admin_access` module option
is set (read from the kernel's [FUSE overview](https://docs.kernel.org/filesystems/fuse/fuse.html), 2026-09-30; not
reproduced on a two-account machine). So there's no disk exception and no root exception here, unlike macOS: a
`fuseblk` NTFS disk that every account can use is one mounted with `allow_other`, and that's what the rule reads. One
known miss: Cmdr run as root on a machine with `allow_sys_admin_access` could enter a mount this hides.

**What it leaves alone**: every non-FUSE mount. A CIFS `uid=` names who owns the files, which says nothing about who
may enter, and a kernel filesystem's access is ordinary permissions on its root.

## A CIFS mount source can name a directory inside the share

`mount -t cifs //server/share/sub /mnt/x` records the whole path in the `/proc/mounts` device field, exactly as macOS
records a DFS sub-mount, so `parse_smb_mount_source` here splits it the same way its macOS twin does: `share` is the
first segment, `SmbMountInfo::subpath` is everything below it. Same field, same meaning, so a share reached this way
derives the share's own volume ID and the backend addresses it through the same anchor. The rule and the incident
behind it live once, in `volumes/DETAILS.md` § "A mount can sit inside its share".

The authority (`user:password@host:port`, a bracketed IPv6 host) goes through the twin's own splitter,
`cmdr_fs::volume::smb_mount_source::split_authority`, so the two platforms can't disagree about a host, a port, or a
username (`volumes/DETAILS.md` § "SMB mount sources are percent-escaped").

Two differences from the macOS twin, both pre-existing: the segments are taken verbatim (percent-decoding is a macOS
mount-source concern, `volumes/DETAILS.md` § "SMB mount sources are percent-escaped"), and GVFS shares don't come
through this parser at all but through `parse_gvfs_smb_dirname`, which carries no subpath. That one reads the server,
share, port, and account off the folder name and URI-decodes each (GVFS's naming: `network/DETAILS.md` § "Linux GVFS
folder names"); `get_smb_mount_info` asks it first, for a share folder only, so every SMB identity read on Linux takes
the same door.

## A path inside a GVFS share resolves to the share

GVFS serves every share through ONE FUSE mount at `/run/user/<uid>/gvfs`, each share a subdirectory, so the
longest-prefix walk over `/proc/mounts` in `resolve_path_volume_fast` lands on that FUSE root for every share: a volume
with no row and no registration. A path under `/run/user/<uid>/gvfs/smb-share:…` (`smb::gvfs_share_root`, pure, no
syscall) answers the share's own row instead, built by the same `smb::gvfs_share_location` discovery lists it with, so
the two can't name one share two ways. ❗ This is what lets a favorite on a GVFS share remember the share's id (the add
gate resolves through here); before, it stored the FUSE root's path id and read "unplugged drive" from the first
listing (caught by `test/e2e-playwright/favorites-offline-smb.spec.ts`, Linux Docker lane, 2026-10-10).
`network_mount_under`, the gate's no-round-trip shortcut, answers the share's folder the same way; reading the table
alone, it named the FUSE root and brought "unplugged" back (same spec, 2026-10-13).

## One volume ID publishes one mount root

**Decision**: `get_mounted_volumes` collapses mounts that share a volume ID through
`cmdr_fs::volume::canonical_root::collapse_by_volume_id`, and `list_locations` dedupes on ID as well as path (favorites on ID only) through the shared
`cmdr_fs::volume::published_locations::dedupe_locations`. macOS
calls the same function from `get_attached_volumes`; the rationale for the rule (and for the shortest-path tie-break)
lives once, in `volumes/DETAILS.md` § "One volume ID publishes one mount root".

**Why here too**: `is_submount()` only catches a bind mount NESTED under another volume, so a share mounted twice at
unrelated paths (`/mnt/data` and `/srv/data`), a CIFS share mounted twice, or a container mount all reach the list as
separate rows deriving one ID. The frontend's `dedupeById` net then drops one of them by arrival order, which is
alphabetical by display name and says nothing about which root is canonical.

**Why a shared function instead of a Linux copy**: the rule is a pure list transform over `(volume id, mount root)`
pairs, not platform knowledge. What IS platform-specific is deriving the ID from a mount (`/proc/mounts` plus
`/dev/disk/by-uuid` here, `getfsstat` plus the filesystem UUID on macOS), and that stays in each platform's module. The
two `LocationInfo` structs stay separate; each implements `MountRootCandidate` so the collapse asks for the two fields
it needs.

**What it does NOT do**: it never moves a pane and never makes a root unfindable. Collapsing only decides what the
switcher lists; the registry keeps every mount root it learns about (`file_system/volume/DETAILS.md` § "A volume ID owns
a set of mount roots"), and the mount watchers' `register_if_absent` records a second mount as a fallback root when it
arrives at runtime. The gap it leaves, same as macOS: mounts that already existed at launch are collapsed BEFORE
`register_discovered_volumes` sees them, so only the canonical root is registered at startup.

**Testability seam**: `get_mounted_volumes_with` takes the ID derivation as a parameter because `volume_id_for_mount`
reads the LIVE `/proc/mounts` and `/dev/disk/by-uuid`, which a `mounts` fixture can't stand in for. A test that needs
two mounts to share an ID has to say so directly.
