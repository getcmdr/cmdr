# File system details

Depth and rationale. `CLAUDE.md` holds the must-knows; this is everything else. Submodule depth lives in each
submodule's own `DETAILS.md` (`volume/`); the listing engine's is `crates/cmdr-listing/DETAILS.md`, the write engine's
`crates/cmdr-operations/DETAILS.md`.

## Module map

Submodules with their own docs: `volume/`, `git/`, and `restic/` (browsing a restic backup's snapshots: the overlay row,
the parked hub, and the write guards). What a person does with a file beyond copying it (opening, tagging, the cloud's
actions) is `crates/cmdr-file-tools`, whose modules `mod.rs` re-exports. The leaves here:

- `watcher.rs`: OS-driven listing updates: the OS half (rebasing, the stat, the full-re-read decision, the `std::fs`
  fallback on `RefreshOutcome::NoVolume`, repeated at most three times while the hand-over answers `NoVolume` again
  because the read owes a re-read, `directory-deleted`) over the engine's `observe_children` and `refresh`. Its
  per-platform streams speak one `ListingChange`: `watcher/fsevents.rs` (macOS, our `cmdr-fsevent-stream` fork, with
  its own debounce window) and `watcher/notify_stream.rs` (elsewhere, `notify-debouncer-full` over inotify).
- `index_provider.rs`: the app's `VolumeProvider`, so the index never has to import `VolumeManager`. Its
  `ensure_direct_smb` is `cmdr_network::smb_connect_directly::connect_directly`, with every `UpgradeResult` but `Success`
  read as a refusal. Its presence answer (`mount_identity`, `is_mounted`) reads the non-blocking mount table by
  filesystem identity (`f_fsid` on macOS, `major:minor` from `/proc/self/mountinfo` on Linux), ❌ never by root path: a
  rename moves a mounted drive's root while the drive stays mounted. `index_provider/real_image.rs` pins that on real
  APFS and HFS+ images (`crates/cmdr-index/src/indexing/host/DETAILS.md` § "The volume seam"). `mount_points` hands
  the index the same table, unfiltered (another account's mounts included), which it cuts the boot scan at. Its
  network answer is § "Local disk or not".
- `attributes_change.rs`: what the Change attributes dialog confirms as it crosses IPC (`AttributeChangeRequest`: only the touched bits, by name), turned into the engine's `AttributeChange` and `AttributesInside`.
- `archive_scratch.rs`: where an archive inside an archive is unpacked (`VolumeHost::scratch`): per instance, one
  budget across every copy (the viewer's kept-copies rule), `.cmdr-nested-*` reaped at startup.
- `backend_settings.rs`: live per-backend knobs.
- `tool_wiring/`: the app's side of the file tools (`crates/cmdr-file-tools/DETAILS.md`), for what needs `tauri` or a
  part of the app: `open_rules.rs` and `send_to.rs` (point each list at its file, broadcast its changes), `tags.rs`
  (the `tags-skipped` event and the command around a toggle), `app_picker/` (macOS's open panel for "Other…"), and
  `state_files.rs`, the one place here that names `state_recovery`. What the tools need at launch is
  `host_wiring/file_tools/`.

## Local disk or not (`filesystem_kind.rs`)

`MountFacts::is_network` (the index's walker choice, in `index_provider.rs`) and `path_is_on_network_mount` (a watch's
`WatchCoverage`), both beside the probe in `crates/cmdr-local/src/filesystem_kind.rs`, share one predicate, `cmdr_fs::filesystem_kind::mount_is_local_disk`, over a single probe (`filesystem_kind::probe_mount_for_path`: `statfs` on macOS,
`/proc/mounts` on Linux) that returns the fs type AND the mount source. A mount is local only if its source is a block
device (`/dev/…`: disks, partitions, attached disk images) or its type is a known local disk type that needn't have a
device source (`zfs`, `overlay`, `tmpfs`, …). Everything else is "network": shares, FUSE, cloud mounts (`pcloudfs`,
rclone and sshfs over `macfuse`/`osxfuse`), and a mount the probe couldn't resolve.

- **Decision: an allowlist of local, not a denylist of network.** Why: a miss in the allowlist walks a local disk with
  the network walker (slower, safe), while a miss in a denylist (`pcloudfs`, a new FSKit type, FUSE-T posing as `nfs`)
  crawls a remote tree at local-walker speed. That's what a pCloud mount did to a search scoped into it.
- **Decision: watch coverage follows the same answer.** A FUSE or cloud mount's other writers never reach FSEvents, so
  `ThisMachineOnly` is the true answer there too.
- **Consequence:** a FUSE mount under `/Volumes` indexes through the network (trait) walker, never the local one.
- ❌ **Don't trust `MNT_LOCAL`**: Xcode's `devicefs` is flagged local.
- ❌ **Don't widen `volumes::is_network_fs_type` instead**: it also picks the volume-ID derivation, so changing it
  re-IDs existing FUSE volumes and orphans their tabs, `lastUsedPaths`, and index DBs.
- Evidence: exFAT, FAT, and HFS+ disk images report `exfat`, `msdos`, and `hfs` from `/dev/diskNs1` sources (verified
  on macOS 26, `hdiutil attach -nobrowse`, 2026-09-30).

## What `mod.rs` is for

`mod.rs` is a facade: it re-exports the listing, write-operation, volume, and watcher surfaces upward, and it owns
startup wiring that legitimately needs to know every backend (`init_volume_manager`, `register_discovered_volumes`,
the SMB-concurrency setting).

What it deliberately does NOT own is the volume registry itself. The singleton and `get_volume_manager()` live in
`volume_registry.rs`, and call sites import them from there. Reasons, and why a `pub use` shim back into this module is
the thing to resist: `crates/cmdr-volumes/src/registry/DETAILS.md` § "Key decisions".

## Hiding transient scratch (`cmdr_fs::staging`)

Every write lands on a `.cmdr-tmp-*` sibling and takes its real name by a rename, so a copy makes files appear under
names the user didn't create for as long as it takes to write them. The 2026-07-31 incident's visible tail was one of
those left in the pane after an otherwise successful 768-file copy: the SMB watcher won the race against the rename, and
its batched add landed after the rename event that would have cleared it.

**Read-path, not watcher.** Filtering where the frontend asks for a range (`CachedListing::rows`) rather than where the
cache is filled is what makes the fix safe. The cache stays the truth; read boundaries reconcile scratch visibility
through the revisioned projection (`crates/cmdr-listing/DETAILS.md` § "Diff event coalescing"). Filtering the watcher instead inverts the bug into a worse one:
a full listing shows the temp, the watcher skips the removal that would clear it, and the pane keeps an entry pointing
at nothing. The `.sb-` filter lived in `crates/cmdr-smb/src/volume/watcher.rs` from 2026-04-10 to 2026-08-01 and had exactly that ghost — its
`continue` sat above the `match action`, so it skipped `Removed` too.

**Re-testing scratch does not require re-deriving every row on every fetch.** Cached row maps and the scratch-candidate
gate keep ordinary directory reads constant-time; `crates/cmdr-listing/DETAILS.md` § "Row numbers" explains their split.

**Other apps' scratch hides by NAME, and that's a different rule on purpose.** macOS safe-save writes
`file.txt.sb-<uuid>` next to the original on every save (TextEdit, Preview, anything on `NSDocument`). There's no
ownership signal available for a file another process is writing and no way to tell a live one from an abandoned one, so
`advanced.showSafeSaveFiles` is a plain name filter over every drive. That coarseness is acceptable only because the
files aren't ours: an abandoned `.sb-` says something about TextEdit's day, not about a Cmdr bug, so nothing diagnostic
is lost by not surfacing it. It defaults to ON (shown), where Cmdr's own defaults to hidden — hiding another app's files
by name is a bigger claim to make on someone's behalf than hiding our own.

**Ownership, not name.** A scratch file a live operation owns is noise; one nobody owns is a leftover from an
interrupted transfer, and hiding that misreports what's on disk. The mint, the in-flight registry, and why the RAII
guard needs a liveness token behind it all live in `crates/cmdr-fs/src/staging.rs`, so a backend crate can stage a write
without reaching into the app; `staging.rs` re-exports them and adds only the two visibility settings.

**Three shapes, one rule.** Cmdr's scratch is the two file markers (`.cmdr-tmp-`, `.cmdr-temp-`) plus a
cross-filesystem move's staging DIRECTORY (`.cmdr-staging-<op>`), which sits in the destination the user is watching for
the length of the move. `cmdr_fs::staging::is_cmdr_scratch_name` is the union the gate asks, and the directory
registers through the same `StagingTemp` mint, so it hides and un-hides by ownership like everything else. ❗ The
union is the LISTING's question only: the sweep that removes one asks the strict per-kind test instead
(`crates/cmdr-operations/DETAILS.md` § "What the sweep does with each kind"), because a staging directory can hold the user's
only copy and a look-alike name must never reach a `remove_dir`.

**Which token the app hands it.** An operation's temps carry a `Weak` to `WriteOperationState`'s liveness token, dropped
by `end_liveness` wherever the operation leaves its engine's registry. ❌ Not `Arc<WriteOperationState>` reachability —
a task the driver abandoned holds one of those too, and the whole point is that its leftovers stop being hidden. A temp
minted outside any operation (the local safe-overwrite's two files) passes `None` and hides only until its function
returns.

**Known gap.** A leftover only becomes visible on the next fetch, and nothing forces one at settle. In practice
`transfer/volume/cleanup.rs::clean_abandoned_staged_writes` deletes the leftovers and that delete fires a watcher event,
so the pane updates on its own; the gap is the narrow case where the DELETE also fails. An immediate reveal would need
the volume-path to display-path mapping the name-keyed registry deliberately avoids.

**The escape hatch.** `advanced.showStagingTempFiles` (Settings > Advanced, off) shows the in-flight ones too. It's a
separate axis from `showHiddenFiles`: turning on dotfiles isn't a request to watch Cmdr's scratch.

## Watcher threading

The listing watch's handler runs on notify-rs's debouncer thread (Linux) or the blocking pool (macOS's FSEvents pump
hands each window to `spawn_blocking`, since the handler stats every path), and neither has a Tokio runtime context, so
`tokio::spawn` there panics with "there is no reactor running". It bit `watcher.rs`'s full-reread fallback path (`>500` events or
ambiguous event kinds), then again in v0.24.0 via the git watcher's `FullRefresh` (CRASH-26SBB). The listing engine
spawns every re-read on the runtime it was built with (`crates/cmdr-listing/CLAUDE.md`, enforced by its
`clippy.toml`), so a `FullRefresh` from any thread is safe. App code on a watcher OS thread uses
`tauri::async_runtime::spawn` (same as `indexing::watch::watcher`), on every watcher OS thread (git, SMB, MTP, archive),
not just notify-rs.

## Arming a listing watch is detached

The listing engine reaches the watcher as its first `ListingObserver` (`watcher::observer()`, installed by
`host_wiring::listing::install`): an open arms through `start_watching_detached`, and a close runs `stop_watching` after the
cache removal. `start_watching_detached` hands the arm to the blocking pool; the listing pipeline never waits for it. Arming is slow,
and slow by an amount that has nothing to do with the directory being listed:

- `FSEventStreamCreate` + `FSEventStreamStart` are a handshake with `fseventsd`, and `create_event_stream` blocks until
  the stream's new CFRunLoop thread has published its `CFRunLoopRef`.
- `coverage_for_watched_path` adds a `statfs`.
- Worst of all, it queues on `WATCHER_MANAGER` behind the PREVIOUS listing's teardown, because the frontend fires
  `listDirectoryEnd(old)` immediately before loading the new directory (`listing-loader.ts`).

That mattered because `read_directory_with_progress` armed the watch before it emitted `listing-complete`, and the pane
renders nothing until that event (`listing-loader.ts::handleListingComplete` is the only place a listing is committed).
So the whole arm was dead time the user saw as a stalled "Sorting your files, preparing view…".

Measured while navigating a warm `~/Downloads` (macOS 26.5.2, 2026-08-11, from the `stall_probe::listing` line): p50
88 ms, p75 288 ms, p90 653 ms, max 1,509 ms, against `read_dir` 0–8 ms and `sort` 0 ms. A release build on the same
machine was worse (p90 775 ms, max 5,081 ms), so this was never a debug-build artifact. **Cost is independent of
directory size** — a 3-entry folder hit 723 ms while a 265-entry folder hit 57 ms — which is what says "lock and
run-loop scheduling", not "I/O proportional to the work".

Two supporting changes came with it:

- **`stop_watching` drops the `WatchedDirectory` OUTSIDE the manager's write lock.** Dropping it tears an FSEvents run
  loop down, and `EventStreamHandler::abort` waits for the loop to go idle before joining the stream's thread. Holding
  the write lock across that is what made an arm queue behind the previous teardown. ❌ Don't fold the removal and the
  drop back into one `if let Ok(mut manager) = …` block.
- **The Linux debouncer uses `NoCache`, not `RecommendedCache`.** The file-id map exists to pair a rename's `From` with
  its `To`, and pays for it by walking the watched directory and `stat`ing every entry at arm time. Cmdr gets nothing
  for that: `handle_directory_change_incremental` collects the unique paths out of a batch and re-stats each one, so a
  rename classifies identically whether it arrives paired or as two halves, and either half on the root is a
  `ListingChange::Structural`.

**The reconcile half of a detached arm is not optional.** `list_directory_end` removes the listing from the listing cache
and then removes a watch the arm may not have inserted yet, so an arm can land on a listing nobody will ever close
again. `arm_and_reconcile` re-checks the listing cache membership after arming and tears the watch down if the listing
went away; without that, each such navigation strands an FSEvents stream, its CFRunLoop thread, and a manager entry for
the life of the process, each one still costing `fseventsd` fan-out. Pinned by
`watcher_test::a_detached_arm_that_lost_the_race_leaves_no_watch_behind`, which drives `arm_and_reconcile` directly so
the losing interleaving is the only one under test.

**A change that lands before the stream starts is caught by an mtime check.** The FSEvents stream starts
"since now", so a child created between the listing's read and the arm is never reported, and the pane missed it
until the user navigated away and back. The arm is not short: under fseventsd load it landed 4–10 s after the open
(verified on macOS 27, release E2E build at load 7–18, `ended while arming` lines in the debug file log, 2026-10-13;
a standalone notify 8.2 loop measured each `watch` at 40–900 ms and each teardown at up to 660 ms on the same host).
`arm_and_reconcile` stats the directory before and after arming and calls `handle_directory_change` only when
`arm_missed_a_change` says so:

- The mtime moved across the arm: a child was created, removed, or renamed.
- The pre-arm mtime is within `MTIME_GRANULARITY` (2 s, FAT's and some SMB servers' tick) of `opened_at`, or later.
  That covers a change in the same coarse tick as the previous one (the mtime doesn't move), a change between the read
  and the first stat, and one while the task waited in the blocking pool. `opened_at` is taken on the open path for
  that last reason.
- Either stat failed: the re-read reports a vanished directory.

Decision/Why: one stat pair per navigation, with the full readdir only when the mtime can't rule a change out, because
an unconditional re-read doubles the I/O of opening a 100k-entry folder. Known gaps: an edit INSIDE an existing child
doesn't touch the directory's mtime, so a size change in the window waits for that file's next event; and a volume
clock running more than a tick behind ours can hide a same-tick change (one running ahead only costs re-reads). Pinned
by `watcher_test::a_detached_arm_rereads_a_change_that_landed_while_it_was_in_flight` (the arm closure writes the file)
and `an_arm_rereads_only_when_the_directory_mtime_cannot_rule_out_a_change`. End to end, `file-watching.spec.ts`
parks the arm on the E2E-only `set_test_arm_hold` latch (`test_mode::wait_for_listing_arm_release`, called in
`arm_listing_watch` after the first stat, a no-op outside E2E mode) and lands a write in the gap without flushing.

`watcher_start_ms` in the `stall_probe::listing` line now measures only the dispatch, so it should read ~0. A
regression that puts arming back on the critical path shows up there first.

The line is `info`, and `warn` when `read_dir_ms` reaches 1,000 (`streaming.rs::listing_done_level`): a busy NAS holds
single requests for 0.3–6 s, and a bundle reader looking for why a folder took long to open finds it at a glance.
`entries=` on the same line tells a huge folder from a held request. On SMB the held call also gets its own rolled-up
line (`cmdr-smb`'s `slow_calls`).

## Tests arm no OS stream

`start_watching` splits into bookkeeping (the `WATCHER_MANAGER` entry, its coverage from `coverage_for_watched_path`,
the reconcile, `stop_watching`) and `arm_stream`, the OS half. A test build arms `WatchStream::Scripted` there: the
manager entry and coverage are real, there's no stream, and its drop is free. A test that blocks on a real delivery
opts its listing in with `watch_for_real(listing_id)` first, and `has_os_stream` says which one a watch got.

Decision/Why: the choice is per listing id because `WATCHER_MANAGER` and the test binary's engine (which arms through
the watch observer) are process-wide, and plain `cargo test` runs every test in one process, so a global switch would
turn real delivery off for the real cell too. An injectable manager couldn't reach arms that go through the shared
engine, and choosing by path root would be magic by location. Test builds default to scripted, so a new test that only
asserts arming can't add `fseventsd` load by accident: a stream start took 4–10 s on a busy host and teardown up to
660 ms, the arming tests logged 8 s timeouts by the dozen, and every live stream starved the real-delivery cells too.
Same split as the git portal (`crates/cmdr-git/DETAILS.md` § "The watcher splits into bookkeeping and a backend") and
the downloads watcher (`apps/desktop/src-tauri/src/downloads/DETAILS.md` § "Testing").

**One real cell**: `watcher_test::entries_that_went_with_a_replaced_watch_root_leave_the_listing`, since what FSEvents
reports for a replaced root is the OS's to answer. ❌ Don't add a second for a property of our batch handling: build
`ListingChange`s and call `handle_directory_change_incremental`, as `rewrite_a_dotfile_beside_a_visible_file` does, or
feed synthetic FSEvents `Event`s through `classify` / `pump` (`watcher_fsevents_test.rs`).
The E2E arm latch (`set_test_arm_hold`) runs in the app, so it always gets the real stream.

## Watcher path rebasing

On macOS, FSEvents reports canonical paths (`/private/tmp/…`) while the listing cache holds the user-navigated form
(`/tmp/…`). `watcher.rs::rebase_event_path` compares the firmlink-normalized forms
(`indexing::paths::firmlinks::normalize_path`) and rebases matching event paths onto the listing's directory. A raw
`path.parent() == dir_path` comparison silently dropped every event for listings under `/tmp`, `/var`, and `/etc`, so
the pane never updated until the user re-navigated.

FSEvents also resolves a **symlinked watch root** and reports events under the real target, so the handler additionally
matches against the `canonicalize`d watch dir. This bit Google Drive, whose `My Drive` is a symlink to `~/My Drive`, so
rename/create/delete never refreshed the pane; iCloud and Dropbox mount real directories and hit the firmlink path
instead.

## Reordered rows

A row whose own sort key changes (an mtime bump under sort-by-date, a size change under sort-by-size) jumps to a new
position while every other row merely slides over. `DiffChangeType::Move` reports that jump with `previous_index` and
`index`, and it carries the fresh entry, so it replaces the `Modify` rather than accompanying it.

**Why a dedicated variant rather than a remove plus an add**: the frontend rides the pane cursor and the selection along
a move by identity (`listing-diff-sync.svelte.ts::reconcileCursorAndSelection`). Reported as a remove plus an add, the
cursor instead stays on the vacated index, which now holds a neighbour. Watch a big folder being deleted in a
date-sorted pane and that reads as if the wrong folder were disappearing, which is exactly how it was found.

Both watcher paths produce it: the incremental path from `update_entry_sorted`'s pane rows (the cache re-inserts the
entry at its new sorted position, and a row that differs before and after is a move), and the full re-read path from
`compute_diff`. Both speak the pane's rows, not entry indices: `crates/cmdr-listing/DETAILS.md` § "Diffs speak the pane's rows".

`compute_diff` has to separate a real jump from the index shift every row below an add or a remove takes, or an ordinary
delete would make the pane chase the cursor around. It reads the surviving rows' old positions in new order and keeps
the longest increasing subsequence of them (patience sorting, O(n log n)); those rows held their relative order, and the
rest are the minimal set that genuinely moved.

**One event's removals are one call**, `listing::remove_entries_by_paths`, not a loop: the batch resolves every doomed
row against the pre-removal listing in a single pass under one write lock, which is what keeps the rows the
`directory-diff` carries in one row space and stops a 500-path event walking the listing 1,000 times. Why, and what
the loop cost: `crates/cmdr-listing/DETAILS.md` § "Entries by path".

## Replacing a watch root

The incremental watcher path classifies each event against the cached listing, so it can only learn about entries the OS
names. When the watched directory is itself replaced (a `git checkout` across branches, `rsync --delete`, unzipping over
a folder, a build regenerating its output dir), macOS names almost none of them.

Measured against a live pane by logging the raw debounced batch (macOS 26.5.2, `notify-debouncer-full` 0.7.0,
2026-08-08),
`rm -rf target && mkdir target && touch gamma.txt delta.txt` delivers exactly:

- `Remove(Folder)` on the watch root
- `Create(Folder)` on the watch root
- `Modify(Metadata(Extended))` on the watch root
- `Create(File)` for each NEW child

There is **no remove event for the old children at all**: the directory went away as a unit, and FSEvents reports the
unit. All three root-level events are correctly rejected by `rebase_event_path` (their parent isn't the watch root), so
a child-only classifier applied the adds and kept every entry the replacement took away. The pane then showed a union of
the old and new listing, indefinitely: no later event ever mentions a removed name, and the ghosts survive a `⌘R`-less
session until the user navigates away and back. Repeated replacements stack more ghosts. The FSEvents stream itself
survives the replacement, so this is not a dead watch: the pane keeps getting *some* updates, which is what made it look
like a refresh timing issue rather than a correctness one.

`watch_root_identity_changed` therefore escalates to the full re-read (`handle_directory_change`) whenever a
`ListingChange::Structural` (a create, remove, rename, mount, or unmount) names the watch root itself (in either path
form, via `event_targets_watch_root`, for the same reason `rebase_event_path` needs two). The re-read diffs against
disk, replaces the listing, and, when the directory is genuinely gone, emits `directory-deleted` and stops the watch.
The real-stream cell `entries_that_went_with_a_replaced_watch_root_leave_the_listing` still passes on
`cmdr-fsevent-stream` (macOS 27.0, 2026-10-29), so the FSEvents shape above holds without `notify` in between.

**Gotcha**: a metadata change on the root (`ListingChange::Content`) is deliberately not a trigger. Every ordinary
child create or remove bumps the directory's own mtime and produces one, so counting it would route every change
through the full re-read and cost the incremental path its entire reason to exist.

## Lost history: a missed rename-out under load (ERR-X84HN)

**Symptom** (2026-10-28, 0.56.0, macOS 27.0.1): another app renamed a file out of a `~/Downloads/<dir>/<dir>` pane, the
indexer's FSEvents stream logged it, and the pane's listing watch fired nothing for 11 minutes, until the person's
delete of the stale row failed. Heavy indexing and SMB load were running. The delete side is handled
(`crates/cmdr-operations/src/delete/DETAILS.md` § "An item that's already gone is done").

**Ruled out** (code reading, notify 8.2.1 and notify-debouncer-full 0.7.0 sources, 2026-10-29, when the macOS watch
still ran on `notify`):

- **Own-write suppression**: nothing in the listing watcher or `cmdr-listing` mutes events after Cmdr's own operation.
  `host().announce` feeds the downloads watcher's ignore set only, so Cmdr's move two minutes earlier can't have muted it.
- **The batch handling**: on macOS a rename reaches us as `Modify(Name(Any))` on the old path (FSEvents only says
  `ItemRenamed`); the debouncer routes it through `handle_rename_from` because the path no longer exists, and
  `handle_directory_change_incremental` rebases it, stats it as gone, and removes the row. `NoCache` changes nothing
  there (§ "Arming a listing watch is detached").
- **The debounce window**: 200 ms by default, and every escape hatch re-reads (a debouncer `Err`, over 500 events,
  `EventKind::Any` / `Other`). A rescan-flagged event becomes the debouncer's `rescan_event`, delivered as `Other`.
- **A late arm**: covered by the mtime check in `arm_and_reconcile`; and an arm hours earlier can't explain a rename
  minutes later.
- **Path forms**: a firmlinked path, a symlinked root, and a differently normalized name all match through
  `canonical_dir` (§ "Watcher path rebasing").

**Leading hypothesis, unverified**: dropped events. Under churn macOS drops fine-grained events and raises
`MustScanSubDirs` (with `UserDropped` / `KernelDropped`) on ever-higher paths, up to `/` (observed by the indexer on
David's Mac, 14 of 28 scans 2026-07-18..20, `crates/cmdr-index/src/indexing/reconcile/reconciler/rescan/route.rs`).
notify's FSEvents callback kept an event only when its path `starts_with` the watched directory, so a rescan anchored
at an ANCESTOR of a listing was discarded before the debouncer saw it, and the listing never learned it lost events.
Reproducing it needs provoked kernel or user drops, which no test here can script.

**What we do about it** (#813, David's pick of option (b) over re-reading open listings from the indexer's stream,
which would tie pane freshness to indexing being on): the macOS watch runs on our `cmdr-fsevent-stream` fork, which
hands over every event, and `watcher/fsevents.rs::classify` decides relevance itself:

- A `MustScanSubDirs` / `UserDropped` / `KernelDropped` anchored at the root or any ancestor (in any path form, up to
  `/`) is a `ListingChange::Rescan`: the listing re-reads. At a direct child, that child is re-stated; deeper, nothing
  the listing shows can have changed.
- The fork's own overflow flag (its channel was full, so events were lost) is a rescan too, cleared once reported.
- Everything else is kept exactly where `notify`'s non-recursive filter kept it: the root and its direct children.
- One `info` line per debounce window names the anchor (`Watcher: FSEvents lost history at …`), so a bug bundle can
  finally tell "macOS lost history and we re-read" from "the watch heard nothing".

Still unconfirmed: whether a single-directory stream is handed ancestor-anchored drops at all. If a stale pane recurs
with no such line in the bundle, the next step is option (a): re-read open listings under the indexer's drop anchors.
Pinned by `watcher_fsevents_test.rs` (synthetic events, including a drop at `/` re-reading a real listing).

## Windows listing watches

`LocalWindowsVolume` answers `can_watch_listings` (#1330), so a pane on a drive or share folder arms the same
`notify_stream.rs` watch Linux uses, over `ReadDirectoryChangesW`. What's Windows-shaped:

- **Paths cross once each way.** The watch opens `cmdr_local::reading::watch_os_path` (the verbatim `\\?\C:\…`, so a
  folder past `MAX_PATH` arms), and `translate` hands every event path through `listing_spelling_of` back to the app
  spelling (`C:/…`) the listing and its rows key on. Without the crossing, `has_entry`'s string match would miss every
  removal. On Linux both are the identity.
- **A rename is two halves** (`FILE_ACTION_RENAMED_OLD_NAME`, `…_NEW_NAME`): both are `Structural`, and the stat sorts
  them, as on Linux.
- **A case-only rename** (`a.txt` → `A.txt`): a Windows stat of the old spelling answers for the new one, so the plain
  stat kept both rows. The handler stats through `get_single_entry` (`FindFirstFileExW` reads the folder's own
  name for it), so the old spelling reads as gone. On macOS and Linux it's the plain stat, no extra syscall.
- **Lost events re-read.** A `ReadDirectoryChangesW` overflow is a `Flag::Rescan` event (`ListingChange::Rescan`, a full
  re-read), and a deleted root is a `Remove(Folder)` on the root (`watch_root_identity_changed`, then
  `directory-deleted`). `notify` 8 dropped both silently, so a bump has to keep them (#1128, #1330; by hand on real
  Windows: flood a watched folder with 20,000 files from four threads, then delete it).
- **Coverage per drive kind**, decided at arm time (`coverage_for_watched_path`, the `GetDriveTypeW` probe in
  `cmdr-local`'s `filesystem_kind.rs`). Verified on Windows 10 22H2 with a `FileSystemWatcher` (which is
  `ReadDirectoryChangesW`) and a second process writing, 2026-11-21:
  - A fixed drive: `EveryWriter` (`C:\`, also through a `C:/` spelling).
  - A `subst` letter: `EveryWriter`. A watch on `Q:\` heard a write through the target folder and the other way round.
    `GetVolumePathNameW` refuses a `subst` path (`ERROR_INVALID_PARAMETER`), so the probe falls back to the letter's
    root, which answers `DRIVE_FIXED` and `NTFS`.
  - A removable drive: `ThisMachineOnly` (`MountProbe::on_removable_drive`). Every writer does go through this
    machine's filesystem driver while it's plugged in, and unplugging it invalidates the handle (the watch's error path
    below), but nobody has checked FAT32's and exFAT's change notifications on one, and an unverified claim mustn't
    let a delete walk skip a read. Raise it once a removable FAT32 and exFAT drive show every writer.
  - A mapped drive or UNC share (`DRIVE_REMOTE`): `ThisMachineOnly`. Over `\\localhost\C$` the watch heard a local
    process's write, because a Windows server answers SMB change notify for every writer, but a NAS may not implement
    it, and no server forwards a change the network buffer (64 KiB) dropped. So it never lets a delete walker skip a
    read.
  - A fixed FAT32, FAT, or ReFS drive probes local (`mount_is_local_disk` knows Windows' own names for them), so it's
    `EveryWriter` like NTFS, and a delete walker there skips its re-read. FAT has no change journal, but change notify
    doesn't need one: the FAT driver answers `IRP_MN_NOTIFY_CHANGE_DIRECTORY` (`FsRtlNotifyFullChangeDirectory`) and
    reports each change from its own create, write, rename, and delete paths (`FsRtlNotifyFullReportChange`), and every
    writer on this machine goes through that driver (verified by reading Microsoft's `fastfat` sample,
    `filesys/fastfat/dirctrl.c` and `fatprocs.h` at `Windows-driver-samples` `d49bb7d72f`, 2026-11-23; not yet watched
    on a real FAT32 fixed drive). ReFS is a native Windows filesystem with the same notify support NTFS has. A
    removable FAT32 or exFAT drive stays `ThisMachineOnly` (above).
- **What the open handle blocks** (notify opens it `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`; same
  probe, 2026-11-21): deleting the watched folder works (it's gone at once, and the same name can be made again),
  renaming the watched folder itself works, deleting an ancestor works. ❗ Renaming or moving an ANCESTOR fails with
  "Access is denied" while a pane shows a folder under it: NTFS refuses to rename a directory with an open handle below
  it, whatever the share mode (#1340).
- **Cmdr's own writes release the watch first** (`watcher/release.rs`). The write engine announces every path before
  its syscall (`OwnWrites`, a rename both ends, a trash its source); on Windows `host_wiring/operations/own_writes.rs` hands
  each announce to `release_watches_at_or_below`, which closes every watch on that folder or below it, and waits for
  the close: notify closes the handle on its own server thread, so `notify_stream::close_now` asks for the `unwatch` and
  waits for its answer, which that thread gives once the handle is closed. A released watch's coverage is
  `None`; after 1 s with no further announce at or above it, it re-arms and re-reads (the pane lands on a parent if
  its folder went with the write). An announce inside a watched folder (every file of a copy) releases nothing and
  costs a read lock. Another program's rename of an ancestor still fails (#1340, decided: live with it).
- **A drive's removal query holds its watches** (`hold_drive` / `take_back_drive` / `forget_drive`): the same close,
  but held: nothing under a held drive re-arms (`rearm` refuses there), a Cmdr write's 1 s quiet timer included, or
  it would reopen a handle the removal waits on. `take_back_drive` re-arms every let-go watch under the drive whatever
  release let it go last, so a second hold or a write during the hold can't leave one behind. The Windows drive watcher
  (`volume_lifecycle/DETAILS.md` § "Windows: drive arrival and removal") takes them back only if the removal is refused; a
  removal that went through moves the pane, which closes the listing.
- **A watch the OS stopped** (a fatal completion error, which notify reports): notify unwatches after
  it, so `notify_stream::arm`'s `lost` hook drops the listing's coverage at once and re-arms after the same quiet
  period. Without it the listing kept `EveryWriter` over a dead watch.
- **In the running app** (a debug build on the builder, 2026-11-21, PowerShell and `cmd` as the other program, the
  pane on `D:\`, which no index watches, so only this watch could update it): a create showed in about 0.6 s; a
  rename, a case-only rename of a file and of a folder, a delete, and a size change all showed (by screenshot); 3,000
  files made in a burst took the over-500 re-read; deleting 20,000 files overflowed the buffer and logged
  `Watcher: the OS lost events for …, re-reading` three times; deleting the watched folder emitted `directory-deleted`
  within about 200 ms. Under a flood from a test program, unpatched 8.2.2 reported nothing and the patched copy
  reported `Rescan` twice. Two engine and frontend gaps it surfaced, neither Windows-watch code: a burst can leave a
  pane two files short (#1342), and a deleted folder on `D:` re-lands on itself instead of its parent (#1341).
  ❗ `cmdr://state`'s rows don't refresh on a same-count change (#1343): check a rename by screenshot.
- **Idle cost**: one directory handle and one pending overlapped read per watch, completed by the kernel, so nothing
  polls the disk. The debouncer thread waits with no timeout while nothing is pending and ticks (a quarter of the
  window) only while events wait (#1345), so an idle watch on Linux wakes nothing (inotify blocks with no timeout too).
  On Windows, notify's server thread also waits with no timeout.

