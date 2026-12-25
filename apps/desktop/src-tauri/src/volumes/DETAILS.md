# Volumes details

Depth and rationale for the seam and the macOS arm. `CLAUDE.md` holds the must-knows; the Linux arm's detail is
`platform/linux/DETAILS.md`.

## The seam

`platform/mod.rs` pins every fn an arm answers (the locations, the mount a path sits on, the SMB mounts, the mount
table's identity and rows, the live space reading, the watcher's start and stop, and `NETWORK_FS_TYPE`, which the
synthetic `network` volume reports), and `mod.rs` re-exports them, so a caller asks `crate::volumes` and never names an
OS. The model (`LocationInfo`, `LocationCategory`, `SmbMountInfo`, `NetworkMount`, `DEFAULT_VOLUME_ID`) is defined once
for every OS: the frontend reads one shape everywhere, and a field one OS forgets is a compile error, not a drifted
twin. `model.rs` holds it, except the row itself (`LocationInfo`, `LocationCategory`), which it re-exports.

**Decision**: the row lives in `cmdr-fs` (`crates/cmdr-fs/src/volume/location.rs`), with the `FavoriteTarget` it
carries. **Why**: `favorites` decides each favorite's reach from the rows beside it, while discovery reads `favorites`.
With the row in the app, one of the two would use the other in a circle.

**Decision**: `model.rs` is a leaf, and the seam takes the watcher's start and stop from each arm's `watcher` module,
❌ never through the arm's root. **Why**: the watchers announce through `volume_broadcast`, which lists through
`volume_listing`, which reads the model and the arm root. A model in `mod.rs` beside the seam's re-exports, or a watcher
re-exported by the arm root, closes that into a module cycle (`desktop-rust-module-cycles`).

`local_volume_id_for_path` answers which local volume a path lies on, from the path alone, for a command handed a path
without its volume (`commands/rename.rs`, `commands/file_system/path_checks.rs`): macOS and Linux have one local root
volume, so every path answers `DEFAULT_VOLUME_ID`, exactly what those commands hard-coded. On Windows each drive and UNC
share is its own volume, so it answers that drive's id (§ "Windows: a volume per drive").

What only one OS has stays in its arm, re-exported under a positive gate: on macOS, disk images, whole-disk units, the
unmount approver, and the readers eject and the SMB paths use; on Linux, the GVFS dirname parser the mount helper reads.

**Decision**: one command module, `commands/volumes.rs`, for every OS, over the seam.
**Why**: a file existing only to be a registration target reads like an OS implementation and invites someone to put
OS behavior in it, which then has to be kept in step with its twin by hand. The pair of hand-maintained command modules
this replaced had drifted: both Linux `list_volumes` and `get_volume_space` ran their blocking work straight on the
async thread with no deadline, so one wedged CIFS mount or a stuck `gvfsd-fuse` held the IPC handler for as long as the
kernel did, while macOS had wrapped both in `blocking_with_timeout_flag` for months.

The shared `confirm_archive_boundary` call in `resolve_path_to_volume` is NOT one of those fixes, despite looking like
one. macOS needs it because `statfs` fails outright on `…/bundle.zip/docs/readme.txt`; Linux's `get_mount_point` is a
longest-prefix match over `/proc/mounts` that never fails, so Linux already resolved such a path to the containing
drive (verified by running the macOS test against the pre-merge Linux module in the Docker lane, where it passed). It's
shared so the contract is explicit: a stat-based fast path added later would otherwise silently start answering `None`
for archive-inner paths.

### Mount text is native

The mount table, NSWorkspace's notifications, GVFS's folder, and the `LocationInfo` rows built from them carry a mount
point as a `String` in the OS's own spelling. `os_mount_path` (`crates/cmdr-fs/src/app_path/mount_text.rs`, re-exported here) is its one crossing to a `Path` (the
registry's OS-event entry points, `mount_registration`, the eject chain, the startup sweep in `file_system/mod.rs`):
named so the native reading stays greppable until discovery carries `PathBuf`s from where it reads them. ❌ Never app text: a stored favorite crosses through
`Favorite::native_path` (`from_literal_store`, then `to_native`), wire text at `crate::wire_path::native`.

## Windows: a volume per drive

Every drive letter, folder-only mount, and mapped share is its own volume (plan D1), keyed by the disk's identity (plan
D8, `docs/specs/windows-port-plan.md`): the system drive is `root`, a local drive or folder mount keys on its volume
GUID, a mapped drive and its UNC spelling on `(server, 445, share)`, a `subst` drive on its path. The ladder and the
drive table's pure rules (`covering_drive`, `display_name`, `is_volume_root`) are `cmdr_fs::volume::windows_volume_ids`,
tested on every OS.

**Decision/Why: the id is the disk's identity, the root only its address** (David, 2026-11-18), the rule macOS and
Linux already run. Identity-keyed state (the drive index, favorites, `lastUsedPaths`, the operation log's volume) then
follows the disk, and Windows reuses and reshuffles drive letters far more than macOS reuses `/Volumes` names. A saved
last root per volume (`location/last_roots.rs`) lets a restored tab or an undo find the disk after a letter swap.
Rejected: the root path as the id (a letter swap hands one disk's index, favorites, and rollbacks to the other, and one
share gets three volumes: `Z:`, its UNC spelling, and Cmdr's own SMB session); the GUID with the letter as display only
(fights D1, which puts the letter in every app path, and has no answer for UNC shares); and path ids with a GUID keying
only the index (fixes the cheapest store and leaves every store holding user intent on the letter).

- **One local volume, one root** (`is_volume_root`): its drive letter, else its shortest folder mount. A folder where a
  lettered volume is mounted AGAIN (`mountvol C:\x\dmount` for `D:`'s GUID) is no row and no root: it's a folder of the
  drive holding it, and a path below it resolves to that drive. **Decision/Why (#1385):** as a second root of `D:`'s
  id, a path below the folder resolved to the `D:/`-rooted volume while its text sat on `C:`, so the pane dropped the
  listing as foreign, kept the old folder in its tab, and the transfer dialog offered it; the switcher also showed a
  second `D:` row with `D:`'s id. Explorer reads the same way: This PC lists `build (D:)` once, and the folder mount
  shows as a folder (with a drive icon) of `C:`, its address bar staying `C:\…\dmount\…` below it. What still knows
  it's a mount: the write engine's guards (`cmdr_local::mounts::list` keeps every folder mount), and a local move into or
  out of it renames or copies by the volume GUIDs the two paths reach (`is_same_filesystem`), never by volume id. The transfer pre-flight asks space of the
  destination folder (`get_space_info_at`, `crates/cmdr-local/DETAILS.md` § "Local volume space"), so it's the mounted
  volume's; the pane's readout too: the space poller keys a pane by the mount under its folder (`apps/desktop/src-tauri/src/space_poller/disk_key.rs`, #1392). The drive index doesn't walk into
  the folder: a mount point is a name-surrogate reparse point, so `std` reads it as a link and the walker lists it as
  one (`cmdr_local::platform::reparse`).

- **The drive table** (`platform/windows/drives.rs::enumerate`): the letters and folder mounts from the mount table the
  write engine's guards read too (`cmdr_local::mounts::list`: `GetLogicalDriveStringsW` and the `FindFirstVolumeW`
  sweep), then per letter `GetDriveTypeW`, the GUID (`GetVolumeNameForVolumeMountPointW`, also each folder mount's key),
  the `subst` target (`QueryDosDeviceW`), a mapped drive's share (`WNetGetConnectionW`, the redirector's own table, no
  server round trip), and for a local drive only `GetVolumeInformationW` (label, filesystem, read-only). What each call
  answers on Windows 10 22H2 sits in that file's header, with its evidence anchor.
- **Favorites** (`platform/windows/mod.rs::favorite_location`): one row per stored favorite, the macOS and Linux twin,
  at its STORED path (`fav-<id>`). Stat'd only on a fixed, `subst`, or RAM drive (a share, a disc, or a path no drive
  holds is left to the reach pass). **Why (#1489)**: the arm once listed a hardcoded `home\Desktop` / `Documents` /
  `Downloads` plus a "Home" row, so a Desktop moved to `D:` listed at its old `C:` path, missed the special-folder
  table, and drew a plain folder.
- **Row icons** (`platform/windows/drive_icons.rs`): filled in `list_locations` only. Only the system drive shows the
  Shell's icon (bounded wait), every other drive its kind's stock icon with no call to it. Which kind
  gets which, and why: `src/icons/DETAILS.md` § "Asking Windows for the pixels" (Drive icons).
- **When it's read**: at startup (`register_every_mount` through `registrable_mount_roots`), on every switcher refresh
  (`list_locations` reads it fresh), when a path names a root the cached table (2 s) doesn't hold, and whenever the
  drive watcher hears a drive come or go (next section).
- **Alias roots**: `registrable_mount_roots` lists a mapped drive's root (`Z:/`) AND its UNC spelling
  (`//server/share/`). Both derive one id, so the registry's double-mount rule records the UNC one as a fallback root of
  the same volume, and the switcher publishes one row (the mapped drive, `canonical_root`'s shortest root).
  `resolve_path_volume_fast` answers a UNC path with the alias row: the same id, rooted at the spelling the path uses,
  so a pane on `//server/share/x` stays consistent with its root. A share nobody mapped answers as an `smb-` volume of
  its own. The row publishes its aliases as `LocationInfo::alias_roots` (`windows_volume_ids::alias_roots_of`: the UNC
  root and any second letter), so the frontend homes a typed `\\server\share\x` on `Z:`'s row with no IPC (#1391).
  ❌ A folder where a lettered volume is mounted again is never an alias (it's a folder of the drive holding it, above).
- **Two letters on one share or one folder of it** (`net use V: …` and `net use W: …` to the same place) are one id, so
  `windows_volume_ids::with_aliases` keeps the first letter by name as the row and makes the other an alias too, the
  UNC root listed once (#1495): one row per id, and `W:/x` still resolves to a row rooted at `W:/`. In the registry `W:/`
  is a fallback root of `V:/`'s volume, like the UNC root, in whichever order they registered
  (`volume_registry/DETAILS.md` § "A mapped letter serves its share"). Its leave is gone at once (`sort_leaving` probes and keeps
  only a UNC alias), and `V:/` leaving promotes `W:/`, which the next read lists as the row (same root and id, so no
  arrival).
- **A drive mapped to a folder below a share** (`net use W: \\server\share\sub`) is a volume of its own, keyed on the
  folder too (`cmdr_fs::volume::smb_folder_volume_id`), with no alias root, and named the way Explorer's This PC names
  it: `sub (\\server\share) (W:)` (`cmdr_fs::volume::windows_volume_ids::mapped_drive`). **Decision/Why (#1481):** keyed
  on the share, `W:/` and a pane's `//server/share/` were two roots of one id, so `W:/x` (the folder's `x`) and the
  share's `x` crossed: the row published the share's root, a navigation to `W:/…` kept the share's volume, and the
  switcher named the whole share. A UNC path into that folder stays the share's own volume.
- **What a mapped share doesn't get yet**: no `SmbMountInfo` (the SMB-mount readers answer nothing), so nothing
  upgrades it to a direct session; its index and mount class come from the generic local paths. Nothing indexes it
  uninvited, as on macOS, where a share waits for its owner's enable; `list_volumes` and `cmdr://state` read each
  Windows row's index status by its id, ❌ never by path, which routed a letter the registry hadn't adopted to `root`
  (#1481, `tools/resources/volumes.rs::index_statuses`). Its row's `fs_type` is
  `NETWORK_FS_TYPE` (`smbfs`), which is exactly what the Windows `is_smb_fs_type` / `is_network_fs_type` answer for,
  so `cmdr://state` and `list_volumes` read it as `kind: smb` and a drive as `kind: local`.
- **`supports_trash`** is `cmdr_local::recycle_bin`'s answer for the row's root (a fixed disk with a volume GUID and its
  bin on), the same one the volume's `has_trash` and the Recycle Bin's refusal read, so the delete dialog never offers a
  bin the trash then refuses (#1332). A share's row says no with no call to it.
- **Names** read like Explorer's This PC (`build (D:)`, `D:` with no label, `media (\\server) (Z:)`); words around
  them are the frontend's. An empty optical drive or card reader lists nothing until media is in.
- **A path that moved roots** (a stick back on another letter) follows its disk through `location/last_roots.rs`: the
  tab restore and the undo planner rebase a recorded path onto the volume's live root. A share at a letter or UNC root
  always does, however many it has: its id names the share (`volume_registry/DETAILS.md` § "A mapped letter serves its
  share").
  - **Decision/Why: only an id that is provably one disk rebases.** An id the registry ever saw at two roots at once
    (`VolumeManager::has_shared_identity`: a `dd` clone, a double mount, a btrfs subvolume or bind mount) is
    marked shared in `volume-roots.json` for good and never rebases: an undo then acts
    on the stored path or refuses, as before the rebase existed. Without it, a clone plugged in alone could take the
    undo meant for its twin, since a block clone also carries the same size, mtime, and inode.
  - **Decision/Why: a restored tab waits for the startup sweep.** `live_volume_path` answers at once for a registered
    id, else waits up to 5 s for `volume-init` (`apps/desktop/src-tauri/src/file_system/discovery.rs`) and then answers `notReady`, and the tab
    keeps its stored id and path, unreachable. Asking before the sweep, the old letter's new disk would answer the path
    and re-key the tab for good.
  - The arrival listener only notes a root in memory; the `volume-roots` thread writes the file, debounced 2 s, pruned
    to 256 volumes seen within a year (a shared one kept longest).

## Windows: drive arrival and removal

`platform/windows/watcher/` (task 39a): a drive arriving or leaving reaches the volume list, the panes, and the index by
subscription, and Windows' "Safely remove" goes through while Cmdr shows the drive. `platform_startup/platform/windows.rs`
starts it. Nothing did until #1481, and no lint said so. Now a seam fn nothing calls warns on every OS, because its pin
isn't a use (`docs/guides/platform-seams.md` § The shape), and
`apps/desktop/src-tauri/src/platform_startup/seams_test.rs` pins each install-at-startup call in its OS's file.

- **Shape.** A `drive-events` thread owns a hidden top-level window (`window.rs`); a `drive-events-worker` thread does
  every read (`worker.rs`). The window reads nothing from a drive (a dead network drive would hang the procedure, and
  Windows' broadcast with it): each signal becomes a job. Arrival and removal signals settle 250 ms into ONE re-read of
  the drive table, diffed by `(root, id)` (`cmdr_fs::volume::windows_device_change::diff_drives`), and each root that
  left or arrived goes to the SHARED lifecycle (`platform/lifecycle.rs`, the handlers macOS feeds): registration, the
  index stop on removal, `volume-mounted` / `volume-unmounted`, a fresh volume list. The panes' fallback and the
  running operations' "drive went away" wording come from there and from `cmdr_fs::os_error` (a pulled drive's handles
  answer `ERROR_DEVICE_NOT_CONNECTED`, `ERROR_FILE_INVALID`, `ERROR_DEV_NOT_EXIST`, `ERROR_NO_MEDIA_IN_DRIVE`, or
  `ERROR_DEVICE_REMOVED`, all `NoDevice` / `DeviceNotConfigured`, so `DeviceDisconnected`).
  - **Decision/Why: a hidden top-level window, ❌ not a message-only one (`HWND_MESSAGE`).** Message-only windows get no
    broadcasts, and `DBT_DEVTYP_VOLUME` and `WM_SETTINGCHANGE` are broadcasts (learn.microsoft.com "Window Features §
    Message-Only Windows", read 2026-11-25). `CM_Register_Notification` was the plan's pick, but it reports device
    interfaces with no drive letter yet assigned, and still needs a handle for the removal query; the window covers
    both with documented, letter-bearing messages.
  - **Decision/Why: the arm root never names `lifecycle`.** Only each arm's `watcher` does: `lifecycle` reaches the
    arm root (`volume_id_for_mount`) and `volume_broadcast`, which lists through `volume_listing` back into the arm
    root, so an arm-root `use` closes a module cycle (`module-cycles`).
  - **Decision/Why: every signal ends in a re-read of the table, ❌ never acting on a message's letters.** The sources
    overlap and none is complete (next list), a letter can be reused by another disk, and an unreadable table
    (`enumerate_listed` answers `None`) keeps the drives as they were, ❌ never "every drive gone".
- **Which source covers which case** (docs read 2026-11-25; the `subst` and `net use` cases are also Windows CI cells,
  `a_subst_drive_arriving_and_leaving_reaches_the_watcher` and `a_drive_mapped_to_a_folder_arrives_and_leaves_as_its_own_share`,
  the rest are on the real-Windows checklist below):
  - **USB stick, external disk, mounted VHD or ISO, card reader's card, optical media**: `WM_DEVICECHANGE`
    `DBT_DEVICEARRIVAL` / `DBT_DEVICEREMOVECOMPLETE` with `DBT_DEVTYP_VOLUME`, broadcast with the letters in
    `dbcv_unitmask`; a card or disc in a drive that stays carries `DBTF_MEDIA` (learn.microsoft.com
    `DEV_BROADCAST_VOLUME`, `DBT_DEVICEARRIVAL`). Media messages come only for drives with a soft eject.
  - **Mapped network drive** (`net use`, Explorer's "Map network drive"): `net use W: …` and `net use W: /delete` in a
    console of the same sign-in DO raise the volume broadcast, `DBT_DEVICEARRIVAL` / `DBT_DEVICEREMOVECOMPLETE` with
    `DBTF_NET`, under 0.3 s after the command, so the row comes and goes and a pane on it falls back with no refresh;
    the Shell's `SHCNE_DRIVEADD` (`0x100`) follows about 5 s later and `SHCNE_DRIVEREMOVED` (`0x80`) right after
    (verified on Windows 10 22H2, Mami, debug build of `63cea1bd89` plus #1481's fix, the watcher's own log, 2026-11-25).
    The `DEV_BROADCAST_VOLUME` remarks read as if network commands didn't broadcast; they do. A mapping lives in its
    sign-in's logon session, so one made from another session (an SSH shell, an elevated token) is no drive of Cmdr's.
  - **`subst` drive**: `DefineDosDevice` broadcasts `WM_SETTINGCHANGE` unless told not to
    (`DDD_NO_BROADCAST_SYSTEM`, learn.microsoft.com `DefineDosDeviceW`), which the window re-reads on. The arrival and
    removal both reach the watcher within about 0.6 s (`a_subst_drive_arriving_and_leaving_reaches_the_watcher`,
    hosted Windows runner, PR #1463, 2026-11-25); which message carried them isn't recorded.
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
    (`file_system::watcher::release::hold_drive`: nothing under it re-arms, a Cmdr write's quiet timer included); then
    it answers `TRUE`. A handle still open past the wait makes Windows refuse the removal honestly ("in use").
  - **Decision/Why: one let-go per drive at a time.** A removal can bring a query AND a lock, and a refusal can bring a
    `DBT_DEVICEQUERYREMOVEFAILED` AND a `GUID_IO_VOLUME_UNLOCK`. A second let-go only notes the lock, and a take-back
    with nothing let go does nothing: a second release would move the drive's epoch (the resume then refuses as
    `EpochMoved`), and a second hold re-marked the watches under a newer generation the first take-back skipped.
  - `DBT_DEVICEQUERYREMOVEFAILED`, `GUID_IO_VOLUME_LOCK_FAILED`, `GUID_IO_VOLUME_UNLOCK`: the handle reopens, every
    let-go watch on the drive re-arms and re-reads (`take_back_drive`), and an index the query stopped resumes through
    the gate (`DriveRelease::resume`, the worker as `ResumeOwner`), which still checks intent and presence. After a
    lock it rescans instead (`Index::rescan_volume` through the gate): a format or `chkdsk /f` rewrote the drive under
    the same id.
  - `DBT_DEVICEREMOVEPENDING` / `DBT_DEVICEREMOVECOMPLETE` on the handle: the handle closes, the registration ends, the
    drive stops being held, and the table is re-read. The unmount-pending flag lifts only when the drive leaves the
    table (and the registry), so no index start lands in between.
  - An unreadable table is read once more after 2 s (a pull can leave the mount table briefly unreadable, and no
    later signal is due); a second failure waits for the next signal.
  - The watch's end joins each thread for 2 s at most: the worker can be mid-read of a dead mapped drive or in an
    index stop, and quit must never hang on it.
  - The Shell registration is `SHCNRF_ShellLevel` only, with no recursive entry: drive and media notices are the
    Shell's own, and an interrupt-level registration would have the Shell watch the file system in Cmdr's process, a
    handle no let-go closes.
  - Proved on the Windows lane by `a_removal_query_lets_go_of_the_drive_and_a_refusal_takes_it_back` (the query sent
    through the window as Windows sends it; NTFS refuses to rename a folder above an open handle, so the rename going
    through proves both handles closed, and the refusal after the pane's watch stops proves the root handle came
    back), plus the two-let-go and two-take-back cells. The query from Windows itself needs a real removable device.
- **A whole-share letter leaving keeps its share** (#1492): when `net use W: \\server\share` goes, its UNC alias
  `//server/share/` leaves the table too, but while the share answers a stat (2 s at most, on a thread of its own) the
  worker announces no leave for it and adopts it again first (`windows_device_change::sort_leaving`), so `W:/`'s leave
  promotes the share's root and a pane on `//server/share/…` stays. A share that doesn't answer leaves with its letter.
  The `volume-unmounted` event then names only `W:/` (no id: the volume lives on), so the frontend moves only panes
  under it (`file-explorer/navigation/DETAILS.md`, the eject section).
- **A share dropping isn't a drive leaving**: `ERROR_DEV_NOT_EXIST` on a mapped drive or UNC path is the link going away
  (`OsErrorClass::of_io_at`, the transfer engine's retry and outage wait), and on a local drive the drive leaving.
- **Cmdr's own eject** (task 39b, `file_system/volume/DETAILS.md` § "Windows: the drive flight") lets go through this
  worker too (`Job::EjectLetGo`): its handle, the listing watches, and an unmount pending, but not the index, which the
  eject stopped itself. ❗ That let-go is the EJECT's (`LetGo::by_eject`): a refusal, a failed lock, or a lock's end
  Windows sends meanwhile doesn't take it back, since the eject's own lock attempt would then meet the reopened handle;
  only the eject's take-back (`Job::EjectTakeBack`) or the drive leaving ends it. A removal query its request brings is a
  second let-go and only notes. The worker's `QueryOwner` skips a resume while Cmdr's eject is in flight
  (`is_ejected_by_another_owner` reads `eject::is_ejecting`): the eject hands its index back itself. Proved on the
  Windows lane by `an_ejects_let_go_outlasts_windows_refusal_and_its_own_take_back_restores_it`.
- **Which rows offer Eject** (`platform/windows/storage.rs`): `cmdr_fs::volume::windows_eject::eject_route` over the
  drive kind and the storage bus `IOCTL_STORAGE_QUERY_PROPERTY` reports (opened with no access rights: no media I/O).
  ❗ Each volume is probed ONCE, off-thread, at the worker's baseline and on each arrival (`probe_soon`), and both
  outcomes are cached by volume id: a device that refuses the query (Storage Spaces, a half-dead stick) or stalls its
  open costs a listing path nothing, since `drive_row` and `resolve_path_volume_fast` read the cache alone. A probe that
  turns a drive ejectable (a USB disk) refreshes the list. Only the eject probes inline (`route_now`), on its blocking
  thread under its deadline. The row's `is_ejectable` and the eject's `eject_target` ask the same question. A mapped
  drive offers none: its share isn't an `SmbVolume` here (no session, no `connectionState`), and un-mapping a person's
  drive letter is a stronger act than macOS's unmount of a share; it waits for the SMB mounts task.
- **Real-Windows checklist** (a USB stick, not yet run): plug in, the stick's row appears with no refresh; open it in a
  pane, "Safely remove" from the tray succeeds and the pane falls back with the removal wording; plug in and turn on
  indexing, "Safely remove" still succeeds (log: "Letting go of … for its removal"); copy a big file onto it and
  "Safely remove" mid-copy: Windows says it's in use, and the pane and index come back (log: "Taking … back"); pull it
  mid-copy: the copy ends with "the drive went away" wording, no hang; mount and eject an ISO from
  Explorer; insert and remove an SD card in a reader; with Cmdr open and both panes elsewhere (no pane on the stick),
  "Safely remove" succeeds; format the stick from Explorer with it indexed: the index rescans afterwards (log:
  "Rescanning … after its lock").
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
     there. Close that app, then try again."), the stick stays, its pane keeps working and refreshes on a change, and the
     index comes back (log: "stayed, so they get their index back"). Close the program and eject again: it goes.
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

## Location categories

`LocationCategory` variants:

- **Favorite**: user-editable, from the `favorites/` store.
- **MainVolume**: root volume at `/`.
- **AttachedVolume**: a mount with a switcher row that no cloud provider serves (see "Which mounts get a row").
- **CloudDrive**: iCloud at `~/Library/Mobile Documents/…`, providers at `~/Library/CloudStorage/`, and a mount a cloud
  provider's own filesystem serves (`is_cloud_mount`).
- **Network**: SFTP and WebDAV places, from the servers arm below. (The synthetic `Servers` row carries it too, but
  that row is minted in `location/path_volume.rs`, not by this module.)
- **MobileDevice**: MTP and ADB storages, appended by `device_volumes.rs`.

Provider identity lives in `cmdr_fs::cloud_provider`, not here: `CloudProvider::from_cloud_storage_dir` maps
`~/Library/CloudStorage/` dir prefixes to a typed provider (Dropbox, GoogleDrive→Google Drive, OneDrive personal or
work, Box, pCloud, else `Other` carrying the first `-`-segment), and `locate` resolves a path to its drive plus that
drive's root. **A drive is one ACCOUNT** (`CloudDrive`): `OneDrive-Personal` and `OneDrive-<organization>`, or two
`GoogleDrive-<email>` folders, are two rows with two IDs and names like `OneDrive (<organization>)`. They once shared
their provider's ID and collapsed into one row. `cloud_drive_folders` and `match_cloud_drive_root` here are thin adapters
over it, so the switcher and the file context menu can't drift on who owns a path. The file context menu needs the same answer plus what each provider can
DO (`supports_eviction`), which is why the enum sits in `file_system/` rather than in `crate::volumes`.

## Case sensitivity

Every row carries `case_sensitive`: whether names on it tell `Test_user_1` from `test_user_1`, which the frontend's path comparisons
follow (`apps/desktop/src/lib/path/DETAILS.md` § "Case sensitivity is the volume's"). It's the volume's property, ❌
never inferred from the OS by a caller, and no row asks the mount: a `pathconf(_PC_CASE_SENSITIVE)` or a probe file is a
call on the mount, which can hang on a dead share (§ Hung mounts). So each answer is a stated default:

- A local disk answers its arm's pinned `LOCAL_DISK_CASE_SENSITIVE`: `false` on macOS (APFS and HFS+ fold case by
  default; a case-sensitive APFS volume reads wrong, the one known gap), `true` on Linux (ext4, Btrfs, XFS; a CIFS mount
  too, since the kernel client compares exactly unless mounted `nocase`), `false` on Windows (NTFS, ReFS, FAT, exFAT).
  The macOS arm gives every row this answer, network mounts included, since it can't tell them apart without a call.
- A GVFS SMB share, a saved share, and the `smb://` network row: `SMB_SHARE_CASE_SENSITIVE` (`false`; Windows servers
  and Samba's default fold case).
- An MTP or ADB storage: `DEVICE_STORAGE_CASE_SENSITIVE` (`false`; FAT and exFAT cards, Android's shared storage).
- A server place (SFTP, WebDAV, S3, NFS): `SERVER_PLACE_CASE_SENSITIVE` (`true`).

## Which mounts get a row

**Decision**: `is_user_facing_mount` admits a mount when the OS doesn't mark it `MNT_DONTBROWSE`, or when
`provider_for_mount` recognizes who serves it (path pattern or fs type: `pcloudfs`, `macfuse` / `osxfuse`,
`/Volumes/pCloudDrive`, `/Volumes/veracrypt*`, `~/.CMVolumes`), wherever it's mounted. It still drops the boot volume (which has its own row), a dot-prefixed mount, anything
under `~/Library/CloudStorage` (the cloud arm publishes those, and a second row would be a duplicate), and another
account's own mount, recognized provider or not (§ "Another account's mounts").

**Why the flag**: `MNT_DONTBROWSE` is the same bit Finder reads to decide what belongs in its sidebar, so it separates
drives from plumbing without this module naming a single system path. Measured on a stock macOS 27 machine: `/dev`,
`/System/Volumes/{VM,Preboot,Update,xarts,iSCPreboot,Hardware,Data}`, the autofs `home` trigger, and `/Volumes/Recovery`
all carry it; `/` and a mounted SMB share don't. The `/Volumes/` prefix test it replaces got this wrong in both
directions: it let `/Volumes/Recovery` through (only a name check saved it) and hid every drive mounted anywhere else.

**Why the provider clause**: a cloud client or FUSE layer may mark its mount unbrowsable and add its own Finder sidebar
shortcut instead, and the flag alone would hide that drive. It's an allowlist of mounts we positively recognize, so it
fails closed: a new system mount stays out without anyone naming it. Nobody has confirmed a real client that does this
(pCloud 4.3.1 was installed on the test Mac with its mount never approved, so there was nothing to inspect, 2026-09-21);
the clause is a precaution, and costs nothing if no provider ever needs it.

**Why not "anything inside `$HOME`"**: that was the rule, on the premise that no system mount lives there. Xcode breaks
it: CoreDevice's `DeviceFS` is an FSKit mount at `~/Library/Developer/CoreDevice/DeviceFS`, fs type `devicefs`, flagged
`nobrowse`, holding only a `.VolumeIcon.icns` and reporting a synthetic 1.10 TB with no BSD disk behind it, so it
showed as a phantom "Devices" drive (verified on macOS 27.0 26A428 with Xcode 27.0, via `mount`, `df`, and
`diskutil info`, 2026-09-21). Unknown: whether it changes shape once an iPhone is attached; it's excluded either way.

**Two questions, one detection**: admission asks `provider.is_some()`; the CLOUD-or-VOLUMES group and the index
affordances ask `is_cloud_storage()` (`is_cloud_mount`). A VeraCrypt or plain macFUSE mount is recognized but isn't
cloud storage, so it gets a row in VOLUMES. Gating admission on `is_cloud_storage()` would drop it; a test pins the
split. The one family where this arm could overlap the cloud arm is iCloud Drive's folder: a mount exactly there shares
the cloud arm's path, and `list_locations` dedupes on path.

**What this does NOT decide**: whether a path can be OPENED. The volume registry sweeps every mount this account can
reach regardless (`file_system/volume/DETAILS.md` § "Registration covers the whole mount table"); a mount dropped here
is still navigable, it just has no row of its own. The one mount the registry skips too is another account's own, next.

## Another account's mounts

**Decision**: a mount is another account's own, and hidden, when its mount-table row says someone else mounted it
(`f_owner` is neither this process's uid nor 0), it isn't a disk (`f_mntfromname` doesn't start with `/dev/`), and it
isn't a network filesystem (`is_network_fs_type`). `mount_is_private_to_another_user` in `mounts.rs` is the one
rule; `MountedBy` is the owner as a type.

**Why**: on a Mac with two accounts that both run pCloud, the kernel table lists both `pCloud Drive` mounts, one per
home folder, and Cmdr gave each a row. The other account's drive can't be opened from this one: its icon lookups
answered `No such file or directory`, the row showed as unavailable, and picking it dropped the pane in the home
folder (reported against 0.48.0). Nothing in discovery looked at who owned a mount.

**What each consumer of the mount table does with such a mount**:

- **The switcher** (`get_attached_volumes`, through `is_user_facing_mount`): no row, so also no local enrichment (NSURL,
  icon, DiskArbitration) against it, and no space poll, since the poller only watches what a pane shows.
- **The registry sweep** (`registrable_mount_roots`): not registered.
- **The mount watcher** (`handle_volume_mounted`, asking `is_private_to_another_user`): no registration, no
  `volume-mounted`, no refresh. An unmount can't be asked about (the row is gone), and finds nothing to remove.
- **The index** (`mount_rows`): STILL listed. The boot scan cuts at every mount inside the boot tree, and it has to
  stop at one it can't enter as well. ❌ Never point the index at `registrable_mount_roots`.
- **Table facts** (`is_mount_point`, `mount_identity_at`, `has_mount_identity`, `mount_sources`, `smb_mounts`):
  unfiltered. They answer what the kernel lists, and the rule excludes disks and network mounts anyway.
- **Adoption** (`mount_registration::adopt_mount_serving`): untouched, so a path inside such a mount that `statfs` does
  answer for still gets its volume on first listing, and the pane shows the real refusal.

**Why the disk exception**: a drive plugged in, or an image attached, while someone else was logged in is "mounted by"
them, and every account can still use it. `/Volumes/Amp`, mounted from `/dev/disk5s1`, carries the mounting user's uid
with a `drwxr-xr-x` root (verified on macOS 27.0 26A428, a C probe printing `f_owner` per `getmntinfo` row, 2026-09-30).

**Why root's mounts stay**: `f_owner` 0 is every system mount, and a FUSE daemon running as root mounts for everyone.

**Why the row and no access probe**: a probe is a syscall per mount that can hang on a dead share (§ "Hung mounts"),
and the drive this rule exists for answered an ambiguous "not there" instead of a refusal. `f_owner` rides in the same
`getfsstat(MNT_NOWAIT)` snapshot as everything else, at no syscall. It's what `mount` prints as "mounted by <name>",
for exactly the rows whose owner isn't 0 (verified with the same probe beside `mount`'s output, 2026-09-30).

**Why network mounts are left alone**: whether another account's SMB, NFS, WebDAV, or AFP mount is usable from this one
is unverified, and hiding a share someone can reach is worse than showing one they can't. The test Mac has one account,
so nothing could be tried from a second. What's known: an SMB mount's root is `drwx------` and owned by the mounting
user (`/Volumes/testshare`, macOS 27.0, `stat`, 2026-09-30), which suggests another account can't enter it. To widen the
rule, mount a share as one account, fast-user-switch, and list it from the other; if it refuses, drop the
`is_network_fs_type` clause and its test. ❗ `is_network_fs_type` also picks the volume-ID derivation and which mounts
skip blocking enrichment: this rule only reads it.

Linux has the same rule for FUSE, read off the mount options: `platform/linux/DETAILS.md` § "Another account's FUSE
mounts".

## Cloud drives become volumes

A cloud drive's folder is no mount, so neither the sweep over the mount table nor the mount watcher ever sees one, and
its ID needs a registration of its own (`cloud_drives.rs`). A provider's own MOUNT (`is_cloud_mount`) is a mount like any
other and stays with `mount_registration`.

**Decision**: every discovery registers what it found (`volume_listing::discover_local`, and `volume-init` at launch,
through the one `register_found`).
**Why**: the switcher and the path resolver look at the folders each time, so a drive set up while Cmdr ran had a row and
an ID, and everything on it answered "not found" until a restart (#2072). Registering where the rows come from means the
switcher can't list a drive that doesn't open. It runs on discovery's own blocking thread, before the rows are enriched
from the registry, and a discovery that lands past its deadline still registers.

**❗ Nothing retires a cloud drive that a discovery doesn't list.** Discovery also comes back short or empty when a read
fails or the Full Disk Access question is open, and retiring would take a live drive from under a running copy. A drive
that did leave keeps an entry whose root is gone, so opening it says the folder isn't there.

**Adoption** is the net under that, for a drive somebody reaches before a discovery does (an agent's tool, a restored tab,
a start on a stale ID). `adopt_serving` answers the listing (`host_wiring/listing/volumes.rs`: the ID and the path must
both be the drive's), `adopt` answers the write engine, which asks by ID alone
(`OperationVolumes::adopt_unregistered`). Both look the drive up among `cloud_drive_folders()`, which lists folders and
reads no icon, and register it only when a folder there derives exactly the requested ID, for the reason
`mount_registration::adopt_mount_serving` gives. An ID of another scheme costs nothing, and while the Full Disk Access
question is open nothing is read or adopted.

**The watch** (`cloud_watch.rs`) is how a drive's row turns up, or goes, by itself: on macOS, a change among the folders
in `~/Library/CloudStorage` asks for `volumes-changed`, whose discovery registers what's new.

- **It decides by looking, ❌ not by reading events.** Each burst (300 ms) lists the folder again and only a different set
  of drives counts. The watch is non-recursive, but a sync client also touches its own folder's metadata, and a provider's
  folder exists before its extension is switched on, while reads on it still fail. A folder that can't be listed changes
  nothing.
- **It waits for the Full Disk Access answer**, as every read of that folder does, so `keep_watching` runs once the gate is
  known at launch and again when it opens (`start_indexing_after_fda_decision`). Its first look only takes note: that path
  must not refresh the volume list on its own.
- **`~/Library/CloudStorage` doesn't exist until a first provider makes it**, and there's nothing to watch before that. The
  main window gaining focus tries again, which setting a provider up ends with, and the drives found then count as new.
  ❌ No polling, and ❌ no watch on `~/Library`, which churns all day.
- iCloud Drive isn't in that folder, so switching it on turns up with the next discovery.
- Linux and Windows name no such folder (`cloud_storage_folder`), so nothing arms there.

## Location IDs (two cross-file sync points)

The boot volume is `root` (`DEFAULT_VOLUME_ID`). A cloud drive's ID is `CloudDrive::volume_id`: the provider's literal ID
for iCloud Drive, an account-less folder, and personal OneDrive, which saved state names, else
`cmdr_fs::volume::cloud_account_volume_id` over the `~/Library/CloudStorage/<provider>-<account>` folder name. Two things
in `cmdr-fs`'s `volume/friendly_error/`, which builds on every OS, mirror `cloud_provider.rs`:
`empty_root.rs` matches the `cloud-icloud` literal (a test in each file pins the text), and `enrich_with_provider`'s
provider list must stay in sync with `CloudProvider`'s.

Every ID is minted by `cmdr_fs::volume::ids` (below).

## `list_locations()`

Aggregates all `LocationCategory` entries in order (favorites first) and deduplicates through
`cmdr_fs::volume::published_locations::dedupe_locations`, shared with the Linux arm: the first row per ID, and the
first volume row per path.

**Decision: a favorite never claims its path.** A favorite is a `fav-<uuid>` shortcut into a volume, not a volume, so
it dedupes on ID only. **Why**: favorites are gathered first, so a favorite at `/` used to take the path slot and drop
the "Macintosh HD" row. The pane's chip then read "Volume", and every favorite on the boot disk resolved to `root`, a
volume missing from the list, so none of them opened (#349). The same held for a favorite at a drive's mount root or a
cloud drive's folder. The consequence: a favorite and a volume can share a path, so a frontend lookup by path must skip
favorites (`pane-volume.ts::volumeMountedAt`).

Inside this listing, `LocationCategory::Network` comes only from the servers arm below: an OS-mounted SMB share is an
`AttachedVolume` under `/Volumes/`, and the OS-level `/Network` browseable location has no sidebar entry.

### The servers arm

`server_volumes::append_server_volumes` folds into `volume_listing::complete` between the device providers and
enrichment: one row per SFTP or WebDAV place the app knows, registered or merely saved (state `Saved`, the greyed row
with the hollow dot). `category: Network`, `fs_type: "sftp"` / `"webdav"`, `is_ejectable: false` (a server has nothing
to unplug; its control says Disconnect), `supports_trash: false`, `pinned: Some(_)`, and `landing_path`: the saved start
folder as an app path, or `None` when the place lands at its root (no start folder, or one the root no longer holds). A
pane picking a `saved` place goes straight to that landing: `apps/desktop/src/lib/file-explorer/navigation/DETAILS.md` §
`path-navigation.ts`.

❗ **A `saved` row and the volume it becomes share ONE id**, minted by `cmdr_fs::volume::sftp_volume_id` /
`webdav_volume_id`, the same ids the registry keys on. That identity is what makes a tab restorable: a tab stores
`(volumeId, path)`, the switcher shows the same id greyed, and activating either dials the same saved entry.

❗ **The pin filters the SWITCHER, not this list.** A volume id with no row is one the app denies exists, and Enter on
a Servers row, a restored tab, a favorite inside a server, and the pane's own lookup all reach for a row by id. So every
place gets a row carrying its own `pinned`, and `pinned` is `None` on every row the cap was never about (a local disk,
a favorite, a mounted SMB share). Where the cap is applied and what the switcher does with it:
`apps/desktop/src/lib/file-explorer/navigation/DETAILS.md` § "The three-things rule, and which side enforces it".

❗ **A registered volume nothing has saved still gets a row.** `forget_server` drops the saved entry without dropping
the session, and a live volume with no row is one a pane can sit on while the switcher denies it exists; the row then
takes its name and root from the volume itself.

❗ **Cached state only, ❌ never the wire**: the listing runs on every `volumes-changed`, so a probe here would turn a
refresh into a round of network traffic. The device-provider seam is deliberately NOT reused;
`crates/cmdr-sftp/DETAILS.md` says why: it lists things that appear and leave on their own.

### Enrichment has two twins

`smb.rs::enrich_from_volume_registry` is the only place a `LocationInfo` learns anything from the `VolumeManager`, and
`platform/linux/smb.rs` carries the twin. Both copy `capabilities()` and `connection_state()`; only the macOS one adds
the `OsMount` fallback, because that fallback is a `mount_smbfs` the Linux build never performs. ❗ A field filled on one
twin and not the other is a pane whose buttons differ by OS, which is exactly what the Docker E2E lane would have hit
with a registered SFTP volume greying out under Linux while it stayed live on a Mac. Each twin has a cell for that.

### One volume ID publishes one mount root

**Decision**: `get_attached_volumes` collapses mounts that share a volume ID
(`cmdr_fs::volume::canonical_root::collapse_by_volume_id`), keeping the SHORTEST path and breaking ties
lexicographically. `list_locations` then dedupes on ID as well as path (favorites on ID only; see above).

The collapse lives in `cmdr-fs` rather than here because it's a pure list transform over `(volume id, mount root)`
pairs, and Linux needs the identical rule (`platform/linux/DETAILS.md`): bind mounts and container mounts make "one ID,
several roots" routine there. `LocationInfo` implements `MountRootCandidate` there, and each platform keeps its own
ID derivation. A second copy would rot independently, which is the whole reason the two enumerations
share this one.

**Why**: a volume ID is identity, and one filesystem can legitimately be mounted twice: macOS mounts the same SMB share
at `/Volumes/testshare` and `/Volumes/testshare-1`, and both derive the same ID (a share keys on `(server, port, share)`; a
local disk on its filesystem UUID). Deduplicating on path alone let both survive under one ID, and everything
downstream keys on the ID:

- `file_system::register_discovered_volumes` registered both, so the registry ended up rooted at whichever mount
  registered last. A pane restoring a saved `/Volumes/testshare/…` path then hit a backend rooted at `/Volumes/testshare-1` and
  the listing failed.
- The frontend builds keyed lists from the volume list, and duplicate keys throw during render (Svelte
  `each_key_duplicate`), which took the transfer dialog down with it.

The shortest path wins because macOS suffixes the LATER mount, so the shortest is the original: the root every saved
path, favorite, and index row already refers to. The choice is pure and order-independent, so discovery order can't
decide identity. Registration keeps the incumbent on a conflict too (`volume_registry/DETAILS.md` § "Key
decisions"), so no single source has to get this right alone.

**A dropped mount that provably names the survivor's own folder becomes its alias root** (`LocationInfo::alias_roots`,
#1391). On macOS that's an SMB mount at the same share folder (`mounts.rs::collapse_with_alias_roots` feeds the anchor,
`SmbMountInfo::subpath`, as `MountRootCandidate::content_anchor`), so `/Volumes/testshare-1` rides on the
`/Volumes/testshare` row and the frontend homes a path below it on the share. A mount at another folder of the share,
and every non-SMB double mount (whose anchor nobody reads), stays alias-free: rebasing would name another folder. Linux
keeps the trait's default (`None`, no aliases), since a bind mount of a subfolder carries its disk's id.

**Publishing one location is not the same as forgetting the others.** The registry keeps every mount root that carries
an ID and promotes a survivor when the active one dies, so the shortest-path rule here is the tie-break among live
roots rather than a permanent binding: `volume_registry/DETAILS.md` § "A volume ID owns a set of mount roots". This
collapse stays purely about what the switcher SHOWS, and it still runs without touching any mount.

## Hung mounts

**The problem.** A network mount (SMB, NFS, …) can wedge so that every metadata syscall on it blocks in the kernel for
30s–forever (uninterruptible: even `SIGKILL` won't land until the mount is force-unmounted). Volume discovery is riddled
with such syscalls, and a single dead mount used to take the whole app down at launch: `init_volume_manager` ran
`get_attached_volumes` synchronously on the main thread (inside the Tauri `setup` closure), and NSFileManager's
`mountedVolumeURLsIncludingResourceValuesForKeys` `getattrlist`s every mount to build the URL array. On a wedged
`/Volumes/testshare` the main thread stuck in `__getattrlist` for 90s+ and the webview never recovered (its startup IPC piled
up behind the frozen process). The MCP `cmdr://state` resource hit the same wall through `list_locations`: reads took a
flat ~30s (one smbfs kernel timeout). (Incident: live NAS QA, 2026-07-13.)

**The fix, in layers.**

1. **Non-blocking enumeration.** `get_attached_volumes` enumerates via `getfsstat(MNT_NOWAIT)` (`enumerate_mounts`), not
   NSFileManager. `MNT_NOWAIT` returns the kernel's cached mount table (mount point, fs type, `MNT_RDONLY` flag, and the
   `f_mntfromname` SMB source) without ever round-tripping to a filesystem, so a wedged mount can't stall it: this is
   the difference between `df -n` and plain `df`. `getfsstat` was verified non-blocking on the exact wedged NAS state
   from the incident. Because fs type and read-only come straight from the snapshot, three former per-volume `statfs`
   calls (`get_fs_type`, `read_only_from_statfs`, `get_smb_mount_info`) are gone from this path. The provider check
   (`is_cloud_provider_mount`) takes the snapshot's fs type for the same reason: it once re-read it with a `statfs` on
   every mount no path pattern matched, SMB and NFS shares included. That hang was reasoned from the code, not
   reproduced against a wedged mount.
2. **Skip blocking enrichment for network mounts.** `build_attached_location` runs the blocking NSURL / NSWorkspace /
   DiskArbitration enrichment (`resolve_local`) ONLY for local mounts. Network mounts (`is_network_fs_type`) derive
   everything from the getfsstat snapshot: id/name from `f_mntfromname` (SMB → "share on server"), `is_ejectable = true`
   without asking (a share ejects by unmounting, like Finder's eject; `file_system/volume/DETAILS.md` § "Eject"), no icon,
   never a disk image. So a dead network mount contributes its entry and never blocks discovery of the healthy volumes
   beside it.
3. **Off-main + timeout-guarded callers.** `init_volume_manager` registers root synchronously (cheap, `/` never hangs)
   and spawns attached/cloud discovery on the `volume-init` helper thread, then re-emits `volumes-changed`. Every caller
   of `list_locations` is wrapped in a ~2s `spawn_blocking` timeout: `volume_listing::discover_local` is the only door
   for the `volumes-changed` push and the `list_volumes` IPC, and it has no unbounded path; the MCP
   `snapshot_volumes` guards its own. So the remaining unguarded blocking path inside `list_locations`
   (`get_cloud_drives`, which still `statfs`/icons per item and would hang on a cloud folder that lives on a wedged
   mount) degrades to a bounded 2s partial result instead of an infinite stall. `get_main_volume` builds root directly
   from `/`, never enumerating.
4. **Favorites never touch a network path.** `list_locations` reads ONE `getfsstat` snapshot and hands it to both
   `attached_volumes_in` and `get_favorites`. Per favorite, the containing mount's fs type comes from that snapshot
   (`mounts::mount_under`, lexical); a folder under a network mount, or a `scheme://` path, gets no `exists()`, no
   `statfs`, and no NSWorkspace icon (`favorites/target.rs::on_disk`). Only a folder on a local disk is stat'd, and it
   gets its icon only when it's there. No favorite is filtered out: a missing one publishes its row for the reach pass to
   word (`favorites/DETAILS.md` § The read side).
5. **A timed-out listing publishes the LAST GOOD one.** `volume_broadcast` keeps the most recent successful
   `list_locations` and re-emits it (still flagged `timed_out`) when a later one misses the deadline. Publishing the
   empty list beside that flag told the frontend "you have no volumes", and since the picker's refresh button re-ran the
   same listing into the same timeout, nothing the user could do brought them back. Rationale and the staleness bound:
   `apps/desktop/src-tauri/src/volume_broadcast/round.rs` § `LocalSnapshot`. A discovery that STARTED before the one already applied can't roll
   the snapshot back, since overlapping rounds are the norm while a mount hangs.
6. **Server rows never wait on local discovery.** Every `volumes-changed` round races discovery against
   `PROVISIONAL_AFTER` (100 ms). A healthy listing wins and the round emits once. A slow one makes the round emit the
   cached local part beside fresh server, device, and registry rows with `discovery_pending: true`, then emit again
   when discovery lands or times out. Before this, one hung mount (a Tailscale SMB share) held the whole list, server
   rows included, for the full 2 s, so a server re-added with a new folder kept its old folder in the switcher (same
   id: host + port + user) and opening it said "Path not found". A mutex orders the events, so one composed from an
   older snapshot never lands after a newer one. Consumers treat `discovery_pending` like `timed_out` for
   retire-by-absence, and the volume store settles a retry only on a non-pending event. `apps/desktop/src-tauri/src/volume_broadcast/round.rs` §
   `Broadcaster::round`.

A pane LISTING a folder on a hung mount is the other half: it says the volume isn't answering after 8 s, keeps waiting
and retrying, and caps the threads the mount can pin. `crates/cmdr-listing/DETAILS.md` § "Stalled listings".

Note that the 2s deadline fires for reasons other than a hung mount: `list_locations` runs on the shared blocking pool,
so a subsystem that saturates the pool starves it just as effectively (`commands/CLAUDE.md` § `BlockingBudget`).

**Follow-up.** `get_cloud_drives` still does unguarded per-item `statfs`/icon; a cloud folder on a hung mount makes
`list_locations` time out (2s), so that listing carries no fresh volumes at all and the broadcast falls back to the last
good set. Fully fixing "one dead mount never hides the others" here needs per-item timeouts for it, tracked separately.

## The mount watcher: observer and handlers

`watcher.rs` is only the `NSWorkspace` observer plumbing: it installs the blocks and pulls the volume path out of each
notification. `lifecycle.rs` holds what each event means (registration, index stop or follow, SMB upgrade, the
`volume-mounted` / `volume-unmounted` events), including the rename handler, which falls back to unmount + mount. The
dependency runs one way, observer to handlers.

- `APP_HANDLE: OnceLock<AppHandle>` (`lifecycle.rs`): app handle the handlers emit through. `start_volume_watcher` sets
  it via `set_app_handle`, and a second set failing is the idempotency gate.
- `OBSERVER_INSTALLED: OnceLock<()>` (`watcher.rs`): idempotency gate for the observer install.

The observer `RcBlock` closures aren't kept in our own static; `addObserverForName:object:queue:usingBlock:` retains the
block for the lifetime of the registration, and we never remove the observer. Same pattern as
`file_system/open_with.rs`. `DualPaneExplorer` uses the `volume-unmounted` event (carrying the volume path) to redirect
panes off ejected volumes.

## Volume space

The space reading (`get_volume_space`, the live readout's memo, and the NSURL resource readers behind them) is the local
backend's: `crates/cmdr-local/DETAILS.md` § "Local volume space". `mod.rs` re-exports `get_volume_space`, the same
reading on every OS; the seam's `live_volume_space` is the polling readout's (the memoized NSURL figure on macOS, the
plain reading on Linux and Windows). The poller reads it for a mount inside a volume (`mount:<root>`), which no `Volume`
answers for, so an arm answering `None` leaves the pane blank below a folder mount (#1392).
`get_volume_space_at_nearest_folder` asks the native folder it found as a `Path`: re-reading it as app text fails on
Windows (`C:\x` is no app path).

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
   unmounting under a live FSEvents watcher can wedge FSKit (`file_system/volume/DETAILS.md` § "Eject").

**The shared deadline** (`ask.rs`). DA times each callback from when it QUEUED it (10 s, `DAQueue.c:178-180`), not from
when the client runs it, and a session runs its callbacks one at a time. So an ask starting while an earlier ask's
window is still open may have been queued inside it, and joins that chain: its deadline is `chain_start +
APPROVAL_STOP_BUDGET` (7 s), leaving 3 s for the client's wake-up, the asks queued behind the stop, and scheduling under
load, while still covering an index shutdown's 5 s live-loop drain. **Time-based, ❌ never gap-based**: a queue that
stalls between two asks would otherwise start a new chain and hand a queued ask a budget its DA timer has already spent.
An ask with no time left answers without waiting, approving only a disk with no index, no ticket in flight, and no busy
write op, and leaving its stop to a detached thread.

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

❗ **A pull can only stop what was recorded while the drive was still mounted**, since a disk that's gone can't be looked
up in the mount table. So a Cmdr volume is noted from every callback that carries a volume path — a disk appearing, and
each ask's own group — and an `Appeared` voids a disk's DECISIONS, never its volume map. Residual: a drive mounted
before the session installs is known only from DA's appeared burst at registration, which races volume discovery; and
"overran the window" is measured as the ask's OWN runtime, so an ask that joined a chain and answered inside 10 s can
still have overrun DA's timer, which started when DA queued it. The eject approval itself is always answered at once.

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
of both partitions, a dissent refuses a non-force unmount, a forced detach ignores that dissent (`hdiutil detach -force` then; `diskutil eject force` since 2026-11-03, #849), and a person's
enable issued during an ask never lands an index on the drive that's leaving. A repo open on the drive with its pack
mapped lets go during the ask, so a plain `diskutil unmount` goes through (Darwin 27.0.0, 2026-10-19); the test host
releases through a real `GitPortal` set on `FakeHost::git`. ❗ A running Cmdr is asked about the lane's images too: they
attach `-nobrowse`, which only keeps them out of the switcher, and the registry takes every mount (§ "Which mounts get a
row"). So that Cmdr's own approver answers each lane unmount alongside the test's, and it must approve a volume it has
no work on (step 7).

## Key decisions

**Decision**: DiskArbitration owns the pre-unmount hook; `NSWorkspaceWillUnmountNotification` is only its fallback.
**Why**: the AppKit notification is posted from AppKit's own DA approval callback on the MAIN thread, so the only way to
hold an unmount from there is to block the main thread, which freezes Cmdr and still meets DA's 10 s limit. A dedicated
session on its own queue holds the unmount without touching the main thread, hears about the refusal (idle) so it can
hand the index back, and is asked for every DA-mediated unmount, `hdiutil` and force included. The fallback keeps the
old best-effort behavior for a Mac where the session can't be created. Measured with a throwaway probe on macOS 26.6.2,
2026-09-14, and against the real session on macOS 27.0, 2026-09-16 (§ "The unmount approver").

**Decision**: Detect mounted disk images (`.dmg`) via DiskArbitration's `DADeviceModel`, set on
`LocationInfo::is_disk_image` (see `disk_image.rs`).
**Why**: Disk images are transient install-style mounts, so the UI suppresses their index affordances and free-space
bars (the frontend reads `isDiskImage`). The reliable signal is DiskArbitration: `DADeviceModel == "Disk Image"` for any
`hdiutil`-attached image (verified on macOS 15.5, 2026-06-27). Read-only is NOT a usable proxy: a writable APFS `.dmg`
reports `mount_is_read_only == false`, and conversely a locked SD card is read-only but not an image, so the two flags
are independent. `fs_type`/`f_mntfromname` don't disambiguate either (a `.dmg` can be APFS/HFS and present a normal
`/dev/diskNsM` source). The DA call is synchronous (no run loop) and cheap next to the per-volume NSURL/icon work, but it
resolves the volume path, so callers gate it to local (non-SMB) mounts to keep a hung network mount from stalling it.
Both `get_attached_volumes` (the switcher list) and `resolve_path_volume_fast` (highlight + transfer-source) set the flag
so they can't drift.

**Decision**: A local volume is ejectable when its media is ejectable (`NSURLVolumeIsEjectableKey`) OR macOS places its
disk on an external bus (`NSURLVolumeIsInternalKey == false`). One rule, `nsurl::offers_eject`, reached by both
`get_attached_volumes` and `resolve_path_volume_fast` through `nsurl::is_volume_ejectable`.
**Why**: the media flag alone means "this media ejects from its drive under software control", which a disk image and
most USB drives answer yes and an external disk macOS sees as FIXED answers no: a user's Thunderbolt/USB SSD (a SanDisk
PRO-G40) showed no eject button in v0.48.0 while a mounted `.dmg` beside it did (reported 2026-09-29; the per-key
values for that drive are inferred, not read off it). The two callers must agree because the switcher's button reads
the first and the eject command re-checks through the second, so a drift shows a button the command then refuses.
Three limits are deliberate:

- ❗ Only an explicit "not internal" counts. A disk macOS gives no answer for stays without a button.
- An internal volume with fixed media (a second APFS volume, an internal data disk) offers none, although Finder does:
  Cmdr can't mount it back, and its eject takes the whole physical disk, which there is the boot disk.
- The boot volume never ejects, even on a Mac booted from an external disk. Network mounts are never asked: they're
  ejectable as they stand (an eject unmounts them), and the lookup can hang on a dead one (§ "Hung mounts"). For the
  same reason `eject::mark_shared_disks` skips them: a share sits on no disk.

**Decision**: Populate `mount_is_read_only` for attached volumes from the `statfs` `MNT_RDONLY` flag (`read_only_from_statfs`).
**Why**: It powers the 🔒 indicator and the copy/move write guard for ANY read-only mount (a read-only `.dmg`, a locked
SD card, an optical disc), not just MTP locked storage. The frontend guard machinery (`file-operation-commands.ts`,
`transfer-entry.ts`) already keys on `mountIsReadOnly`, so populating the flag activates it with no frontend change; backend
`validate_destination_writable` (via `libc::access`) is the second line of defense.

**Decision**: A volume ID is derived from the volume's IDENTITY, never from the shape of its mount path, and every ID is
built by one funnel (`cmdr_fs::volume::ids`; `ids.rs` here picks the constructor).
**Why**: A volume ID keys the index DB, `lastUsedPaths`, tab `volumeId` fields, the `VolumeManager` registry, and
therefore operation routing. Deriving it by DELETING characters (strip everything outside `[a-z0-9-]`, then lowercase)
is a many-to-one map, so it hands two volumes one identity: `/Volumes/My Disk` and `/Volumes/My_Disk` both became
`volumesmydisk`, and a NAS's `Public` share and a Docker container's `public` share both became `volumespublic`. The
collision cross-contaminates every per-volume store, and the user-visible bug was a wrong-case path leaking from a
stale `lastUsedPaths` entry into `SmbVolume::list_directory`, where the case-sensitive `strip_prefix` against
`mount_path` failed and the smb2 path was built as `Volumes\Public` (relative under the share root), producing
`STATUS_OBJECT_PATH_NOT_FOUND` from Samba. Reads and destructive operations landing on the wrong disk is the same bug
with worse consequences.

Three properties make that unreachable rather than unlikely:

1. **Injective encoding.** Every derived ID is `{scheme}-{slug}-{digest}`, where the digest is 64 bits of BLAKE3 over
   the length-prefixed, scheme-separated canonical tuple. The slug is lossy and cosmetic (so a data dir stays
   eyeballable); nothing may key off it. Length-prefixing is what stops `("test", "nasshare")` and `("testnas",
   "share")` hashing the same bytes. Cryptographic rather than a fast hash because volume names are user-controlled, so
   a *chosen* collision has to be out of reach too. The bounded length matters: these are filename components
   (`index-{id}.db`).
2. **The best available identity source, per kind.** SMB keys on `(server, port, share)` with server and share
   lowercased (DNS hostnames and SMB share names are both case-insensitive, so that's canonicalization, not loss); MTP
   on the device serial; a local volume on its filesystem UUID; anything else on its mount path. `volume_id_for` is the
   single rule, shared by `get_attached_volumes` and `resolve_path_volume_fast` so they can't disagree about one
   volume.
3. **A loud registry.** `VolumeManager::register` warns when one ID would cover two different `root()`s. Not
   reachable from a derived ID, but a byte-for-byte volume clone reports the same UUID as its original, and so does a
   filesystem mounted twice; both are genuinely ambiguous, and neither may be silent.

**Decision**: A local volume's ID keys on its filesystem UUID (`NSURLVolumeUUIDStringKey`), not on its mount point.
**Why**: The mount point isn't stable. Plug a disk in while `/Volumes/Backup` is taken and macOS mounts it at
`/Volumes/Backup 1`; rename a volume and it moves too. A path-keyed ID therefore orphaned that volume's index and saved
paths and forced a full rescan, for the same physical disk. The UUID is read through `LocalVolumeMeta`, the existing
"blocking, local mounts only" seam, so the NSURL round-trip never happens for a network mount (it hangs on a dead one,
which is the whole point of § "Hung mounts"). A volume without a UUID (tmpfs, most FUSE mounts) falls back to its path.
`NSURLVolumeUUIDStringKey` is stringly-typed, and a typo would silently return `None` forever while every volume
quietly fell back to a path ID, so `nsurl::tests::the_boot_volume_reports_a_uuid` pins that the key still resolves
(verified on macOS 26.5.2, `getResourceValue:forKey:`, 2026-08-10).

The unmount path can't use any of this: it goes through `VolumeManager::remove_root` (root-keyed, like
`find_by_root`), because neither statfs nor NSURL recovers a gone mount's identity. When that unregisters the volume, the
watcher hands its id to `network::os_mount_notice::forget_unmounted_volume` (the Linux watcher does the same), so a
server whose slow-connection notice named this share can speak again after a remount (`network/DETAILS.md` § "Telling
the user about a kernel-mount fallback").

**Decision**: Index databases keyed by an ID from the retired scheme are deleted at launch (the reclaim half of
`Index::start_root_at_launch`, driven by `is_legacy_volume_id`), rather than migrated.
**Why**: They're disposable caches, so the cost of dropping one is a rescan, while the cost of a mis-targeted rename is
a corrupt index. Nothing can mint a legacy ID any more, so nothing will ever open these files again; left alone they'd
sit in the data dir until the LRU cap happened to reach them, which for a user under the cap is never. Persisted tab
IDs need no migration at all: `pane/initialization.ts` already re-resolves every tab's volume from its path at startup
precisely because a stored ID can go stale.

**Decision**: Gate launch-time icon fetches on the FDA decision (`crate::fda_gate::is_fda_pending_runtime()`).
**Why**: `NSWorkspace.iconForFile:` resolution touches LaunchServices and several adjacent TCC services beyond the input
path. On a fresh prod install with FDA off, calling it for `/Applications`, `~/Desktop`, `~/Documents`, `~/Downloads`,
the iCloud root, and per-provider cloud-storage paths stacked 5-10 macOS native permission popups (MediaLibrary,
AppData, Desktop, Documents, Downloads, …) on top of the in-app FDA modal, exactly the onboarding flood the modal is
meant to replace. Returning `icon: None` from `get_icon_for_path()` while the gate is pending eliminates the class; the
frontend falls back to a generic folder icon, so the sidebar still shows favorite/volume entries (just generic for the
few seconds before the user decides). See `commands/indexing.rs::start_indexing_after_fda_decision` for the gate-clear +
re-emit on the deny path; the allow path requires a restart, so re-entering `setup()` sets the gate to `false` via the
OS probe. The gate's frontend half is `apps/desktop/src/lib/onboarding/CLAUDE.md`.

**Decision**: Use `NSWorkspace` notifications, not an FSEvents watcher on `/Volumes`.
**Why**: FSEvents fires when the kernel writes a directory entry under `/Volumes`, which races the mount: `statfs` on the
new mount point still returns the root filesystem's `fsid` until the OS finishes mounting. Polling `fsid` to settle
times out on slow drives behind USB-C/Thunderbolt docks, and a timeout would filter the volume out until an app
restart. `NSWorkspace` notifications are posted by `diskarbitrationd` after the mount is fully settled and
`NSFileManager` metadata is ready, so there's no race, and they carry the volume URL directly in
`userInfo[NSWorkspaceVolumeURLKey]` (no diffing or polling). DiskArbitration would work too but needs a CFRunLoop
scheduled separately from Tokio; `NSWorkspace` rides on the AppKit runloop Tauri already runs.

**Decision**: Use `OnceLock` for `APP_HANDLE` and `OBSERVER_INSTALLED`.
**Why**: `start_volume_watcher` must be idempotent; `OnceLock::set` failing on the second call is the gate. `LazyLock`
would initialize eagerly, which doesn't work because the `AppHandle` isn't available at static-init time.

**Decision**: Use `NSURLVolumeAvailableCapacityForImportantUsageKey` with fallback to `NSURLVolumeAvailableCapacityKey`.
**Why**: The "ForImportantUsage" key accounts for purgeable space (iCloud, APFS snapshots), matching what Finder shows.
The plain key reports only physically free blocks, misleadingly low on APFS volumes with purgeable data. The fallback
handles older macOS versions lacking the key.

**Decision**: `supports_trash` defaults to `true` for unknown filesystem types.
**Why**: Optimistic default. Most local filesystems support trash; the exceptions (network mounts, FAT-family) are
explicitly listed. If an unknown fs type doesn't support trash, the op fails gracefully at trash time, better than
pessimistically disabling trash for a filesystem that supports it.

**Decision**: Use `libc::statfs` for filesystem type detection, not `NSURLVolumeLocalizedFormatDescriptionKey`.
**Why**: The NSURL key returns a locale-dependent human string ("APFS (Case-sensitive)"). `statfs.f_fstypename` returns
a stable machine identifier ("apfs", "smbfs", "nfs") that matches against the known network/non-trash list.

**Decision**: Every `statfs` name field is read through `fs_type::statfs_string` (UTF-8, lossy), never
`c as u8 as char`.
**Why**: `f_mntonname` and `f_mntfromname` hold real paths, so the latin-1 read turned a mount at `/Volumes/公開` into
`/Volumes/å¬é`. The mangled path then failed its own `statfs`, `get_smb_mount_info` returned `None`, and the share
published as an unknown volume under a `path-volumes-å-é-…` id instead of its `smb-…` one (verified against
`smb-consumer-unicode` on macOS 15.5, 2026-08-22). Lossy rather than strict, because a mount label is whatever bytes
the volume carries and a replacement character beats losing the mount.

## SMB mount sources are percent-escaped

macOS's SMB stack only speaks URLs: `mount_smbfs //guest@localhost/café` is rejected outright ("URL parsing failed"),
and a mount of that share records `//guest:@localhost:11484/caf%C3%A9` in `f_mntfromname`. `parse_smb_mount_source`
percent-DECODES server, share, and username on the way out (`decode_mount_field`), so everything downstream compares
and hashes the name the server actually advertises.

Left escaped, the mounted `café` never equals the advertised `café`: `mount.rs::find_mount_path_for_share` reports a
live mount as missing (so the app re-mounts a share it already has), and `smb_volume_id` derives one id from the share
list and a different one from `statfs` for the same mount. Both halves are caught by
`smb_integration_mount_non_ascii_share`, which mounts `café` for real and then asserts BOTH that
`find_mount_path_for_share` finds it and that `resolve_path_volume_fast` derives the `(server, port, share)` id from
that live mount. A `%` that isn't a valid escape is a character in a name, so a decode failure keeps the source text
rather than dropping the mount.

The authority half (`user:password@host:port`, with a bracketed IPv6 host) goes through
`cmdr_fs::volume::smb_mount_source::split_authority`, shared with the Linux twin: a guest mount records its empty
password (`//guest:@…`), which must never ride along in the username, and an IPv6 host comes back unbracketed with its
port (`//guest:@[::1]:18445/public` → `::1`, 18445). The rules: `crates/cmdr-fs/DETAILS.md`.

The escaping half lives with the mount: `network/mount.rs::build_smb_mount_url`.

## A mount can sit inside its share

A share name is ONE path segment: it's what goes to TreeConnect, so it can never carry a separator. A mount source with
more segments than that (`//test_user_13@example.com/SYSVOL/example.com`) names a DIRECTORY inside the share, and
`parse_smb_mount_source` splits it accordingly into `share` plus `SmbMountInfo::subpath` (`None` at the share root,
never `Some("")`, which would make the downstream join prepend a `/`).

macOS produces this shape on its own: it follows a DFS referral by making a SECOND mount underneath the namespace root,
so `smb://example.com/SYSVOL` leaves `/Volumes/SYSVOL/example.com` live beside `/Volumes/SYSVOL`. A subdirectory mount
(`mount_smbfs //server/share/sub`) is the same shape asked for deliberately, and Linux's `mount -t cifs` records it the
same way, which is why `platform/linux/smb.rs` parses identically.

Swallowing the whole tail into `share` sent `SYSVOL/example.com` to TreeConnect, which no server has a share for:
`STATUS_BAD_NETWORK_NAME`, so the share stayed on the slow kernel mount and the user was warned about a share already
connected directly one level up (reported as ERR-48RZX).

**Decoding happens per SEGMENT, after the split.** Each segment is escaped on its own
(§ "SMB mount sources are percent-escaped"), so decoding the tail as one string would turn a `%2F` inside a directory
name into a separator that was never in the path.

**A mount anchored inside a share is the SAME volume as the share.** `volume_id_for` keys on `(server, port, share)`
and ignores the subpath, so the nested mount and the namespace root collapse to one ID, one session, one index, and one
set of saved paths, and the redundant upgrade attempt short-circuits as already-direct. What the backend then does with
the anchor (both path directions, and how a promotion between mount roots resolves one): `crates/cmdr-smb/DETAILS.md`
§ "A mount anchored inside the share".

## Gotchas

**Gotcha**: `VolumeInfo` is a type alias for `LocationInfo`, not a separate type.
**Why**: The frontend sends/receives `VolumeInfo`, but locations also cover favorites and cloud drives. The alias keeps
IPC compatibility without a frontend migration.

**Gotcha**: The watcher registers/unregisters volumes with `VolumeManager` directly (tight coupling to
`volume_registry::get_volume_manager()`).
**Why**: A mounting volume must be immediately available for file operations. Emitting only a Tauri event and letting the
frontend trigger registration would open a race window where ops fail because the volume isn't registered yet. Direct
registration ensures that by the time the frontend gets `volume-mounted`, the volume is usable.

**Gotcha**: `get_main_volume`, `get_attached_volumes`, and `nsurl_volume_space` wrap their bodies in
`objc2::rc::autoreleasepool`.
**Why**: Called from `spawn_blocking` threads. Without a pool, the per-call `NSFileManager`/`NSURL`/`NSString`/`NSNumber`
objects accumulate in a default pool that's never drained, leaking memory over hours.

**Gotcha**: The observer block in `watcher.rs::install_observers` runs on the main thread.
**Why**: With `queue: nil`, AppKit dispatches the block on the thread that posted the notification, and
`diskarbitrationd` posts on the main thread, and the mount and unmount blocks run their `lifecycle.rs` handler inline.
Keep both cheap: `register_mount_root` is microseconds,
`try_upgrade_smb_mount` and `emit_volumes_changed` both `tauri::async_runtime::spawn`, and `app.emit` is non-blocking.
Don't add blocking I/O here without moving it onto a background task. The rename block does exactly that: following a
rename derives an id (an NSURL read) and restarts the drive's index (a drain of up to seconds), so it hands
`handle_volume_renamed` a thread of its own (`volume_registry/DETAILS.md` § "A renamed drive").

**Gotcha**: `userInfo` is downcast with `Retained::cast_unchecked` to `NSDictionary<NSString, NSURL>`.
**Why**: AppKit documents the values under `NSWorkspaceVolumeURLKey` and, on a rename, `NSWorkspaceVolumeOldURLKey` as
`NSURL`s, and those are the only keys read through the cast (the dictionary also carries localized-name `NSString`s). The unchecked cast trades a runtime
type check for a hard contract on Apple's side. A safer alternative (`cast::<NSDictionary>` plus a per-value
`downcast::<NSURL>`) costs an `isKindOfClass:` call per notification. We lean on the documented contract; revisit if a
future macOS version breaks it.

## Dependencies

- External: `dirs`, `objc2`, `objc2_foundation`, `objc2_app_kit` (`NSWorkspace`), `block2` (`RcBlock`).
- Internal: `crate::volume_registry::get_volume_manager`, `crate::file_system::volume::LocalPosixVolume`, `crate::icons::get_icon_for_path`.
