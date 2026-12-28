# cmdr-local details

Pull-tier docs for the local backend: decisions, the reader, space, the rename primitive, the tests, and the capped
surface. Must-knows live in `CLAUDE.md`. The trait shape, capability matrix, and streaming patterns every backend shares
are `apps/desktop/src-tauri/src/file_system/volume/DETAILS.md`.

## Decisions

**Decision**: `LocalPosixVolume` is a crate of its own, like every other backend **Why**: so the write engine can depend
on a crate for every local primitive (the backend, the reader, the no-replace rename, space, the mount probes) without
depending on the app. Folding it into `cmdr-fs` was rejected: that crate is shared vocabulary every backend builds on,
and the local backend brings objc2/NSURL and the live-space memo with it.

**Decision**: `xattr` and `libc` are `cfg(unix)` dependencies **Why**: the backend is a POSIX one, and neither builds
for Windows the way it's used here. A Windows local disk is a sibling backend behind the same `Volume` trait, not `cfg`
arms through this one.

**Decision**: `LocalPosixVolume` takes a `VolumeHost` at construction, like every backend crate **Why**: its couplings
were the app's LOCAL machinery rather than a protocol: the pane patch after a mutation, the watch-coverage oracle, and
the panes' name order, plus space, macOS metadata, and the mount probes. The first three are `ListingHost` calls
(`directory_changed`, `local_watch_coverage`, `sort_listing`; the app answers them in
`apps/desktop/src-tauri/src/host_wiring/listing/backends.rs`), and the rest is OS-probe code that lives here, so the
backend names nothing in the app. `patch_listing_after_local_mutation` stays the backend's own: it `std::fs`-stats the
changed entry, which no backend on a protocol can do, and names the folder to the host by its app path (POSIX: the
native path through `from_native`, a name that isn't Unicode text with its escape; a path it refuses keys no pane, so
its patch is skipped and logged). The host is a required argument, ❗ never a default: a production volume on
`VolumeHost::detached()` would silently turn off the scan oracle's fast path and leave panes stale after every local
copy. The git portal is ❌ not a coupling: it reaches a repo's virtual trees through a route plus a listing overlay, and
`local_posix.rs` names git nowhere (`crates/cmdr-drives/src/git/DETAILS.md` § "Two seams, no hooks"). Seam rationale:
`crates/cmdr-fs/src/volume/host/DETAILS.md`.

**Decision**: a `Volume` method's blocking work goes to an ambient `tokio::task::spawn_blocking`, not to
`self.host.runtime()` **Why**: a `Volume` method runs on its CALLER's runtime, as every backend's does (SMB, SFTP,
WebDAV, and archive spawn the same way): the trait is runtime-agnostic, and the caller (the write engine, a pane
listing) already chose which runtime polls the future. Routing only the blocking half to the host's would split one call
across two pools for nothing; in production both are the app runtime. The write engine's own spawn rule
(`crates/cmdr-operations/src/host/CLAUDE.md`) covers the engine, not the backends it drives.

**Decision**: the mount probes the engine and `volumes*/` ask live here, and their callers name this crate **Why**:
they're the same OS-probe code the backend's own answers need (the `getfsstat` snapshot in `mount_table.rs`, `statfs` in
`statfs.rs`, `/proc/mounts` in `linux_mounts.rs`, the filesystem behind a path and whether it's a network one in
`filesystem_kind.rs`, which on Linux resolves the path's links first, since the table is matched by text), and none of
them knows the app. The platform-free classification they feed (`FilesystemKind`, `MaxFileSize`, `mount_is_local_disk`)
is `cmdr_fs::filesystem_kind`. What stays app-side is policy over the snapshot: which rows the switcher shows, and whose
mount is another account's own
(`crates/cmdr-volumes/src/discovery/platform/macos/mounts.rs::mount_is_private_to_another_user`).

**Decision**: `write_from_stream` hands each file to its drive (`cmdr_fs::durable::sync_to_drive`, a plain `fsync` on
macOS) and notes it and its parent directory in the volume's `DeviceBarriers`; `Volume::flush_writes` runs the closing
pass (each noted directory's `fsync`, then one `F_FULLFSYNC` per device written). **Why**: Every cross-volume copy/move
that lands on a local disk (MTP → Local, SMB → Local, USB import) flows through this one method. A bare `file.flush()`
is a userspace no-op on a raw `std::fs::File`, so without a sync the bytes would sit only in the OS page cache when the
op reports "complete", letting the user eject or sleep and lose data (on a move, from both sides). A plain `fsync` stops
at the drive's cache on macOS, though, and the barrier past it costs ~4 ms a file on an internal SSD and far more on a
spinning disk, which made a many-small-file import ~30x slower than Finder (#1145). One barrier covers every file handed
over before it, so the volume barriers on an interval (2 s) and in `flush_writes`, and each directory gets one `fsync`
per pass however many files it gained (it used to be one per file). The caller owes `flush_writes` before it reports a
write done or deletes a source: the volume copy, the cross-volume move (before each sweep), archive move-out, fresh
compress, the remote archive upload, and the drag-out fulfillment all run it. The tracker lives on the volume, so two
operations writing through one volume share it, which only adds coverage: a barrier for one op covers the other's
earlier files, and each still runs its own close. A per-file sync that refuses doesn't fail its write (the bytes are
written); it waits in the tracker (`DeviceBarriers::note_unconfirmed`), and the next `flush_writes` answers it, so a
move keeps its source. It used to be logged and nothing else, which on Linux or a network mount, where no barrier
follows, let a move delete sources over it. The directory syncs stay best-effort (logged under
`target: "write_durability"`; a link has no bytes to sync, so `create_symlink` notes its directory,
`DeviceBarriers::owe_dir`), and a refused barrier is an `IoError` naming the item it went through. Shared tracker,
shared answers: a refused sync answers whichever operation flushes next (`streams.rs::flush_writes`), and besides that
only its own write says it (`StreamWritten::is_unsynced`). The sync stays per file here, unlike the local engine's,
which waits for the pass: this engine's copies run concurrently and overlap their syncs, and a pass that took them over
measured slower. Non-local backends keep the default `Ok`: durability there is the device's or server's concern once it
answered. The rule and its measurements: `crates/cmdr-operations/src/transfer/DETAILS.md` § Durability. Pinned by
`local_posix_durability_test.rs` (content through the finish path, no barrier until `flush_writes` and then one, a
refused sync failing the flush, and a link covered by it). Unknown-length writes take the same path.

**Decision**: `LocalPosixVolume` overrides `is_directory` and `entry_kind` with a bare `lstat` **Why**: `get_metadata`
also stats a link's target and looks up owner names, none of which answers "what is at this path". Both answers see a
link as the link, which a move engine depends on (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Symlinks are
opaque to a move"); ❌ don't route either through `get_metadata`, whose `is_directory` is true for a link to a folder.
On a mount that may hide links, `entry_kind` and `reached_node` also ask
`cmdr_fs::dir_read::hidden_loops::leads_back_to`.

**Decision**: `LocalPosixVolume` overrides `list_directory_as_source`, and `scan_subtree` filters its walk the same way,
leaving out the AppleDouble sidecars of a FAT or exFAT folder **Why**: the kernel serves `._name` as `name`'s xattrs
there, so a cross-volume copy that also streamed it landed a stray hidden file. The pane's `list_directory` still shows
them, since they're on disk. A level with no `._` name never leaves the async task. `with_sidecar_probe` lets a test
play a FAT volume on APFS. Rule: `crates/cmdr-fs/src/apple_double.rs`; who lists as a source:
`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A source is listed as a source".

## A consumer's test build is a test build here too

`cfg(test)` is set only while this crate compiles its OWN tests, so the app's tests would otherwise run the production
shape of everything below. The `testing` feature (the app turns it on through a dev-dependency) widens exactly what the
app's test build needs, the reach items with `any(test, feature = "testing")` and the behavior gates through
`TEST_FAST_PATHS` (the decision below):

- `space::get_volume_space` answers from `statvfs` (§ "Local volume space"): without it, the #357 stall comes back in
  the write engine's transfer and archive move-out suites and the app's ADB suites.
- `PROGRESS_SAMPLE_INTERVAL` is 1 ms (§ "The local reader").
- `LocalPosixVolume::with_sidecar_probe`, which the write engine's `copy_sidecar_tests.rs` plays a FAT folder with.
- `reading::list_directory_with` / `Lister` / `added_at_by_path`, which force a lister for the parity cells and
  `examples/listing_bench`.

The first two are `cfg!` branches rather than `#[cfg]` items, so both arms compile in every build and neither leaves
dead code behind in the other.

**Decision: the two behavior gates read `TEST_FAST_PATHS` (`lib.rs`), which also requires `debug_assertions`.** Why:
Cargo builds a bench target with its package's dev-dependencies, so the engine's Criterion bench
(`crates/cmdr-operations/benches/transfer_benchmarks.rs`) compiles this crate with `testing` on. Gated on `testing`
alone, the bench measured the fast paths, and `stream_large_file` ran 17% faster than what ships
(`docs/notes/transfer-extraction-baseline.md` § "Criterion, after"). A separate cargo feature can't make the cut: the
engine's own tests need the `statvfs` answer (#357), and one package's tests and benches share one dev-dependency
feature set. The `bench` profile has no `debug_assertions` and every test profile does, so the cut falls exactly between
them. The reach items (`with_sidecar_probe`, `list_directory_with`) stay on `testing` alone: the bench needs them to
compile, and they change no behavior. (verified with a temporary
`const _: () = assert!(cfg!(feature = "testing") && !TEST_FAST_PATHS)`:
`cargo bench -p cmdr-operations --bench transfer_benchmarks -- --test` built and passed,
`cargo check -p cmdr-operations --tests` refused it, 2026-10-17)

## The local reader

`reading.rs` is the local reader: `list_directory_core` (every entry of a folder, built into `FileEntry`s and sorted by
the host's `sort_listing`), `get_single_entry` (one path), and `supported_dates_of` (which dates a folder's listing
carries, `LocalPosixVolume::supported_dates`'s answer). `LocalPosixVolume` lists and stats through it, and so do the
paths that read a local directory with no volume in hand: the app's watcher (its unregistered-volume fallback and its
per-entry re-stat) and `tags.rs`. It's the local backend's reader, not the listing engine's, which is why it sits here
and `cmdr-listing` only sees the `FileEntry`s it returns. `mutation.rs` is the other half:
`patch_listing_after_local_mutation`, what a successful local mutation means for the listing cache
(`apps/desktop/src-tauri/src/file_system/volume/DETAILS.md` § "Mutation notification"). The app's `create.rs` sends its
instant row for mkdir, mkfile, and paste-as-file through it too.

### Two listers, one entry

- **`read_dir`** (`read_dir_entries`): every name, then one `lstat` per entry, plus one `stat` of a link's target
  (through `LinkFollow`) for `is_directory`. Linux, and every macOS filesystem but APFS and HFS+.
- **`getattrlistbulk`** (`crates/cmdr-local/src/reading/bulk.rs`, macOS): one syscall per 64 KiB batch, every attribute
  an entry needs plus the added date in each record, decoded through `cmdr_fs::attr_buf` (the one decoder of that
  layout; `crates/cmdr-fs/DETAILS.md` § "`attr_buf`: the packed attribute layout"). At 100k entries, 1.4× faster warm
  and 1.5–2.7× cold-ish depending on load (`docs/notes/getattrlistbulk-listing-benchmarks-2026-10.md` § "Production
  lister").

**How one is picked.** `bulk::read_entries` opens the folder (`O_DIRECTORY`, the open `opendir` does, so access and TCC
errors are today's) and asks `fstatfs` on that fd: bulk iff `f_fstypename` is `apfs` or `hfs` (`bulk_eligible`).

- **Decision**: an allowlist of filesystem type names, per listing, no cache. **Why**: speed, not support, is the
  question. smbfs supports bulk (a `VOL_CAP_INT_ATTRLIST` probe says yes) but runs it 2.2× slower (it re-enumerates over
  the wire where `lstat` hits its attribute cache); `MNT_LOCAL` alone would admit exFAT, FAT, NTFS, and FUSE; exFAT and
  FAT get bulk through VFS emulation with nothing gained, and FAT's allocated size reads 0; an unknown filesystem keeps
  the proven path. `fstatfs` on the open fd is about a microsecond, answers the root volume listing a folder on another
  filesystem by construction, and can't go stale on a remount that reuses an `fsid`.
- `only_apfs_and_hfs_take_the_bulk_lister` is the only automated proof that FAT and smbfs stay on `read_dir` (no CI box
  mounts either, and ❌ no FAT image: an FSKit `msdos` unmount once panicked a Mac).

**What two Unicode forms of a name are in a folder.** `unicode_forms_of(dir)` (`reading/platform/`) is
`LocalPosixVolume::unicode_forms`'s answer, from the type of the filesystem `dir` is on. ❗ Only APFS may say `OneName`:
macOS's SMB, HFS+, exFAT, and FAT drivers take some look-alike pairs as two files. The evidence and what the answer
decides: `crates/cmdr-fs/DETAILS.md` § "Two Unicode forms of one name".

**Two files under one listed name.** `twin_names.rs` answers which of some paths can reach another file than their
row's, and which new names a folder holds only out of a lookup's reach, from the folder's own names. Why, and who
refuses on it: `crates/cmdr-operations/DETAILS.md` § "Two files under one listed name".
`cmdr_fs::testing::PretendListing` stands in for a doubled listing in tests, since no local disk makes one, and
`PlayedTwin` for a folder that really lists one entry as another.

**Which dates a listing claims.** `supported_dates_of(dir)` is `LocalPosixVolume::supported_dates`'s answer, run on
`spawn_blocking` beside the listing: Added iff `bulk_eligible` (the lister's own predicate), Created iff the folder's
`stat` carries a birth time (macOS always; Linux when `statx` returns `STATX_BTIME`). The cross-backend matrix and the
conformance rule are `crates/cmdr-fs/DETAILS.md` § "Which dates each volume lists".

- **Decision**: claim by construction from what the listers fill, ❌ not from `getattrlist(ATTR_VOL_ATTRIBUTES)`.
  **Why**: a claim that disagrees with the filler either strips a Created date the lister shows (smbfs, exFAT) or claims
  an Added it never fills (an unknown filesystem that validates `ADDEDTIME` stays on `read_dir`). The benchmark's
  `volcaps` agrees with the claim on every filesystem measured
  (`docs/notes/getattrlistbulk-listing-benchmarks-2026-10.md`). `FilesystemKind` is a test oracle, ❌ not the decider.

**One entry builder.** `entry_from_metadata` builds an entry from an `lstat`; `entry_from_lstat` (the `read_dir` path,
and a doubtful bulk record) and `get_single_entry` both go through it, so the listing and the watcher's re-stat can't
drift. `minimal_row` is the one shape for an entry nothing could be read about (name, link bit for the icon, nothing
else). Bulk builds its trusted entries from the record, with the same rules: `is_directory` from a link's target (one
`stat`), everything else from the link; `permissions = (ACCESSMASK & 0o7777) | type_bits(OBJTYPE)` (APFS's mask already
carries `S_IFMT`, HFS+'s may not); `physical_size` from `ALLOCSIZE`, which matches `st_blocks * 512` on APFS and HFS+
(compressed and sparse files included).

**Following a link (`crates/cmdr-local/src/reading/follow.rs`, #2116).** A link's folderness is its target's, one `stat`
away, and every builder (`entry_from_metadata`, bulk's trusted record) asks the folder's `LinkFollow`
(`ListingDir::follow()`, built once per listing from `ListingHost::full_disk_access_pending`; `get_single_entry` and a
mutation's patch build their own), ❌ never `stat`s a target itself.

- **Question closed**: the plain inline `stat`, exactly what every lister did before #2116.
- **Question open** (macOS first launch, the Full Disk Access question on screen): the link is resolved with
  `cmdr_fs::physical_walk` (the walk the agent tools' live gate shares) from its folder's CANONICAL path, so a `..`
  after a symlinked ancestor pops the physical parent. Every component is checked against `cmdr_fs::tcc_paths` (folds
  case, Unicode form, the `/System/Volumes/Data` prefix, and share names) BEFORE it's looked at, so a link to a link, or
  through a folder link, into a protected place never touches it. A refused target stays a link of unknown kind
  (`is_directory` false). Same rule as the agent tools' `DiskAccess::before_touch`; the reader can't depend on that
  crate, so the seam is one `ListingHost` method the app answers from `fda_gate`.
- **Opening an unfollowed link** asks then (`entry-activation.ts`, the `link_target_is_dir` command, which FOLLOWS it,
  bounded to 2 s, local volumes only; `stat_paths_kinds` reports a link as a link, drag-and-drop relies on it): a link
  to a folder still browses, and a macOS prompt for a protected target is expected there, since a person chose to open
  it.
- **Decision**: following is inline on purpose, with no helper thread, deadline, or stuck-mount memory. **Why**: a link
  onto a dead mount stalling its listing is the pre-existing behavior of every lister (a plain `stat`), and out of scope
  for #2116, which is the consent prompt. A shared bounded helper thread was tried and dropped: its concurrency (queues,
  stall clocks, detached threads) cost more than the problem; the closed-question path costs what it did before. If dead
  mounts need a bound, bound the LISTING (one deadline around the whole read, as the pane's listing task already has),
  ❌ not each link.
- **Cost** (`listing_bench`, macOS release build, 10,000 entries, load ~10, 2026-12-19; CPU before → after): no links 33
  → 32 ms, 300 links 35 → 35 ms, 5,000 links 36 → 37 ms (all within noise); question open, 5,000 links 83 ms.
- **Residual**: a pane listed while the question was open keeps its unfollowed links as non-folders after it closes,
  until the folder re-lists (Enter still browses them). Also, while the question is open every link in a listing that
  sits inside a protected anchor is refused, since the link's own place is protected.
- **Residual**: a component swapped for a link between the walk's check and the `stat` (the agent gate refuses links
  outright for this). Rare; the gate's job is the consent prompt, not a security boundary.

**❗ Never drop, invent, or reshape an entry.** Write paths act on this listing's fields: delete stops descending at
`is_symlink` (a link reported as a plain folder deletes its TARGET's children), hardlink dedup and rollback's
self-collision check trust `inode`. So the bulk path ends one of three ways:

- Every record trusted: their entries.
- A record in doubt (`ATTR_CMN_ERROR` set, or a required attribute's returned bit clear: type, mtime, owner, group,
  mode, flags, file id, a folder's mount status, a non-folder's link count, allocated size, and length): that ONE entry
  is `entry_from_lstat`, today's answer. If its `lstat` fails too, today's minimal row when an unerrored record still
  has a valid type (it picks the icon), else the stream is in doubt. Birth and added time are optional: invalid reads
  `None`, never 0.
- The stream in doubt (a `BadRecord`, a nameless or untyped unreadable record, `EINTR`, `EACCES`, `ENOTSUP`, `EINVAL`):
  discard every bulk entry, reset the progress tally, and list again through `read_dir` from scratch. `bulk::Failure`
  carries no entries, so a partial or merged listing can't be returned. `EACCES` is the common one: a readable but
  unsearchable (`0444`) folder fails the whole call where `read_dir` lists minimal rows. `EINTR` isn't retried in place:
  nothing says a resumed call can't skip a batch. Any other errno reaches the caller, as a `read_dir` iteration error
  does.

**Mount points and firmlinks** come back describing the folder they COVER (the stub's owner, mode, and times). Detected
by `ATTR_DIR_MOUNTSTATUS & DIR_MNTSTATUS_MNTPOINT` or `SF_FIRMLINK` in the flags, they're built wholly from
`get_single_entry` (added date included), the minimal row if that fails, ❌ never the stub. At `/`, 9 of 22 entries take
this path.

**The added date never depends on which lister ran.** On a bulk-eligible folder, the `read_dir` lister (forced, or the
re-list after a doubtful stream) and a doubtful record fill `added_at` with one `getattrlist(ATTR_CMN_ADDEDTIME)` each
(`bulk::added_at_by_path`, ~3.5 µs, paid only on those rare paths), and `get_single_entry` does the same when its PARENT
is bulk-eligible (`statfs` of the path itself would follow a final symlink). Elsewhere, no `added_at`. HFS+ records none
for a symlink (verified on macOS 27.0.1, `reading_parity_test` on a `testing::disk_images` HFS+ image, 2026-10-22).

- **Decision**: that parent `statfs` runs on every `get_single_entry`, ❌ no per-device eligibility cache. **Why**: a
  cache keyed on `st_dev` and cleared by a kqueue `EVFILT_FS` thread was built, measured, and reverted: it saved ~1 µs
  per call (APFS 4.5 → 3.3 µs; smbfs answers the warm `statfs` from its client cache, so no round trip either), which
  doesn't pay for a resident thread and device-number-reuse races. Numbers and the revisit condition:
  `docs/notes/getattrlistbulk-listing-benchmarks-2026-10.md` § "What a re-stat costs, and why it keeps its `statfs`".

**Intended differences from a `read_dir` listing:**

- A sandbox-protected entry (`/private/var/db/...`, where `lstat` gets `EPERM`) lists as what it is from bulk, where
  `read_dir` shows a dateless "file" minimal row. Opening it still says "no permission".
- A name that vanishes mid-enumeration drops out (the kernel's next batch omits it), where `read_dir` shows a minimal
  row for a name that vanished between `readdir` and `lstat`. The watcher's event reconciles either way.

**What's unverified or untested here:**

- TCC (Desktop, Documents, Downloads, iCloud Drive): `open(O_DIRECTORY)` is the gate `opendir` hits, so a denial is the
  same `EPERM` at open, but neither lister has run under the app's own TCC identity. On David's QA list.
- Dataless (evicted iCloud) files: every requested attribute is metadata the kernel keeps for an evicted file, and
  nothing reads content or xattrs, so nothing should materialize. Unverified (no evicted file at hand, 2026-10-22).
  Enumerating a dataless FOLDER materializes it with either lister.
- Non-UTF-8 names never reach bulk (APFS and HFS+ refuse them with `EILSEQ`); the name decodes through `to_string_lossy`
  and the path joins the raw bytes, as `read_dir` does.

**Progress.** The pane's "Loaded N files…" readout needs `on_progress` fed while the stat loop runs (why it matters:
`crates/cmdr-listing/DETAILS.md` § "Local listing progress"), but the local backend can't take the callback where the
work happens. `on_progress` is `Sync` but not `Send`, and `LocalPosixVolume` runs its stat loop on `spawn_blocking`,
which demands `Send + 'static`. So the two halves are split:

- `list_directory_core_with_tally` publishes into a `ListingTally` as it stats, one relaxed atomic bump per entry,
  unthrottled. That's free next to the `stat` it accompanies.
- `LocalPosixVolume::list_directory` samples the tally every `PROGRESS_SAMPLE_INTERVAL` through
  `cmdr_fs::volume::listing_progress::report_while`, and calls `on_progress` from there. The callback never leaves the
  async task that owns it. The git portal's commit walk uses the same helper.

Two details the helper depends on. Its `select!` is `biased` so a listing that finished during a tick returns its real
result rather than spending another sample on an approximate count. And a snapshot of zero is dropped rather than
emitted, because the blocking pool may not have picked the task up yet and "Loaded 0 files..." is worse than the
"Opening folder..." it would replace.

Putting the throttle in the sampler rather than the stat loop means one place decides how often the number changes, and
it's the place that knows it's driving a UI. `PROGRESS_SAMPLE_INTERVAL` is 200 ms in production and 1 ms in a test
build. Even 1 ms guarantees no tick: under load the async side can wake only after a fast read is done (#755, 2 in 40
red under 32 CPU hogs). So `listing_a_local_directory_reports_progress_while_it_reads` pins the wiring by holding the
read after its first entry until a tick lands, through `LocalPosixVolume::with_listing_hook` (a `testing`-gated hook the
tally runs after each entry it counts). ❌ Don't pin it with a bigger folder: no size outlasts a starved sampler.

SMB and MTP wire `on_progress` through their own listing loops directly, having no `spawn_blocking` hop to cross.

**Metadata tiers.** Tiers 1-2 are fetched eagerly (stat + uid→name), tiers 3-4 deferred. With 50k+ files, each metadata
piece has a different cost: Tier 1 (name, size, dates, permissions) is free from a single `stat()`; Tier 2 (owner name,
symlink target) is ~1 μs and cacheable; Tier 3 (macOS Spotlight/NSURL metadata) costs ~50-100 μs/file; Tier 4 (EXIF,
PDF) costs 1-100 ms+ and reads file content. The full tier table: `docs/notes/file-metadata-tiers.md`.

The added date rides with the core listing (§ "Two listers, one entry"), and nothing reads NSURL per entry. Finder tags
are deferred, and `list_directory_core` never reads them: `crates/cmdr-listing/DETAILS.md` § "Finder tags".

## Local volume space

`get_volume_space(path)` uses `NSURLVolumeTotalCapacityKey` and `NSURLVolumeAvailableCapacityForImportantUsageKey`
(falls back to `NSURLVolumeAvailableCapacityKey`) on macOS, and `statvfs` on Linux. Returns `None` for non-existent
paths. Its `path` is app text (what the IPC command and the poller hand it), crossed once with `from_wire` then
`to_native_plain`; `get_space_info_for_path` takes the native `Path` and asks the same two readers directly.

`space.rs` holds it, beside `get_space_info_for_path` (what `Volume::get_space_info` returns) and the `statvfs` reading
Linux uses and macOS falls back to.

**Decision**: both local volumes answer `get_space_info_at(path)` for the nearest folder at or above `path` that exists
(`space_info_at_nearest_folder`), ❌ never the root's figure. **Why (#1385)**: below a mount inside the volume (a folder
mount of `D:` on `C:`, a share's second mount on macOS, which panes reach on the boot disk) the root's free space is
another disk's, and the transfer pre-flight (`dest_space_if_known`) let a copy start that couldn't fit, or refused one
that could. `GetDiskFreeSpaceExW` and `statvfs` both follow the mount. The pane's readout and the transfer dialog's
figure read the folder's disk too (#1392): the space poller keys a pane's watch by the mount under its folder
(`apps/desktop/src-tauri/src/space_poller/disk_key.rs`), and the IPC command reads the app's
`volumes::get_volume_space_at_nearest_folder`.

**Decision**: on Linux, `get_volume_space` is THE `statvfs` call: the app's
`volumes::get_volume_space_at_nearest_folder` reads it for the IPC command, and the space poller's unregistered-path
fallback calls it, so ❌ never write a second `statvfs` in the app. **Why**: the app once kept its own copy, which
derived `used` as `total - available` (counting root-reserved blocks as used) while a `Volume`'s answer read `f_bfree`,
so the switcher and a transfer's pre-flight could disagree on one disk (#465).

**Decision**: a test build answers from `statvfs` (`space::get_space_info_statvfs`), and only the NSURL tests in
`space.rs` call the real `nsurl_volume_space`. **Why**: the first NSURL call in a process runs `CFBundleGetMainBundle`,
which `readdir`s the test binary's own directory. On a bloated `target/debug/deps` (457k entries) with ~16 nextest
processes doing that at once, transfer, archive move-out, and ADB tests reaching the copy pre-flight or
`LocalPosixVolume::get_space_info` blew their 5 s waits (#357). Every space path (`get_space_info_for_path`,
`live_volume_space`, the copy pre-flight, the IPC command) funnels through `get_volume_space` or
`get_space_info_for_path`, which both read `TEST_FAST_PATHS`, so those two are the seam. "A test build" means this
crate's own and the app's (through `testing`, § "A consumer's test build is a test build here too").
`space::tests::a_test_build_answers_a_space_query_without_nsurl` pins it. Verified 2026-10-14 with a tripwire on every
NSURL resource lookup: none of the 54 tests in the five suites #357 named reaches one.

### The budget for throwaway copies

`space::budget_at(dir)` is the smaller of 1% of the drive holding `dir` and 10% of its free space, zero when the drive
can't be asked. `space/budget/platform/` reads the drive cheaply: `live_volume_space` on macOS, ❗ with no `statvfs`
fallback, so a drive that won't say keeps no copies; `get_space_info_for_path` on Linux and Windows.

### Live volume space

`live_space.rs::live_volume_space(path)` is what the space poller reads every 2 s (through `Volume::get_live_space_info`
and the poller's unregistered-path fallback). It returns the same important-usage figure as `get_volume_space`, mostly
at `statfs` cost:

- **Why**: on the boot volume the important-usage query costs ~6.5 ms of CPU (5.9 of it system time, plus work in the
  `deleted` daemon), against ~0.01 ms for `statfs`. The poller asks for the boot volume permanently (the low-space
  check), so that alone was ~0.33% of a core. On external and SMB volumes the query is ~0.02 ms; the cost is
  CacheDelete's purgeable accounting on the boot container.
- **How**: important-usage free = `statfs` free + purgeable, and ordinary writes and deletes move `statfs` and the
  important-usage figure by the same bytes while purgeable holds still. So each filesystem (keyed by mount point) keeps
  an anchor: the last important-usage reading and the `statfs` taken beside it. A live reading is the anchor plus how
  far `statfs` moved since, clamped to the drive.
- **When it asks again** (`plan`): no anchor yet; the anchor is 60 s old; `statfs` drifted by 1/1,000 of the drive (one
  readout step: past that it may be macOS purging, which raises `statfs` free while the important-usage figure holds);
  the total changed; or a write operation settled since (`expect_space_change`, from the app's
  `TauriEventSink::emit_settled`), because deleting a file a Time Machine local snapshot still holds frees purgeable
  space `statfs` never sees.
- **Evidence** (verified on macOS 27.0, a Swift probe sampling all three figures every 2 s for 5 min, 2026-09-27):
  `statfs` free equals `NSURLVolumeAvailableCapacityKey` to the byte, purgeable held at 10.692 GB through 3.3 GB of
  writes, and the anchor-plus-delta figure stayed within 0.4 MB of the real one (one sample 10 MB off: a write inside
  the call). Numbers and before/after CPU: `docs/notes/performance/space-poll-cost-2026-09-27.md`.
- ❌ **Only for readouts that poll.** Copy validation and the transfer pre-flight act on the figure once, so they keep
  calling `get_volume_space`, which always asks.
- The anchors are a process-wide memo (`ANCHORS`), the one static here: a cache of an OS answer the poller and
  `expect_space_change` share, not engine state.

## Local renames are atomic-exclusive

`LocalPosixVolume` routes every non-forced rename through the shared atomic-exclusive primitive,
`rename_local_exclusive`. This applies equally to `/`, attached disks, Dropbox, iCloud, and other local POSIX roots
registered with non-root volume IDs. Forced renames retain normal POSIX replacement semantics because the caller
explicitly authorized replacement.

**There is exactly one implementation of it**, and the write engine's `overwrite::rename_no_replace` (`cmdr-operations`)
is a one-line delegation to it, as is the in-flight sweep's local landing. Both names have to stay one function: while
they were two, only the copy side degraded on a filesystem lacking the kernel flag, so the pane's own renames failed on
every mounted SMB share while a copy landing in the same folder succeeded (ERR-8RFN4, app 0.45.1).

**The kernel flag is not universal.** `renamex_np(RENAME_EXCL)` and `renameat2(RENAME_NOREPLACE)` are APFS, HFS+, and
ext4; macOS's smbfs answers `ENOTSUP` (errno 45, verified twice against Synology SMB mounts: macOS 26.6.2 from the
ERR-8RFN4 bundle's log, and macOS 27.0 by a direct `renamex_np` probe where APFS took the flag, the mount returned errno
45, and the check-then-rename fallback landed, 2026-09-17), and other non-native mounts answer `EINVAL` or `ENOSYS`.
Those three degrade to a `symlink_metadata` check then a plain `rename(2)`; ❌ every other errno reaches the caller
unchanged, or a refusal the filesystem meant becomes a second, quieter way to fail. The degradation is racy and
deliberately so: a lost race refuses, where a bare `rename(2)` would clobber silently and unrecoverably.

**FAT32 and exFAT are NOT on the degraded path**, which is worth knowing before sizing any work that calls itself "the
USB-stick case": both take the flag and answer `EEXIST` (verified on macOS 27.0 by a direct `renamex_np` probe against
freshly created FAT32 and exFAT disk images alongside HFS+ and APFS controls, all four identical, 2026-09-19). What
actually reaches the fallback is macOS-mounted SMB and FUSE mounts.

**The check is three-valued, and ❗ that is the whole point.** `name_state` folds the `symlink_metadata` result into
`Occupied` / `Free` / `Unknown(err)`, and `rename_if_free` renames on `Free` alone. A stat that failed for any reason
other than the name being free has proved nothing about the name, so `Unknown` refuses and carries the filesystem's own
errno out. Collapsing it into "free" (which `.is_ok()` did) turns every transient stat failure into a silent,
unrecoverable clobber, on exactly the flaky mounts that reach this path in the first place. The enum exists so the fold
can't be written as a bool again.

The `ENOTSUP` path can't be reached on a filesystem a test can mount, and `testing::disk_images` is not for minting a
FAT image, so `rename_exclusive_with` takes the attempt as a parameter and `local_posix_test.rs` injects the errno. The
`Unknown` arm needs no seam at all: a stat and the rename beside it resolve the same path through the same permissions,
so nothing a test can set up fails one without failing the other, and only a transient failure separates them.
`local_posix_test.rs` hands `rename_if_free` the verdict directly instead.

## The Windows sibling

`LocalWindowsVolume` (`src/platform/local_windows.rs`) is the local disk on Windows, a SIBLING of `LocalPosixVolume`,
and `src/platform/mod.rs` picks one per OS family (`cfg(unix)` / `cfg(target_os = "windows")`) as the alias
`LocalVolume`. `rename_local_exclusive` and the shared constructors (`local_folder`, `on_mount`, `with_listing_hook`)
are pinned to one signature across both. The bodies that create, remove, rename, and re-date are in
`src/platform/local_windows/mutations.rs`; what each promises is on the `Volume` method in `local_windows.rs`.

**Decision**: a caller that means "this machine's local disk" names `LocalVolume`; one that depends on the OS family
(modes, xattrs, inodes, errnos, `std::os::unix`, or the POSIX-only `barriers_issued`, `barriers`,
`with_barrier_interval`, `with_sidecar_probe`) names the sibling (app-path plan, decided 2026-11-18). **Why**: a
consumer that names an OS can't build on the other one, and the sibling's name is the marker that a site really is
POSIX-only. The same holds for this crate's tests: a cell over `LocalVolume` runs on every OS (§ "Testing").

**Decision**: siblings, ❌ not Windows arms inside the POSIX volume (windows-port plan, task 35). **Why**: the POSIX
volume is `lstat`, kernel rename flags, modes, xattrs, and `fsync` through and through, and a Windows one is `\\?\`
paths, `MoveFileExW`, attributes, reparse points, and alternate data streams. Arms inside one type would put a `cfg` on
nearly every method and hide which answers are real.

- **App paths in, app paths out** (plan D1): the volume's root and every path it takes and hands back is
  `C:/Users/test_user_1` or `//server/share/x`, crossing to Win32 at `AppPath::to_native` (§ "App paths in and out").
- **The no-replace rename** is `MoveFileExW` with no flags: the filesystem refuses a taken name in the same step that
  renames, so Windows needs no degraded check-then-rename path. ❗ `std::fs::rename` REPLACES on Windows, so it's the
  forced path only, and it's one replacement step (`supports_atomic_replace_rename` is true). A destination another
  program holds open, or a read-only one, is refused whole (verified on Windows 10 22H2, NTFS, the hostile cells in
  `local_windows_test.rs`, 2026-11-18).
- **Delete** picks `RemoveDirectoryW` by the entry's own `FILE_ATTRIBUTE_DIRECTORY`, so a directory symlink or junction
  goes as the link, its target untouched, broken or not (verified on Windows 10 22H2, NTFS, for a junction in
  `local_windows_test.rs`, 2026-11-18; a directory symlink by
  `local_windows_test::a_symlink_is_a_folder_link_exactly_when_its_target_is_a_folder`). A read-only FILE (Windows'
  Locked) refuses as `PermissionDenied` before any call, standing in for macOS's `EPERM`: `std::fs::remove_file` would
  delete it, so a move's sweep would take an original nobody agreed to (#1331). `clear_blockers` clears the attribute
  for a consented move or a reversal's retry (`crates/cmdr-operations/DETAILS.md` § "Moving Locked items").
- **Its removals and renames ask `refuse_acting_through` first, as `LocalPosixVolume`'s do**, though no Windows mount
  gives a link away today, so the question costs nothing: a played share (`cmdr_fs::testing::hide_links_under`) meets
  one door on every OS.
- **Links** (`src/platform/local_windows/links.rs`): `read_link_target` reads the entry's reparse tag
  (`FileAttributeTagInfo` on a handle that opens the reparse point itself) and tells links from the rest by Windows' own
  rule, the tag's name-surrogate bit (`src/platform/reparse.rs`, pure, pinned on every OS): a symlink and a junction
  read their target through `std::fs::read_link` (a junction's absolute, `\??\` dropped); a OneDrive placeholder, an app
  execution alias, or a deduplicated file is the item itself (`Ok(None)`); another surrogate (a WSL symlink) is
  `NotSupported`. `std`'s `is_symlink` rests on the same bit, so a listing and this never disagree. `create_symlink`
  makes a FOLDER link when the target, read against the link's folder with `..` by text (a `\\?\` path never
  normalizes), is a folder now, and a file link otherwise, a missing target included. **Decision**: the target is stored
  verbatim but for its separators, every `/` a `\`, and a relative (or drive-less rooted) target reads back with `/`; a
  target with a prefix (`C:\x`, `\\server\share`, `\\?\`) reads back as stored. **Why**: Windows resolves a link's
  content with `\` alone, so a relative `../lib/x` carried from macOS or Linux would land a link that opens nothing
  (Go's `os.Symlink` and Git for Windows convert the same way), and a `..\lib\x` carried the other way opens nothing
  there; only the separator moves, never the target's meaning
  (`local_windows_test::a_symlink_is_a_folder_link_exactly_when_its_target_is_a_folder` opens a link made from a `/`
  target). **Decision**: a filesystem without links (`ERROR_NOT_SUPPORTED`, `ERROR_INVALID_FUNCTION`) answers
  `NotSupported`, which the engine leaves out and counts (or reports as `LinksNotSupported` for one link picked alone);
  no privilege to make links (`ERROR_PRIVILEGE_NOT_HELD`: no Developer Mode, not elevated) answers `PermissionDenied`
  carrying that code, which the engine reports as `LinksNeedDeveloperMode` (`reparse.rs`' `needs_link_privilege`,
  #1376), since the drive holds links and the person can allow them; ❌ never elevate, and ❌ never fall back to a
  junction. **Why**: a junction is a different thing (folders only, absolute targets, resolved by the server on a
  share), so a copy that quietly made one would land something other than what the source holds. An access refusal stays
  a permission refusal.
- **A local copy's link** (`LocalLink`, `links.rs`, #1376): the write engine's local copy reads a link at the source and
  makes the SAME kind at the destination: a junction as a junction (its whole reparse data buffer read with
  `FSCTL_GET_REPARSE_POINT` and written onto a fresh empty folder with `FSCTL_SET_REPARSE_POINT`, the folder removed
  again on a refusal), a symlink as a file or folder symlink by the `FILE_ATTRIBUTE_DIRECTORY` on the link itself, its
  target as stored. **Why** not `create_symlink`'s rule: a copy has the source, so it keeps the source's kind, which a
  dangling target or a relative one that resolves differently beside the new name would otherwise flip. A junction needs
  no privilege, so a junction copies without Developer Mode; a symlink without it refuses `ERROR_PRIVILEGE_NOT_HELD`,
  which the engine reports as `LinksNeedDeveloperMode`, as it does the volume's. Pinned by
  `crates/cmdr-operations/src/transfer/windows_link_carry_tests.rs` on the Windows lane.
- **`has_trash`** reads `recycle_bin.rs`, the ONE "does this drive keep a Recycle Bin" answer (a fixed disk Windows
  names a volume GUID for, its bin not turned off), which the app's switcher row and the Recycle Bin arm's refusal read
  too, so the three can't disagree (#1332). A share's mount class says no first, with no call to it; the rest reads live
  (no disk I/O), so an Explorer setting counts at the next question. Its size limit, per item, is
  `DriveBin::limit_bytes`. Whether the bin's folders on the disk still work is `DriveBin::opens`, which opens them with
  the rights a recycle needs and writes nothing: ❌ not part of `has_trash`, since a damaged bin is one to repair, and a
  drive "without a bin" would offer to delete for good.
- **The reader** is `reading.rs` with a Windows arm (`src/reading/platform/windows.rs`): no added date,
  `FILE_ATTRIBUTE_HIDDEN` as `is_hidden` (Windows rows carry no `listed_flags`; macOS rows carry the four BSD user flags
  from `st_flags` through `UserFlags::from_st_flags`, on both the bulk and `read_dir` paths, `None` when none are set;
  Linux lists none). `reading/platform/` is the reader's seam on every OS now (how a caller's native path is located,
  the per-entry stat, the lister pick, the single-entry finish); the listing loop and the entry's shape stay shared.
  **Decision**: a Windows listing builds its rows off `read_dir`'s own find data (`find_data_entries`: `std`'s
  `read_dir` is `FindFirstFileExW` with basic info, and `DirEntry::metadata` is the record it read), ❌ no `lstat` per
  entry, and ❌ no hand-rolled `FindFirstFileExW` loop. **Why**: the stat per entry was nearly all of a listing's cost,
  while `FIND_FIRST_EX_LARGE_FETCH` bought nothing measurable on local NTFS
  (`docs/notes/windows-port/windows-lister-2026-11.md`). The forced `Lister::ReadDir` keeps the stat per entry, and
  `reading_test::the_production_lister_agrees_with_an_lstat_per_entry` holds the two to the same rows. ❗ A directory
  record lags a file another program holds open for writing: its size and date catch up when that handle closes, as
  Explorer shows, and NTFS sends no change notification meanwhile, so the watcher hears nothing either (#1387).
- **A refresh reads past that lag** (`Volume::list_directory_for_refresh`, which every full re-read of an open listing
  asks: ⌘R, the MCP `refresh`, a watcher rescan, a write op's top-up). **Decision**: the listing keeps the find data; a
  refresh (`Pick::Refresh`, `refresh_entries`) re-reads by handle every entry of a folder up to `REFRESH_RESTAT_CAP`
  (1,000) entries, through the `read_dir` lister, and in a bigger folder the 1,000 files with the newest find-data
  modified time. A single-entry stat (`get_single_entry`, the watcher's) is by handle already. **Why**: "re-read what
  changed since the last listing" can't work, because the lagging record doesn't change and no event names the file. A
  file being written was last recorded when its writer opened it or first grew it, so it ranks among the newest; the cap
  holds a refresh to about 50–70 ms over its listing in any folder (a debug build on the hosted runner). Gap: in a
  folder past the cap where more than 1,000 files were written after the open one, that file keeps its recorded size
  until its writer closes it. `src/reading/platform/windows_refresh_test.rs` holds a real open, appended file to both
  paths; the numbers are in `docs/notes/windows-port/windows-lister-2026-11.md`. macOS and Linux list a refresh as they
  list anything (a bulk record or an `lstat` is the entry's own, live).
- **Space** is `GetDiskFreeSpaceExW` (`src/space/platform/windows.rs`), beside `statvfs` for macOS and Linux.
- **The filesystem kind** is `GetVolumePathNameW` plus `GetVolumeInformationW` (`filesystem_kind.rs`,
  `probe_mount_for_path`'s Windows arm), for a fixed or removable drive only (`GetDriveTypeW`): a mapped network drive
  reports the server's `NTFS`, so it stays `Other` and network to `is_network`. The name rules never rest on it alone: a
  local disk on Windows is held to Win32's refusals whatever it answers (`crates/cmdr-fs/DETAILS.md` § "Name rules").
  Unverified on a Windows host until the builder runs `name_rules_test.rs`'s `cfg(windows)` cell.
- **The mount table** (`src/mounts/platform/windows.rs`, whose module docs carry the Win32 answers it rests on): every
  drive letter plus every folder a volume is mounted in, and "is this a mount point" by
  `GetVolumeNameForVolumeMountPointW`, which answers only for a drive root or a volume mount point (a junction, even one
  to `C:\`, is none).

  **Decision**: `list` spells each mount the way `std::fs::canonicalize` spells a folder: verbatim (`\\?\C:\`), a folder
  mount in its ON-DISK case read from the reparse point itself. **Why**: the write engine's `mount_at_or_under`
  canonicalizes the folder it's about to remove and asks `mount.strip_prefix(resolved)`, which compares components
  exactly; the mount manager keeps whatever case a mount was made with, so its own spelling could miss a mount under the
  folder and let an Overwrite empty the volume. `is_mount_point` normalizes instead, since its callers pass a volume
  root in app spelling (`C:/`) as often as a resolved one.

  **Decision**: a sweep that stops short (`FindNextVolumeW` failing with anything but `ERROR_NO_MORE_FILES`, or a
  volume's `GetVolumePathNamesForVolumeNameW` failing past its `ERROR_MORE_DATA` retry) makes the whole table `None`.
  **Why**: the volumes read so far would miss a folder mount, the one an Overwrite would empty; `None` is the guards'
  "refuse". Every volume on mami answered, the EFI and recovery partitions (no paths) and an empty optical drive
  included (PowerShell P/Invoke, 2026-11-21).

  **Decision**: a network path is never a local mount (`Some(false)`), and a bare share root can't say (`None`).
  **Why**: a share can't hold a volume mount point, and asking would be a round trip to a server that may be dead;
  `None` keeps the engine's "drive left" answer from firing on a share it can't see.

- **Streams and the copy scan are the POSIX volume's own bodies**, shared: `src/streams.rs` (read stream, ranged and
  resumed reads, the durable streamed write) and `src/copy_scan.rs` (the walk and the batch; a selected link whose
  target is gone counts as one entry, ❌ never a failed scan), each taking the OS path a sibling crossed to once.
  `streams/platform/` holds what differs: a resume's version (Windows: the serial and file id off the open handle,
  `FileId::of_open`, length, last-write and creation ticks, and `FILE_BASIC_INFO.ChangeTime`, which moves on any write,
  a last-write time put back included, so a same-length rewrite in place refuses the resume as POSIX's `ctime` does;
  `local_volume_test::a_resumed_read_refuses_a_same_length_rewrite_with_its_date_put_back`. FAT and exFAT answer a zero
  change time, so there the last-write time is the whole check), `read_at` vs `seek_read`, the owner-only create mode
  (POSIX only), and the path an error names (the app path on Windows, never `\\?\`). A Windows write syncs with
  `FlushFileBuffers` per file through the volume's own `DeviceBarriers`; a cancel closes the handle before removing the
  partial, since Windows won't delete an open file. The copy scan's recorder names a walked entry under the caller's app
  path, its folder's path joined with its own name (`copy_scan.rs::EntryNames`, one `AppNameBuf::from_native_os` per
  entry, ❌ never the whole native path read back per entry), on both siblings. Its sizes come from
  `dir_read::walk_sizes`: on Windows the folder's own records, no file opened, so a file being written counts at its
  recorded size (`crates/cmdr-fs/DETAILS.md` § "A size walk lists in bulk").
- **Decision**: `CreateOrReplace` writes in place on Windows too, ❌ no temp inside the backend. **Why**: the trait's
  contract (`WriteMode::CreateOrReplace`): the engine always stages a user's file under a temp and lands it with the
  atomic replacing rename, so a second stage here would cost a rename per file and protect nothing.
- **Node identity** (`node_identity`) is `FileId::read_at` (the link itself) plus the creation time
  (`NodeIdentity::from_parts`), the same read the journal's `NodeIdentity::of_at` makes: NTFS's 64-bit file reference
  fits, a ReFS 128-bit id answers `None`.
- **Metadata** (`apply_metadata`, `folder_metadata`, `metadata_caps`) is the POSIX volume's own body, shared:
  `src/item_metadata.rs`, over `cmdr_fs::metadata`'s Windows arm. The caps claim the creation date and the flags on
  files and folders: a FILE's read-only attribute is Locked and the hidden attribute is Hidden, read off the source's
  stat (`flags_of`) and put on after the landing in one `SetFileAttributesW` (`add_flags`), the same flags the move's
  Locked question and `clear_blockers` speak. So a copy, and a cross-drive Move anyway, lands a read-only file read-only
  (#1352), on both engines (the local one reads `LocalCarried::read`, the volume one `apply_metadata`). **Decision**:
  the attributes ride as user flags, ❌ not as a mode. **Why**: they are what Finder's Hidden and Locked are on macOS,
  so a copy between the two OSes (over SMB too, `cmdr-smb`'s `user_flags_of`) keeps them by the classes the engine
  already carries, and a POSIX mode's `0444` has no honest Windows reading for a folder (its read-only bit is Explorer's
  customization marker). The mode stays `NotApplicable`; append-only and no-dump have no attribute.
- **Write access** (`write_access_at`, `src/platform/local_windows/write_access.rs`) asks two things of the nearest
  folder that exists: the volume's `FILE_READ_ONLY_VOLUME` flag (`GetVolumeInformationByHandleW`) and whether the
  folder's DACL grants this process's token `FILE_ADD_FILE` (`AccessCheck`). What the two mean together is
  `src/platform/write_verdict.rs`, pure and pinned on every OS: a read-only volume is `ReadOnlyFilesystem`, a refusal
  `NoPermission`, a descriptor or token nobody could read `Unknown`. ❗ On a share (a UNC path, or a drive letter
  `GetDriveTypeW` calls `DRIVE_REMOTE`) a refusal is `Unknown` too: the server's DACL names the server's accounts (a
  NAS's own users, Samba's `S-1-22-*` unix SIDs), which a local token never holds, so `AccessCheck` would refuse a
  folder the server lets this user write and the pre-flight would block a legitimate copy. A grant still counts, and the
  probe errs toward "writable" everywhere: a wrong yes costs only the copy's own typed refusal later, a wrong no blocks
  the copy. It reads no mandatory label (an integrity-level refusal answers `Writable`), and a UAC-filtered admin
  token's deny-only Administrators SID is honored as `AccessCheck` honors it. **Decision**: `AccessCheck`, ❌ not an
  open asking for `FILE_ADD_FILE`. **Why**: a folder opens only with backup semantics, which a token with
  `SeBackupPrivilege` enabled gets past whatever the DACL says, while the copy's own creates are refused: the open
  answered `Writable` for a folder denying everyone `FILE_ADD_FILE` on GitHub's hosted runner (PR #1374, 2026-11-22).
  The write engine's `local_disk::write_probe` asks the same helper (`write_access_of`, #1377), beside an open of its
  own. A folder's read-only attribute is never consulted (Explorer's marker, which NTFS doesn't enforce). A folder link
  answers for its target, and one that leads to a share counts as on it: the helper resolves the path first, since a
  link has a DACL of its own (`write_access_of_a_folder_link_is_its_targets`). A folder that can't say where it is (a
  server may refuse that below a folder this user can't list) is taken to be where the nearest level above it that can
  say is (`may_be_on_a_share`), ❌ never where its text says: `C:\nas\team` may sit on a share through `C:\nas`.
- **Xattrs are NTFS streams** (`crates/cmdr-fs/DETAILS.md` § "Extended attributes on Windows"), through the body both
  siblings share, `src/xattrs.rs`. **Decision**: whether the drive keeps any is learned once per volume, on the side,
  after its first good listing (`local_windows/drive_streams.rs`), and until then `supports_xattrs` and `metadata_caps`
  say yes. **Why**: both answer without touching a path, asking a dead share can take minutes, and a wrong yes costs
  nothing: each write asks its own item's drive, answers `NotSupported`, and a copy counts the loss. The answer is the
  root's; a stick mounted in a folder of `C:` is told apart by those same per-item answers.
- **Decision**: no owner name on Windows (`FileEntry::owner` stays empty, its "unknown"). **Why**: a Windows owner is a
  SID in each entry's security descriptor, a handle open per entry, about doubling a listing's cost, and nothing shows
  `FileEntry::owner` on any OS today (the About card's owner is the app that made a file). Reading it only on a single
  entry would make a watcher's re-stat row disagree with the listed one. When a surface wants it, it reads one item's
  owner on demand.

What's real and what's stubbed, by name: the windows-port plan, § "Windows build state" and task 35's entry. Every
capability not yet real keeps the trait's conservative default, so nothing answers by guessing.
`local_conformance_test.rs` and `local_volume_test.rs` run on Windows too, each cell the Windows volume can't keep yet
ignored there (`cfg_attr(target_os = "windows", ignore = …)`) with what it lacks; their folder-link cells build a
junction there (`local_conformance_test::link_to_folder`, `mklink /J`, which needs no privilege).

## App paths in and out

Both volumes take and hand back app paths (`/Users/x`, `C:/Users/x`; `crates/cmdr-fs/DETAILS.md` § "App paths") and
cross to the OS once per call.

- **The crossing down**: `LocalPosixVolume::os_path` (`located`, which also hands back the app path when it took the
  typed way) and `LocalWindowsVolume::locate`. Both end at `AppPath::to_native`: the bytes on POSIX, the verbatim `\\?\`
  form on Windows, so a trailing dot or space, a device name (`dup.`, `con.txt`), and a path past `MAX_PATH` name
  exactly their file. Both siblings' refusals arrive as an `io::Error` whose kind carries the class
  (`platform::native_refusal`: another alphabet's escape, a `:`, or a path past the ceiling is `InvalidFilename`, so
  `VolumeError::InvalidName`; the rest `InvalidInput`), the typed `NativeRefusal` as its source. A method that answers
  no `Result` answers its "can't tell" value for a refused path (`Presence::Unknown`, `WriteAccess::Unknown`, no node,
  no metadata), as Windows always did.
- **❗ A canonical path is refused, ❌ never anchored as text, on POSIX too** (Gotcha/Why): `os_path` used to fall back
  to a text spelling when `to_native` refused, which wrote an escape as its own UTF-8. An SMB share's `a<U+D800>.txt`
  (the unit escape U+10E800) then landed on the Mac as a file literally named `a` + U+10E800, and a cross-volume move
  went on to delete the source's units. Now a canonical path with no POSIX spelling (`ForeignEscape`, a scheme path, a
  drive path) is `VolumeError::InvalidName` / `InvalidInput`, and so is every call on a canonical root that has none.
  Pinned by `local_posix_test::a_canonical_path_with_no_native_spelling_is_refused_typed_and_writes_nothing` and
  `cmdr-operations`' `foreign_escape_move_tests.rs`.
- **Decision**: on POSIX a non-canonical path crosses at its canonical twin (`x/link/` names the link itself,
  `lstat("x/link")`, ❌ never its target), and one with no twin (relative, a `..`) is refused as
  `NativeRefusal::NotCanonical`. **Why**: the OS reads such text differently from what it spells (`lstat("link/")`
  follows the link, `link/..` is the target's parent), so a `..` can name another file across a link. A canonical path
  off the root (`local_folder("/tmp")` handed `/x`) still anchors under it by its native bytes. Pinned by
  `wire_path_shape_test.rs` and `local_posix_test.rs`.
- **Decision**: a root reads at the native row door (kept as spelled, `/Volumes/X/` stays), and the OS opens its
  canonical twin. `try_on_mount` refuses an empty root or one holding a `..`, and the app's registry drops that volume
  and logs why (`volumes::platform::kept_mount`); `on_mount` and `local_folder` panic on one, for a test's root.
- **Where a Windows caller's path lands** (`platform/anchor.rs`, table-tested on every OS): a drive or UNC path names
  its own place, a POSIX `/a` and a relative `a/b` (or `a\b` from `Path::join`) hang under the root, a scheme path is
  kept so the crossing refuses it, and a `..` is refused typed, ❌ never resolved by text.
- **Rows** (`reading/row.rs`): a `ListingDir` holds the OS path the reader lists and, when it's canonical, the app path
  its rows join under (`AppPath::join`, so no row ever gains a Windows `\`). The stat goes through the raw OS name. A
  name that isn't Unicode text (a Linux byte, a Windows unpaired surrogate) or holds a literal escape-range code point
  is spelled losslessly (`AppNameBuf::from_native_os`), and a row-spelled folder keeps the OS path's own text, each name
  spelled losslessly (`AppPathBuf::from_native_row`). `FileEntry.name == file_name(FileEntry.path)` always, so two names
  differing only in invalid bytes list as two rows (pinned by `reading_parity_test.rs`'s non-UTF-8 cells, Linux only).
- **Decision**: one spelling per file, whichever reader built the row. A named child (a mutation's re-stat, a conflict
  probe) takes the name in its app spelling and joins it typed, its escape decoded by `to_native` to the file the OS
  holds, so `get_metadata`, a mutation patch, and the listing give the file ONE row (pinned by `local_names_test.rs`'s
  `posix_tests`, which uses a literal plane-16 name on macOS, where APFS refuses non-UTF-8).
- **The `&Path` entry points** (`list_directory_core`, `get_single_entry`, `rename_local_exclusive`,
  `patch_listing_after_local_mutation`, space, the old constructors) take a NATIVE path. On Windows either spelling
  crosses up through `from_native` (`C:\x`, `C:/x`, `\\?\C:\x`), and the old constructors expand 8.3 short names first
  (`cmdr_fs::app_path::expand_short_names`), since a listing never shows a short name, but only for a root holding a `~`
  (`src/platform/short_names.rs`). Typed forms beside them (`local_folder_at`, `on_mount_at`,
  `rename_local_exclusive_at`) take an app path; the native forms take a `PathBuf`. `platform/mod.rs` pins each pair to
  one signature on both OSes.
- **Decision**: an old Windows constructor reads the disk for 8.3 names only when its root holds a `~`, ❌ not lazily at
  the first disk call. **Why**: a constructor runs on the registering thread, and `GetLongPathNameW` reads every folder
  on the path, so on an offline share it waits out the SMB timeout there. `Volume::root` is synchronous and must answer
  the long spelling from the start, so putting the expansion off would change what it answers. Every short name Windows
  generates holds a `~` (`LONGNA~1`); the drive, share, and profile roots Cmdr registers hold none.
- **Decision**: the conflict scan refuses a source name that isn't one plain name (empty, `.`, `..`, a `/`, a NUL; on
  Windows also `\`) as `InvalidName`, for that ITEM alone: it names no destination, so it can't collide, the refusal is
  logged (a `ScanConflict` carries no per-item error), and the batch's other items are still checked. **Why**:
  `Path::join` of `..` asked about the destination's parent (and reported it as a conflict), and of `/x` about `/x`
  itself; no listing yields such a name, so only a broken or hostile caller sends one, and one such name must not cost
  the dialog every other answer. A name holding escape code points (a literal plane-16 name) is one plain name, checked
  by today's text join.

## The conflict scan

- **Decision**: `scan_for_conflicts` reads the destination folder ONCE (`taken_names.rs`) and stats only the source
  names whose `name_fold::collision_candidate_key` the folder holds; both siblings do. **Why**: one stat per source made
  a 200,000-item paste into an EMPTY folder cost 528 ms in a release build (10.5 s in a dev build, David's QA); the read
  answers it in 12 ms, and a 200,000-entry destination with 100,000 clashes in 489 ms
  (`crates/cmdr-local/examples/conflict_bench.rs`, macOS 27.2 APFS, 2026-12-13).
- The candidate key is looser than any filesystem's rule (case with full folds, Unicode and compatibility forms,
  accents, trailing dots and spaces), and the stat still confirms every hit, so the answer is the per-name probe's on
  every volume: a case-sensitive APFS keeps `Foo` and `foo` apart because the stat of `Foo` misses. A name with a `~` is
  always stated (a FAT or NTFS short name resolves but never lists). A folder it can't list (`--x`, a listing that
  stops) falls back to stating every name; a missing one holds nothing. Pinned by `local_volume_test.rs` § "The conflict
  scan".

## Landing a link

`read_link_target` and `create_symlink` are the local half of `Volume`'s link seam, and they store and read a target
verbatim, ❌ never resolved (the transfer side: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A copy
carries a link as the link"). `readlink`'s `EINVAL` means "no link here" (`None`). `can_hold_links` answers for the
backend, but a filesystem under a local volume may have none: `create_symlink` turns `ENOTSUP`, `EOPNOTSUPP`, and
`ENOSYS` into `NotSupported`, and `EPERM` only on Linux's FAT or exFAT mounts, whose drivers answer it
(`refused_by_a_fat_driver`, shared with the engine); an immutable folder's `EPERM` stays a permission refusal. ❗
`ENOTSUP` and `EOPNOTSUPP` are one number on Linux and two on macOS, so that test compares values: a `matches!` pattern
naming both doesn't compile on Linux. The copy scan counts a nested link, so totals agree with the preview and
`scan_walk`.

`parent_for_dot_dot` (Unix) answers a typed `..` as the kernel does: past a link, the TARGET's parent
(`cmdr_fs::volume::dot_dot::parent_across_links`). It reads links anywhere on the machine (`to_native` then `readlink`),
not under the volume's root alone, since a target can leave it. `resolved_path` is the same reach for a whole path:
`cmdr_fs::disk::canonicalize` on both platforms, less macOS's Data volume prefix, and it can leave the root too. The
Windows volume keeps the trait's lexical default on purpose: Win32 resolves `..` by text before the disk sees it,
junctions and directory symlinks included (ran, the app-path plan's review round 3).

## Changing attributes

Both siblings answer "Change attributes" through `attributes.rs`: three `Volume` doors on the blocking pool over
`cmdr_fs::metadata::{read,write}_local_attributes` (the host syscalls, the step order, the link and identity guards:
`crates/cmdr-fs/DETAILS.md` § "Changing attributes"), and what a path offers.

- **Decision**: the model is one pure table over the filesystem's RAW type string and the mount's read-only flag
  (`attributes::model_for`, every OS's table pinned on every OS by `attributes_test.rs`). **Why**:
  `cmdr_fs::filesystem_kind::FilesystemKind` folds tmpfs, nfs, overlay, and f2fs into `Other`, and the Linux E2E
  container's `/tmp` is on `overlay`.
- The table: apfs and hfs offer the mode plus Locked and Hidden on macOS; ext2/3/4, btrfs, xfs, zfs, nfs, nfs4, tmpfs,
  overlay, and f2fs offer the mode alone (Linux keeps no flag a process sets: `chattr` needs a capability). msdos and
  exfat on macOS offer Hidden alone (below); vfat, fat, fat32, and exfat on Linux fake one mode for all
  (`NoPermissionsOnThisFilesystem`); smbfs, smb3, and cifs point at the direct connection (`ThroughOsMount`); a
  read-only mount, and NTFS on macOS (a read-only driver), offer nothing (`ReadOnlyVolume`); anything else is
  `UnknownFilesystem`. Windows offers the four DOS attributes on NTFS, ReFS, FAT, FAT32, and exFAT.
- **Decision**: FAT and exFAT on macOS offer Hidden alone, no mode and no Locked. **Why**: the msdos and exfat drivers
  map `UF_HIDDEN` to the on-disk DOS hidden attribute (`0x02`) on files and folders, so `lstat` reads it back and the
  next mount reads it off the directory entry. `uchg` lands as the DOS read-only bit (`0x01`) on a FILE (a write then
  refuses with `EPERM`), but a FOLDER drops it with `lchflags` answering 0, so offering Locked would report a folder
  done that isn't (verified on macOS 27.2.1, FSKit `msdos` and `exfat` on `attach_legacy_fat_fixture` images, raw
  directory entries read off the backing file after `sync`, 2026-12-17). A remount isn't cycled: an FSKit `msdos`
  unmount once kernel-panicked a Mac, so the on-disk byte stands in for it. Pinned by the hand-run
  `src/fat_attributes_hand_run.rs` (the lane subtracts it; run command in its header). Offering Locked on files only
  would need a per-kind flag rule like the DOS read-only one (`AttributeChange::target`).
- The read-only flag is `statvfs`'s `ST_RDONLY` on Unix (a mounted DMG, the sealed system volume). Windows' probe has no
  such flag, so a read-only Windows volume offers the attributes and each write meets the refusal, a counted skip.
- Linux without `/proc/self/fd` (a bare container) answers `NotSupportedHere`: the write goes through it, and ❌ never
  falls back to a `chmod(path)` that follows links.
- Pinned by `local_conformance_test.rs` (the shared contract, a link to a folder and to a file) and, on macOS,
  `local_flags_test.rs` § `change_attributes` (a Locked file takes a chmod through the step order; a decmpfs file reads
  the same bytes after a Hidden toggle; unmanaged `st_flags` bits survive), and on Windows `local_windows_test.rs` (a
  bit the change doesn't name survives). A real refusal needs a file someone else owns or `schg`, which a test can't
  make unprivileged (and the Linux Docker lane runs as root, where nothing refuses), so the refusal cells are
  `cmdr_fs::metadata`'s `attribute_steps_tests.rs`, over a fake. ❌ Never point a test at a system file: as root, the
  chmod lands.

## Testing

- **Every OS by default.** A cell over `LocalVolume` builds its folder with `AppTestDir` and its volume with
  `test_support::volume_at`, and runs on macOS, Linux, and Windows; a cell the Windows volume can't keep yet is
  `cfg_attr(target_os = "windows", ignore = …)` with what it lacks, a named debt that turns on when the capability
  lands. Only a file or module that needs a POSIX or Win32 feature is gated, with the reason on the gate.
- `local_conformance_test.rs` (every OS): the shared `cmdr_fs::volume::conformance` assertions, the way every crate
  backend keeps its own. The roster and what each defends: `crates/cmdr-fs/DETAILS.md` § "The shared assertions in
  `volume::conformance`".
- `local_volume_test.rs` (every OS): what the volume declares (indexing, Trash, by mount), write ops and their refusals,
  listing and stat'ing, the conflict scan, the copy scan and streams, space, and listing progress.
- `local_names_test.rs`: the conflict scan's per-item refusal (every OS); `posix_tests`, a name whose app spelling holds
  an escape answering one row text whichever reader built it (listing, `get_metadata`, a mutation patch); `win32_tests`,
  the names Win32's plain paths misread (`dup.`, `con.txt`, `a:b`, unpaired surrogates; § "App paths in and out").
- `local_posix_test.rs` (macOS, Linux): the POSIX volume's own cells (`os_path` and the non-canonical shapes,
  `/.hidden`, symlinks, modes, the host keyed by native paths, the rename's degradation). `local_windows_test.rs`
  (Windows): the Windows volume's hostile cells (§ "The Windows sibling"). `local_posix_durability_test.rs`,
  `local_posix_link_test.rs`, and `local_posix_resume_test.rs` (macOS, Linux): barriers, links and `..`, and resumes
  keyed by inode.
- `src/platform/anchor_test.rs` and `src/platform/short_names_test.rs` (every OS): the Windows anchoring table and the
  short-name gate, as pure logic.
- `test_support::at(volume, "a/b")`: a cell's typed path under its volume's root, the same on every OS. A cell that pins
  a non-canonical spelling builds it at `AppPath::from_listed_row` (the row door; a `..` refused there).
- `reading_test.rs` (every OS): the reader on its own; the inline `tests` modules in `space.rs` (every OS, plus macOS's
  `nsurl_tests`), `live_space.rs`, `mount_table.rs`, and `linux_mounts.rs` pin the probes.
- `reading_parity_test.rs`: what the listers yield, field for field, each listed entry equal to its `get_single_entry`
  re-stat (every field, `added_at` included, through `Debug`). Each field a write path acts on also gets a cell against
  `lstat` itself, since parity alone can't see both readers going wrong together. Every cell runs once per entry of
  `LISTERS` (bulk and `read_dir` on macOS, `read_dir` on Linux) through `reading::list_directory_with`. The one known
  difference: `/.hidden` at a volume root, which the re-stat never applies. Its `real_image` module (a mount point's
  parent, the fixture on HFS+) runs in `pnpm check disk-images`.
- `crates/cmdr-local/src/reading/bulk_test.rs`: the bulk lister's own policy over hand-built `attr_buf::Record`s (a
  doubtful record is its `lstat`, a mount point its re-stat) and a broken stream (a real first batch, then a bad record
  or an errno, injected through `read_entries_with`'s batch source): the result must equal the `read_dir` listing
  exactly.
- **The cells that need the app's real host stay app-side**, in
  `apps/desktop/src-tauri/src/listing_host/tests/local_host_test.rs` (every OS): the watch-coverage answer following the
  real OS watcher, the panes' name order, and a mutation reaching the pane through the app's composer. They assert on
  `host_wiring::listing::backends::AppListings`, so they live beside it.

## The public surface is capped

`index-crate-isolation` holds this crate to its measured surface (13 root promises, ten public modules, 44 items, no
handle), with no headroom. A backend's API is the `Volume` trait, `cmdr-fs`'s promise, so everything counted serves an
app read of a local disk that doesn't go through a volume:

- **The root**: `LocalPosixVolume`, `rename_local_exclusive` (the engine's landings and the in-flight sweep) and its
  typed twin `rename_local_exclusive_at` (both reach the root through `platform`'s one glob, like Windows'
  `write_access_of`, the write engine's probe), and `rename_volume_error` (the app's single rename, which names the
  right path in its error).
- **`reading`** (`list_directory_core`, `get_single_entry`; `list_directory_with`, `Lister`, and `added_at_by_path` are
  `testing`-gated, for the parity cells and `examples/listing_bench`) and **`mutation`**
  (`patch_listing_after_local_mutation`): the watcher, `tags.rs`, and `create.rs`'s instant row. `watch_os_path` and
  `listing_spelling_of` are the listing watch's path crossing, down and back up (the verbatim `\\?\` folder it opens on
  Windows, the app spelling its events come back in; the identity elsewhere), added for the Windows watch (#1330).
  `get_single_entry` answers `NotFound` for a Windows name the folder holds under another spelling
  (`platform::named_exactly`), so a case-only rename's old name reads as gone to the watcher.
- **`space`** (`get_space_info_for_path`, `get_volume_space`, `budget_at`) and **`live_space`** (`live_volume_space`,
  `expect_space_change`): the index's tier-2 progress, the copy pre-flight, the IPC command, the space poller, and what
  throwaway copies may fill (the viewer's kept copies and the nested-archive scratch).
- **`mounts`** (`list`, `is_mount_point`): the one door to the mount table, per OS behind `mounts/platform/`, so the
  write engine's mount guards never name the OS. The app's Windows drive list reads its letters and folder mounts from
  `list` too, so the Windows arm's letter and GUID-sweep helpers stay private. Raised the ceiling by one module and two
  items (2026-11-11): the wider surface is the better design, because every caller that moves onto it is a two-arm OS
  dispatch gone, and once the app's volume code reads its records through it too, `mount_table` and `linux_mounts` can
  go private.
- **The mount probes**: `filesystem_kind` (seven, counting `probe_mount_for_path`'s three platform arms), `mount_table`
  (four), `statfs` (three), `nsurl` (two), and `linux_mounts` (16, the `/proc/mounts` and `mountinfo` readers the app's
  Linux volumes arm builds on). The counter reads source, so each platform's module counts whatever the build target.

A new item names which of these callers it serves, or goes behind `testing`.
