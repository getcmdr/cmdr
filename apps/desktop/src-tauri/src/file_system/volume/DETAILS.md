# Volume abstraction details

Pull-tier docs for `file_system/volume/`: architecture, flows, and decision rationale. Must-know invariants and gotchas
live in `CLAUDE.md`.

This module defines the `Volume` trait (the core abstraction for all storage backends in Cmdr) and mount registration. The
`VolumeManager` registry is its own module, `crates/cmdr-volumes/src/registry/DETAILS.md`. Per-backend implementations live in `backends/CLAUDE.md`. The friendly-error system (used by
every backend to turn raw OS errors into warm user-facing copy) lives in `friendly_error/CLAUDE.md`.

## Purpose

Every file system operation (listing, copy, rename, delete, indexing, watching) goes through a `Volume`. The trait hides
the differences between a local POSIX path, an MTP or ADB device, an archive, an SMB / SFTP / WebDAV server, and an
in-memory test fixture. Callers never touch the filesystem directly; they call `Volume` methods with **paths relative to the volume root**.

## Key files

- **`mod.rs`**: `Volume` trait (async: most methods return `Pin<Box<dyn Future>>`; sync: `name`, `root`, `supports_*`, `local_path`, `space_poll_interval`) plus the `VolumeReadStream` and `SequentialExtract` sub-traits. Re-exports `types::*`, `error::VolumeError`, and `ids::*`
- **`types.rs`**: the data types the trait exchanges (`StreamLength`, `WriteMode`, `SpaceInfo`, `CopyScanResult`, `BatchScanResult`, `ScanConflict`, `SourceItemInfo`, `LaneKey`, `ListingProgress`, `MutationEvent`)
- **`error.rs`**: `VolumeError`, the IPC-facing error union, with its `Display`/`Error` impls and its `from_io_at` / `from_io_without_path` constructors
- **`ids.rs`** (in `cmdr-fs`): the funnel every volume ID is built through (`local_volume_id`, `path_volume_id`,
  `smb_volume_id`, `mtp_device_id`, `is_legacy_volume_id`). Which constructor a macOS mount goes through is
  `crate::volumes::ids`; the Linux twin is the Linux arm's `volume_id_for_mount`
- **`unlock.rs`**: the one place a password is handed to a locked container (an archive, a restic repo), for the dialog's
  `unlock_container` and the agent tools' `unlock` alike. An archive inside another container (an archive, a backup) is
  entered at its own path, so its password never goes to the container around it. Why an unlock is dropped rather than detached:
  `commands/DETAILS.md` § "IPC deadlines detach, never drop"
- **`backends/`**: what a caller reaching a backend crate from the app still has to know, and no backend: every one is a crate, imported by crate name at its call sites. See `backends/CLAUDE.md`.
- **`friendly_error/`**: User-facing error messages + provider detection. See `friendly_error/CLAUDE.md`.

## Architecture

The layers, bottom to top, in plain words. Each layer only talks to the one below it through a named interface, and
the crate boundary is what makes that a compile error rather than a habit.

1. **The vocabulary: `crates/cmdr-fs`.** The `Volume` trait, every type it speaks in (`FileEntry`, `VolumeError`,
   `MutationEvent`, the scan results), the shared walkers (`scan_walk`, `patching`), the conformance assertions, and
   the **host seams** (`src/volume/host/`): the eight questions a backend may ask the app around it (report a listing
   change, ask the fresh-listing oracle, get a runtime handle, report a connection transition, read credentials, trust
   a host key, notify the index, read a setting). No `tauri`, no English.
2. **The backends.** One `impl Volume` per storage kind. A backend has TWO faces, and the trait is only one of them:
   - The **file-ops face** is the `Volume` trait, and it is 100% of what the transfer engine, the panes, the delete
     walker, and the indexer's BFS use. Nothing above this layer knows which backend it holds; a copy from a phone to a
     NAS is `open_read_stream` on one `Arc<dyn Volume>` and `write_from_stream` on another.
   - The **lifecycle face** is everything that happens around the trait: discovering the server or device, connecting,
     hotplug, reconnect after a dropped session, live change events, feeding the index, and saying "I need
     credentials". This face has no trait. A crate backend routes it through the host seams (typed values, no prose)
     plus a `VolumeHost` handed in at construction; the app's adapters turn each answer into a frontend event or a
     cache write.
   - Crate backends (no `tauri`, verified alone by `cargo check -p <crate>`): `cmdr-archive`, `cmdr-smb`, `cmdr-sftp`,
     `cmdr-webdav`, `cmdr-adb`, `cmdr-mtp`, `cmdr-git`, and `cmdr-local` (`LocalPosixVolume`, the local disk).
     `InMemoryVolume` (in `cmdr-fs`) is the test and stress fixture.
3. **The app-side half of each backend.** What a backend can't answer from its protocol alone, and what must know the
   concrete type: discovery UI, the keychain, the OS mount, the ptpcamerad workaround, and REGISTRATION. A backend never
   registers itself; a wiring module (`network/smb_upgrade.rs`, `network/sftp_volume_wiring.rs`,
   `network/webdav_volume_wiring.rs`, `adb/`, `mtp/volume_wiring.rs`) mints the volume, hands it the app's `VolumeHost`
   (`volume_host::host()`), and inserts it. Device backends also register a `DeviceVolumeProvider`
   (`device_volumes.rs`) so the volume list and eject can fold over them. Beside it sits the listing engine's overlay
   seam, `crates/cmdr-listing/src/host/overlays.rs`: a `ListingOverlay` (handed over by `host_wiring::listing::install`) contributes extra rows to ONE directory's listing, folded
   in by the listing pipeline (`crates/cmdr-listing/src/streaming.rs`, `crates/cmdr-listing/src/operations.rs`, and every watcher-driven `FullRefresh`)
   after the volume's entries arrive and before the cache insert. A contributed row shadows a real one of the same
   name. Today's one contributor is the git portal, which puts the six virtual category rows into a repo's `.git/`
   listing (`file_system/git/overlay.rs`).
   ❌ **Never move an overlay into a `Volume` impl or into the volume manager.** Contributed rows must reach a PANE and
   nothing else: a copy scan, a delete walker, and the indexer all list through `Volume`, and the last time one of them
   could see a row with no inode behind it, deleting a repo folder stopped with `.git/` still on disk. The same rule is
   why a listing an overlay decorated is never authoritative for a walker: `CachedListing::has_overlay_rows` records
   it, and `Listings::authoritative_listing` declines any listing carrying some, whatever its watch reports.
4. **The registry: `VolumeManager`** (`crates/cmdr-volumes`). Volume id → `Arc<dyn Volume>`, plus the mount-root set per entry,
   archive routing in `resolve`, retirement on removal, and the arrival subscription.
5. **The consumers.** `crates/cmdr-operations/` (copy, move, delete, the cross-volume engine), `cmdr-listing` (panes
   and the listing cache), `indexing/`'s BFS scanner, `file_viewer/`, and the MCP tools. All of them hold `Arc<dyn Volume>` and
   nothing more specific; `VolumeKind` branches exist only for eject and for the local scanner's fast path.

```
consumers: transfer engine, panes, delete, indexer BFS, viewer, MCP
        │  Arc<dyn Volume>
VolumeManager (registry; resolve routes .zip paths to ArchiveVolume,
               .git/<category>/ paths to GitPortalVolume, and
               <repo>/Browse snapshots/… paths to ResticVolume)
        │
backends ── file-ops face: impl Volume ──────────────────────────────┐
  crates: LocalPosix Archive Smb Sftp WebDav S3 Adb Mtp GitPortal Restic │ cmdr-fs: Volume trait,
  cmdr-fs: InMemory (tests)                                          │ types, walkers, host seams
        │  lifecycle face: VolumeHost seams
app-side halves: wiring + registration, discovery, keychain, mounts, ptpcamerad, DeviceVolumeProvider, tauri events
```

Moving a backend into a crate is therefore never only a file move: the file-ops face already is the trait, so the work
is entirely on the lifecycle face, replacing each direct reach with a seam and each `tauri` event with a typed value
the app maps. SMB's retrofit is the worked example; the cost model and the two things a crate does NOT buy:
`crates/cmdr-fs/src/volume/host/DETAILS.md` § "What a backend crate buys".

**Drive indexing does NOT go through `Volume`.** The local scanner and the FSEvents watcher are called directly by the
indexing lifecycle (`indexing::scanner::{scan_volume, scan_subtree}`, `DriveWatcher::start`), dispatched on
`VolumeKind::uses_local_scanner()`; SMB, MTP, and ADB index through `network_scanner::scan_volume_via_trait`, a BFS over
`Volume::list_directory`. So `list_directory` is the only volume abstraction the indexer uses, and a new backend gets
indexed by implementing it, not by implementing an indexing hook.

Every non-forced `LocalPosixVolume::rename` is atomic-no-overwrite. macOS uses `renamex_np(RENAME_EXCL)` and Linux uses
`renameat2(RENAME_NOREPLACE)`, covering the boot volume, attached local volumes, and cloud folders registered under
their own volume IDs. A separate metadata check followed by plain `rename` is not an acceptable substitute.

## Trait capability model

Optional methods default to `Err(VolumeError::NotSupported)` or `false`, so new volume types can be added incrementally. Key capability flags:

- `can_watch_listings()`: enables the `notify`-based *listing* file watcher in `operations.rs` (separate from the drive-index watcher, which the indexing lifecycle owns). `MtpVolume` returns `false` (it has its own USB event loop).
- `supports_export()`: "this volume can stream its bytes via `open_read_stream`" (so it can act as a source in a cross-volume copy). Gates the copy dialog's "copy from this volume" UI, and `copy_between_volumes` refuses a `false` source synchronously, before it opens anything and without logging a line. Local, MTP, SMB, Archive, SFTP, WebDAV, and InMemory return `true`. ❗ Implementing the read path does NOT declare it, and that gap is invisible from inside a backend: `SftpVolume` shipped with `open_read_stream`, `read_range`, and `supports_streaming()` all working and this predicate defaulted to `false`, so every copy off a server was refused with nothing failing anywhere. `conformance::assert_export_matches_the_bytes_offered` now streams a seeded file back byte for byte and holds the declaration to what happened, in both directions; every backend's suite runs it.
- `is_writable()`: whether the backend accepts mutations at all (create, rename, delete). Default `false`, matching the `NotSupported` default of every mutation method, so a backend opts in when it implements them. `true` for `LocalPosixVolume`, `SmbVolume`, `MtpVolume`, and `InMemoryVolume`; `ArchiveVolume` restates `false` explicitly, because writing INTO a zip is the app's managed archive-edit rewrite and never mutates through the volume. It is a claim about the BACKEND, so a read-only MOUNT of a writable backend still answers `true` — that mount's own read-only flag travels separately as the location's `mountIsReadOnly`. The predicate keeps the bare name while the published field spells its subject out (`backend_can_write`): inside a `Volume` impl the subject can only be the backend, while the published struct sits next to the location's mount flag, where it can't. This is the one capability predicate whose answer reaches the user as UI state (New folder / New file / Rename / Paste render enabled off it), so `conformance::assert_writability_matches_the_mutations_offered` pins it against real behavior in both directions.
- `capabilities()`: the published fold of the predicates above into `VolumeCapabilities` (`backend_can_write`, `can_export`, `can_share_links`, `renames_can_copy`, `can_be_indexed`, which folds `backend_kind().can_be_indexed()` with `mount_class()`, and `has_os_mount_fallback`, which folds `backend_kind().has_os_mount_fallback()` and is `true` for SMB alone, so only an SMB share's green dot says "connected directly"), the struct that travels over IPC so the frontend receives capability as DATA. `can_be_indexed` is one decision read twice: the switcher's index affordances gate on it, and `cmdr-index`'s `Index::start_volume` refuses a registered volume it says no for. For a `LocalPosixVolume` the mount decides half of it: every mount registration (`mount_registration.rs`, the attached-volume and Linux location passes, the Linux watcher) probes `volumes::mount_class_at`, which reads the SAME two facts the index's routing does (the local-disk allowlist the local-external walker checks, and the SMB lookup the SMB gate checks), so an NFS, AFP, Finder-WebDAV, or FUSE mount publishes `false` and is never offered indexing that could only be refused. `LocalPosixVolume::local_folder` is for a folder on a local disk (the boot volume, a cloud-sync folder), and the name says so; a mount goes through `on_mount` with its probed class, so no mount can publish "indexable" by default. ❌ Never override it and never compute an answer inside it: growing the surface means adding a predicate and folding it there. Only what a consumer OUTSIDE the backend acts on belongs in the struct; the predicates that steer the operations engine stay predicates. Published onto each `LocationInfo` by `volumes::enrich_from_volume_registry` (and its Linux twin), which is also why a location with no registered volume carries `capabilities: null` and lets the frontend fall back to its per-kind defaults.
- `supports_streaming()`: enables cross-volume transfers via `open_read_stream` / `write_from_stream`. `LocalPosixVolume`, `MtpVolume`, `SmbVolume`, `ArchiveVolume`, `SftpVolume`, `WebdavVolume`, and `InMemoryVolume` all return `true`. This is the universal byte path for every non-APFS-clone copy. A new backend implements the two streaming methods AND states both this and `supports_export()`; nothing in production reads this predicate on its own, so `assert_export_matches_the_bytes_offered` is what keeps it honest alongside the one that is read.
- `supports_unknown_length_writes()`: whether `write_from_stream` can consume generated output whose final byte count is unavailable before EOF. It is deliberately separate from `supports_streaming()`: MTP's `SendObject` can stream known files but cannot frame an unknown body. Default `false`; Local, SMB, SFTP, ADB, NFS, and S3 (a multipart upload, or one PUT when the stream ends inside its first part) opt in, and WebDAV does until its server shows that it needs the length, which that write answers as `VolumeError::LengthRequired` (`crates/cmdr-webdav/DETAILS.md` § "An upload of unknown length"). A false backend rejects `StreamLength::Unknown` before destination or source I/O, and `write_is_single_shot(Unknown)` is always false. The shared conformance assertion pins refusal, zero source polls, and byte-for-byte destination preservation.
- `publishes_writes_whole()`: whether EVERY `write_from_stream` is published whole by the protocol (nothing at the name until the write completes, nothing after one that doesn't, and a replaced file readable until then). Default `false`; `true` for `S3Volume` only (PUT and `CompleteMultipartUpload`). The transfer engine then writes the final name with no `.cmdr-tmp-*` staging and takes a file→file Overwrite in place, because a staged landing there is a server-side copy plus a delete. Weaker than `write_is_single_shot` (a request stays open while the source drains, and `CreateNew` may be a check before the write), so only the staging decision reads it: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Whole-publish destinations".
- `rename_work(path)`: whether renaming that ENTRY is one cheap server-side call (`RenameWork::OneCall`, the default, with no I/O) or a copy of its bytes plus a delete (`CopyThenDelete`). Answered per entry, ❌ never inferred from a backend kind: `S3Volume` renames an object up to its part floor (64 MiB) in one call and a folder or a bigger object never. ❗ Every `rename` caller asks it first and sends a `CopyThenDelete` entry through the transfer engine as a same-volume move (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A same-volume move whose renames copy"); `rename` itself still refuses one with `NotSupported`, so nothing copies a folder by accident. The callers and their routes: `crates/cmdr-operations/DETAILS.md` § "Renames that run as moves".
- `tally_subtree(path, cap)`: files, bytes, folders, and each file's size and date under a path, stopping once more than `cap` are found (`SubtreeTally::complete` says whether it did). F2 asks it how big a rename that copies would be, and what it costs. Default: one listing per folder (`cmdr_fs::volume::server_side::tally_by_listing`); `S3Volume` lists recursively, a thousand keys a request.
- `delete_files(paths)`: deletes a batch of FILES the caller just listed, one result per path. Default: `delete` per path, a path already gone answering `Ok`. `S3Volume` sends `DeleteObjects`, a thousand keys a request; a move's source sweep calls it once per folder level.
- `copy_on_server(source, from, to, mode, progress)`: the transfer engine's one server-side copy, asked before every streamed file. `source` may be the same volume or a sibling the backend can copy across; ❗ the backend decides that from `source`'s concrete type and identity, ❌ never a path. The default is `copy_within` for the very same instance (SFTP's `copy-data`, ADB's `cp`; SMB's copychunk keeps that gate) under `CreateOrReplace` only; `S3Volume` copies between any places of one account (`CopyObject`, or `UploadPartCopy` past the part floor), unless the provider copies within one bucket only. A pause lands at `ServerCopyProgress::checkpoint`, between an S3 copy's parts or an SMB copy's slices. `NotSupported` means "stream it". The engine first asks `may_copy_on_server_from(source)`, the same decision as a pure predicate (default: the same instance on a backend that `supports_copy_within`), and stages nothing when it says no. `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Server-side copy".
- `metadata_caps()`: which metadata classes this backend keeps on what a copy writes and which its read streams report (`cmdr_fs::metadata::MetadataCaps`). Default `MetadataCaps::NONE`. `reports` holding `MODE` is also the archive compress planner's answer to "is a listed `FileEntry::permissions` a REAL mode somebody recorded, rather than the `0` of no permission concept": `LocalPosixVolume` (`st_mode`), `GitPortalVolume` (the tree entry's kind), `ArchiveVolume` (zip external attributes / the tar header / 7z's unix extension), and `AdbVolume` (the device's `stat`); SMB, SFTP, WebDAV, and MTP carry none. ❗ A backend claiming a class it doesn't honor fails its conformance run, and one keeping a class it doesn't claim makes every copy onto it report a loss that didn't happen. The copy-side contract: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata".
- `max_concurrent_ops()`: how many streaming copies the copy engine can drive in parallel against this volume. The batch copy path resolves a pair through `transfer_concurrency` (`crates/cmdr-operations/src/transfer/volume/copy.rs`), clamped to 32, and keeps that many copy tasks in flight. It is NOT a plain `min()`: a volume answering `operations_are_local() == true` reports a CPU guard-rail rather than a transport limit, so its cap doesn't bound a remote peer. Defaults to `1` (safe for any new backend). Current values: `LocalPosixVolume` returns `available_parallelism()/2` clamped to 4..=16 (local); `SmbVolume` returns the `network.smbConcurrency` setting, default 10, range 1..=32; `MtpVolume` returns 1 (USB bulk transport is serial, and that 1 is what routes a phone to the serial driver); `InMemoryVolume` returns 32 (local).
- `operations_are_local()`: whether one operation here is a local syscall rather than a transport round trip. A claim about COST, so it is a different question from `supports_local_fs_access` (an OS-mounted SMB share is `true` there, `false` here). Default `false`, the conservative answer in both directions. `true` for `LocalPosixVolume` and `InMemoryVolume` only.
- `create_directory_all()`: reports `DirectoryCreation::{Created, AlreadyExisted}` for the LEAF. The copy driver skips its destination conflict pre-check entirely on `Created` (`transfer/DETAILS.md` § "Answering the pre-check from one listing"), so an overriding backend must answer honestly and answer `AlreadyExisted` when unsure — including when it lost a create race. A FILE at the path or at an ancestor is refused with `VolumeError::NotADirectory` carrying the file's path, ❌ never `AlreadyExisted` and never the `NotFound` of the level below; a link that leads to a folder is a folder here, and the walk creates through it (`crates/cmdr-fs/src/volume/mkdir_all.rs`).
- `presence()` / `exists()` / `is_directory()`: `presence` is the three-way answer (`Presence::{Present, Absent, Unknown}`), and `exists` is it folded to a yes/no (`Unknown` reads as no), so a backend overrides `presence`, ❌ never `exists`. `presence` defaults to `Presence::of(get_metadata)`: only `NotFound` is `Absent`, and a refusal is `Unknown` (#1018: SMB's `stat(..).is_ok()` read a QNAP folder the account may not read as deleted, and the pane walked to its parent). `is_directory` defaults to the directory bit. `GitPortalVolume` takes both defaults, and `AdbVolume`, `SftpVolume`, and `WebDavVolume` take the `is_directory` one. Override only for a cheaper primitive or a different truth: `SmbVolume` answers with a bare protocol `stat` (and the share root without a round trip at all), `ArchiveVolume` reads its parsed central directory (a locked or unreadable archive is `Unknown`), `InMemoryVolume` its map, `MtpVolume` counts a `DuplicateName` as `Present`, and `LocalPosixVolume` uses `symlink_metadata`, because a BROKEN symlink is still something on disk the user can see and delete while `get_metadata` would say it isn't there. `AdbVolume`, `SftpVolume`, `WebDavVolume`, `NfsVolume`, and `S3Volume` keep a `presence` override for a lifecycle reason rather than a cost one: the default routes through their `noting`-wrapped `get_metadata`, so a bare existence probe on a dropped link would report a connection transition and drive a reconnect.
- `local_path()`: returns `Some` only for local volumes; allows `copyfile(2)` fast-path in copy operations. `SmbVolume` returns `None` so copies go through smb2 instead of the slow OS mount. ❗ Also THE predicate for "this volume's paths are ones a local library can open", which is what the git portal's route and listing overlay both key on (`file_system/git/DETAILS.md` § "Two seams, no hooks").
- `routes_over_a_parent()`: whether a ROUTE minted this volume rather than a mount, so its root is a path inside another volume's storage. Default `false`; `true` on `ArchiveVolume` (root = the `.zip` file) and `GitPortalVolume` (root = `<worktree>/.git`). Read by `mount_id_for_path`, which must not hand a routed volume a path that belongs to the disk under it. ❗ A new routed backend has to declare it: nothing else can tell, and the symptom is silent (index reads land on a mount with no index). `InMemoryVolume::routing_over_a_parent()` is the stub for pinning a host's rule without naming a concrete backend.
- `local_backing_file()`: the one local FILE a volume presents as a folder. Default `None`; `ArchiveVolume` answers its `.zip` (or tar, 7z) when the parent is local, `None` on a remote parent or inside another archive. Read by the copy engine to hand an archive's `com.apple.quarantine` to everything an extract creates (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "An extract carries the archive's quarantine"). A trait question so the engine stays backend-blind and the backend never reads its parent's metadata.
- `supports_local_fs_access()`: whether `std::fs` operations (stat, read_dir) work on this volume's paths. Default `true`. `MtpVolume` and `SmbVolume` return `false`. Used to skip the legacy synthetic entry diff path (now superseded by `notify_mutation`).
- `paths_are_os_visible()`: whether ANOTHER app can open a `file://` URL built from a path this volume hands out. Defaults to whatever `supports_local_fs_access()` says, which is right wherever the two coincide. `SmbVolume` is the one backend that splits them: it answers `false` above (its own I/O rides smb2, never `std::fs`) and `true` here, because the sneaky mount keeps the share OS-mounted and every path it yields is an ordinary `/Volumes/…` path. Consumed by the macOS drag-out path (`commands/file_system/drag/platform/macos.rs::locality_for_volume`) to pick the pasteboard layout: `false` means promise-only items, which only Finder accepts, so a backend that answers it wrong makes drags into browsers and mail clients silently do nothing while Finder keeps working. It is a claim about the MOUNT, not the backend kind, so it has to track the mount going away — see `note_root_mount_gone` below.
- `note_root_mount_gone()`: the registry telling a volume that its active mount root is gone and there was no live sibling to promote it to (`crates/cmdr-volumes/src/registry/DETAILS.md` § "A volume ID owns a set of mount roots"). Default no-op; only `SmbVolume` overrides, latching `paths_are_os_visible()` to `false` while its smb2 session keeps browsing. A volume can't work this out for itself — nothing may probe a mount — and the failure it prevents is silent: paths that still list fine in Cmdr, and a drag out of them that does nothing.
- `notify_mutation(volume_id, parent_path, mutation)`: called after a successful mutation (create, delete, rename, and `write_from_stream`) to update the listing cache immediately. Fire-and-forget, no error propagation. See "Mutation notification" below.
- `connection_state()`: how live this volume's session is, for the switcher dot and the reconnect manager. Default `None`. Every connecting backend implements it: `SmbVolume` (`Direct` / `Disconnected`; the `OsMount` variant is attached by `enrich_from_volume_registry`, never by a volume), `SftpVolume` (all four, including `NeedsHostKeyApproval`), `WebdavVolume`, `S3Volume`, and `AdbVolume`. ❗ `is_some()` is NOT an "is this SMB" test — that's `backend_kind()`.
- `attempt_reconnect()`: tries to rebuild the volume's underlying session in place after a transient connection loss. Default `Err(NotSupported)`. `SmbVolume`, `SftpVolume`, `WebdavVolume`, and `S3Volume` override it; the Tauri command `reconnect_volume` and the FE reconnect manager call this on each backoff tick. Idempotent and single-flight: concurrent callers wait on the same in-flight attempt instead of dog-piling the server.
- `reconnect_with_credentials(username, password)`: reconnect with freshly-entered credentials, replacing whatever was cached. Default `Err(NotSupported)`; `SmbVolume` persists the new password (so the next reconnect is silent) then runs `attempt_reconnect`, and accepts a CHANGED username. ❗ `SftpVolume`, `WebdavVolume`, and `S3Volume` (whose username is the access key id) refuse a changed one, because the volume id IS the account; `SignInShape` is what tells the sheet which it is. Invoked by the Tauri command `reconnect_volume_with_credentials` behind the "Sign in" prompt shown after an auth-failure reconnect give-up.
- `on_unmount()`: lifecycle hook called before unregistration. `SmbVolume` uses it to disconnect its smb2 session. Default is no-op.
- `on_superseded()`: lifecycle hook for "a newer instance took my id, but the device is still here". Defaults to `on_unmount()`; `SmbVolume` overrides it to keep serving the holders that already have it. Contract: `backends/DETAILS.md` § "Supersede vs. unmount".
- `begin_scan_session()` / `end_scan_session()`: default-no-op async hooks the indexing lifecycle
  (`indexing/lifecycle/manager/network_scan.rs`) calls right before and after a background `Volume`-trait scan/reconcile
  walk. Let a backend open scan-scoped resources for the duration of a walk. `SmbVolume` overrides them to open/close a
  pool of extra TCP sessions the cold walk lists across (canonical: `crates/cmdr-smb/DETAILS.md` § "SMB scan-connection
  pool"); the pool is invisible to the scanner, which keeps calling `list_directory_for_scan`. MTP keeps the default
  (its single USB pipe can't parallelize), and local volumes never reach this path.
- `connection_liveness()`: has this volume's connection been PROVEN dead, as opposed to merely slow to answer? Three-valued (`None` = no evidence either way, which is what every backend but SMB answers). It exists to gate the one aggressive thing the transfer watchdog does — ending the wait on a task that has stopped moving — and a wrong `Dead` kills healthy slow transfers, so the bar is proof rather than suspicion. ❌ Never answer it from elapsed silence: a large write to a loaded spinning-disk NAS is legitimately slow and looks identical on the wire to a dead server. Telling the two apart needs a keepalive (an ECHO answered inside a window) and a clock that counts every inbound byte as it lands; `smb2` 0.23.0+ exposes exactly that as `Connection::liveness()`, and `SmbVolume` maps it (`crates/cmdr-smb/src/volume/liveness.rs`). A missed probe alone is still never death: a busy NAS drops probes. The mapping, and everything the answer gates: `crates/cmdr-operations/src/transfer/DETAILS.md` § "The watchdog ACTS".
- `connection_bytes_received()`: payload bytes the connection has received, counted as they land (a response still arriving included). `None` for every backend but SMB. A RATE source for the transfer watchdog while nothing lands, ❌ never progress: those bytes are unverified until their frame completes, and the count is connection-wide. It can drop (a rebuilt session counts from zero), so a reader only compares it with its own earlier readings. What the watchdog does with it: `crates/cmdr-operations/src/transfer/DETAILS.md` § "The stall signal".
- `rerooted(new_root)`: build an equivalent volume rooted somewhere else, or `None` (the default) for "leave me where
  I am". This is how the registry carries out a promotion when a volume's active mount root dies and another mount
  reaches the same filesystem; see `crates/cmdr-volumes/src/registry/DETAILS.md` § "A volume ID owns a set of mount roots". Implement it wherever the root is
  pure addressing: `LocalPosixVolume` does it in one line, and `SmbVolume` hands out another instance over its shared
  session (`crates/cmdr-smb/DETAILS.md` § "Re-rooting a share"). Declining is not a failure mode: a backend whose transport is
  anchored to the old root keeps its registration instead of being handed a root it can't serve.
- `addressed_at(root)`: this volume for ONE path spelled at another of its known roots, or `None` (the default) for "ask
  me at my own". Only `SmbVolume` answers it, since a local volume reads any absolute path as the place it names. Unlike
  `rerooted` it commits nothing; see `crates/cmdr-volumes/src/registry/DETAILS.md` § "A mapped letter serves its share".
- `space_poll_interval()`: recommended interval for the live disk-space poller (`space_poller/`). Default 2 s (local volumes). `SmbVolume` and `MtpVolume` override to 5 s. `InMemoryVolume` returns `None` (no polling). The poller uses this to tick each volume at its own cadence.
- `get_live_space_info()`: the figure the space poller reads each tick. Defaults to `get_space_info`. `LocalPosixVolume` overrides it on macOS with `live_space::live_volume_space`, Finder's important-usage figure at mostly `statfs` cost (`crates/cmdr-local/DETAILS.md` § "Live volume space"). ❌ Don't call it from anything that acts on the figure once, like the transfer pre-flight: that keeps `get_space_info` / `get_space_info_at`, which always ask for the exact figure.
- `write_access_at(path)`: whether a write into the folder at `path`, or the nearest existing one above it, would be taken, as a three-state `WriteAccess` (`Writable` / `Unwritable { reason }` / `Unknown`), asked WITHOUT writing. Default `Unknown`. `LocalPosixVolume` reads `statvfs` `ST_RDONLY` and `access(W_OK)`, so it tells `ReadOnlyFilesystem` from `NoPermission`; `MtpVolume` answers `ReadOnlyFilesystem` for a storage the device reports read-only and `Unknown` otherwise; `AdbVolume` runs `test -w`, whose exit 1 is `Unexplained` because the exit code can't say why. The transfer pre-flight asks it before the space check: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A destination folder that takes no writes".
- `create_directory_errors_on_existing_dir()`: whether `create_directory` reliably returns `VolumeError::AlreadyExists` for an existing same-name dir. Default `true` (LocalPosix, SMB, InMemory all do). `MtpVolume` overrides to `false` — the MTP protocol allows same-name sibling objects and `create_folder` silently makes a duplicate, so the folder-merge walker (`crates/cmdr-operations/src/transfer/volume/strategy.rs`) pre-checks existence on MTP instead of trusting the create to error. A blindly-created duplicate would make a merge target the wrong directory.
- `listing_watch_coverage(path)`: what a live watch on this volume's cached listing for `path` actually observes, as a three-state `WatchCoverage` (`None` / `ThisMachineOnly` / `EveryWriter`). Three consumers today:
    1. `cmdr_listing::Listings::authoritative_listing` (the "fresh-listing oracle") — write-op pre-flight scans, and the look-alike check before a new name (`crates/cmdr-operations/DETAILS.md` § "Look-alike names"), reuse a cached listing instead of re-reading.
    2. `cmdr_operations::delete::scan_volume_recursive` (the oracle-aware delete walker) — same idea, per-recursion-level.
    3. The `refresh_listing` Tauri command (`commands/file_system/listing.rs`) — short-circuits the post-transfer redundant `list_directory` re-read entirely when the volume is keeping the cache fresh via `notify_mutation`. Without this, a 1k-entry MTP folder paid ~17 s + USB session collision after every transfer outcome, wedging the next user op. Only the unforced callers consult it: a `force: true` refresh (⌘R, the MCP `refresh` tool) re-reads regardless, since `EveryWriter` covers the volume's own writes and a user asking for a re-read is usually asking about someone else's.
  Only `EveryWriter` authorizes any of them to skip a read. Default `None`, so a new backend without a real watcher can't accidentally claim freshness.

  **Why three states and not a bool.** An OS-mounted network share (SMB, NFS, AFP, WebDAV) is served by `LocalPosixVolume`, and an FSEvents watch on it really does deliver this machine's writes through the mount — the pane updates correctly after your own copy. It delivers NOTHING for a change another client makes to the share, because FSEvents is a local-VFS notifier rather than a share notifier (verified on macOS 26.5.2 against a live `smbfs` mount, 2026-08-08; `docs/notes/silent-inertness-hunt-2026-08-08.md`). A boolean forces that case to lie in one direction or the other: `true` hands a delete walker entries that may already be wrong, `false` throws away a watch that's genuinely keeping the pane current. `ThisMachineOnly` says exactly what's true, and an exhaustive match makes every future caller pick a side.

  **Freshness contract**: `EveryWriter` is a claim about WHICH WRITERS reach us, never about latency. Every backend has a debounce or settling window between a real change and the cache reflecting it: local FS ≈ 10 ms (FSEvents coalesce), SMB 200 ms (watcher debounce; > 50 events/dir triggers a `FullRefresh`), MTP 500 ms (event debouncer plus per-device polling; many cameras emit no events at all, so on those `EveryWriter` means only "the device is reachable, and it's the only writer"). Callers must treat the result as "fresh as our most recent observation" — the same guarantee a `list_directory` call gives. The MTP and SMB answers are volume-level, not path-level: once covered, every path on that volume is oracle-eligible.

## Conflict classification fields

`scan_for_conflicts` is what powers the upfront Transfer dialog's "N folders will merge / N conflicts" classification, so each `ScanConflict` carries the type of both sides:

- `ScanConflict.source_is_directory` / `dest_is_directory`: let the FE tell a dir-vs-dir collision (a silent merge, never a conflict) from a file clash or a cross-type clash (a real conflict). The FE counts only the latter toward `totalConflictCount` and the bulk-skip set; dir-vs-dir surfaces as the "will merge" info line. The source flag comes from the caller-supplied `SourceItemInfo`; the dest flag from the dest listing entry the scan already lists.
- `SourceItemInfo.is_directory`: the caller (the conflict-scan command) knows each source's type from the `FileEntry` it already holds and passes it in, so backends copy it straight onto `ScanConflict.source_is_directory` without a per-source `is_directory` round-trip.

The sibling per-file conflict event (`cmdr_operations::types::WriteConflictEvent`, emitted mid-operation when a deep clash needs a human) carries `source_size: Option<KnownSize>` for the same reason: a cross-type clash can now surface on the same-volume fast path, where no pre-flight scan ran, so a folder source's size is genuinely unknown. The FE renders `(unknown)` for a `None` source size, and `size_difference` collapses to `None` unless both sides are `KnownSize::Exact` (a drive-index floor, `AtLeast`, renders `≥` and is never compared). (`ScanConflict.source_size` itself stays a plain `u64` — the upfront scan always has a size for the items it lists.)

Folders always merge (see `crates/cmdr-operations/src/transfer/volume/CLAUDE.md` § "Merge and conflicts"), so these flags exist purely to classify, never to gate a folder behind a prompt.

## Cancel-aware variants

`list_directory_with_cancel(path, on_progress, cancel)` and
`delete_with_cancel(path, cancel)` accept an
`Option<&CancellationToken>` — the one cancellation primitive every layer of
Cmdr speaks — that backends interpret as a cooperative stop signal. Default
impls delegate to the non-cancel `list_directory` / `delete`, dropping the token
— so adding a new backend doesn't have to implement them unless its operations
are interruptible at a meaningful boundary. `list_directory_for_scan` is the
third: the index scanner's entry point, whose default is
`list_directory_with_cancel`.

- `MtpVolume` overrides all three. mtp-rs polls its own `Arc<AtomicBool>`-backed
  `CancelToken`, so `MtpCancelBridge` mirrors the token into one for the
  duration of a call, through a task parked on `cancelled()` that retires when
  the bridge drops. That bails the per-handle `GetObjectInfo` loop within one
  USB roundtrip's latency.
- `LocalPosixVolume` and `InMemoryVolume` inherit the default (ignore the
  token); local listings are effectively atomic.
- `SmbVolume` lists one server batch at a time (smb2's `DirectoryReader`) and
  checks the token between batches, in `list_directory_with_cancel` and in
  `list_directory_for_scan` (which also draws from its per-scan connection
  pool). A cancelled reader closes in the background:
  `crates/cmdr-smb/DETAILS.md` § "Listing a batch at a time".

The write-op layer hands `Some(&state.backend_cancel)` (the same token
`cancel_write_operation` cancels when intent leaves `Running`). Volumes that
ignore it are unaffected; volumes that consume it stop their wire activity, not
just the loop above.

See `apps/desktop/src-tauri/src/mtp/DETAILS.md` § "Cancel propagation wiring" for the
MTP-specific wiring and the rationale for "between-roundtrip" cancel vs PTP
`CancelTransaction`.

## Building a new volume

Adding a new backend (say, FTP, WebDAV, S3, or a new device protocol) is a matter of implementing the `Volume` trait and opting into the capability flags that make sense for your backend. The checklist below walks the path in the order you'd hit each concern.

Work through it top-to-bottom. Each tier depends on the previous being solid. Ship to users only after tier 3.

### Tier 1: make it listable (mandatory)

Without these, the volume can't even appear in the UI:

- [ ] Implement `name()` and `root()` (return the display name and the path everything is relative to).
- [ ] Implement `list_directory(path, on_progress)`: the core read. **Feed `on_progress` as you enumerate**, and don't rename the parameter to `_on_progress` to quiet the compiler. It drives the pane's "Loaded N files..." readout, which is all the user sees while a big folder reads; dropping it leaves them on "Opening folder..." for the whole wait, and nothing fails to say so. If your enumeration happens on a thread the callback can't reach (it's `Sync` but not `Send`, so `spawn_blocking` is out), publish counts into a shared tally and sample it from the async side: `LocalPosixVolume` is the worked example, described in `crates/cmdr-local/DETAILS.md` § "The local reader".
- [ ] Implement `get_metadata(path)`: per-entry stat.
- [ ] Leave `exists(path)` and `is_directory(path)` on the trait default, which derives both from your `get_metadata`. Override one only for a cheaper protocol primitive, or for a truth `get_metadata` doesn't tell (a broken symlink, a probe that must not drive a reconnect).
- [ ] Implement `get_space_info()`: for the volume usage bar and pre-copy space checks. Answer `SpaceInfo::Bounded` where the backend knows a capacity, `SpaceInfo::Unbounded { used_bytes }` where the storage has no ceiling but reports what it holds (a quota-less WebDAV account), and `VolumeError::NotSupported` where the protocol can't say at all. ❌ Never zeros: the pre-flight reads a zero `available` as "no room" and refuses every copy. A backend spanning several filesystems (ADB: a read-only system image at `/` beside the shared storage) also overrides `get_space_info_at(path)`, which the pre-flight asks about the destination folder. A volume over a parent (`ArchiveVolume`, `GitPortalVolume`) forwards `get_space_info_at` to the parent with its own path there. Answer `write_access_at(path)` too if your protocol can tell, without writing, that a folder takes no writes; otherwise leave the `Unknown` default, ❌ never a guess.
- [ ] Mint its ID with a function in `cmdr_fs::volume::ids` (add one per kind of identity): registration takes a `VolumeId`, which nothing else can build.
- [ ] Register the volume via `VolumeManager::register_if_absent` (not `register`; see "Key decisions" below).
- [ ] Add unit tests using a fake/in-memory harness or real fixtures.

### Tier 2: make it writable (recommended for real-world use)

Everything below is optional per the trait (methods default to `Err(NotSupported)` or `false`), but a read-only volume is rarely useful:

- [ ] Implement `create_directory`, `create_file`, `delete`, `rename`.
- [ ] After each successful mutation, call `self.notify_mutation(&volume_id, parent_path, MutationEvent::...)` so the listing cache updates immediately. Override `notify_mutation` on the trait if your backend can answer `get_metadata` faster than `std::fs::metadata` would (MTP and SMB do this).
- [ ] Return `supports_streaming() = true` and implement `open_read_stream` + `write_from_stream`. These are the byte path for every cross-volume copy. The Copy dialog uses them for "this volume ↔ anywhere" transfers.
- [ ] Return `supports_export() = true` if the volume should appear as a copy source in the UI.
- [ ] Implement `scan_for_copy` (count + bytes) and `scan_for_conflicts` (destination collision detection). These feed the Copy dialog's pre-flight. `scan_for_conflicts` takes a `SourceItemInfo` per source and emits a `ScanConflict` per collision; see "Conflict classification fields" above for the `is_directory` flags it must populate. ❗ A destination that isn't there yet holds nothing, so it answers an empty list rather than the `NotFound` its listing hit: pasting into a folder the transfer is about to create is ordinary, and the caller propagates what you return.
- [ ] Map your backend's errors through a `map_*_error` function that takes the PATH the failure was about and returns `VolumeError`. The path-carrying variants (`NotFound`, `PermissionDenied`, `AlreadyExists`, `IsADirectory`, `DeletePending`, `FileInUse`) must get the path, never your layer's wording; `assert_not_found_carries_the_path` holds you to it. Connection-loss errors should trigger a state transition (see `SmbVolume::handle_smb_result` as a reference) so subsequent calls fail fast.
- [ ] **No full-file buffering in per-file transfer paths.** Don't drain the incoming `VolumeReadStream` into a `Vec<u8>` before writing, and don't collect the remote file into a `Vec<u8>` before yielding. An 8 GB copy would allocate 8 GB of RAM. See the "Streaming requirement" section on each trait method's doc comment: `open_read_stream`, `write_from_stream`.

### Tier 3: integrate with the wider app (optional, but mostly expected)

- [ ] If the backend's paths are real local-filesystem paths a `notify` watch can be pointed at, set `can_watch_listings() = true`. If your change-notification channel is your OWN (SMB's CHANGE_NOTIFY, MTP's USB event loop, the archive content watch), leave it `false` and drive `notify_directory_changed` from that channel instead. ❌ Don't answer `true` because the volume happens to sit under an OS mount: an FSEvents watch on a network mount can't see other clients (see `listing_watch_coverage` above), so that trades a real channel for a blind one.
- [ ] Implement `listing_watch_coverage(path)` if your backend can cheaply answer "what does a live watch on this listing see?". Answering `EveryWriter` opts the volume into the fresh-listing oracle: write-op pre-flight scans (copy/move scan preview) reuse cached entries from the listing cache instead of paying a `list_directory` round trip. Default `None` is the safe choice — without a real watcher, the cache may be arbitrarily stale. Pick the variant matching what your notification channel is WIRED to, not what you wish it covered: under-claiming costs a re-read, over-claiming hands stale entries to a delete walker. Path-level (LocalPosixVolume) is the most accurate signal; volume-level (MTP "device connected", SMB "Direct + watcher running") is fine when the channel is volume-wide. Be honest about the per-backend debounce window in the doc comment; see `try_get_authoritative_listing` for the freshness contract.
- [ ] If `std::fs` operations work on the volume's paths (you're a local FS with extra flavor), leave `supports_local_fs_access()` at the default `true`. Otherwise override to `false` so the legacy synthetic-diff path is skipped.
- [ ] Answer `paths_are_os_visible()` separately if your backend keeps an OS mount alive alongside its own transport (as SMB does). It inherits `supports_local_fs_access()` otherwise, so a backend whose paths ARE openable by other apps but which reads them over its own protocol has to say so, or every drag out of its pane degrades to Finder-only file promises. Then handle `note_root_mount_gone()` too: your own transport survives the mount going away, and that's exactly when a hardcoded `true` starts publishing URLs that open nowhere.
- [ ] If `std::fs::copy` can target this volume's paths directly, return `Some(root)` from `local_path()`. The copy path will prefer `copyfile(3)` / `copy_file_range(2)` for same-device copies. Otherwise return `None` (the default).
- [ ] Override `lane_key()` to a STABLE identifier for the shared physical resource a transfer contends on (MTP device serial, SMB server+share, local mount root). The operation manager serializes write ops that share a lane (budget 1) and parallelizes disjoint ones; the default returns the volume root, which is right for an independent mount but would over-serialize if multiple `Volume` instances actually share one device/pipe. See `crates/cmdr-operations/DETAILS.md` § "Operation manager".
- [ ] Override `space_poll_interval()` to whatever polling cadence your backend can afford (local 2 s, network 5 s, none = don't poll).
- [ ] If your backend holds a session that can drop (FTP, S3, SFTP, anything network-bound), emit `volume-connection-changed` (`network::VolumeConnectionChanged` + the `VolumeConnection` enum) on every transition and you inherit the whole frontend recovery story for free: the unreachable banner, the per-volume backoff cycle, and the "Sign in" prompt when saved credentials go stale. ❌ Don't add a backend-named connection event alongside it; the channel is backend-neutral on purpose. Map your internal state machine onto the wire enum the way `From<ConnectionState> for VolumeConnection` does in `crates/cmdr-smb/src/volume/state.rs`, and emit `NeedsCredentials` straight from your reconnect give-up path (no backend rests in it). Flow: `crates/cmdr-smb/DETAILS.md` § "SMB live-reconnect lifecycle".
- [ ] If the volume needs async teardown (session close, handle drop), implement `on_unmount`. The default is a no-op.
- [ ] If tearing that state down mid-flight would break a caller still holding an `Arc`, also implement `on_superseded` (it defaults to `on_unmount`).
- [ ] If the volume is a DEVICE (a phone or a camera: something that appears and leaves on its own rather than being mounted or signed into), register a `device_volumes::DeviceVolumeProvider` at startup and call `device_volumes::notify_devices_changed(id)` on every hotplug edge. `volume_listing::complete` folds over every provider, and eject and path resolution ask the registry which provider owns an id or a path, so nothing outside `device_volumes.rs` names your backend. Answer `entries()` from cached state, ❌ never from the wire: the listing runs on every `volumes-changed`. `MtpDeviceProvider` (`mtp/volume_wiring.rs`) and `AdbDeviceProvider` (`adb/`) are the two; a network volume is not a device and stays out of it: it gets its row from the servers arm in `volume_listing::complete`, which reads the saved-server stores plus the registry (`crates/cmdr-volumes/src/discovery/DETAILS.md`).
- [ ] Add a branch to `detect_provider` / `provider_suggestion` in `friendly_error/provider.rs` (see `friendly_error/CLAUDE.md`) if there's a recognizable path shape or fs type worth calling out in friendly errors.
- [ ] Add a capability-matrix row below and update the `docs/architecture.md` volume line if the shape changes meaningfully.

### Tier 4: E2E and friendly-error polish

- [ ] **Call every `cmdr_fs::volume::conformance` assertion your backend can run.** These are the promises that only a comment would otherwise hold, each one load-bearing for data safety: `delete` never recurses, `rename(force = false)` refuses an existing destination, `create_file` refuses rather than truncates, `create_directory_all` reports a pre-existing leaf as `AlreadyExisted`, names a file in the way, and creates through a link to a folder, `scan_for_conflicts` reads a destination that isn't there yet as empty, the two capability declarations match the methods they speak for, and `NotFound` carries the path. Every existing backend calls the ones it implements, and skipping yours is how a backend claims a contract by implementing the trait and breaks it where nobody looks (MTP's `delete` did exactly that, for years). What each one is for: `crates/cmdr-fs/DETAILS.md` § "The shared assertions in `volume::conformance`".
- [ ] Add integration tests (real fixtures if possible; see the Docker SMB containers for inspiration).
- [ ] Verify your backend's common failure modes classify well: each one should reach a `ListingErrorReason` that words up usefully, not the generic I/O fallback. The Rust side ships no prose, so check the reason in `friendly_error/tests.rs` and the rendered copy through the debug window's error-pane preview. `docs/guides/error-handling.md`.
- [ ] Stress-test concurrent reads and writes (the `stress_tests_*` modules in indexing are the reference pattern).

## Capability matrix

At-a-glance view of which capabilities each current volume opts into. Use this when picking a reference implementation for your new volume.

| Capability | Local | MTP | SMB | InMemory | Archive | S3 | NFS |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `list_directory` / metadata | yes | yes | yes | yes | yes | yes | yes: READDIRPLUS (READDIR + LOOKUP fallback) |
| Mutations (create/delete/rename) | yes | yes | yes | yes | no: read-only (mutation planned) | yes: folder markers, one-node delete, small-file rename by copy | yes: claim-then-rename, never-recursive delete |
| `rename_work` | `OneCall` (default) | `OneCall` (default) | `OneCall` (default) | `OneCall`, or `CopyThenDelete` (knob: `with_renames_by_copy`) | `OneCall` (default; renames refused) | `CopyThenDelete` for a folder or an object past 64 MiB | `OneCall` (default) |
| `delete_files` | default (one by one) | default | default | default, batch sizes recorded | default | yes: `DeleteObjects`, 1,000 keys a request | default |
| `copy_on_server` | default (`copy_within`: none) | default | yes: copychunk within one share | default | default | yes: within one account, across buckets unless the provider forbids it | default (v3 has none) |
| `supports_export` | yes | yes | yes | yes | yes | yes | yes |
| `supports_streaming` | yes | yes | yes | yes | yes | yes | yes |
| `supports_unknown_length_writes` | yes | no | yes | no (knob: `with_unknown_length_writes`) | no | yes: multipart, or one PUT for a short stream | yes: offset `WRITE`s |
| `publishes_writes_whole` | no | no | no | no (knob: `with_whole_publish`) | no | yes: PUT and multipart completion | no |
| `supports_atomic_replace_rename` | yes | no | yes: `ReplaceIfExists` | no | no | no | yes: one `RENAME` |
| `open_read_stream` | yes: spawn_blocking | yes: owned download | yes: channel-backed | yes: in-memory | yes: core `ArchiveEntryReader` | yes: ranged GET, body pulled per chunk | yes: windowed positioned READs, depth 8 |
| `read_range` | yes: `pread` | yes: `GetPartialObject64` | yes: positioned READ | no | no | yes: ranged GET | yes: the same window |
| `supports_share_links` | no | no | no | no | no | yes: presigned GET, signed offline | no |
| `renames_can_copy` | no | no | no | no (knob: `with_renames_by_copy`) | no | yes: a folder, or an object past the part floor | no |
| `write_from_stream` | yes: spawn_blocking | yes: streaming | yes: streaming | yes: in-memory | no (mutation planned) | yes: final key, one streamed PUT or a multipart upload | yes: `UNSTABLE` WRITE spans, each vouched for by a `COMMIT` |
| `can_watch_listings` | yes: FSEvents/inotify | no (own USB watcher) | no (own smb2 CHANGE_NOTIFY watcher) | no | no (own content watch on the `.zip`) | no (S3 has no change feed a client holds) | no (polls: one `GETATTR` per shown folder every 3 s) |
| `listing_watch_coverage` | path-level (WATCHER_MANAGER); `ThisMachineOnly` on a network mount | volume-level `EveryWriter` (device connected) | volume-level `EveryWriter` (watcher + Direct) | `None` (default) | `EveryWriter` while the content watch lives | `None` (default) | `None` (default; a poll can't vouch for a pre-flight) |
| `supports_local_fs_access` | yes (default) | no | no | no | no (inner paths) | no | no |
| `paths_are_os_visible` | yes (inherited) | no (inherited) | yes: OVERRIDE while its mount lives | no (inherited) | no (inherited) | no (inherited) | no (inherited) |
| `local_path` | yes: `Some(root)` | `None` | `None` | `None` | `None` | `None` | `None` |
| `notify_mutation` | default (std::fs) | yes: MTP `get_metadata` | yes: smb2 `get_metadata` | yes: in-memory | n/a (read-only) | yes: the write's own verifying HEAD, else a stat | yes: the shared `PatchSource` patcher, one stat |
| `create_directory_errors_on_existing_dir` | yes (default) | no (protocol allows dup names) | yes (default) | yes (default) | n/a (read-only) | yes: checked before the marker is written | yes: `MKDIR`'s `EXIST` |
| `scanner` / `watcher` (indexing) | yes / yes | no | no | no | no | no (every request costs money) | no |
| `rerooted` | yes: new instance | `None` (device-anchored) | yes: new instance, shared session; `None` for an unrecorded root when anchored inside the share | `None` (default) | `None` (inner paths) | `None` (default) | `None` (default) |
| `on_unmount` | default | default | yes: drops smb2 session | default | default | yes: drops the client | yes: ends the session, `UMNT` best effort |
| `on_superseded` | default | default | yes: retires id, keeps session | default | default | yes: retires id, keeps client | yes: retires id, keeps connection |
| `connection_state` | `None` | `None` | yes | `None` | `None` | yes | yes |
| `backend_kind` | `Local` (default) | `Mtp` | `Smb` | `Archive` | `GitPortal` | `S3` | `Nfs` |
| `space_poll_interval` | 2 s (default) | 5 s | 5 s | `None` | `None` | `None` | 5 s |
| `lane_key` / `get_space_info` | mount root / statvfs+NSURL | device serial / device | server+share / smb2 | root or override / configured | **parent's** / **parent's** | account (endpoint + key id) / `NotSupported` | server (host + canonical port) / `FSSTAT` |
| `max_concurrent_ops` | 4..=16 (core-based) | 1 (USB bulk serial) | `network.smbConcurrency` | 32 | 1 (initial cap) | 4 (constant) | 4 (constant) |
| `operations_are_local` | yes: `true` | `false` | `false` | yes: `true` | `false` | `false` | `false` |

Legend: `yes` = implemented, `no` = opted out (default or explicitly), ⚠️ = implemented but suboptimal (memory-heavy or otherwise worth revisiting).

`S3Volume` is one place on an S3 account (a bucket, or the account root that lists them). It lists, stats, reads,
writes (to the final key: `publishes_writes_whole`), copies on the server within the account, and mints share links
(`crates/cmdr-s3/CLAUDE.md`). A folder or a big object renames by copy (`rename_work`). Its `lane_key` is the ACCOUNT,
since every bucket under one key shares the endpoint's request budget.

`NfsVolume` is one export on an NFSv3 server, through Cmdr's own user-space client (`crates/cmdr-nfs/CLAUDE.md`). Its
`lane_key` is the SERVER, since two exports on one NAS share its disks and its link. It has no change notification to
subscribe to, so it is the one backend that polls, and only the folders panes show (`ListingHost::open_listing_paths`).

`ArchiveVolume` is the read-only zip backend (`crates/cmdr-archive/CLAUDE.md`); its `lane_key` and
`get_space_info` uniquely delegate to a **parent** volume (the volume storing the `.zip`), so archive work shares the
device's lane and the space check sees the parent drive's real free space.

When adding a new volume, add a column for it and fill in each row. The matrix doubles as a self-review: gaps will stare back at you.

## Streaming patterns

Reads and writes have different shapes because the consumer relationship is different:

- **Reads** return a `VolumeReadStream` that an external caller polls. The download handle has to live past the function call and cross async contexts. That's where the lifetime/ownership gymnastics below come from.
- **Writes** consume a stream (or a local file) inside the method itself. The chunk loop is the consumer, so there's nothing to hand off. For backends with a `'static` writer (smb2 0.9's owned `FileWriter`, mtp-rs's `upload_stream`), drive the writer directly on a cloned session handle — no lock held across I/O. For backends whose writer borrows from the session, hold the session lock for the chunk loop's duration. `SmbVolume::write_from_stream` is the reference implementation: clone the session once, open the smb2 `FileWriter` on the clone, loop `write_chunk`, call `finish()` on success or `abort()` on cancel. No task spawn, no channel, no self-referential struct, no client mutex held while WRITEs are in flight.

Both sides carry `StreamLength`. Real-file readers return `Known(size)` and existing transfer callers preserve it.
Generated readers return `Unknown`; zero remains the exact length of an empty stream and is never used as a sentinel.
Writers match the length before I/O. Progress is one `StreamWriteProgress` payload with cumulative bytes and the same
declared length, so callbacks cannot swap two positional byte counts.

The rest of this section is about **read-side** lifetime handling. Which pattern to pick depends on whether your protocol SDK's download handle is `'static` or borrowed.

### Pattern A: cached session + bounded windows (use when the SDK exposes a stateless partial-read primitive)

If the SDK can read an arbitrary byte range on demand (no held streaming handle), cache the resolved session in your stream struct and issue one bounded read per `next_chunk`. Nothing is held between reads, so there's no lifetime gymnastics, no task, and no channel. **Example: `MtpReadStream`** (`crates/cmdr-mtp/src/volume/streams.rs`), which pulls mtp-rs's `FileDownload` one window per call (one `GetPartialObject64` each).

```rust
struct MtpReadStream {
    session: MtpReadSession,  // caches the mtp-rs FileDownload (owns size/offset/EOF)
    device_id: String,
}
```

`next_chunk()` delegates to the connection layer's `read_next_window`, which takes the per-device lock for one window. The window bookkeeping (size, offset, clamp-to-remaining, EOF, short reads, the 0-byte-before-EOF stall guard) lives in mtp-rs's `FileDownload`, not here. MTP also shows the edge of this pattern: a device without partial reads gets one held-open transfer, so the session keeps the device lock between calls and its cancel and drop stop that transfer. Both paths and the lock invariant live in `crates/cmdr-mtp/src/connection/DETAILS.md` § "Bounded-window reads".

### Pattern B: channel-backed stream (use when the SDK's download type borrows `&mut Connection`)

If the SDK's download handle holds a borrow against the session (like `smb2::FileDownload<'a>` borrowing `&'a mut Connection`), you can't stuff it into a `'static` struct. Use a background producer task that holds an `OwnedMutexGuard` over the session, drives the download, and feeds chunks through a bounded mpsc channel. The consumer half is shared: `cmdr_fs::volume::ChannelReadStream` (the channel, the drop-cancellation, the progress counters), so a backend writes only its producer. **Examples**: `crates/cmdr-smb/src/volume/read_stream.rs` → `open_smb_download_stream`, and `crates/cmdr-sftp/src/volume/streams.rs` → `open_read_stream_impl`.

Key building blocks:
- `Arc<tokio::sync::Mutex<Session>>` so the task can call `lock_owned()` and own the guard until done.
- Bounded mpsc channel (capacity ~4) for backpressure. Peak memory is `capacity × chunk_size`, a few MB regardless of file size.
- Oneshot channel for the total size (reported before the first chunk so the consumer sees the correct `total_size()` synchronously).
- Oneshot channel for cancellation. `Drop` on the stream sends the signal, producer breaks its loop and releases the guard.
- If the session state (connection health) can transition on protocol errors, wrap the state atomic in `Arc<AtomicU8>` so the task can update it from outside `&self` context.

### Anti-pattern: pre-buffering the whole file

Don't slurp the whole file into a `Vec<u8>` before yielding chunks. For an 8 GB file that means an 8 GB allocation. If the consumer API is stream-shaped, the producer should stream too.

The same rule applies to write paths: `write_from_stream` must drive the backend's chunk-by-chunk writer (for example, smb2's `FileWriter`) rather than slurping the source into a `Vec<u8>` first. See the "Streaming requirement" section on each Volume trait method's doc comment.

## Path handling gotchas

### The two dialects, and who reconciles them

The UI speaks two path dialects, and a leading `/` doesn't tell them apart:

- A **pane** sends the absolute path it displays (`/Volumes/testshare/photos`).
- The **transfer dialog's destination box** is VOLUME-RELATIVE (`/photos`), because the volume is a separate dropdown
  beside it. Same for the conflict scan and the exists-probe that feed that box.

`cmdr_fs::volume::root_anchored(root, path)` folds both into the absolute, root-anchored form: every spelling of the
root (empty, `.`, `/`) is the root itself; a path already under the root (matched by whole COMPONENTS, so
`/Volumes/testshare-1` is not under `/Volumes/testshare`) passes through; anything else is volume-relative and hangs off the
root. It's idempotent, so a call site anchors without knowing which dialect it holds, and a scheme-shaped root
(`mtp://device/storage`) works the same.

**The CALLER anchors; the backend stays strict.** `SmbVolume::to_smb_path` answers `NotFound` for an absolute path
outside its mount rather than guessing at the dialect, because guessing addressed real files at the wrong place. That
strictness is why the anchoring has to happen: an unanchored `/photos` reached the SMB backend as an out-of-mount
absolute path and failed a move into a share subfolder in 2 ms, before any I/O, reporting the DESTINATION as a missing
source (`SourceNotFound`, since `map_volume_error` maps every `VolumeError::NotFound` to it). Anchoring at the IPC
boundary is `commands/file_system/volume_copy.rs::resolve_dest_path`, which every copy / move / compress / scan
destination goes through, plus `path_exists`.

- **`LocalPosixVolume::resolve`** is `root_anchored` (that shared rule is what makes an O_EXCL reservation in
  `transfer/volume/conflict.rs` land where `write_from_stream` will later write, and a `note_pending_write_for_cmdr`
  registration match the path the writer hits).
- **`MtpVolume::to_mtp_path`**: strips the `mtp://{device}/{storage}/` URL prefix and leading slashes, returning the
  bare relative path the MTP library expects. Lenient about a bare `/DCIM`, which is why MTP never showed the failure
  SMB did.
- **`InMemoryVolume::normalize`**: always resolves to an absolute path anchored at `/`.

## Integration status

`LocalPosixVolume` is wired into the indexing subsystem. `VolumeManager` is actively used.

## Key decisions

**Decision**: Trait with optional methods defaulting to `NotSupported`/`false`
**Why**: New volume types (SMB, S3, FTP) will have vastly different capability sets. Forcing every implementor to stub out every method would be noisy and error-prone. Defaults let new backends start with just `list_directory` + `get_metadata` and opt in to capabilities incrementally. The alternative (a capabilities bitfield) would require runtime checks everywhere and couldn't express return-type differences.

**Decision**: drive indexing has no hook on `Volume`
**Why**: the indexer reaches a volume in exactly two ways, and neither wants a per-volume plugin object. The local disk is scanned and watched by concrete calls from the lifecycle layer, chosen by volume KIND; every other transport is walked through `Volume::list_directory`. A `scanner()` / `watcher()` pair on the trait was written for "future backends", and the backends that arrived (SMB, MTP) chose the BFS shape instead, so it sat uncalled. Don't re-add it: an abstraction with one implementor and no caller costs a real dependency (`file_system` → `indexing`) to buy nothing.

**Decision**: `Volume` trait is async (methods return `Pin<Box<dyn Future>>`)
**Why**: MTP and SMB operations are inherently async (USB bulk transfers, network I/O). The previous sync trait required `block_on` bridges that risked nested-runtime panics in cross-volume streaming. The async trait lets MTP and SMB call their async backends directly. `LocalPosixVolume` wraps its blocking I/O in `spawn_blocking`. Sync-only methods (`name()`, `root()`, `supports_*()`, capability flags) remain non-async.

**Decision**: `VolumeError` stores `String` messages, not the original `std::io::Error`
**Why**: `std::io::Error` is not `Clone`, but `VolumeError` needs to be `Clone` for ergonomic error propagation across thread boundaries and for serialization to the frontend. Storing the formatted message loses the original error type but keeps the information that matters for user-facing error messages. The `IoError` variant also carries `raw_os_error: Option<i32>` so the friendly error mapper can match on platform-specific errno codes.

**Decision**: there is no `From<std::io::Error> for VolumeError`; io errors convert through `VolumeError::from_io_at(&err, path)`
**Why**: `NotFound`, `PermissionDenied`, and `AlreadyExists` are defined to carry the PATH, and `transfer_error.rs::map_volume_error` forwards that payload into `SourceNotFound { path }`, which the frontend renders as the name of the file the user is missing. A bare `io::Error` has no path inside it, so a blanket `From` could only put the errno's own sentence there, and every `?` on an io error silently did. Removing the impl makes the compiler ask "which path?" at each site; `from_io_without_path` is the explicit escape for a pipe, socket, or already-open handle, where the three path-carrying variants have nothing honest to carry. Held by `cmdr_fs::volume::conformance::assert_not_found_carries_the_path`, now wired into every backend. `from_io_at` also lifts the kinds with a typed home (read-only filesystem, full disk or quota, a name the filesystem can't hold, is-a-directory), the way `cmdr-adb` does, so a copy onto a mounted installer image reads as a read-only destination instead of a generic failure. Every other errno stays on `IoError`, because `note_root_failure` and transfer retry dispatch on it; the list and that guardrail live on `from_io_at`'s doc comment.

**Decision**: `LocalPosixVolume` uses `symlink_metadata` for `exists()` instead of `Path::exists()`
**Why**: `Path::exists()` follows symlinks. A dangling symlink returns `false`, which would make the volume claim a file doesn't exist when it visibly does in a directory listing. `symlink_metadata` detects the symlink itself, matching what the user sees.

**Decision**: `notify_mutation` lives on the Volume trait, not in Tauri commands
**Why**: Every mutation method (`create_file`, `create_directory`, `delete`, `rename`) knows what changed. Adding the notification call at the end of each method keeps it colocated with the mutation. The alternative (notification calls in every Tauri command) is fragile, easy to miss a call site.

### Registration covers the whole mount table

**Decision**: `mount_registration::register_every_mount` registers every row of the kernel's mount table this account
can reach at startup, browsable or not, and it is the only way a mount becomes a registered volume (the mount watcher and the listing's adoption
path go through the same module). What the volume SWITCHER publishes stays a separate, stricter question that
`crates/cmdr-volumes/src/discovery/platform/macos/mounts.rs` answers.

**Why**: path resolution and volume registration were two different answers to "which volumes exist", and resolution's
was bigger. `resolve_path_volume_fast` reads `statfs`, so it mints an ID for any mount; registration took
`get_attached_volumes()`, which required a `/Volumes/` prefix. Every mount elsewhere therefore resolved to an ID nothing
served, and the listing ended in `VolumeError::NotFound` with the pane on a dead end. Users
hit it through cloud clients that mount into the home folder (pCloud's `~/pCloud Drive` is `pcloudfs`, a real mount, and
a favorite pointing at it failed every time), and it was reproducible with any `mount -t hfs` outside `/Volumes`.

The asymmetry is what makes the rule one-directional: registering a mount nothing resolves to costs a HashMap entry,
while skipping one that resolution can name costs the user their folder. So the sweep never filters. It's cheap because
registration is an insert plus the arrival listeners, and `register_if_absent` keeps every incumbent, so it can't
downgrade an upgraded `smb2` session or rename a switcher row (discovery re-registers those with their pretty names
right after).

**The one row the sweep leaves out** is another account's own mount (a second user's cloud or FUSE drive), which this
account can't open, so resolution has no business naming it either. The platform's `registrable_mount_roots` draws that
line, and the mount watcher asks the same question; adoption below still covers the case where `statfs` does answer for
a path inside one. The rule and its evidence: `crates/cmdr-volumes/src/discovery/DETAILS.md` § "Another account's mounts" (Linux:
`crates/cmdr-volumes/src/discovery/platform/linux/DETAILS.md` § "Another account's FUSE mounts").

**Adoption**, the net under the sweep: a listing whose ID nothing serves asks whether the mount under its path derives
exactly that ID, and registers it if so (`adopt_mount_serving`). It covers the two gaps a startup sweep can't: a
filesystem mounted while Cmdr runs that posts no `NSWorkspace` notification (FUSE and NFS-backed cloud drives don't, so
the watcher never hears), and a tab restored before the sweep finishes (discovery runs off the main thread deliberately,
so a resolve can beat it).

❗ The ID equality check is the whole safety argument, and adoption may never be loosened past it. Asking the SAME
funnel what the live mount is called, and requiring the answer to equal the requested ID, means adoption can only ever
confirm what the caller already believed: it can't invent a volume, can't answer for a disconnected phone or a saved
server (those IDs derive from no mount, so they never match and keep their `NotConnected` answer), and can't bind a
path to a drive it isn't on. For the same reason the registration then uses the ID the probe proved rather than
re-deriving it, which would reopen a window for a mount change to bind the path elsewhere.

### Recursive destination create

**Decision**: `Volume::create_directory_all` is a trait DEFAULT (mkdir -p), not a per-backend method
**Why**: The volume-aware transfer pipelines (`copy_volumes_with_progress` / `move_volumes_with_progress` / `move_within_same_volume_with_progress`) need to auto-create a missing destination folder on EVERY backend, matching the local-FS `ensure_destination_dir`. A default method built on the existing `is_directory()` + `create_directory()` primitives gives every backend (local, SMB, MTP, in-memory) the behavior for free, with no `smb2`/`mtp-rs` changes. The default walks `dest`'s ancestors leaf→root until one leads to a directory, then creates the missing ones shallowest-first; one that exists and leads anywhere else stops it with `NotADirectory` before anything is created (a bare `exists()` stopped at a FILE just as happily). Probing per component before creating is what makes it safe on backends whose `create_directory` can't signal a collision (`MtpVolume`, `create_directory_errors_on_existing_dir() == false`, which would otherwise make a duplicate same-name sibling): the helper never calls `create_directory` on a level it already saw exist. An `AlreadyExists` from `create_directory` (a concurrent op won the race) is also treated as success, so re-creating an existing ancestor is a no-op. The leaf-first walk keeps the network/IPC round-trips minimal — when only the leaf is new, it's one probe plus one `create_directory`. Backends override only if they gain a cheaper native recursive mkdir; SMB and MTP don't, so the per-component loop is correct there. Wired into the transfer gate AFTER the dest-inside-source guard (same order as local), so a copy can't create a folder inside its own source. Covered by `inmemory_test.rs` (the trait default, idempotency, partial-tree, typed-failure, and MTP-semantics no-duplicate cases), the cross/same-volume in-memory transfer tests, and the Docker SMB `smb_integration_copy_creates_missing_nested_dest`. MTP recursive-create rides the shared default + the `errors_on_existing` pre-check path; it lacks a device test (no mockable MTP harness).

**Decision**: `Volume::scan_for_copy_batch` returns `BatchScanResult { aggregate, per_path }`
**Why**: The copy engine needs per-source type+size hints (`is_directory`, `total_bytes`) for its `source_hints` map, which seeds conflict detection and feeds the SMB compound fast-path's size hint. Returning both at once (one trait call, one round-trip per backend) avoids the N separate `scan_for_copy` calls that an aggregate-only batch API would force. Scan-preview callers that only want the aggregate just read `.aggregate`. `LocalPosixVolume` and `InMemoryVolume` inherit the default (serial per-path loop, cheap); `MtpVolume` preserves its "group by parent dir" batch; `SmbVolume` overrides with the pipelined stat path. See `backends/CLAUDE.md` for the per-backend overrides.

**Decision**: All cross-volume copy flows through `open_read_stream` / `write_from_stream`
**Why**: The three plausible copy paths (local↔local, local↔volume, volume↔volume) all reduce to "open a reader, pipe to a writer." The APFS clonefile fast path is the only one with a real capability difference. Routing the other two through a single streaming path means new backends (S3, WebDAV, FTP) implement two methods instead of four, concurrency lives in one place (`volume/copy.rs`), and features like resume / checksum / progress benefit every direction at once. Don't reintroduce `export_to_local` / `import_from_local`.

**Decision**: `Volume::list_directory` / `scan_for_copy_batch_with_boundary` callbacks take a `ListingProgress { files, dirs, bytes }` struct (not `Fn(usize)` — files-only).
**Why**: A files-only count makes MTP and Direct SMB scan previews show "0 bytes / N files / 0 dirs" climbing through the scan, because `run_volume_scan_preview` has nothing else to forward to the mid-stream `scan-preview-progress` event. The struct lets each backend track running file count, dir count, and byte total as it enumerates entries (MTP per-handle in `crates/cmdr-mtp/src/connection/directory_ops.rs`, SMB in a single tally pass after `list_directory_impl`, the default trait impl in `scan_for_copy_batch_with_boundary`). Self-documenting field semantics; room to grow (symlinks, special files). Streaming-listing UI callers (`commands/file_system/listing.rs`) read `progress.entries()` (= `files + dirs`) which preserves their "Loaded N entries…" display. The baseline-shift logic in `run_oracle_aware_batch_scan` shifts files / dirs / bytes together so cross-group accumulation stays cumulative. Pinned by `scan_preview_listing_progress_tests`.

**Decision**: Progress callbacks use `&dyn Fn(StreamWriteProgress) -> ControlFlow<()>`, not `FnMut`
**Why**: One named payload prevents cumulative bytes and expected length from being swapped, while `Fn` keeps the
`Volume` trait object-safe. Callers use atomics or cells when they need interior mutation.

**Decision**: `on_unmount()` trait method instead of `Any` downcasting
**Why**: Avoids runtime type checking, extensible for future volume types (S3, FTP might also need cleanup), consistent with the trait's design of optional methods with default no-ops.

### File in use

`VolumeError::FileInUse(path)` means one thing: someone else has this file open (another app, another computer, the server itself), and closing it there, then retrying, is the way out. The transfer dialog, the rename line, and the viewer all word it that way (cmdr-reports#110). A backend maps its own spelling of that fact to it, carrying the path, and ❌ nothing else: a busy mount or device is `OsErrorClass::Busy` (`EBUSY`), read as `ResourceBusy`, which no app closing fixes.

Mapped (verified by reading each mapper and its protocol's status set, 2026-11-12):

- **SMB**: smb2's `ErrorKind::SharingViolation` (`STATUS_SHARING_VIOLATION`, `STATUS_FILE_LOCK_CONFLICT`), `crates/cmdr-smb/src/volume/mapping.rs`.
- **WebDAV**: `423 Locked` (RFC 4918 § 11.3: another client holds a WebDAV lock, the way an office app editing over WebDAV does), `crates/cmdr-webdav/src/errors.rs::map_status`. It used to be an `IoError` of class `Busy`; the listing reads both as `ResourceBusy`, so only the transfer dialog and the rename line changed.
- **Local, Windows**: `ERROR_SHARING_VIOLATION` (32) and `ERROR_LOCK_VIOLATION` (33), class `OsErrorClass::InUseByAnotherApp`, in `VolumeError::from_io_at` and, for the local copy engine, `cmdr-operations`' `classify_io_error` (`WriteOperationError::FileInUse`). The viewer's `From<io::Error>` maps it too.

Deliberately left alone:

- **Local macOS and Linux `EBUSY`**: a mount point or device in use, not a file someone has open. Stays `Busy`.
- **Local `ETXTBSY`** (writing an executable that's running): close in meaning, but rare in a file manager (overwriting a program while it runs, mostly on Linux; not characterized on macOS), and `InUseByAnotherApp` has no Unix code by design (`os_error/mod.rs`), which `io_of_class` relies on. Stays `Other`.
- **SFTP**: the v3 protocol every server speaks has no lock status (`SSH_FX_LOCK_CONFLICT` is v6), and OpenSSH's `sftp-server` folds `EBUSY` and friends into `SSH_FX_FAILURE`, which is also every other failure. Nothing to tell apart.
- **NFS**: v3's status set has no lock or share-deny status (locks live in the separate NLM protocol; `NFS4ERR_LOCKED` / `NFS4ERR_SHARE_DENIED` are v4, which Cmdr doesn't speak). `JUKEBOX` is "try later", not "someone has it open", and stays `WouldBlock`.
- **S3**: objects have no open handles; Object Lock is retention, which a close can't fix.
- **MTP**: `DeviceBusy` is the whole PHONE refusing a transaction, not one file, and stays its own variant.
- **ADB**: the device's `EBUSY` stays `Busy` (same reason as local). Its `ETXTBSY` (26) isn't in the device table, so it stays `Other`, for the same reason as local.

## Gotchas

**Gotcha**: `LocalPosixVolume::resolve` has a three-way branch for absolute paths
**Why**: The frontend sometimes sends full absolute paths (like `/Users/test_user_4/Documents`), not paths relative to the volume root. If the volume root is `/Users/test_user_4/Dropbox`, the resolve logic must detect whether the absolute path is already inside the root (pass through), whether the root is `/` (pass through), or neither (strip leading `/` and join). Getting this wrong silently serves the wrong directory.

**Gotcha**: `write_from_stream` is a mutation; call `notify_mutation` on success on backends with unreliable out-of-band notifications
**Why**: `write_from_stream` originally relied on the SMB CHANGE_NOTIFY watcher / MTP USB event loop to patch the listing cache after a cross-volume copy. Both are lossy under load: the smb2 watcher keeps one outstanding `CHANGE_NOTIFY` request at a time, and Samba drops events that arrive between consecutive responses (real reproduction: 9 files copied, 4 events delivered, destination pane showed 4 files until the user navigated away and back — files written fine, only the cache was stale). Many MTP devices emit no self-mutation events at all. The other mutation methods (`create_file`, `create_directory`, `delete`, `rename`) already call `self.notify_mutation(...)` after success; `write_from_stream` must too. `LocalPosixVolume` is the exception: FSEvents is reliable, so local mutations don't need the extra patch. The "After each successful mutation, call `self.notify_mutation(...)`" rule in the Tier 2 checklist includes `write_from_stream`.

**Decision**: `SpaceInfo` is a two-variant enum (`Bounded` / `Unbounded`), not three `Option`s
**Why**: A volume either has a total or it doesn't, and the two answers need different UI. Storage with no ceiling still knows what it holds, and a stock Nextcloud account is exactly that: RFC 4331 answers `quota-available-bytes: -3` (sabre/dav's unlimited sentinel) beside a real `quota-used-bytes`. Three `Option`s would let a caller build an `available` with no `total`, which is a percentage with no denominator, and every consumer would then owe a guard: the pane's bar would fill at an invented width, and the 80% / 95% severity bands would fire on a volume that can't run out. As an enum that value can't be constructed, so the guard is the type rather than a rule. `available_bytes()` returns `Option<u64>` and is the one accessor the free-space pre-flight reads (`crates/cmdr-operations/src/transfer/volume/DETAILS.md`); the frontend's `getUsageBar` is its twin, answering `null` where there's no bar to draw (`src/lib/file-explorer/DETAILS.md`). The whole enum crosses IPC, so an unbounded reading survives all the way to the indicator.

**Gotcha**: On macOS, never use `statvfs` alone for disk space. Use `NSURLVolumeAvailableCapacityForImportantUsageKey`
**Why**: `statvfs` reports only physically free blocks and ignores purgeable space (APFS snapshots, iCloud caches), which can be tens of GB. This causes inconsistent numbers between the status bar (NSURL API) and copy validation (`statvfs`), and prematurely blocks copies that would succeed. `get_space_info_for_path` (`crates/cmdr-local/src/space.rs`) calls `get_volume_space()` on macOS and falls back to `statvfs` on Linux.

## Testing

- **E2E error injection**: The `Volume` trait has an `inject_error(&self, errno: i32)` method behind the `playwright-e2e` feature flag. `LocalPosixVolume` and `InMemoryVolume` implement it. The next `list_directory` call returns the injected errno, then clears it (single-shot, so retry tests work). Default is no-op.
- `inmemory_test.rs`: integration tests combining `InMemoryVolume` + `VolumeManager`, streaming state, sort helpers
- `mtp_scan_oracle_tests.rs`, `smb_scan_oracle_tests.rs`: oracle-aware batch-scan integration tests for MTP and SMB
- `smb_index_scan_test.rs`, `smb_media_fetch_integration_test.rs`: the two Docker-gated cells where `cmdr-index` meets a
  real `cmdr-smb` session (the BFS scanner, and media enrichment's byte fetcher). They live app-side because only this
  side can build both halves; the fixtures come from `operations_host::backend_suites::smb_test_support`

`LocalPosixVolume`'s own tests are in its crate (`crates/cmdr-local/DETAILS.md` § "Testing"); `MtpVolume`'s live
with it in `crates/cmdr-mtp/src/volume/`. A crate backend's app-side cells sit beside the app code they assert on, not
here or there: `crates/cmdr-smb/DETAILS.md` § "Which side a test lives on".

## Mutation notification

`Volume::notify_mutation`'s trait default is a **no-op**, and that's deliberate: the trait lives in `cmdr-fs`, which
knows nothing about the listing cache. Every backend that can be mutated overrides it.

- `LocalPosixVolume` calls `cmdr_local::mutation::patch_listing_after_local_mutation`, which stats the affected
  entry through `std::fs` and turns it into the right `DirectoryChange`. It needs no git exception: a path in a virtual
  `.git` tree never reaches this volume, because `resolve` routed it to the portal.
- `SmbVolume` and `MtpVolume` build the entry from their own protocol's `get_metadata` (faster than `std::fs` would be,
  and on MTP `std::fs` isn't an option at all) and report through their `VolumeHost`'s `ListingHost::directory_changed`, which reaches the same composer.
- `ArchiveVolume` never calls it, because it implements no mutation: `create_file`, `delete`, `rename`, and
  `write_from_stream` inherit the trait's `NotSupported` default, and `create_directory_all` overrides it only to
  return the same (pinned by `volume_test.rs::every_mutation_is_unsupported`). Zip edits are real, but they go around
  this backend: `cmdr_operations::archive_edit` drives `ArchiveMutator` against the containing filesystem, so the
  `.zip` file's OWN volume is what notifies. `crates/cmdr-operations/src/rename.rs` takes a plain `get` rather than `resolve`
  for exactly that reason: a rename must never route to the `ArchiveVolume`.

**Why it's a no-op rather than a required method**: making it required would force ~45 `impl Volume for` sites — mostly
test doubles — to each write `Box::pin(async {})` for no gain. The no-op is also more correct than the local-FS default
it replaced, which had `InMemoryVolume` and every test double statting the real filesystem.

**The cost, stated plainly**: a new mutable backend that forgets to override this gets a silently stale destination
pane rather than a free correct one. That's what the `CLAUDE.md` guardrail and the Tier 2 checklist above are for.
