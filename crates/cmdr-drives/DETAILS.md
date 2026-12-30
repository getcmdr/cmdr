# cmdr-drives details

`CLAUDE.md` has the must-knows. Which volumes there are: `crates/cmdr-volumes/src/discovery/DETAILS.md`; the trait:
`crates/cmdr-fs/src/volume/mod.rs`; the registry and its mount roots: `crates/cmdr-volumes/src/registry/DETAILS.md`. The
listing watches, the git browser, and the restic browser have docs beside them (`src/watcher/`, `src/git/`,
`src/restic/`).

## What the app hands in

Two values, both answered in `apps/desktop/src-tauri/src/host_wiring/drives.rs` and kept in `drives_host.rs`:

- **`FromApp`** (`src/from_app.rs`), for ejecting, the gate, and the mounts. `index_door::connect` turns it into the one
  `Drives`: the answers plus the gate. ❗ One per app, since a second gate would let an index start on a drive that's
  leaving. A watcher, an OS callback, or a background thread holds a clone.
- **`ListingSide`** (`src/listing_side.rs`), for what follows the open listings: `ListingWatches`, `GitBrowser`, and
  `ResticBrowser`. Asked per call, ❌ never kept: the listing engine is built over their observers, so it exists only
  after them. They're wired before the volume routes, which ask two of them.

- **Background work goes to the volume host's runtime**, the app's own: most callers are OS threads with no reactor. The
  holder scan's thread enters it, since a GVFS share is asked about over D-Bus.
- **An error that can raise an error report goes through `report_error!`** (`src/report.rs`), which the app answers with
  its own `log_error!`.
- **What tests get**: `testing::OwnDrives` has a registry, a gate, and a record of its own.
  `testing::{listings, watches, git, restic, registry}` are one world per process, so register under an id no other test
  uses. A build with the `testing` feature scripts every OS stream, for the app's tests too. What needs the write
  engine, a phone, or a live share is in the app's `drive_cells/`.

## Why a crate of its own

Letting go of a volume means telling its index, its listing watches, its sessions, and the volume list. So eject, the
drive-release gate, the unmount approver, and the mount watchers sit above `cmdr-volumes` and `cmdr-network`, which
can't name them back.

- **A server's Disconnect lives here too** (`eject::unmount_host_shares`), since its answer names what stayed with an
  `EjectError`. `cmdr_network::os_mount` keeps what the OS does about it.
- **Log lines keep the target of the module they came from** (`LOG_TARGET`, `eject`, `volumes::windows`): filters and
  past reports know them.

## The mount watcher: observer and handlers

`watcher.rs` is only the `NSWorkspace` observer plumbing: it installs the blocks and pulls the volume path out of each
notification. `lifecycle.rs` holds what each event means (registration, index stop or follow, SMB upgrade, the
`volume-mounted` / `volume-unmounted` events), including the rename handler, which falls back to unmount + mount. The
dependency runs one way, observer to handlers.

- `OBSERVER_INSTALLED: OnceLock<()>` (`watcher.rs`): what makes `start_volume_watcher` idempotent. Each block holds the
  `Drives` its handler takes.

The observer `RcBlock` closures aren't kept in our own static; `addObserverForName:object:queue:usingBlock:` retains the
block for the lifetime of the registration, and we never remove the observer. Same pattern as
`crates/cmdr-file-tools/src/open_with.rs`. `DualPaneExplorer` uses the `volume-unmounted` event (carrying the volume
path) to redirect panes off ejected volumes.

## Linux: the two mount watchers

`platform/linux/watcher.rs` diffs the mount table, registers with `VolumeManager`, and emits `volume-mounted` /
`volume-unmounted`; `gvfs_watcher.rs` does the same for GVFS shares.

**Decision**: two watchers, one on the mount table (§ "Linux: watching the mount table"), one on GVFS's mount tracker (§
"Linux: watching GVFS shares"). **Why**: GVFS SMB shares don't appear in `/proc/mounts`. GVFS uses a single FUSE mount
for the whole `gvfs/` directory; individual SMB shares are subdirectories of that FUSE mount, so one coming or going
leaves the table as it was. Watching both sources is the only way to detect all volume changes.

**Decision**: both watchers register a mount with `register_if_absent`, as the macOS arm does. **Why**: they hear about
Cmdr's own mounts too, and by then the share's direct `SmbVolume` may be serving. `register` replaces a volume at the
same root, so a late event would drop the direct session for the slow mount.

## Linux: watching the mount table

A dedicated `mount-table-watch` thread blocks in `poll()` on an open `/proc/self/mounts`, asking for `POLLPRI`. The
kernel reports `POLLPRI | POLLERR` once per change to the process's mount namespace and nothing in between, so the
thread re-reads `/proc/mounts` and diffs it (`check_for_mount_changes`) only when something mounted or unmounted. The
change signal is per namespace, so the watch sees the same table every `/proc/mounts` read does.

The second descriptor in that `poll()` is one end of a `UnixStream` pair, and it's the stop signal: dropping
`MountTableWatch` closes the other end, the thread wakes on the hang-up and returns, and the drop joins it.
`stop_volume_watcher` does that from `app_lifecycle::stop_background_services`. The thread also returns, logged, when
`poll` fails with anything but `EINTR` or the table descriptor reports `POLLHUP` / `POLLNVAL`: both descriptors are
owned for the thread's whole life, so neither is transient, and retrying would spin.

**❌ Don't go back to inotify on `/proc/mounts`.** A mount raises no inotify event there, so that watch only woke on
`IN_OPEN` (which `notify` subscribes to), and the handler's own read is an open: each check queued the next. It woke
19,246 times in 500 ms with no mount change (verified in the `rust:latest` container the Linux Rust lane uses, running
`watching_the_mount_table_doesnt_wake_itself` against the inotify version, 2026-09-12). In the app that meant reading
the table about a thousand times a second, all the time. When a stray descriptor close in the Linux E2E run made those
reads fail, each failure unregistered every volume and re-registered it on the next good read, and that churn kept the
bad descriptor number in circulation until glibc aborted on a netlink socket.

**An unreadable table is `None`, never empty.** `linux_mounts::parse_proc_mounts` returns `Option`, and
`check_mount_table` skips the diff on `None`, so a failed read can't report `/` as unmounted. `list_locations` lists no
attached volumes for that call, and the lookups (`get_mount_point`, `volume_uuid_for_mount`, `get_smb_mount_info`,
`is_mount_point`) answer `None`.

`a_real_mount_wakes_the_watch` covers the wake side by mounting a tmpfs, which needs `CAP_SYS_ADMIN`, so it's
`#[ignore]`d: run it with `--run-ignored=ignored-only` from a `docker exec --privileged` into the Linux test container.

## Linux: watching GVFS shares

`gvfs_watcher.rs` subscribes on the session bus to `Mounted` and `Unmounted` from GVFS's mount tracker
(`org.gtk.vfs.Daemon`, `/org/gtk/vfs/mounttracker`, `org.gtk.vfs.MountTracker`). A signal only means "look again": the
folder names under `/run/user/<uid>/gvfs/` stay the one source of what's mounted, diffed against the last read. That
covers a share anyone mounts or unmounts, Cmdr included.
`crates/cmdr-volumes/src/discovery/platform/linux/gvfs_tracker.rs` holds that address, and asks the same tracker which
process serves a share, for the look at who has files open there (§ "Eject").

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
- **A share that mounts gets Cmdr's direct connection**, as a share Finder mounts does on macOS
  (`platform/lifecycle.rs`), with the same limits: session credentials only, and the per-share switch holds. An unmount
  ends the direct session, whoever unmounts, so a copy over it waits ("Waiting for public to come back…") and carries on
  only once a direct session serves the share again (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Waiting out a
  volume that went away"). Without the connection on mount, a share remounted in the file manager would stay on the slow
  mount, and the copy would wait out its 15 minutes. `let_go_if_unmounted` lets go of a connection that lands after its
  share unmounted, whichever automatic path made it: `network` calls it at the end of each attempt, handed in by whoever
  started that attempt (`cmdr_network::smb_upgrade::resolve_and_register_smb_volume`), since it can't name this module.
- **Its server joins the Servers list**, as a CIFS share's does (`crates/cmdr-network/DETAILS.md` § "Servers behind
  mounted shares").
- **A session bus that closes gets a last round, then new subscriptions are tried for a minute.** `gvfsd` leaves with
  the bus and takes every share along, with nothing left to send a signal (gvfs 1.54.4, `dbus-daemon` killed and started
  again: the folder emptied, and the next `gio mount` started a new `gvfsd`, 2026-12-23).
- **Reads run on the blocking pool, one at a time**: a hung `gvfsd-fuse` can hold one, and then only this watch waits. A
  dead server alone doesn't: the folder names come from `gvfsd-fuse`'s own table.
- **The subscription doesn't start `gvfsd` and doesn't need it running**, since it often starts with the first mount.
  With no session bus, there's no GVFS: that's one line in the log. Connecting has a deadline, because a half-configured
  bus never answers.

The D-Bus half runs against a real `dbus-daemon` in `the_mount_tracker_and_its_daemon_are_heard_on_a_real_bus`,
`#[ignore]`d because the Rust test containers have none. The whole path is
`test/e2e-playwright/favorites-offline-smb.spec.ts` in the Linux Docker lane.

## The unmount approver

`unmount_approver/` answers DiskArbitration's unmount approval, so a drive is let go BEFORE any DA-mediated unmount,
whoever started it: Finder, `diskutil`, `hdiutil`, `NSWorkspace`, another app, or Cmdr's own eject. It takes over from
the `NSWorkspaceWillUnmountNotification` handler, which stays only as the fallback for a Mac where the approver can't
install: that handler is racy by construction (it spawns a thread and returns, so the unmount runs alongside the stop)
and leaves a refused unmount's index stopped for good.

**The session.** One `DASession` on its own serial queue at user-initiated QoS (a lower one lets Cmdr's own indexing
load stall an ask), carrying unmount-approval, appeared, disappeared, description-changed (watching
`kDADiskDescriptionVolumePathKey`), and idle callbacks. It gets its dispatch queue LAST, after every registration, so no
callback can run against a half-registered session. Registering the non-approval kinds is also what keeps it
recoverable: DA stops asking a session that timed out until that session copies its callback queue again, and it's the
other callback kinds' delivery that clears the flag (`DAQueue.c:548-550`, `DAServer.c:2147`, read from
DiskArbitration-535.0.10, 2026-09-14).

**What an ask does**, on that queue, in `callbacks.rs`:

1. Reads the disk's description: BSD node, volume UUID, whole-disk BSD unit, and volume path. No path, no registered
   volume whose ACTIVE root is that path, or a disk this session doesn't act on → approve at once.
2. Moves that whole disk's ask generation, which voids every resume candidate offered before it.
3. Computes the group: every registered volume mounted on the same BSD unit (`disk_units.rs`). **Why the unit**: a
   whole-disk request's per-volume asks are linked by BSD unit and arrive back to back, so the first ask has to let go
   of the group or the second spends its own window waiting. A physical disk's other container is a different request.
   `disk_units.rs` is shared with Cmdr's own eject, which passes a whole PHYSICAL disk's units (its own plus every
   synthesized container on it) rather than one, and reads `bsd_name_at` to name the node under a mount. ❗ **An
   `AskGroup` has TWO answers, ❌ never one list**, the same rule `DiskMounts` and `HolderScan` carry: a mount table
   that wouldn't answer sets `unit_unreadable`, and step 7 then dissents whatever the volumes it COULD see said. Reading
   it as an empty unit would let the ask stop only the volume that was clicked and approve an unmount that takes a
   sibling down under its live FSEvents watcher. ❗ The one exception is Cmdr's own one-volume eject
   (`Host::is_ejecting_alone`): that ask is known not to be a whole-disk request's first, so the group is that volume
   and its siblings keep their indexes. Any other one-volume unmount (Finder's) can't be told apart, so its siblings
   stop and come back at idle.
4. Marks the group unmount-pending at the drive-release gate, so no start lands on it meanwhile, then lets go of the git
   repos on the group's volumes (`Host::let_go_of_repos` → `cmdr_git::GitPortal::release_volume`, under the same
   deadline): a plain unmount FAILS while any repo there has a pack file mapped, which used to make an open repo block
   the user's eject (GitHub #488). In memory only, and milliseconds unless a status or commit walk is mid-read, which it
   stops. What it does and why: `crates/cmdr-git/DETAILS.md` § "Letting go of a volume that's about to unmount".
5. `drive_release::release(group, deadline)`: the one wait a DA queue may make.
6. Records every volume it stopped while indexing, and carries an earlier ask's record forward to this epoch and
   generation. A volume Cmdr's own eject is taking down belongs to that flight, so the approver records none of those.
7. Answers: dissent (`kDAReturnBusy`) if a volume that had work is still letting go, a repo wouldn't let go in time, a
   write op is busy on the disk, or the unit read came back unreadable; otherwise approve. ❗ **"Had work" is read
   before the release, after step 4**: a local external index, or a start holding the ticket. With neither, nothing can
   start there until the unmount settles, so a stop the deadline cut short on such a volume is no reason to refuse.
   Background work never blocks an eject that has nothing to wait for. **Why**: an ask arriving with milliseconds of a
   busy chain's budget left can't even collect a no-op stop's answer, and refusing over it failed the unmount of a disk
   image Cmdr never indexed (production Cmdr against the disk-images lane, 2026-11-02, `ask.rs`'s `VolumeAnswer`).
   Residual, shared with the no-time-left answer: a cancelled start's half-built manager that holds the volume with no
   registry key and no ticket isn't seen. A volume that HAD work and is still letting go keeps the dissent, since
   unmounting under a live FSEvents watcher can wedge FSKit (§ "Eject").

**A share's ask** (`on_network_unmount_ask`). DA lists a network volume as a disk with no BSD node, so steps 1–7 don't
apply: there's no index and no disk group to let go of, and it's always approved. The ask is only noted
(`src/departures.rs`), because a drop raises none: that's how a share somebody ejected in Finder is told from one macOS
dropped, which an operation waiting for it may have opened again (`crates/cmdr-network/DETAILS.md` § "Opening a dropped
share again"). A share still mounted at the next idle was refused, and the note is called off, but Cmdr doesn't open
that share again if it drops later: somebody wanted it gone. Live: `share_back_live_test.rs`.

**The shared deadline** (`ask.rs`). DA times each callback from when it QUEUED it (10 s, `DAQueue.c:178-180`), not from
when the client runs it, and a session runs its callbacks one at a time. So an ask starting while an earlier ask's
window is still open may have been queued inside it, and joins that chain: its deadline is
`chain_start + APPROVAL_STOP_BUDGET` (7 s), leaving 3 s for the client's wake-up, the asks queued behind the stop, and
scheduling under load, while still covering an index shutdown's 5 s live-loop drain. **Time-based, ❌ never gap-based**:
a queue that stalls between two asks would otherwise start a new chain and hand a queued ask a budget its DA timer has
already spent. An ask with no time left answers without waiting, approving only a disk with no index, no ticket in
flight, and no busy write op, and leaving its stop to a detached thread.

**Handing the drive back** (`records.rs`). An ask, or a whole-disk request, doesn't mean the unmount happens: the kernel
can still answer EBUSY. The signal that a refusal settled is DA's private idle callback (`DARegisterIdleCallback`,
through `dlsym`); no public callback marks a refusal to an observer. At idle, every unmount-pending flag clears and
every record goes to `drive_release::resume`, which settles, re-checks, and starts what's still owed. The owner stands
behind a record until a newer ask on its disk, and presence comes from the mount table, ❌ never from the callback
disk's description, which is a frozen copy nothing refreshes (`DiskArbitration/DADisk.c:184`). A record is consumed by
its resume, so a later idle can't start the same volume twice. `Appeared` and `Disappeared` drop a disk's records,
because DA hands a freed BSD unit to the next disk at once.

**Why a mount ended** (`causes.rs`). An unmount Cmdr was asked about has already let go of the drive. One nobody asked
about hasn't, and leaves an index holding a filesystem that isn't there. The machine is pure and fed by the same
callbacks, in DiskArbitration's delivery order, ❌ never by timing:

- a volume path clearing is `Asked` when an ask marked that BSD node, otherwise `Unasked` (a raw `/sbin/umount`, or an
  unmount DA made while this session was skipped);
- a whole disk disappearing is `Ejected` when an eject approval came, otherwise `Pulled` — or `Unknown` when an ask on
  that disk had overrun `DA_RESPONSE_WINDOW`, because DA skips a timed-out session for approvals and the eject approval
  that would have said "ejected" may never have arrived. `Unknown` acts like `Pulled`: stopping an index twice is cheap,
  leaving one on a gone drive isn't.

`Unasked`, `Pulled`, and `Unknown` release through the gate with owner `Vanish` under `VANISH_STOP_WAIT` (15 s), on a
thread off the DA queue, with one `warn` naming the cause. ❌ No resume: a drive that vanished is owed nothing back, and
the crate's own stop writes the rebuild marker when deletes were in flight
(`crates/cmdr-index/src/indexing/lifecycle/DETAILS.md` § "The rebuild marker").

❗ **A pull can only stop what was recorded while the drive was still mounted**, since a disk that's gone can't be
looked up in the mount table. So a Cmdr volume is noted from every callback that carries a volume path — a disk
appearing, and each ask's own group — and an `Appeared` voids a disk's DECISIONS, never its volume map. Residual: a
drive mounted before the session installs is known only from DA's appeared burst at registration, which races volume
discovery; and "overran the window" is measured as the ask's OWN runtime, so an ask that joined a chain and answered
inside 10 s can still have overrun DA's timer, which started when DA queued it. The eject approval itself is always
answered at once.

**What it can't do.** Under force (`diskutil unmount force`, `hdiutil detach -force`), DA asks, ignores the dissent, and
unmounts anyway (`DARequest.c:1610`), so the stop work happens on every ask and the dissent is only the non-force
fallback. When several indexed drives are ejected together and the chain's budget runs out, the later asks dissent with
their stops detached; under force that leaves the FSKit wedge exposure for that drive. Per-disk DA sessions are the only
thing that would beat it, and they're deferred (GitHub [#248](https://github.com/getcmdr/cmdr/issues/248)). A raw
`/sbin/umount` bypasses DA entirely: no ask, no `WillUnmount`, only the aftermath.

**Evidence.** The DA behavior this section rests on (which requests ask, the queue-time timer, the timed-out session
going silent, idle's meaning, a pulled disk's callback order) is measured and cited in
`docs/notes/diskarbitration-unmount-evidence-2026-09.md`.

**Install failure** keeps the old hook: `install_or_fall_back` installs the `WillUnmount` observer only when the
approver couldn't install, and logs an `error`. ❌ Never both: two pre-unmount hooks stop the same index twice.

**Tests.** `callbacks.rs` and `records.rs` run on injected seams (`test_seams.rs`) and a fake clock. The real-image lane
(`real_image.rs`, `pnpm check disk-images`) installs a session that acts only on its own image's BSD nodes and drives
real `diskutil` unmounts: verified on macOS 27.0 (2026-09-16) that an idle volume's unmount is asked about while it's
still mounted, a held file's refusal hands the index back after the idle, the first ask of a two-partition disk lets go
of both partitions, a dissent refuses a non-force unmount, a forced detach ignores that dissent (`hdiutil detach -force`
then; `diskutil eject force` since 2026-11-03, #849), and a person's enable issued during an ask never lands an index on
the drive that's leaving. A repo open on the drive with its pack mapped lets go during the ask, so a plain
`diskutil unmount` goes through (Darwin 27.0.0, 2026-10-19); the test host releases through a real `GitPortal` set on
`FakeHost::git`. ❗ A running Cmdr is asked about the lane's images too: they attach `-nobrowse`, which only keeps them
out of the switcher, and the registry takes every mount (`crates/cmdr-volumes/src/discovery/DETAILS.md` § "Which mounts
get a row"). So that Cmdr's own approver answers each lane unmount alongside the test's, and it must approve a volume it
has no work on (step 7).

## Windows: drive arrival and removal

`platform/windows/watcher/` (task 39a): a drive arriving or leaving reaches the volume list, the panes, and the index by
subscription, and Windows' "Safely remove" goes through while Cmdr shows the drive.
`platform_startup/platform/windows.rs` starts it. Nothing did until #1481, and no lint said so. Now a seam fn nothing
calls warns on every OS, because its pin isn't a use (`docs/guides/platform-seams.md` § The shape), and
`apps/desktop/src-tauri/src/platform_startup/seams_test.rs` pins each install-at-startup call in its OS's file.

- **Shape.** A `drive-events` thread owns a hidden top-level window (`window.rs`); a `drive-events-worker` thread does
  every read (`worker.rs`). The window reads nothing from a drive (a dead network drive would hang the procedure, and
  Windows' broadcast with it): each signal becomes a job. Arrival and removal signals settle 250 ms into ONE re-read of
  the drive table, diffed by `(root, id)` (`cmdr_fs::volume::windows_device_change::diff_drives`), and each root that
  left or arrived goes to the SHARED lifecycle (`platform/lifecycle.rs`, the handlers macOS feeds): registration, the
  index stop on removal, `volume-mounted` / `volume-unmounted`, a fresh volume list. The panes' fallback and the running
  operations' "drive went away" wording come from there and from `cmdr_fs::os_error` (a pulled drive's handles answer
  `ERROR_DEVICE_NOT_CONNECTED`, `ERROR_FILE_INVALID`, `ERROR_DEV_NOT_EXIST`, `ERROR_NO_MEDIA_IN_DRIVE`, or
  `ERROR_DEVICE_REMOVED`, all `NoDevice` / `DeviceNotConfigured`, so `DeviceDisconnected`).
  - **Decision/Why: a hidden top-level window, ❌ not a message-only one (`HWND_MESSAGE`).** Message-only windows get no
    broadcasts, and `DBT_DEVTYP_VOLUME` and `WM_SETTINGCHANGE` are broadcasts (learn.microsoft.com "Window Features §
    Message-Only Windows", read 2026-11-25). `CM_Register_Notification` was the plan's pick, but it reports device
    interfaces with no drive letter yet assigned, and still needs a handle for the removal query; the window covers both
    with documented, letter-bearing messages.
  - **Only each arm's `watcher` names `lifecycle`**, ❌ never `volumes`: it uses `volumes` and `volume_broadcast`, which
    lists through `volume_listing` back into `volumes`.
  - **Decision/Why: every signal ends in a re-read of the table, ❌ never acting on a message's letters.** The sources
    overlap and none is complete (next list), a letter can be reused by another disk, and an unreadable table
    (`enumerate_listed` answers `None`) keeps the drives as they were, ❌ never "every drive gone".
- **Which source covers which case** (docs read 2026-11-25; the `subst` and `net use` cases are also Windows CI cells,
  `a_subst_drive_arriving_and_leaving_reaches_the_watcher` and
  `a_drive_mapped_to_a_folder_arrives_and_leaves_as_its_own_share`, the rest are on the real-Windows checklist below):
  - **USB stick, external disk, mounted VHD or ISO, card reader's card, optical media**: `WM_DEVICECHANGE`
    `DBT_DEVICEARRIVAL` / `DBT_DEVICEREMOVECOMPLETE` with `DBT_DEVTYP_VOLUME`, broadcast with the letters in
    `dbcv_unitmask`; a card or disc in a drive that stays carries `DBTF_MEDIA` (learn.microsoft.com
    `DEV_BROADCAST_VOLUME`, `DBT_DEVICEARRIVAL`). Media messages come only for drives with a soft eject.
  - **Mapped network drive** (`net use`, Explorer's "Map network drive"): `net use W: …` and `net use W: /delete` in a
    console of the same sign-in DO raise the volume broadcast, `DBT_DEVICEARRIVAL` / `DBT_DEVICEREMOVECOMPLETE` with
    `DBTF_NET`, under 0.3 s after the command, so the row comes and goes and a pane on it falls back with no refresh;
    the Shell's `SHCNE_DRIVEADD` (`0x100`) follows about 5 s later and `SHCNE_DRIVEREMOVED` (`0x80`) right after
    (verified on Windows 10 22H2, Mami, debug build of `63cea1bd89` plus #1481's fix, the watcher's own log,
    2026-11-25). The `DEV_BROADCAST_VOLUME` remarks read as if network commands didn't broadcast; they do. A mapping
    lives in its sign-in's logon session, so one made from another session (an SSH shell, an elevated token) is no drive
    of Cmdr's.
  - **`subst` drive**: `DefineDosDevice` broadcasts `WM_SETTINGCHANGE` unless told not to (`DDD_NO_BROADCAST_SYSTEM`,
    learn.microsoft.com `DefineDosDeviceW`), which the window re-reads on. The arrival and removal both reach the
    watcher within about 0.6 s (`a_subst_drive_arriving_and_leaving_reaches_the_watcher`, hosted Windows runner, PR
    #1463, 2026-11-25); which message carried them isn't recorded.
  - **Media inserted or removed** also arrives as `SHCNE_MEDIAINSERTED` / `SHCNE_MEDIAREMOVED`, a second source for the
    same re-read.
- **Safe removal (#1363 part 2, #1340).** Windows asks a handle holder before removing a device only if it registered
  that handle (`DBT_DEVTYP_HANDLE`), and Cmdr's own (the index's root watch, a pane's listing watch) live inside
  `notify`. So the worker opens one more handle on each local drive's root (`hears_removal_queries`: fixed, removable,
  or optical, not the system drive, a share, a `subst`, or a RAM disk) and registers it ("Processing a Request to Remove
  a Device", learn.microsoft.com, read 2026-11-25).
  - `DBT_DEVICEQUERYREMOVE`, or a volume lock (`DBT_CUSTOMEVENT` `GUID_IO_VOLUME_LOCK`: format, `chkdsk /f`): the window
    waits (8 s at most) while the worker closes its handle, marks an unmount pending at the drive-release gate, stops
    the index (`stop_removable_volume`, 6 s), and holds every listing watch on the drive
    (`cmdr_drives::watcher::release::hold_drive`: nothing under it re-arms, a Cmdr write's quiet timer included); then
    it answers `TRUE`. A handle still open past the wait makes Windows refuse the removal honestly ("in use").
  - **Decision/Why: one let-go per drive at a time.** A removal can bring a query AND a lock, and a refusal can bring a
    `DBT_DEVICEQUERYREMOVEFAILED` AND a `GUID_IO_VOLUME_UNLOCK`. A second let-go only notes the lock, and a take-back
    with nothing let go does nothing: a second release would move the drive's epoch (the resume then refuses as
    `EpochMoved`), and a second hold re-marked the watches under a newer generation the first take-back skipped.
  - `DBT_DEVICEQUERYREMOVEFAILED`, `GUID_IO_VOLUME_LOCK_FAILED`, `GUID_IO_VOLUME_UNLOCK`: the handle reopens, every
    let-go watch on the drive re-arms and re-reads (`take_back_drive`), and an index the query stopped resumes through
    the gate (`DriveRelease::resume`, the worker as `ResumeOwner`), which still checks intent and presence. After a lock
    it rescans instead (`Index::rescan_volume` through the gate): a format or `chkdsk /f` rewrote the drive under the
    same id.
  - `DBT_DEVICEREMOVEPENDING` / `DBT_DEVICEREMOVECOMPLETE` on the handle: the handle closes, the registration ends, the
    drive stops being held, and the table is re-read. The unmount-pending flag lifts only when the drive leaves the
    table (and the registry), so no index start lands in between.
  - An unreadable table is read once more after 2 s (a pull can leave the mount table briefly unreadable, and no later
    signal is due); a second failure waits for the next signal.
  - The watch's end joins each thread for 2 s at most: the worker can be mid-read of a dead mapped drive or in an index
    stop, and quit must never hang on it.
  - The Shell registration is `SHCNRF_ShellLevel` only, with no recursive entry: drive and media notices are the Shell's
    own, and an interrupt-level registration would have the Shell watch the file system in Cmdr's process, a handle no
    let-go closes.
  - Proved on the Windows lane by `a_removal_query_lets_go_of_the_drive_and_a_refusal_takes_it_back` (the query sent
    through the window as Windows sends it; NTFS refuses to rename a folder above an open handle, so the rename going
    through proves both handles closed, and the refusal after the pane's watch stops proves the root handle came back),
    plus the two-let-go and two-take-back cells. The query from Windows itself needs a real removable device.
- **A whole-share letter leaving keeps its share** (#1492): when `net use W: \\server\share` goes, its UNC alias
  `//server/share/` leaves the table too, but while the share answers a stat (2 s at most, on a thread of its own) the
  worker announces no leave for it and adopts it again first (`windows_device_change::sort_leaving`), so `W:/`'s leave
  promotes the share's root and a pane on `//server/share/…` stays. A share that doesn't answer leaves with its letter.
  The `volume-unmounted` event then names only `W:/` (no id: the volume lives on), so the frontend moves only panes
  under it (`file-explorer/navigation/DETAILS.md`, the eject section).
- **A share dropping isn't a drive leaving**: `ERROR_DEV_NOT_EXIST` on a mapped drive or UNC path is the link going away
  (`OsErrorClass::of_io_at`, the transfer engine's retry and outage wait), and on a local drive the drive leaving.
- **Cmdr's own eject** (task 39b, § "Windows: the drive flight") lets go through this worker too (`Job::EjectLetGo`):
  its handle, the listing watches, and an unmount pending, but not the index, which the eject stopped itself. ❗ That
  let-go is the EJECT's (`LetGo::by_eject`): a refusal, a failed lock, or a lock's end Windows sends meanwhile doesn't
  take it back, since the eject's own lock attempt would then meet the reopened handle; only the eject's take-back
  (`Job::EjectTakeBack`) or the drive leaving ends it. A removal query its request brings is a second let-go and only
  notes. The worker's `QueryOwner` skips a resume while Cmdr's eject is in flight (`is_ejected_by_another_owner` reads
  `eject::is_ejecting`): the eject hands its index back itself. Proved on the Windows lane by
  `an_ejects_let_go_outlasts_windows_refusal_and_its_own_take_back_restores_it`.
- **Which rows offer Eject** (`crates/cmdr-volumes/src/discovery/platform/windows/storage.rs`):
  `cmdr_fs::volume::windows_eject::eject_route` over the drive kind and the storage bus `IOCTL_STORAGE_QUERY_PROPERTY`
  reports (opened with no access rights: no media I/O). ❗ Each volume is probed ONCE, off-thread, at the worker's
  baseline and on each arrival (`probe_soon`), and both outcomes are cached by volume id: a device that refuses the
  query (Storage Spaces, a half-dead stick) or stalls its open costs a listing path nothing, since `drive_row` and
  `resolve_path_volume_fast` read the cache alone. A probe that turns a drive ejectable (a USB disk) refreshes the list.
  Only the eject probes inline (`route_now`), on its blocking thread under its deadline. The row's `is_ejectable` and
  the eject's `eject_target` ask the same question. A mapped drive offers none: its share isn't an `SmbVolume` here (no
  session, no `connectionState`), and un-mapping a person's drive letter is a stronger act than macOS's unmount of a
  share; it waits for the SMB mounts task.
- **Real-Windows checklist** (a USB stick, not yet run): plug in, the stick's row appears with no refresh; open it in a
  pane, "Safely remove" from the tray succeeds and the pane falls back with the removal wording; plug in and turn on
  indexing, "Safely remove" still succeeds (log: "Letting go of … for its removal"); copy a big file onto it and "Safely
  remove" mid-copy: Windows says it's in use, and the pane and index come back (log: "Taking … back"); pull it mid-copy:
  the copy ends with "the drive went away" wording, no hang; mount and eject an ISO from Explorer; insert and remove an
  SD card in a reader; with Cmdr open and both panes elsewhere (no pane on the stick), "Safely remove" succeeds; format
  the stick from Explorer with it indexed: the index rescans afterwards (log: "Rescanning … after its lock").
- **Real-Windows eject checklist** (task 39b; a USB stick). An idle stick's eject and a held file's refusal ran on
  2026-12-09 (`docs/notes/windows-port/real-windows-check-2026-12-09-usb.md` § 5); the rest hasn't:
  1. The stick's row in the volume picker shows the eject button; the system drive's doesn't.
  2. Eject from the picker with both panes elsewhere: the row leaves, the stick vanishes from Explorer and the tray's
     "Safely remove" list, and Device Manager shows it stopped (code 47) until it's replugged (log: "Windows ejected").
  3. Replug, open the stick in a pane, eject from the breadcrumb's context menu, then the main menu's Eject item and its
     shortcut: each ejects, and the pane falls back with the removal wording.
  4. Replug, turn indexing on for the stick, eject: it goes (log: "Letting go of … for Cmdr's own eject").
  5. Replug, `cd /d E:\` into the stick in Command Prompt (Notepad doesn't keep a file open; a video playing in the
     Media Player app does), eject: the toast names the program ("Windows Command Processor is still using something
     there. Close that app, then try again."), the stick stays, its pane keeps working and refreshes on a change, and
     the index comes back (log: "stayed, so they get their index back"). Close the program and eject again: it goes.
  6. While a copy onto the stick runs, the eject button is disabled; an MCP `eject` answers `busy`.
  7. A DVD or an ISO mounted from Explorer, and a VHD mounted from Disk Management: Eject takes each away (a disc's tray
     opens); with a file open on it, the same refusal naming the program.
  8. A USB stick with two partitions: Eject takes both letters away, as the tray does.
  9. Same stick: start a big copy onto partition 2, then eject partition 1: it refuses as busy, and the copy finishes.
  10. Start an eject with something holding the stick (so it pends), then start a copy onto it: the copy waits in the
      queue, and starts (or meets the drive gone) once the eject ends.
  11. A VHD and a VHDX mounted from Disk Management, Cmdr NOT run as administrator: Eject detaches each through File
      Explorer's own Eject (log: "asking the Shell's Eject"), with no administrator prompt.
  12. A USB hard disk (one that reports `DRIVE_FIXED`) plugged in while Cmdr runs: its Eject button appears within a
      moment, with no manual refresh.

## Eject

`eject/` owns volume teardown across every kind, on every OS: `mod.rs` holds the pipeline and `EjectError`,
`index_stop.rs` letting the drive's index go first, `unmount_tool.rs` the tool run and its retries, `platform/` what
each OS answers (the tool, `diskutil` on macOS and `umount` on Linux; ejectability; whether an SMB disconnect unmounts;
Windows has no tool and ejects through `eject/platform/drive_flight.rs`, § "Windows: the drive flight"),
`disk_reach.rs` + `disk_flight.rs` + `pre_check.rs` + `volumes::disk_target` (macOS) the per-physical-disk eject below,
`holders/` the scan that names a refusal's holders, and `escalate.rs` the normal-then-force takedown of an SMB mount
that may be dead ("Eject and save" below). ❗ **`crates/cmdr-volumes/src/discovery/platform/macos/disk_target.rs` asks
IOKit for the default port with the literal 0, ❌ never `kIOMainPortDefault`.** That global arrived in macOS 12, dyld
binds a data symbol before `main`, and v0.46.0 shipped it: every macOS 10.15 and 11 user got
`Symbol not found: _kIOMainPortDefault` and an abort at launch, with IOKit itself present all along. `IOKitLib.h` calls
the constant "a synonym for NULL", so 0 names the same port on every version. `desktop-macos-symbol-floor` fails a build
that imports a symbol newer than the floor now.

`commands::eject::eject_volume` is a thin delegate; the pipeline is:

1. **Busy gate**: refuse (`EjectError::Busy`) if a write op is touching the volume (`file_system::busy_volume_ids`), so
   a transfer can't be truncated. The picker already disables Eject for busy volumes; this defends against a race or an
   MCP/automation caller.
2. **Classify**: a device volume (a `device_volumes::DeviceVolumeProvider` answers `owns_volume_id` from live state;
   MTP, ADB) → that provider's `eject`; a remote session (`BackendKind::detaches_by_session_drop`: SFTP, WebDAV) → drop
   that session; a registered `SmbVolume` (`backend_kind() == Smb`) → `diskutil unmount` (FSEvents drives smb2 teardown
   via `on_unmount`); otherwise NSURL/`/sys/block` ejectability → `diskutil eject` (powers down USB, detaches DMGs). The
   pure `decide_eject_action` makes this choice and is unit-tested without touching the FS. ❗ A remote session is asked
   about BEFORE the mount questions: `is_ejectable` is a question about a mount, and a server Cmdr dialed has no
   mount-table row to answer it, so asking first offered an Eject on an open SFTP place that could only turn itself down
   (`ERR-P7F5Q`).
3. **Execute**, always through `run_teardown`: the provider's eject (MTP closes the session; ADB only retires the
   volume, since `adb` has no per-client detach), a remote session drop, or a `diskutil`/`umount` subprocess under a 30
   s timeout (why: "A slow refusal is still a refusal" below). A `diskutil eject` on macOS goes the per-disk way below;
   SMB, a mount no physical disk backs, and every Linux teardown stay per volume.

**Both answers are typed, because an agent reads them.** The MCP `eject` tool reaches this same pipeline, and
`no-error-string-match` applies to an agent parsing us too, so success answers `EjectOutcome` (which teardown ran) and
every refusal carries its variant's tag in the tool's `data.refusal` (`crates/cmdr-tools/src/actions/eject.rs`). The two
vocabularies are pinned to each other by a test rather than by discipline: the tool's tag for a variant must equal that
variant's own serde name.

**A remote place detaches by dropping its session, and stays saved.** SFTP and WebDAV go through
`cmdr_network::server_places::disconnect_place_inner`, the ONE way a place's session is dropped: calling either wiring's
`disconnect` directly skips the `VolumeUnmounted` event that sends a pane standing on the place home. Dropping the
session IS the clean shutdown and can't refuse (there is no `Sftp::close()`; it hangs forever over a `russh` channel),
so the one unhappy answer is `RemoteNotConnected`: nothing was registered under that id, and the id names a place the
app has saved. That last question goes to the places store, ❌ never to the id's shape, and it exists so a saved but
disconnected server hears words about a server rather than `VolumeNotFound`'s words about a drive. Forgetting the server
is `forget_server`, a separate act.

**Every refusal is logged once, in Rust.** `run_teardown` is the choke point every eject and SMB disconnect passes
through, and it writes one `warn` on target `eject` naming the volume ID, the command (`diskutil eject`, `umount`) or
the provider, the mount path, and how the tool ended: its exit status and stderr, which usually names the process
holding the drive ("Unmount was dissented by PID 51419"). It has to be Rust's log, because the frontend's line in
`wordEjectRefusal` is a warn, and production frontend logging keeps errors only. `unmount_tool::run` answers a
`ToolOutcome` rather than an `EjectError` so the exit status survives to that line, and `unmount_tool::settle` maps it
onto the wire type: only a tool that EXITED with a code is `UnmountRefused`. One that couldn't start or died to a signal
is `Unexpected`, since "something is still in use there" would be a lie there.

**A failure for a volume that's no longer mounted counts as done.** When the tool doesn't succeed, `settle` asks whether
the mount root is still in the OS mount table (`cmdr_local::mounts::is_mount_point`: the non-blocking
`getfsstat(MNT_NOWAIT)` snapshot discovery reads on macOS, `/proc/mounts` on Linux), and if it isn't, the eject answers
`Ok`: the person's goal is met. That covers an eject of a path something already unmounted (`diskutil` exits 1, "Failed
to find disk"), and a timed-out unmount that landed anyway. The `info` line still records what the tool said. The
evidence is typed and can't block: ❌ not the tool's stderr (`error-string-match`), ❌ not a probe of the mount root (a
`statfs` on a hung network mount blocks 30–120 s), and not the registry either, because the unmount notification can
land milliseconds after `diskutil` exits. A mount table that can't be read counts as "still mounted", so a real refusal
never turns into a silent success. The decision is the pure `unmount_tool::settle`, with the table read passed in as a
closure it calls only on failure. For a physical disk that closure asks about the WHOLE disk (§ "Cmdr's own eject, per
physical disk"), since a `diskutil eject` that unmounted this volume and stopped at a held sibling would otherwise read
as done.

**Real-image pins of the eject.** `eject/real_image.rs` (macOS, `#[ignore]`d, the `disk-image` nextest group) runs
`settle_with_retries` with the real mount-table read and a `run_tool` that sends each `diskutil eject` through the
disk-image harness (`crates/cmdr-fs/DETAILS.md` § "`testing::disk_images`"), which proves the mount point is the image's
own before every attempt. An idle APFS volume ejects and its image detaches; a file held open by a child process answers
`UnmountRefused` after the retries, still mounted, and NAMES that child's pid AND its kind, which is `Cmdr` because a
holder this test started really is Cmdr's own descendant. One more pins the disk-image rule: the process serving an
attached image reads `DiskImage` against the drive its backing file sits on, and doesn't against a drive it doesn't.
Another runs that shape through the whole retries-and-scan path with `diskimagesiod` serving the image
(`attach_stored_here`), and reads `DiskImage` for a pid the walk can't see. Five more pin the per-disk eject: both
volumes of an APFS container resolve to one `DiskKey` whose units carry the physical disk and the container; an idle
two-volume disk answers `Ok` only once both volumes went and the image detached; ejecting A while a file on B is held
answers `UnmountRefused` with the disk still attached, naming the holder that sits on the SIBLING (which is what proves
the scan covers every captured mount, not just the volume clicked), on a two-volume APFS container and on two HFS+
partitions of one disk; and after that partial unmount the sibling still mounted gets its index back while the one that
really went stays stopped (verified on macOS 27.0, hand run, 2026-09-16). More pin Finder's model (Darwin 27.0.0, hand
run, 2026-10-30): one volume goes alone with its sibling and disk staying and the last one takes the disk, on APFS and
on HFS+; a held volume refuses with its sibling still mounted; a held sibling doesn't stop one volume going alone; Eject
all's pre-check finds a held sibling with nothing unmounted, and goes ahead once it lets go. They run in the opt-in
disk-image lane: `pnpm check disk-images`, or any `pnpm check --only-slow` on a Mac (`scripts/check/checks/DETAILS.md` §
"The disk-image lane").

**A refusal is retried before anyone hears about it.** When `settle` answers `UnmountRefused`,
`unmount_tool::settle_with_retries` runs the tool again after each pause in `REFUSAL_RETRY_BACKOFF` (0.5 s, 1 s, 1.5 s:
at most four runs), re-settling every time, so a volume that left the mount table in between counts as done. Why: the
usual dissenter isn't Cmdr. The first time a pane shows an unseen `.app`, the icon fetch makes `/usr/libexec/lsd`
(LaunchServices) register the bundle, and `lsd` holds the volume for about 0.3–0.9 s; a user saw 1–3 s in ERR-TT2FH, and
a plain retry 2 s later worked (verified on macOS 26.6.2, reproduced with a dev build, 2026-09-12: the `warn` line named
`dissented by PID 983 (/usr/libexec/lsd)`). `TimedOut` and `Unexpected` aren't retried (a timeout already waited 30 s,
and a tool that couldn't start won't start next time), and neither is a device teardown. Each intermediate refusal logs
at `info` with its attempt number and the tool's outcome, so the logs show how often transient holds happen; a final
refusal logs the one `warn`, naming how many attempts were made, and a success after retries logs `info` with the count.
Both verbs retry, so `disconnect_smb` does too; for an eject the loop runs inside its flight, so the spinner covers it
and a joined caller gets the final answer. The cost: a real hold (an app with a file open on the drive) reports about 3
s later than it would without the retries. The loop takes the tool and the mount-table read as closures, so its tests
run a scripted fake tool on a paused clock.

**A refusal names who held the drive.** `eject/holders/` asks the kernel which processes have the drive open, so the
toast can say which app to close rather than only that something is using it. `run_teardown` runs it ONCE, after the
last attempt, over the teardown's mounts that are still in the table: the per-disk flight's captured mounts, an SMB
share's own mount path, or the one volume of a macFUSE mount. Inside the retry loop it would multiply a scan that takes
142 ms to 9.4 s by four attempts and describe holds that had already let go; hooked in `run_teardown` rather than in the
flight, every kind is named the same way and a flight that hands an index back has already named its holders. The answer
rides on `EjectError::UnmountRefused`, and the MCP `eject` tool repeats it in `ToolError.data` beside
`"outcome": "unmountRefused"`, so an agent acts on the typed value rather than on our sentence.

- **The walk**: `proc_listpidspath(PROC_ALL_PIDS, PATH_IS_VOLUME | EXCLUDE_EVTONLY)` per path, then `proc_pidpath` per
  pid for a name, deduped by pid in first-seen order, dropping a pid that ended meanwhile (ESRCH). Two `extern "C"`
  lines in `holders/scan.rs`; ❌ no `libproc` crate for two functions. It sees SAME-UID processes only
  (`CHECK_SAME_USER`, `xnu/bsd/kern/proc_info.c:2196-2211`) and misses a memory-mapped-only holder, so a root-owned
  dissenter leaves a refusal naming nobody. That's the residual the deferred DA teardown would close.
- **The walk costs what the machine has open, ❌ not what the drive has**, and one FILE costs more than a drive.
  `libproc` asks every process for its folders, files, and threads, then about each open file. It then asks every
  process about its mapped memory: one call each for a drive, but one call per memory region for a file
  (`check_process_text` without `PATH_IS_VOLUME`), and a process can have thousands (read in full in `xnu`'s
  `libsyscall/wrappers/libproc/proc_listpidspath.c`, `main`, 2026-12-23). So ❌ never read a file scan's time as what an
  eject's scan costs.
- **A busy CPU isn't what makes it slow.** With 941 processes of one person and no file open on a network share, a drive
  takes 0.16 to 0.18 s and one file 0.23 to 0.26 s, and 32 busy loops at most double that (0.17 to 0.38 s, and 0.28 to
  0.49 s). The scans of many seconds were on a Mac where apps held files on a mounted share (#2226). (Measured on macOS
  27.2.1, an M3 Max with two SMB shares mounted, through `proc_listpidspath` alone, 2026-12-23.)
- **How tests ask**: the default-lane tests ask about one process group (`scan::Among`); the walk over everyone is
  pinned in the disk-image lane.
- **Bounded and abandonable.** `proc_listpidspath` `stat`s its path before it walks the process list (142 ms to 9.4 s
  under load together, and forever on a wedged mount), so the walk runs on ONE plain std thread nobody joins, under
  `HOLDER_BUDGET` (1.5 s, injected so the real-image lane can give a loaded machine more room). ❌ Never
  `spawn_blocking`: a wedged scan would hold one of the pool's threads for as long as the mount stays wedged. Past the
  budget the thread is left to end on its own.
- ❗ **`HolderScan` has TWO answers, ❌ never one list**, the same rule `DiskMounts` carries. Only `Complete` with an
  empty list may read as "nobody is holding it". A scan with nothing to ask about (every captured mount left the table),
  one the budget walked away from, or one whose mount changed device under it is `Incomplete`, and it still carries
  whatever it did name. Collapsing the two would word a plainly-held drive as free, which is the exact shape of defects
  this area has shipped before.
- **The device is read on BOTH sides of each walk** (`stat().st_dev`; ❌ not `f_fsid`, which on the boot volume names
  the sealed system snapshot). DiskArbitration reuses mount points and BSD units at once, so a volume that went away and
  a different one that took its place mid-scan would have the scan name somebody else's drive's holders, which is worse
  than naming nobody. That `stat` is the ONE sanctioned probe of a mount root in the app, and it's sound only because it
  lives on the thread the budget abandons.
- **Linux walks `/proc`** (`eject/platform/open_files.rs`), and names every holder `Unclassified`, or `Cmdr`. A drive
  nobody was found on answers `Incomplete`, since root or another account may hold it: ❌ not an empty `Complete`, which
  would claim nothing holds the drive. A GVFS share answers `Complete`, since nobody else can open one.
- **Windows asks the kernel and the Restart Manager** (`holders/platform/windows/`), § "Windows: who holds the drive"
  below. The rules that follow are macOS's.

**What KIND of holder each one is** (macOS, `holders/facts.rs`) is what picks the sentence: "macOS is still using
something there. Wait a minute…" and "Photos is still using something there. Close it…" are different actions. ❌ Never
decided from a process name, a path prefix, or a message. The rules run in order and the first that answers wins:

1. Cmdr's own process, or one it started (its whole ancestor chain, up to eight levels, stopping at launchd) → `Cmdr`.
2. An app this process or an ancestor belongs to (`NSRunningApplication`, any activation policy but prohibited) → `App`.
   This is what names Warp for a `zsh` a person `cd`'d into the drive.
3. A disk image whose backing `.dmg` sits on the drive → `DiskImage`, the one a person frees by ejecting the image
   rather than by closing anything. These rules only see a process the walk named; a server it can't see is below.
4. The app macOS holds RESPONSIBLE for it (`responsibility_get_pid_responsible_for_pid`, through `dlsym`) → `App`, which
   turns a `com.apple.WebKit.WebContent` helper into the browser behind it. A responsible process with no
   `NSRunningApplication` (Google Drive's is one) still names itself, from the display name its signature seals.
5. An executable that lives on the drive being ejected → `Tool`, with ❗ no code-signing query.
6. An Apple platform binary (`kSecCodeInfoPlatformIdentifier`) → `System`; anything else → `Tool`. A signature nothing
   could read stays `Unclassified`, since "tool" would be a guess.

- ❗ **A code-signing query runs only when a process's executable is known to be off every target mount** (invariant
  14). `SecCodeCopyGuestWithAttributes` READS the binary, which puts Cmdr itself in the kernel's holder list for the
  very drive it's letting go of: measured at 4.5 s, with a Whole unmount in that window naming the prober as the
  dissenter. Rule 5 is that guard as much as it is a classification, and rule 4's signature fallback carries its own
  copy of it. The device comparison is the executable's own `lstat().st_dev` against each mount's; ❌ never `f_fsid`,
  and ❌ never a path prefix. An unreadable mount root or executable leaves the holder `Unclassified` and skips the
  query, ❌ never "known elsewhere".
- **Two stages, one budget.** The walk names every holder by its executable; the facts run after every path has
  answered, on the same abandonable thread. That order is what gives rule 5 the device of EVERY mount of the teardown (a
  process holding one partition may run from a sibling), and it's what makes the budget behave: a holder the facts never
  reached keeps its name and stays `Unclassified`, where facts inside the walk would have taken its whole path's list
  with them.
- **Disk images come from `hdiutil info -plist`**, whose `hdid-pid` IS the process holding the backing file, so an image
  lands on a real pid instead of an invented one. ❌ Not IOKit's `IOHDIXHDDriveOutKernel` `image-path`, which names the
  image but carries no pid. Read at most once per refusal (18 ms with two images attached, macOS 27.0, 2026-09-16).
- ❗ **An image's server can be invisible to the walk, so images also join the answer on their own.** `hdiutil attach`
  gets a same-uid `diskimages-helper`, which the walk names and rule 3 classifies. An image opened from Finder gets a
  `diskimagesiod` of its own under uid 271 (parent launchd), which `CHECK_SAME_USER` hides, so that refusal read "held
  by nobody" and worded "wait a minute", which never frees the drive (verified on macOS 27.0.1, `open -g` and
  `diskutil image attach` of an image on another image's volume, `diskutil unmount` naming `diskimagesiod` as dissenter,
  2026-10-30). So after the facts, `facts::images_the_walk_missed` adds every attached image whose backing file's device
  is one of the drive's and whose `hdid-pid` the walk didn't name, as a `DiskImage` holder. An attached image holds its
  backing file's volume by construction, so that's no guess. ❌ Not from `diskutil`'s stderr: it names only one
  dissenter, and it's prose. It runs last on the abandonable thread, because each `lstat` of a backing file can hang on
  a wedged share, and the arm of `HolderScan` doesn't change: it still says only whether the walk covered every mount.
- **Responsibility is INHERITED, and launchd adopting a process doesn't clear it** (verified on macOS 27.0, 2026-09-16):
  a holder started through a shell that exited, `PPID` 1, still answered the terminal app behind it. So rule 4 names the
  app a drive-resident tool was STARTED from, and rule 5 answers for a holder no app ever launched. Both are honest
  sentences, and neither reads the binary.
- **Accepted tradeoffs.** `backupd` reads `System`, and so does a helper with no responsible answer under launchd and an
  orphaned platform CLI: each is "wait a minute", which is the right advice for all three. A path heuristic was rejected
  outright. Root-owned holders aren't visible to a same-uid walk at all, so those refusals still name nobody until the
  deferred DA teardown. And the private responsible-process symbol is allowed to be missing: that costs a WebKit helper
  its browser's name, never the eject.

**Windows: who holds the drive** (`holders/platform/windows/`). The drive flight asks once, right after a veto and
before its take-back, over every volume of the unit, on the same abandonable thread and `HOLDER_BUDGET` as macOS; an
eject that goes through never asks. Nothing needs elevation.

- **The walk** (`open_files.rs`): the system's handle table, then each file handle asked which volume it's on, through a
  copy that closes at once. It covers files, folders, and a terminal's current folder, plus every program that runs from
  the drive (a portable app keeps its file open with no handle). Decision/Why: Windows has no one call for it. The
  Restart Manager takes file names, so it would need a walk of the whole drive, and the kernel's per-file list
  (`FileProcessIdsUsingFileInformation`) asked on a volume answers only who opened the raw volume: it named the
  link-tracking service and missed the holder (verified on GitHub's `windows-latest`, CI run 51234232370, 2026-12-23).
- ❗ **Each handle gets one question, `FileVolumeNameInformation`**, which the I/O manager answers itself. ❌ Never one
  a file system answers (`GetVolumeInformationByHandleW`, a path): it waits for as long as another program's own
  blocking call on that handle does, and a folder watcher's may never end. That missed the watcher itself, cost 60 ms a
  handle, and needed threads that stayed behind after each refused eject.
- **What it costs**: 25 ms for 67,000 open handles, 165 ms for 241,000, 43,000 of them files (Windows 10 22H2, an
  i3-6100U, 2026-12-23). The walk still stops at 900 ms, under the budget, and hands over who it found.
- **What no elevation costs**: Cmdr can't look into a service's handles, or an administrator's or another account's
  program's, so one of those is named only when it runs from the drive (verified with an elevated PowerShell on the same
  laptop). ❌ Never ask for elevation to name one.
- ❗ **The walk stays in the person's own session, elevated or not**: opening `lsass.exe`, in the services' session, for
  its handles is what antivirus rules against password theft watch for. Otherwise it does what PowerToys' File Locksmith
  does, only after a refused eject, and never reads another program's memory. Defender reported nothing (same laptop).
- **The names**: one Toolhelp snapshot, which opens no process.
- **The kinds**: the Restart Manager, asked by process, so it opens nothing on the drive. A program with a window is an
  `App` and a console program a `Tool`, both under the name Windows shows for them ("Windows PowerShell"); a process
  `IsProcessCritical` vouches for is `System`; a service or a background process is `Unclassified`, under its
  executable's name. ❗ So is File Explorer: a window showing the drive lets go when Windows asks, so it's rarely what
  refused, and must never outrank the real holder.
- ❗ **`RmCritical` alone never reads as Windows.** It also covers a program the person's account may not shut down,
  like an editor run as administrator from the drive, and "Wait a minute" never frees that one.
- **Cmdr's own pid is `Cmdr`**: the flight let go before asking, so a handle still open is a bug worth a report. ❌ No
  rule for what Cmdr started, since a terminal opened from Cmdr is its child process here.
- ❗ **Nobody named is `Incomplete`**, ❌ never an empty `Complete`: Windows refused, so the scan missed the holder. The
  toast then says "Something is still in use there. Close any open files and apps, then try again."
- **Known gap**: a VHD or ISO stored on the drive and still mounted is held by the kernel, so it reads that unnamed
  sentence rather than "eject that image first".

**A slow refusal is still a refusal, and retries stop at a budget.** A refusal can take a long time to ARRIVE: after
`unmount(2)` answers EBUSY, `diskarbitrationd` scans every process with
`proc_listpidspath(PROC_ALL_PIDS, PATH_IS_VOLUME)` to name the dissenter before it answers (`DARequest.c`), and the
scan's time follows system load. `diskutil eject` refusals of a held APFS disk image at load 2.2–2.5 took 20.4, 1.8,
0.5, 27.8, and 0.6 s (verified on macOS 26.6.2, `diskutil eject` against a DMG held open, 2026-09-12). At a 15 s tool
timeout two of those five read as a false `TimedOut` ("may still eject"), skipped the retry, and lost the stderr naming
the holder, so `TOOL_TIMEOUT` is 30 s. With four runs that long an eject could spin for about 2 minutes, so
`RETRY_BUDGET` (30 s) stops a NEW attempt from starting once the time since the first attempt plus the next pause would
pass it; the final refusal still logs the one `warn`, with the attempt count and the elapsed time. The budget is 30 s
because a slow answer comes from the scan, not from a long hold, so a retry after one can still succeed: even the worst
measured refusal (27.8 s) gets one. Worst case on the spinner: the tool phase is at most 60 s (the budget, plus one last
run that starts just inside it and hits the timeout), so an eject is at most 80 s (the 5 s ejectability check, the 15 s
index stop, then that 60 s), and an SMB disconnect, which runs only the tool phase, at most 60 s. The tests script a
tool that answers after a set delay through the real `within_tool_timeout`, on a paused clock.

**"Eject and save" forces only a mount that didn't answer** (`eject/escalate.rs`). Its one caller is an SMB host's
address move (`server_move_smb.rs`, `docs/notes/server-address-move.md` § "SMB: a pending move"): a NAS that got a new
IP leaves its old-address mounts DEAD, and a normal unmount of a dead SMB mount hangs. Each mount gets a normal unmount
first, a registered volume through the whole `eject()` pipeline (busy gate, index stop, retries) and an unregistered
kernel mount by path through `run_teardown`. That second one has no volume id, so a teardown names what it takes down as
a `Leaving` (`unmount_tool.rs`): a volume, or an unregistered mount's path. ❌ Never the path as an id. Then:

- Decision: **only `TimedOut` escalates**, to `UnmountVerb::ForceUnmount` (`diskutil unmount force`; Linux `umount -f`,
  the kernel's force for an unreachable CIFS mount). Why: no answer is what a dead mount gives, and forcing a dead mount
  loses nothing.
- Decision: ❌ **a refusal is never forced.** `UnmountRefused` means something has files open there: the mount is LIVE,
  and forcing it could lose someone's unsaved work in another app. The refusal goes back as-is, holders and all, so the
  sheet can say who's holding it. Every other answer stops too: `NotResponding` never reached the unmount, so forcing
  past it would skip the index stop the wedge guard needs, and `Busy` is a transfer in flight.
- Decision: **the normal attempt keeps the full `TOOL_TIMEOUT`, ❌ no shorter deadline on this path.** A shorter one
  would read a slow REFUSAL from a live mount as no answer and force it: `diskarbitrationd`'s dissenter scan took up to
  27.8 s to refuse (above). The cost is up to 30 s on a dead mount, with the sheet's button showing progress the whole
  time.
- A registered volume's force runs as its own eject flight (`in_flight::join_or_start`), so the switcher shows it
  ejecting, and it skips the index stop: the normal eject only reaches the tool, and so its timeout, after the stop let
  go. A volume gone from the registry by then answers `AlreadyGone` (the unmount the timeout didn't cancel landed).
- Linux scope: `umount -f` covers a kernel CIFS mount, `gio mount -u -f` a GVFS share (§ "Linux: a GVFS share").
- Not verified against a real dead mount (one can't be staged in a test): the escalation rule is unit-pinned in
  `escalate.rs` with scripted answers, and the move's ordering in `server_move_smb_test.rs`.

**No step can hang an eject forever.** Every blocking step in the pipeline runs under a deadline. A disk image whose
backing FILE lives on a hung SMB share looks like a local ejectable volume, yet its `statfs`/NSURL lookup and its index
stop can block for 30–120 s or for good; with the in-flight join below, one wedged flight would strand every later click
on a spinner and keep the volume in the ejecting set. `eject/deadlines.rs` holds the tiers: the ejectability check gets
5 s (a read, but one that may wake a sleeping disk), the disk lookup 5 s (all memory and MIG calls, so only a wedged
`diskarbitrationd` reaches it), the index stop 15 s (it drains the index writer, which takes seconds), and a device
provider's eject 15 s (MTP closes its session when the last handle drops, which a wedged phone can stall). Each races a
join handle through `deadline::timeout_detached_typed`, so a stuck blocking thread is detached (it can't be cancelled),
logged at `warn`, and the flight lands. Each expiry keeps its copy true: a stalled ejectability check, disk lookup, or
index stop answers `NotResponding { step }` ("isn't responding, so it's still connected"), because nothing was unmounted
and `TimedOut`'s copy promises the eject may still land. The `errors.eject.notResponding` copy already covers the new
step, so no key changed. ❌ A stalled check is never guessed `NotEjectable` (the false-alarm family ERR-TT2FH belongs
to), and ❌ a stalled index stop never reaches the unmount, since an index that may still hold the volume can wedge
FSKit. A stalled device eject answers `TimedOut`, which IS true there: its disconnect already started and runs on.
`provider_for_volume_id` needs no deadline (both providers answer from memory, and MTP's device-map mutex is held only
for bookkeeping), the mount-table reads never block, and the unmount tool has `TOOL_TIMEOUT`. The tests hand
`within_deadline` a future that never resolves and let a paused clock run out the deadline.

**The index stop waits for the index to let go of the drive, not for the stop to be asked.** `stop_index_blocking`
releases the volume through the drive-release gate (§ "One release, one start") inside `INDEX_STOP_DEADLINE`: the gate
waits for a start still in flight (a person's enable probing the drive), then runs `Index::stop_removable_volume` with
the same wait, which answers `Released` only once every index manager on the drive has shut down
(`crates/cmdr-index/src/indexing/lifecycle/DETAILS.md` § "When a volume has been let go"). A stop that lands while the
drive's index is still starting, or while a scan start or another teardown holds its manager, returns before that
manager is gone, and treating that return as done let the unmount run under a live watcher. So `StillReleasing` answers
the same `NotResponding { step: IndexStop }` as the deadline, and a stop that panicked answers `Unexpected` (the gate
reads a panic as still releasing, and `stop_index_blocking` remembers it): ❌ neither reaches the unmount.
`stop_index_blocking` takes the stop as a parameter, so `eject::tests` pins both without an index.
`stop_indexes_blocking` underneath it stops a whole disk's volumes under that one deadline, answering an `IndexStopped`
that still names which volumes DID let go, so the flight below can hand those back.

**How far an eject reaches: Finder's model** (macOS; David's decision, GitHub #839). `disk_reach.rs` decides, per
request:

- **Eject** (`eject`, `EjectScope::Volume`) with another row-earning volume mounted on the disk:
  `DiskReach::ThisVolume`. `diskutil unmount` of that one mount, only that volume gated and stopped, answering
  `EjectOutcome::VolumeEjectedDiskStays`, which the frontend turns into "keep the drive plugged in". As its disk's last
  volume: `DiskReach::WholeDisk`, the flight below, `DiskEjected`.
- **Eject all** (`eject_all`, `EjectScope::Disk`): always `WholeDisk`. Offered where the listing set
  `LocationInfo::shares_disk_with_others` (two or more rows on one `DiskKey`, asked of IOKit only when a listing has two
  ejectable rows, under a 2 s deadline; a stall costs the item for one listing).
- Decision: **only a mount that earns a switcher row keeps the disk up** (`mounts::mount_points_with_rows`). Why: a
  hidden mount has no row to eject it from, so counting one would leave the person's last visible volume unable to power
  the disk down. `diskutil eject` takes it along, and refuses honestly if it's held. The disk-image lane's mounts are
  all `-nobrowse`, so its pins answer that question with "yes" for each, plus one pin of the real answer.
- ❗ **One flight per disk at a time, and a one-volume flight's answer is nobody else's** (`in_flight::DiskClaim`). A
  second eject on the disk awaits it and then decides again (`DiskFlight::DecideAgainAfter`). Why: two siblings ejected
  together would each read the other as still mounted, unmount alone, and leave an empty disk powered on. A whole-disk
  flight is still joined.
- ❗ **A one-volume flight's unmount approval asks about that volume alone** (`in_flight::is_ejecting_alone`, read by
  the approver's `group_of`), so siblings keep their indexes, watchers, and repos. A Finder unmount of one volume can't
  be told from a whole-disk request's first ask, so it still stops the unit and resumes at idle (§ "The unmount
  approver").

**Eject all asks before it unmounts anything** (`pre_check.rs`). `diskutil eject` isn't atomic: it unmounts what it can
and stops at a held volume, so a refusal alone leaves a half-ejected disk (verified on macOS 27.0.1, a GPT stick with
APFS and exFAT volumes, 2026-10-30). Whenever a teardown captures more than one mount, the flight scans them after the
index stop: a holder that outlasts `REFUSAL_RETRY_BACKOFF`'s pauses answers `EjectError::HeldBeforeEject` with nothing
unmounted, and what the stop took is handed back. Only `App`, `Tool`, `DiskImage`, and a process Cmdr started block. ❌
Not `System` (it lets go as the unmount starts), ❌ not `Unclassified` (it says nothing, and refusing over a daemon
nobody can close strands the drive), ❌ not this process (the approver lets go of its repos when asked), and ❌ not an
empty `Incomplete` scan. It only narrows the race: a holder arriving after the scan, or one the same-uid walk can't see,
still gets the honest `UnmountRefused` with some volumes gone.

**Cmdr's own eject, per physical disk.** `diskutil eject` works per DISK, so an eject aimed at one volume takes the
whole disk down: a sibling partition or APFS volume Cmdr indexes would meet that unmount with a live FSEvents watcher on
it, and an eject that unmounts the volume clicked while a held sibling keeps the disk up must never answer `Ok` with the
drive still powered on. `crates/cmdr-volumes/src/discovery/platform/macos/disk_target.rs` and `eject/disk_flight.rs`
(macOS; Linux and SMB keep the per-volume path) make the flight match the tool. A `ThisVolume` flight runs the same
steps with one sibling, `diskutil unmount`, and "done" meaning that one mount left:

1. **Resolve** (`disk_target::resolve`, under `DISK_RESOLVE_DEADLINE`): the non-blocking mount table names the volume's
   BSD node, then IOKit's `IOService` plane is walked up to the topmost WHOLE media and back down (recursively) for
   every whole media on it. The topmost one is the HARDWARE: an APFS volume's own whole disk is the synthesized
   container, so stopping there would miss the physical disk carrying it, and a second container on that disk would
   never be seen. `DiskKey` is the physical whole's `IORegistryEntryGetRegistryEntryID`, and the disk's reach is those
   BSD units, which `volumes::disk_units::mounted_volumes_on` turns into its mounted volumes. ❗ Whole-ness comes from
   IOKit's own `Whole` property and the unit from `BSD Unit`: ❌ never a class name or the shape of a `diskNsM` string.
   ❌ No `statfs` and no `realpath` (what `DADiskCreateFromVolumePath` runs), so a disk image backed by a file on a hung
   share can't block it. A path that left the table answers `Ok` like `is_already_unmounted`; a mount no physical disk
   backs (macFUSE) keeps the per-volume teardown.
2. **Capture and adopt**: the disk's mounted volumes become its registered SIBLINGS by active root, the clicked one
   first, and the flight claims its `DiskKey` in `in_flight`, taking every sibling into the ejecting set under its own
   flight. So a sibling's own `eject()` joins in `join_or_start` before `is_already_unmounted` ever runs, and a sibling
   whose flight had already started resolves to the same key and awaits this one. One teardown per disk, both orders.
3. **Gate and stop together**: a write op on ANY of the disk's volumes answers `Busy` (the teardown would truncate a
   transfer on a sibling just as surely), and one `release` stops every sibling inside the one `INDEX_STOP_DEADLINE`.
4. **Teardown**: each attempt is aimed at a mount of the disk that's still LISTED, not at the volume clicked, which a
   partial unmount has already taken away; and "done" needs every captured mount gone AND a fresh `mounted_volumes_on`
   finding nothing else on the disk. Fail closed: a volume mounted after the capture, or one Cmdr never registered,
   keeps the disk alive. ❗ **A read of the disk has THREE answers, ❌ never two** (`DiskMounts`): what's mounted,
   nothing, and "nobody could say". A silent DiskArbitration read as an empty disk would answer `Ok` for an eject that
   left the drive powered on, and at step 2 it would hide the siblings the pre-stop has to cover and then unmount under
   one's live watcher, so the capture answers `NotResponding { DiskResolve }` on it and the teardown reads it as still
   mounted. ❗ **BOTH halves of that read can fail and both answer `Unreadable`**: the DiskArbitration session, and the
   kernel mount table the units are matched against (`volumes::mounts::mount_sources`, which answers `None`, ❌ never an
   empty list, for the same reason). The mount table's own unreadable answer fails closed the same way
   (`is_still_mounted`).
5. **Hand back what stayed**: a refusal resumes every sibling that was indexing, through the gate with the flight as
   `ResumeOwner` (presence from each sibling's captured root, so the volume that really went stays stopped). ❗ The
   epochs are read AFTER the teardown settles: the flight's own `diskutil eject` triggers an unmount approval per
   volume, and each ask's release moves the epoch, so one read at the pre-stop would fail every check. A partial stop
   hands back what did let go and leaves the rest to their own continuations; a `TimedOut` answers at once and waits for
   the run the timeout abandoned (`unmount_tool::AbandonedRun`) to end before handing anything back, since that unmount
   may still land. The owner asks `is_ejecting_by_another`, not `is_ejecting`: its own adopted siblings read as ejecting
   until it lands.

**Windows: the drive flight** (task 39b, `eject/platform/drive_flight.rs` + `eject/platform/windows.rs`). Windows has no
unmount tool, so an ejectable drive's `DiskutilEject` runs a flight of its own over the drive's UNIT: every volume the
request takes down with it (no `disk_reach`, no Eject all). An SMB share's `DiskutilUnmount` runs Windows' "unmount
tool", which is `WNetCancelConnection2W` on its drive letter (forced only for `ForceUnmount`), so open files settle as
`UnmountRefused`; a share with no letter lets go of its UNC root (`volumes::let_go_of_share_root`). ❌ Never a tool that
"couldn't start": that settled as `Unexpected` (real-Windows check, 2026-12-08).

**Which letter a share's eject takes** (`cmdr_fs::volume::windows_eject`, pure; #1905): the one the pressed control
showed (`eject_volume`'s `shown_root`, the row's own path), else, for a caller naming only the id (MCP), the letter the
drive table lists as the share's row, else its UNC root. ❌ Never `volume.root()` alone: one id can be on two letters,
and the active root can be another than the pane shows. Right before each call the letter is asked what it maps
(`check_letter`): another share, or a drive, stays untouched and the eject counts as done, since the share left that
letter; an answer Windows won't give refuses. macOS and Linux keep the active root (`eject/platform/unix.rs`).

1. **Which drives, and how** (`cmdr_fs::volume::windows_eject`, pure; the bus read is
   `crates/cmdr-volumes/src/discovery/platform/windows/storage.rs`): a stick, card, or any `DRIVE_REMOVABLE` drive, and
   a fixed disk on USB, FireWire, SD, or MMC take the whole DEVICE (`CM_Request_Device_EjectW` on the disk's nearest
   `DN_REMOVABLE` ancestor, what the tray's "Safely remove" does); a disc comes out with its drive staying (lock,
   dismount, `IOCTL_STORAGE_EJECT_MEDIA`); a mounted VHD, VHDX, or ISO detaches (lock, dismount, `DetachVirtualDisk` on
   its backing file, the lock held until the detach returns), whatever drive type it reports, the parity of a macOS disk
   image. An unelevated VHD or VHDX detach answers 1314 (no `SE_MANAGE_VOLUME_NAME`); then the lock and image handles
   close and File Explorer's own Eject verb runs, which needs no privilege, and only a drive that actually left counts
   (`eject/platform/windows_shell_eject.rs`). Never the system drive, an internal disk (a hot-plug SATA port included:
   Explorer offers no Eject there and a misclick takes a working disk offline), a share, a `subst`, or a RAM disk.
   Decision/Why per route and the API evidence: the two files' headers.
2. **The unit** (`crates/cmdr-volumes/src/discovery/platform/windows/device_tree.rs`, read on the blocking pool under
   `DISK_RESOLVE_DEADLINE`): every local volume under the same removable device node (each partition of a stick, each
   slot of a multi-slot reader), or on the same disk number for a disc or an image. ❗ Decision/Why: the request takes
   them all, and a copy onto partition 2 runs between files and between a staged write's close and its rename with no
   handle open, so Windows' veto can't protect it; only Cmdr's own refusal does. The unit's other volumes join the
   flight in the ejecting set through the same claim a macOS disk flight makes (`in_flight::disk::join_or_own_disk`,
   keyed by `UnitKey::as_u64`), so their own ejects join it; a unit another flight already owns is joined instead.
3. **The sequence**: busy check over the unit (a transfer on ANY member answers `Busy`), the index stop of every member
   through the gate (`release_for_unmount`, the same classification as `stop_indexes_blocking`), the watcher's let-go of
   every member (§ "Windows: drive arrival and removal"), then the request on its own `drive-eject` thread under
   `REQUEST_DEADLINE` (30 s, `TOOL_TIMEOUT`'s budget).
4. **Answers**: ejected → `DiskEjected`, and the drives leave through the watcher's own removal signals (panes fall
   back, `volume-unmounted`), nothing announced here. A veto (`request_verdict`: the veto type is read before the return
   code) or a refused lock (retried over `REFUSAL_RETRY_BACKOFF` first) → `UnmountRefused` with who holds the drive
   (`DriveSide::holders`, § "Windows: who holds the drive"): the veto itself names a device or a module, never a
   program. A denied open, lock, or detach (a VHD's volume opens for writing, an administrator's right) and
   `CR_ACCESS_DENIED` / `PNP_VetoInsufficientRights` → `NeedsAdministrator` (`errors.eject.needsAdministrator`), ❌
   never a veto's "close your files". Anything else Windows turns down or Cmdr can't ask (no removable ancestor, a
   dismount refused, no image file named) → `OsDeclined` (`errors.eject.osDeclined`: try again, or eject it from File
   Explorer), ❌ never the catch-all `Unexpected`, whose words name nothing to do. A VHD's image file comes from
   `GetStorageDependencyInformation` with `HOST_VOLUMES`, asked after the lock and BEFORE the dismount
   (`windows.rs::BACKING_FILE_QUERY`; without the flag Windows lists the images stored ON the volume, which is how the
   real-Windows check of 2026-12-07 found the eject never detaching). On every non-eject the watcher takes back and each
   index the flight stopped resumes through the gate (`DriveResume`), its epoch read at hand-back, ❌ not at the stop: a
   removal query reaching an untracked drive's watcher may have released it again. ❌ Never forced.
5. **A timeout answers `TimedOut` at once, but the unit LINGERS in the ejecting set** (the ownership moves to the
   request's end, and `DiskOwnership::hold_past_landing` keeps the asked volume too) until the request truly ends: a
   later eject of any volume of the unit joins the timed-out flight (hearing `TimedOut`, which is true) instead of
   starting a teardown, and no operation starts on the unit. ❗ Why: `CM_Request_Device_EjectW` can't be cancelled; a
   second eject starting under it would let go and take back under the first request, and the first one's take-back
   would then reopen Cmdr's handle and veto the second.
6. **The one `warn` comes from the flight**, not `run_teardown`: no tool runs, so the flight is its own choke point.

**No operation starts on a volume being ejected** (every OS; the write engine's admission,
`crates/cmdr-operations/src/manager.rs`). A queued or new copy, move, delete, compress, or archive edit touching a
volume in the ejecting set waits in the queue (`OperationVolumes::is_ejecting`) and starts when the eject lands
(`OperationVolumes::on_eject_ended`, which `in_flight`'s landing tells); if the drive went, it meets the drive-gone
wording it would anyway. ❗ The engine marks an admitted op busy and THEN asks again, while an eject marks its volumes
ejecting and THEN reads the busy set, so one of the two always sees the other. Decision/Why: waiting rather than
refusing needs no new wording and loses no request when the eject is refused. Instant ops (rename, new folder, new file)
aren't held: each is one syscall under an open handle, which Windows' veto and macOS's dissent already cover.

Tests: `eject/platform/drive_flight/tests.rs` drives the sequence on every OS with a scripted side and a fake index
(eject, a two-partition unit letting go of both, a copy on partition 2 refusing partition 1, a veto with both indexes
coming back, a veto naming its holder, a denied detach, a refusal with nothing indexed, an index that won't let go, a
timeout that lingers and ends refused); `in_flight/tests.rs` pins the hold past a timeout; `windows_eject`'s cells pin
the route per kind and bus; `crates/cmdr-volumes/src/discovery/platform/windows/mod.rs` pins the unit grouping; the
watcher's eject let-go is a Windows lane cell; `cmdr-operations`'
`an_op_on_a_volume_being_ejected_waits_and_starts_once_the_eject_ends` pins the queue hold. A real eject can't run on
CI: § "Windows: drive arrival and removal" carries the real-machine checklist.

**Unmounted but not powered down is a silent `Ok`.** When every mount of the disk left the table but the hardware stayed
attached (API-driven ejects of APFS media can do that: `NSWorkspace` ejects the synthesized container and leaves the
image attached, `docs/notes/diskarbitration-unmount-evidence-2026-09.md`), the eject answers `Ok` with an `info` line:
the person's files are safe to unplug, and `diskutil` gives no typed signal to tell the case apart. Revisit when someone
reports a drive still powered after Cmdr's eject, or when the DA teardown lands, whose `DADiskEject` status would make
it a typed outcome (GitHub [#249](https://github.com/getcmdr/cmdr/issues/249)).

**One eject at a time per volume.** `eject` hands the pipeline to `in_flight::join_or_start`: a request for a volume
whose eject is still running JOINS that flight and gets its answer, with no second teardown. A slow `diskutil` (10.5 s
in one user's log) invites repeat clicks, and every caller lands here: both switcher buttons, the native menu, and MCP.
The join-or-start decision happens under a lock before `join_or_start` returns, so nothing slips in between. The flight
runs on its own tokio task, so it finishes even if every caller stops waiting, and a panic inside it answers
`Unexpected`; a drop guard in that task takes the volume out of the set before any caller sees the answer. The volumes
in flight are the EJECTING set, the busy set's twin: `ejecting_volume_ids()`, pushed as `volumes-ejecting-changed` on
every change (emitted under the lock, so two changes can't arrive out of order) and bootstrapped with
`get_ejecting_volume_ids`. The frontend shows those controls in progress and the native menus render their Eject item
disabled, but the join is what makes a second request harmless when the UI is stale. A request after the flight lands
starts a new one: nothing caches the answer, so a retry really retries. `disconnect_smb` doesn't join; it's the
reconnect view's Disconnect, a separate action.

**A registered volume whose mount root already left the table is done before anything runs.** Once a flight lands, the
control re-enables while the row lingers until `volumes-changed` arrives, and a click there would reach
`resolve_is_ejectable`, which answers "not ejectable" for a path that's gone. So `eject_now` asks `is_already_unmounted`
first, for every registered non-device volume, and answers `Ok` with an `info` line. It trusts "not mounted" only for an
ID whose scheme names a mount (`cmdr_fs::volume::VolumeScheme::is_mount_backed`: `vol-`, `path-`, `smb-`): a cloud
drive's root is a plain folder that was never in the table, so it keeps answering `NotEjectable`, and `root` is always
mounted. It's the same non-probing read `settle` uses, so a hung mount can't block it and an unreadable table counts as
still mounted.

**A share ejects by unmounting, whatever serves it.** `eject_now` routes a volume to `diskutil unmount` when
`unmounts_like_a_share` says so: an SMB volume in any state, or (macOS) any volume whose mount the non-blocking table
lists on a network filesystem (`smbfs`, NFS, AFP, WebDAV; `platform::is_network_mount`). The second half is a share
macOS mounted that Cmdr hasn't moved onto its own connection yet: a `LocalPosixVolume` (`BackendKind::Local`) on an
`smbfs` mount. NSURL calls every network mount not ejectable, so before this it answered `NotEjectable` ("This drive
isn't removable") for the Eject its row offered. The listing marks network rows `is_ejectable` for the same reason, so
the picker's offer and this route agree (`crates/cmdr-volumes/src/discovery/DETAILS.md` § "Hung mounts"). Linux answers
`true` for a GVFS share alone, and Windows always `false`.

**Linux: a GVFS share** (`eject/platform/gvfs_unmount.rs`). GVFS serves every share through one FUSE mount, so a share
is never in the mount table: asking it read every mounted share as `AlreadyGone`, and Unmount said it worked with the
share still there (#2270). So `platform::is_mounted` asks GVFS's own list (`volumes::gvfs_shares`), and `gio mount -u`
does the unmounting, by path, since a share mounted as a guest and with an account is two mounts and only the path names
one.

- Decision: **Cmdr looks for holders before it asks `gio`** (`eject/platform/open_files.rs`, a `/proc` walk that never
  touches the share), and refuses as `umount` would. Why: GVFS calls a share busy only while a request to its server is
  running, so `gio` took a share with a file open between two writes, and one with a `cp` running, exited 0, and left
  the writer with `EIO` (gvfs 1.54.4, Samba 4.19, 2026-12-23). The same walk names the holders in the refusal.
- **Cmdr's own handles count only when they write.** A viewer window keeps its file open for as long as it's up, and a
  listing stuck on a dead share never ends, so either would refuse the unmount for good, with a sentence blaming Cmdr.
  Cutting a reader of ours off loses nothing. (A drive is different: `umount` itself refuses there, so the walk names
  us.)
- **A sandbox has its own paths.** Bubblewrap (Flatpak's too) and rootless containers can mount the share, or a folder
  of it, anywhere, and `/proc/<pid>/fd` then spells it their way. So a process in another mount namespace is matched by
  where its own `mountinfo` puts GVFS's device (bubblewrap 0.9.0, `--bind … /run/host/gvfs`, 2026-12-23).
- **An app that talks to GVFS without FUSE has no open file in `/proc`, but it has a socket**
  (`eject/platform/gvfs_clients.rs`, #2345). GNOME Files does that, and anything else opening an `smb://` address. For
  each file such an app opens, the share's `gvfsd-smb` makes a `socketpair` and hands it one end, until the app closes
  the file (`daemon/gvfschannel.c`). An app that's only connected has a D-Bus connection there, whose listening end has
  an address. So a pair with no address at either end is an open file, and its holder counts like any other: refused and
  named. `crates/cmdr-volumes/src/discovery/platform/linux/gvfs_tracker.rs` finds the `gvfsd-smb` (one per share), and
  `sock_diag(7)` the other end of each of its sockets, as any account.
  - Evidence (gvfs 1.54.4, Samba 4.19, Nautilus 46.4 under Xvfb, all as a plain user, 2026-12-23): in every one of 80
    rounds, a `gio save` between two writes was named and its share kept, with an idle Nautilus window open on the
    share, which then didn't stop the unmount. Nautilus held a pair for as long as it copied a file there, and none
    while idle, with thumbnails on for remote folders too. An app saving to another share of the same server changed
    nothing. eog, gedit, GNOME Text Editor, and Evince held a pair for under half a second, while loading, which the
    retries of a refused unmount outlast. `on_a_real_share_a_saving_app_stops_the_unmount_and_an_idle_one_doesnt`
    repeats the first part.
  - It stays quick: with 16,000 more unix sockets open, finding the pairs took 14 ms on average, 27 ms at most (5 ms and
    27 ms without them; a debug build on four busy cores). Each socket is asked about on its own, ❌ never the whole
    list.
  - Readers count too, as they do under FUSE: the kernel can't tell which way a file is open, and an unmount cuts both
    off. Cmdr's own pairs never count, since it writes to a share through FUSE alone.
  - **A file open for nobody in sight counts too** (`Unseen::Somebody`), and the refusal then names no app: GVFS and the
    kernel say the file is open, whoever has it. The app hides from `/proc` (`PR_SET_DUMPABLE`), hasn't picked its
    socket up yet, or has the file memory-mapped alone. Each was cut off without a word before (a `Gio` and a FUSE
    writer that hid, a socket in an unread message, a mapped file; gvfs 1.54.4, Samba 4.19, 2026-12-23).
    - It's asked again after the walk, so a file closed meanwhile is none.
    - `gvfsd-fuse` has a pair for each file that's open under FUSE, one per path. With no app seen there, only Cmdr's
      own descriptors explain them, so it's somebody unseen when there are more pairs than those. It lets go of each
      when it's closed: none was left after 4,800 random opens, writes, renames, and deletes from four threads. Cmdr
      reading in a loop from four threads looked like somebody else in up to 4% of the looks, which the retries outlast.
    - On a server that stopped answering it keeps the pair for another 40 to 60 s after the file is closed. That refuses
      no more than before: `gio` calls the share busy for exactly as long (`smbd` stopped with `SIGSTOP`, same setup).
      Nobody has the file by then, so that's `Unseen::LettingGo`, and the refusal says to wait a minute, ❌ not to close
      an app. The kernel tells the two apart: `/sys/fs/fuse/connections/<minor>/waiting` counts what `gvfsd-fuse` hasn't
      answered yet. It read 2 for the 40 s the pair stayed after a close, and 0 with a file open for writing or
      memory-mapped alone, the server paused or not (Ubuntu 26.04's gvfs, kernel 7.2, Samba paused, 2026-12-23).
  - A sandboxed app is seen as any other: bubblewrap with a PID, user, network, and mount namespace of its own was
    named, and so was a child that inherited the socket after its parent ended (same setup).
  - GVFS's other processes don't count: `gvfsd-archive` reads its file for as long as the archive is mounted.
  - Whatever can't be asked (no session bus, no `sock_diag`, a silent `gvfsd`) is `Unseen::CouldntTell`: the unmount
    goes on as the desktop's own would, ❌ never a refusal over a guess, and a refusal from `gio` then doesn't claim
    that nobody was there. The bus gets 5 s before an unmount, since a busy machine is slow too and a frozen `gvfsd`
    can't unmount anything anyway (stopped with `SIGSTOP`, `gio` alone ran into `TOOL_TIMEOUT`).
- What the look still can't see: a process that opens a file after it and before the unmount, and one that hides from
  `/proc` with only a folder of the share open.
- ❗ **`gio`'s exit 0 counts only once the folder is gone** from the list, and a list that can't be read (a frozen
  `gvfsd-fuse`) leaves `gio`'s word, which is `gvfsd`'s.
- **A dead server costs 20 s**: GVFS waits that long for it, then unmounts anyway (same setup, `smbd` stopped). With a
  request stuck on it, longer: past `TOOL_TIMEOUT` the answer is `TimedOut`, and the unmount still lands on its own,
  since killing `gio` doesn't cancel it.
- **Both kinds of Disconnect do the same.** One share's runs the teardown (`platform::disconnect_unmounts`). A server's
  (`eject/platform/server_shares.rs`) runs one eject flight per share, all at once, with the busy check, and answers
  which shares stayed and why (`ServerDisconnect::kept`), so the Servers list never says "Disconnected" or "No mounted
  shares" over one that did. macOS and Windows log those instead and answer an empty `kept`.
- A CIFS mount stays with `umount`, which only root may run. A share's Disconnect therefore only drops the direct
  session there, and a server's names it as kept. `umount` exits 32 for a busy mount and a forbidden one alike, so
  `eject/platform/rights.rs` tells them apart by who may unmount: a refusal to anyone but root, on a mount `/etc/fstab`
  gives no `user` option, is `NeedsAdministrator`, which isn't retried and doesn't send anyone to close files.

**An ID the registry no longer knows stays `VolumeNotFound`.** It could be a volume that finished unmounting a moment
ago, or an ID that never existed (an MCP caller's typo), and with no mount root left there's nothing typed to ask, so
answering `Ok` would hand automation a false success. The UI's own controls reach it only in a narrow race, and its copy
("That drive isn't connected any more, so there's nothing to eject") already reads right there.

The MCP `eject` tool wraps `eject::eject` directly (not the command), surfacing `Busy` / non-ejectable as honest tool
errors; see `crates/cmdr-tools/src/actions/DETAILS.md`.

Errors are the typed `EjectError` (`Busy`, `VolumeNotFound`, `NotEjectable`, `NotAnSmbVolume`,
`DeviceDisconnectRefused`, `UnmountRefused`, `HeldBeforeEject`, `TimedOut`, `NotResponding`, `Unexpected`), and it IS
the wire type: `commands::eject` passes it straight through, so nothing is flattened on the way out and the frontend
words each variant from `errors.eject.*` (`src/lib/file-explorer/navigation/DETAILS.md` § "Eject button + row context
menu"). `diskutil`'s own stderr rides in the `detail` field of `UnmountRefused` / `DeviceDisconnectRefused` and goes to
the LOG, never into the toast; who held the drive rides beside it as the typed `HolderScan` (§ "A refusal names who held
the drive"). Returns once teardown is _initiated_ — `volume-unmounted` / `mtp-device-disconnected` fire shortly after
and panes rooted at the volume redirect to root. `disconnect_smb_volume` (in `commands::network`) is the same unmount
for the explicit SMB-disconnect path.

**Why the drive indexer stops before `diskutil unmount` runs.** Unmounting a local volume — especially FAT/exFAT via
macOS's FSKit `msdos` service — while a process still holds it open (an FSEvents watcher or open file handle) can wedge
the FSKit service mid-unmount, which on macOS 26 escalated to a WindowServer watchdog kernel panic (observed
2026-07-15). So `stop_index_then_unmount` above stops a `LocalExternal` volume's index — dropping its FSEvents watcher
and closing its SQLite handles — BEFORE the `diskutil` subprocess runs. The post-unmount
`NSWorkspaceDidUnmountNotification` hook is only cleanup (the volume's already gone), not wedge-prevention. See
`crates/cmdr-index/src/indexing/transports/DETAILS.md` § "Unmount/eject lifecycle (the wedge-safe ordering)" for the
full incident writeup and the ordering guarantee.

## One release, one start

`drive_release/` is the one door for every app-side index stop of a removable drive Cmdr decides on, and every app-side
start of a non-root index. Stops: the eject's pre-stop (`stop_index_blocking`), the DiskArbitration unmount approver's
ask (`crates/cmdr-drives/src/platform/macos/unmount_approver/`, which also sets the unmount-pending flag and resumes
what it stopped), and the `WillUnmount` / `DidUnmount` hooks (`crates/cmdr-drives/src/platform/lifecycle.rs`; BOTH stand
down while the approver is installed, and stand in only for one that couldn't). Starts: `enable_drive_index` and
`rescan_drive_index` (IPC and MCP), the master switch's resume loop in `set_indexing_enabled`, a search's
`Index::read_ground` (`search/ground/plan.rs`), and a renamed drive's restart (`Index::follow_volume_move`,
`crates/cmdr-drives/src/platform/lifecycle.rs`). The user's `disable_drive_index` goes through it too. The boot disk's
launch and FDA starts stay outside, and the gate passes `root` straight through: it never unmounts.

**Why one door.** A `LocalExternal` start has no index instance and no `VolumeHold` through its classification probe (up
to 2 s) and store open, and `Index::start_volume` returns only after `resume_or_scan` and `start_pending_phases`. A stop
landing in that window finds nothing to stop, and the start then stands a watcher up on a drive that's unmounting. Every
stop is one piece of work with its own budget, and every start has to be serialized against all of them. ❌ Never a bare
`Index::start_volume`, `rescan_volume`, `cover`, or `stop_removable_volume` from app code.

**Per volume id**, under one mutex and one condvar: an epoch, at most one ticket (held for a `Start`, a `Disable`, or a
release's `LateStop`), a pending-resume flag, and an unmount-pending flag.

- **`release(ids, deadline, stop, record_late)`** moves every epoch first (the other order lets an unstarted resume slip
  through), waits for a ticket in flight, then runs each volume's `stop` on a thread of its own, concurrently, all
  bounded by the one `deadline` instant. Per volume it answers `NothingToStop`, `Released { was_indexing }` (a
  `LocalExternal` index was there before the stop), or `StillReleasing`, with the epoch it set. ❌ A ticket still in
  flight at the deadline is `StillReleasing`, never `NothingToStop`. A stop still running keeps running detached and
  reports to `record_late`; a volume whose ticket was still in flight gets a late stop that takes the ticket straight
  from the start as it drops, so no waiting start slips in between. A stop that panicked reads as `StillReleasing`. It
  blocks up to `deadline`, the one wait a DA queue may make.
- **`start` / `start_blocking`** take the ticket before the start's first check and drop it when the start call has
  returned, ❌ never at spawn. Every kind waits for a ticket in flight. A person's `UserEnable` / `UserRescan` also
  waits out `unmount_pending` and Cmdr's own eject in flight (`eject::is_ejecting`), bounded by `UNMOUNT_PENDING_WAIT`
  (30 s; the slowest refusal measured took 27.8 s). Past it, or when the drive left the mount table meanwhile, no start
  runs and the command answers `EnableIndexingOutcome::DriveLeaving`. `MasterResume`, `SearchCover`, and `DriveRenamed`
  skip a leaving drive at once, and the search answers without it as for an unmounted drive. Past the wait with only
  another start in flight, the answer is `AnotherStartStillRunning`, which the command returns as its `Err`.
- **`disable`** moves the epoch, waits for a ticket in flight, holds a `Disable` ticket through `Index::disable_volume`,
  and moves the epoch again before letting go: a disable always has the last word over a resume.
- **`resume(candidates, owner)`** (`resume.rs`): a candidate joins a start or resume already under way. Any epoch move
  (a release or a disable) cancels a pending resume, so a newer candidate queues a batch of its own: on a refused
  `unmountDisk`, the second volume's ask releases the first again while the first idle's resume still settles, and
  joining that void batch would lose the resume for good. The rest settle `RESUME_SETTLE` (2 s) on one thread and read
  intent once (`Index::drives_to_resume`, which opens databases, so ❌ never on an ask). Then, per candidate: no ticket,
  no unmount pending, an unchanged epoch, the `ResumeOwner`'s checks (it still owns the record, the volume is listed, no
  other owner is ejecting it), and intent. The record is consumed either way, so a later idle never re-runs a start (a
  stopped first scan would get `force_scan`). The start runs on the Tauri runtime holding the ticket. The macOS unmount
  approver is the one owner that resumes through the gate and the one caller of `set_unmount_pending` /
  `clear_unmount_pending` (`crates/cmdr-drives/src/platform/macos/unmount_approver/callbacks.rs`), which is why
  `resume.rs` carries a `dead_code` expectation naming that platform. The eject's own flight resumes through
  `FlightResume` (`eject/disk_flight.rs`).

**Lock order.** The gate reads `eject::is_ejecting` under its own lock, and an eject flight's `Landing` wakes the gate
only after dropping `IN_FLIGHT`. ❌ Never take the gate's lock while holding `IN_FLIGHT`.

**Residuals.** A start that doesn't come through the gate (the index crate's own `start_again` on `ShuttingDown`) can
restart before the old manager drops, so the waiter answers `StillReleasing` and the eject refuses honestly. The unmount
hooks pre-check the kind (`volume_kind == LocalExternal`), so they don't wait on a start still probing a drive Finder
unmounts. A `statfs` hung past `FS_PROBE_TIMEOUT` is abandoned and can outlive its ticket.

**Tests** (`drive_release/tests.rs`) run the gate on an injected `IndexDoor` (kind, intent, resumed starts, the ejecting
set, presence) and a fake clock moved by hand, with starts and stops the test holds open, so no test waits out a real
deadline.

## Key decisions

**Decision**: DiskArbitration owns the pre-unmount hook; `NSWorkspaceWillUnmountNotification` is only its fallback.
**Why**: the AppKit notification is posted from AppKit's own DA approval callback on the MAIN thread, so the only way to
hold an unmount from there is to block the main thread, which freezes Cmdr and still meets DA's 10 s limit. A dedicated
session on its own queue holds the unmount without touching the main thread, hears about the refusal (idle) so it can
hand the index back, and is asked for every DA-mediated unmount, `hdiutil` and force included. The fallback keeps the
old best-effort behavior for a Mac where the session can't be created. Measured with a throwaway probe on macOS 26.6.2,
2026-09-14, and against the real session on macOS 27.0, 2026-09-16 (§ "The unmount approver").

**Decision**: Use `NSWorkspace` notifications, not an FSEvents watcher on `/Volumes`. **Why**: FSEvents fires when the
kernel writes a directory entry under `/Volumes`, which races the mount: `statfs` on the new mount point still returns
the root filesystem's `fsid` until the OS finishes mounting. Polling `fsid` to settle times out on slow drives behind
USB-C/Thunderbolt docks, and a timeout would filter the volume out until an app restart. `NSWorkspace` notifications are
posted by `diskarbitrationd` after the mount is fully settled and `NSFileManager` metadata is ready, so there's no race,
and they carry the volume URL directly in `userInfo[NSWorkspaceVolumeURLKey]` (no diffing or polling). DiskArbitration
would work too but needs a CFRunLoop scheduled separately from Tokio; `NSWorkspace` rides on the AppKit runloop Tauri
already runs.

**Decision**: a `OnceLock<()>` per OS (`OBSERVER_INSTALLED`, `STARTED`) marks the watcher as started. **Why**:
`start_volume_watcher` must be idempotent, and `OnceLock::set` failing on the second call is the gate.

## Gotchas

**Gotcha**: The watcher registers/unregisters volumes with `VolumeManager` directly (`FromApp::network`'s registry).
**Why**: A mounting volume must be immediately available for file operations. Emitting only a Tauri event and letting
the frontend trigger registration would open a race window where ops fail because the volume isn't registered yet.
Direct registration ensures that by the time the frontend gets `volume-mounted`, the volume is usable.

**Gotcha**: The observer block in `watcher.rs::install_observers` runs on the main thread. **Why**: With `queue: nil`,
AppKit dispatches the block on the thread that posted the notification, and `diskarbitrationd` posts on the main thread,
and the mount and unmount blocks run their `lifecycle.rs` handler inline. Keep both cheap: `register_mount_root` is
microseconds, `try_upgrade_smb_mount` and the app's `volumes_changed` both spawn, and its emit is non-blocking. Don't
add blocking I/O here without moving it onto a background task. The rename block does exactly that: following a rename
derives an id (an NSURL read) and restarts the drive's index (a drain of up to seconds), so it hands
`handle_volume_renamed` a thread of its own (`crates/cmdr-volumes/src/registry/DETAILS.md` § "A renamed drive").

**Gotcha**: `userInfo` is downcast with `Retained::cast_unchecked` to `NSDictionary<NSString, NSURL>`. **Why**: AppKit
documents the values under `NSWorkspaceVolumeURLKey` and, on a rename, `NSWorkspaceVolumeOldURLKey` as `NSURL`s, and
those are the only keys read through the cast (the dictionary also carries localized-name `NSString`s). The unchecked
cast trades a runtime type check for a hard contract on Apple's side. A safer alternative (`cast::<NSDictionary>` plus a
per-value `downcast::<NSURL>`) costs an `isKindOfClass:` call per notification. We lean on the documented contract;
revisit if a future macOS version breaks it.

## Local disk or not (`filesystem_kind.rs`)

`MountFacts::is_network` (the index's walker choice, in `index_provider.rs`) and `path_is_on_network_mount` (a watch's
`WatchCoverage`), both beside the probe in `crates/cmdr-local/src/filesystem_kind.rs`, share one predicate,
`cmdr_fs::filesystem_kind::mount_is_local_disk`, over a single probe (`filesystem_kind::probe_mount_for_path`: `statfs`
on macOS, `/proc/mounts` on Linux) that returns the fs type AND the mount source. A mount is local only if its source is
a block device (`/dev/…`: disks, partitions, attached disk images) or its type is a known local disk type that needn't
have a device source (`zfs`, `overlay`, `tmpfs`, …). Everything else is "network": shares, FUSE, cloud mounts
(`pcloudfs`, rclone and sshfs over `macfuse`/`osxfuse`), and a mount the probe couldn't resolve.

- **Decision: an allowlist of local, not a denylist of network.** Why: a miss in the allowlist walks a local disk with
  the network walker (slower, safe), while a miss in a denylist (`pcloudfs`, a new FSKit type, FUSE-T posing as `nfs`)
  crawls a remote tree at local-walker speed. That's what a pCloud mount did to a search scoped into it.
- **Decision: watch coverage follows the same answer.** A FUSE or cloud mount's other writers never reach FSEvents, so
  `ThisMachineOnly` is the true answer there too.
- **Consequence:** a FUSE mount under `/Volumes` indexes through the network (trait) walker, never the local one.
- ❌ **Don't trust `MNT_LOCAL`**: Xcode's `devicefs` is flagged local.
- ❌ **Don't widen `volumes::is_network_fs_type` instead**: it also picks the volume-ID derivation, so changing it
  re-IDs existing FUSE volumes and orphans their tabs, `lastUsedPaths`, and index DBs.
- Evidence: exFAT, FAT, and HFS+ disk images report `exfat`, `msdos`, and `hfs` from `/dev/diskNs1` sources (verified on
  macOS 26, `hdiutil attach -nobrowse`, 2026-09-30).

## Registration covers the whole mount table

**Decision**: `mount_registration::register_every_mount` registers every row of the kernel's mount table this account
can reach at startup, browsable or not, and it is the only way a mount becomes a registered volume (the mount watcher
and the listing's adoption path go through the same module). What the volume SWITCHER publishes stays a separate,
stricter question that `crates/cmdr-volumes/src/discovery/platform/macos/mounts.rs` answers.

**Why**: path resolution and volume registration were two different answers to "which volumes exist", and resolution's
was bigger. `resolve_path_volume_fast` reads `statfs`, so it mints an ID for any mount; registration took
`get_attached_volumes()`, which required a `/Volumes/` prefix. Every mount elsewhere therefore resolved to an ID nothing
served, and the listing ended in `VolumeError::NotFound` with the pane on a dead end. Users hit it through cloud clients
that mount into the home folder (pCloud's `~/pCloud Drive` is `pcloudfs`, a real mount, and a favorite pointing at it
failed every time), and it was reproducible with any `mount -t hfs` outside `/Volumes`.

The asymmetry is what makes the rule one-directional: registering a mount nothing resolves to costs a HashMap entry,
while skipping one that resolution can name costs the user their folder. So the sweep never filters. It's cheap because
registration is an insert plus the arrival listeners, and `register_if_absent` keeps every incumbent, so it can't
downgrade an upgraded `smb2` session or rename a switcher row (discovery re-registers those with their pretty names
right after).

**The one row the sweep leaves out** is another account's own mount (a second user's cloud or FUSE drive), which this
account can't open, so resolution has no business naming it either. The platform's `registrable_mount_roots` draws that
line, and the mount watcher asks the same question; adoption below still covers the case where `statfs` does answer for
a path inside one. The rule and its evidence: `crates/cmdr-volumes/src/discovery/DETAILS.md` § "Another account's
mounts" (Linux: `crates/cmdr-volumes/src/discovery/platform/linux/DETAILS.md` § "Another account's FUSE mounts").

**Adoption**, the net under the sweep: a listing whose ID nothing serves asks whether the mount under its path derives
exactly that ID, and registers it if so (`adopt_mount_serving`). It covers the two gaps a startup sweep can't: a
filesystem mounted while Cmdr runs that posts no `NSWorkspace` notification (FUSE and NFS-backed cloud drives don't, so
the watcher never hears), and a tab restored before the sweep finishes (discovery runs off the main thread deliberately,
so a resolve can beat it).

❗ The ID equality check is the whole safety argument, and adoption may never be loosened past it. Asking the SAME
funnel what the live mount is called, and requiring the answer to equal the requested ID, means adoption can only ever
confirm what the caller already believed: it can't invent a volume, can't answer for a disconnected phone or a saved
server (those IDs derive from no mount, so they never match and keep their `NotConnected` answer), and can't bind a path
to a drive it isn't on. For the same reason the registration then uses the ID the probe proved rather than re-deriving
it, which would reopen a window for a mount change to bind the path elsewhere.

## The volume wiring

- `index_provider.rs`: the app's `VolumeProvider`, so the index never has to import `VolumeManager`. Its
  `ensure_direct_smb` is `cmdr_network::smb_connect_directly::connect_directly`, with every `UpgradeResult` but
  `Success` read as a refusal. Its presence answer (`mount_identity`, `is_mounted`) reads the non-blocking mount table
  by filesystem identity (`f_fsid` on macOS, `major:minor` from `/proc/self/mountinfo` on Linux), ❌ never by root path:
  a rename moves a mounted drive's root while the drive stays mounted. `index_provider/real_image.rs` pins that on real
  APFS and HFS+ images (`crates/cmdr-index/src/indexing/host/DETAILS.md` § "The volume seam"). `mount_points` hands the
  index the same table, unfiltered (another account's mounts included), which it cuts the boot scan at. Its network
  answer is § "Local disk or not".
- `archive_scratch.rs`: where an archive inside an archive is unpacked (`VolumeHost::scratch`): per instance, one budget
  across every copy (the viewer's kept-copies rule), `.cmdr-nested-*` reaped at startup. A file on its way from one
  folder of a phone to another passes through here too, under a budget of its own: all the disk has free but 1 GiB.
- `backend_settings.rs`: live per-backend knobs.
