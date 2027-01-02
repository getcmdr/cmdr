# Write operations details

Pull-tier docs for the `cmdr-operations` crate: architecture, flows, and decision rationale. Read this before any
non-trivial work here: editing, planning, reorganizing, or advising. Must-knows live in `CLAUDE.md`; the seams and the
runtime in `src/host/DETAILS.md`; the app's answers to them in `apps/desktop/src-tauri/src/host_wiring/DETAILS.md`.

Frontend counterpart: `apps/desktop/src/lib/file-operations/CLAUDE.md` (umbrella) plus colocated child docs for
`apps/desktop/src/lib/file-operations/transfer/CLAUDE.md`, `apps/desktop/src/lib/file-operations/delete/CLAUDE.md`,
`apps/desktop/src/lib/file-operations/mkdir/CLAUDE.md`, and `apps/desktop/src/lib/file-operations/mkfile/CLAUDE.md`.

Subdirs:

- `src/host/CLAUDE.md` — the seams the host answers, the runtime the engine spawns on, and the cycle rules for both.
- `src/transfer/CLAUDE.md` — copy + move (local FS, cross-volume, MTP, SMB), conflict resolution, the shared transfer
  driver, platform-specific copy backends.
- `src/delete/CLAUDE.md` — delete walker (local + volume-aware), trash, the oracle-aware delete fast path.
- `src/archive_edit/CLAUDE.md` — zip edits and fresh compression; `src/transfer_tree/CLAUDE.md` — the live tree a
  transfer shows.

## Purpose

Implements the destructive file operations as background tasks that report to the host through event sinks. Every
operation is cancellable, reports byte-level progress, and handles edge cases: symlink loops, same-inode overwrites,
network mounts, cross-filesystem moves, and name/path length limits. The crate names no `tauri` (`index-crate-isolation`
enforces it): the engine reports facts, and the host decides what a person sees.

**Decision: the crate and its handle are named for what the UI says.** "Operations" is the app's word already (the
operation queue, `operations-changed`, `src/lib/file-operations/`), it covers everything the crate holds (copy, move,
delete, trash, rename, create, zip edits), and it avoids a `cmdr_transfer::transfer::` stutter. The engine-wide seam is
`EngineEvents`, so it never reads as the per-op `OperationEventSink`.

Ask Cmdr bulk renames use the same managed-operation lifecycle. Every local rename that isn't a self-rename or a
confirmed folder replace is atomic-no-overwrite (a confirmed file replace runs as a move: § "Renames that run as moves")
through `cmdr_local::rename_local_exclusive` (`crates/cmdr-local/DETAILS.md` § "Local renames are atomic-exclusive"),
and root bulk-renames share that primitive directly. The dialog's target-exists preflight improves review UX, but only
the kernel operation closes the check-to-rename race.

Pre-flight scans reuse cached listings when the source volume reports `WatchCoverage::EveryWriter`, avoiding redundant
`list_directory` calls. The freshness contract and per-backend debounce windows are documented in
`apps/desktop/src-tauri/src/file_system/volume/CLAUDE.md` and
`crates/cmdr-listing/src/authoritative.rs::try_get_authoritative_listing`.

## Must-knows, in full

`CLAUDE.md` keeps each of these as one line; this is the full text, with the why each line compresses.

- **`spawn_managed` for copy/move/delete/trash, `run_instant` for rename/mkdir/mkfile**; blocking work runs in
  `host.runtime().spawn_blocking`, so a starter returns an id before I/O.
- **An instant op emits no `WriteCompleteEvent`** (analytics WRAPS its driver): ❌ never emit inside one, or the
  in-archive early return drops in-zip ops. It refuses with a typed `MutationError`, ❌ never a sentence.
- **A spawned op reserves every lane it touches or waits Queued**; the next admits on `on_settled`, ❌ never `Drop`.
  "Start now" skips the wait, ❌ never the reserving (§ "Starting one now").
- **The intent's writers are `IntentCell`'s** (`operation_intent.rs`). Cancel keeps copied files; Rollback removes what
  it still recognizes, VERIFYING before each destructive act (❌ never a batch or a fork; the `Drop` net rechecks by
  itself). Pause is orthogonal, cancel wins. A wind-down reversal sees its op only as a `WindDown`.
- **A loop parks where it checks cancel**, via `state.stop_or_park_sync()` / `_async()`, ❌ never hand-rolled; a SCAN's
  own is `ScanPause`, owing `note_parked`. **Parking on a PERSON owes both edges**, the `human_wait.rs` clock AND
  `announce_human_wait(sink)`, or the ETA lies. Clicks stop via `backend_cancel`; `backend_abort` /
  `cancel_all_write_operations` are the quit deadline's. The boundary reads `stop_work`, `backend_cancel`'s child, which
  a concurrent copy's first failure also fires (alone, so the intent stays `Running`): `src/transfer/DETAILS.md` §
  "Cancel and rollback reach a parked driver".
- **`write-conflict` takes an `ArmedConflict`** (`conflict_slot.rs`), so the slot is armed first; ❌ the dispatch mutex
  never spans a write. An answer NAMES its clash (`ConflictId`): ❌ never fuse `AlreadyResolved`, `StaleAnswer`, or
  `NoPendingConflict`, nor leave a settled prompt up.
- **Crossing types takes a person's consent, per SHAPE** (`conflict::resolution_for_clash`, ALL THREE engines): only a
  plain Overwrite answered for that `ClashKind` replaces, ITS "* all" carry included; the config policy, same-kind
  carries, and `OverwriteSmaller`/`Older` `Skip`. ❌ Never reduce a conditional before it. What ARRIVES is the caller's
  word (`IncomingItem`).
- **Emit through `OperationEventSink`** (spawns: `src/host/`); `write-settled` fires once, AFTER the terminal event. A
  cross-FS move speaks TWICE per source on `source_item_done`, so the LAST wins.
- **EVERY local write lands via `overwrite::stage_and_land_file`** (temp+rename, which replaces a file in one step, or
  through an aside); announce each destination BEFORE the syscall: the writers take it as `host::Announced` (a rename's
  SOURCE too, by hand). Leftovers carry a KIND (❌ only a `temp` goes on sight); ❌ only the installed engine's
  `claim_ledger` opens the ledger. § "What the sweep does with each kind".
- **Every mutation journals through its `OpScope`**; a VOLUME op passes its REAL volume id. Bulk rename journals each
  hop as it lands: ❌ never batch to the end, nor put a rotation temp in `in_flight_temps` as a `Temp` (its sweep
  DELETES one; it's a `Parked` item, § "An item parked under a private name"). A single rename journals its source's
  size and mtime on every volume (one `get_metadata` probe off the local disk), or the planner can't verify the undo and
  skips it as `unverifiablePrecondition`. A copy or move onto a local disk also journals the node each item landed as
  (`journal_landed.rs`), which an undo and "Tell me about this" hold the item to. It's read off an `lstat` the engine
  holds anyway, AFTER the item's last date write: APFS lowers a birth time to an earlier modified time (verified on
  macOS 27.0.1: `touch -t` on a fresh file moved its `stat -f %B` back with it, 2026-11-13), so a node read before the
  dates go on would make every undo read the file as a stranger. A stat that fails records none, ❌ never fails the
  operation. Accepted cost: a volume transfer landing on a local disk reads each landed file's node one `node_identity`
  call at a time after its source (`LandedReadBack::nodes`), estimated 1–2 s for 50,000 files off a share, against a
  copy that takes minutes (by reading, 2026-11-14); one blocking batch per source is the fix if it ever shows.
  `crates/cmdr-operation-log/DETAILS.md` § "A landed item must still be the node that landed".
- **A transfer carries both volumes as typed sides** (`transfer_sides.rs`), captured at start: a vanished drive can't be
  named later. A drive that LEFT is the mount table's answer, ❌ never an errno.
- **Free space: `free_space.rs`**, `statvfs` first, slow NSURL only on a shortfall; a shortfall is the person's call
  (`SpaceShortfall`). Copy reserves `total_bytes`, ❌ never the dedup'd `dedup_bytes` (delete's).
- **❌ The `types` vocabulary floor `use`s no sibling**, `types/events.rs` included. It holds `LifecycleStatus`, the ONE
  lifecycle answer: ❌ never re-derive it from a presence test, no new variant.
- **Every preview runs under a `ScanWatchdog`**, bounded by INACTIVITY: feed the progress callback, and whoever settles
  it CLAIMS the outcome.
- **A FAILED op is retained out-of-band**, the one exception to removal; `retain_failure` emits only after the record is
  GONE. **A test owns its engine** (`testing::TestOperations`), ❌ never a `static`.

## Driving the engine without Cmdr

A host hands over the two seams nothing works without (an engine with no volumes writes nothing; one with no events
leaves every dialog on "Copying…") and takes the do-nothing answer for the rest:

```rust
let engine = Operations::builder(Arc::new(MyVolumes), Arc::new(MyEvents))
    .volume_host(my_volume_host)        // optional: its runtime runs every op, else cmdr-fs's fallback runtime
    .operation_log(operation_log)       // optional: else a detached log, which journals nothing
    .own_writes(Arc::new(MyOwnWrites))  // optional, like index / pacing / name_order / operation_sinks
    .build();
// Once, on the engine that is the host's only one, and only then: replays and sweeps
// the last run's leftovers. `None` runs unpersisted and raises `LedgerUnpersisted`.
let _sweep = engine.claim_ledger(Some(data_dir))?;
let started = engine
    .start_volume_copy(
        Arc::new(MySink),               // this operation's `OperationEventSink`
        "root".into(),
        vec!["/tmp/a.txt".into()],
        "root".into(),
        "/tmp/out".into(),
        VolumeCopyConfig::default(),
        Initiator::User,                // `cmdr_operation_log::types::Initiator`
        None,                           // no source binding
    )
    .await?;
// `MySink` hears progress, then exactly one terminal event, then `emit_settled`.
engine.cancel_write_operation(&started.operation_id, false);
```

`MyVolumes` answers `OperationVolumes` (and its supertrait, the rollback planner's `VolumeLookup`): the volume behind an
id, path routing, and arrivals. `MyEvents` answers `EngineEvents`: the queue snapshot, the busy-volume set, the transfer
pair, error reports. Everything the builder doesn't name defaults to a no-op answer (`src/host/DETAILS.md` § "Optional
seams default to doing nothing"). The crate's own tests build a `testing::TestOperations` instead (§ "Test isolation: an
engine of the test's own"), and the Criterion bench (`benches/transfer_benchmarks.rs`) a detached engine through
`testing::bench`.

## Files (top level)

Where a symbol lives and who calls it: `codegraph_search` / `codegraph_explore`. The spine: `CLAUDE.md` § Module map.
The full top-level inventory is here:

- `lib.rs` (the `Operations` handle and its `Inner`, and the public list: the `pub use` lines, everything outside the
  crate may name; every submodule but `host` is private), `testing/` (`any(test, feature = "testing")`:
  `TestOperations`, an engine a test owns, in `engine.rs`; the Criterion bench's door in `bench.rs`; and what test cells
  outside the crate reach beyond the public list), `golden/` (`any(test, feature = "golden")`: the golden-trace
  scenarios, written once against a `World`, their normalizer, and `VOLUME_GOLDENS`, the volume fixtures embedded; run
  by `golden_trace_tests.rs` on both engines and by `cmdr-demo`'s `golden_test.rs` on the demo's host, natively and in
  wasm. Its own feature because `testing` pulls `cmdr-local`, which wasm32 can't build), `fuzzing/`
  (`feature = "fuzzing"`, which implies `testing` and tokio's paused clock: the generated write-sequences harness,
  `src/fuzzing/CLAUDE.md`), `write_start.rs` (the same-`root` delete and trash starts, routing to the local disk or the
  volume engine; a move has one start, `start_volume_move` in `routing.rs`, whose dispatcher runs the local engine for
  every local move; `local_move_entry.rs` is the local engine's test-only entry for the engine's cells), `wire_paths.rs`
  (where a local start's `AppPathBuf`s cross into the native `std::path` bodies behind it, `start_native`, refusing
  typed a path with no native spelling, and the way back for a value a body made itself, `engine_app` (`from_native`,
  else the native row door), with its text exit `engine_text`; `app_child`, a new name under a folder joined typed,
  since `Path::join` on Windows made `/docs` + `photos` the one name `docs\photos` in a POSIX volume's `/`, and which
  canonicalizes the folder (`/a/./b` + `x` is `/a/b/x`, the listing's spelling; on Windows `C:/Users/x/new`, the row a
  local listing shows, pinned by `create/tests.rs::a_create_under_a_drive_folder_answers_the_path_the_listing_spells`);
  plus the guard a trailing `/` or `/.` goes through, because POSIX resolves `x/link/` through the link, so a raw IPC
  delete of one emptied the link's target and a move or rename took the target. The public starts take app paths their
  caller read with `from_wire` (which drops it), and `start_native` crosses a row spelling at its canonical twin; pinned
  per op by `trailing_separator_tests.rs`), `local_start.rs` (the local copy, move, delete, and trash starters and the
  `start_write_operation` lifecycle they share), `local_disk/` (the host's own disk as the shared code needs it: errnos,
  a file's device and mode, the no-replace rename, mount and filesystem questions, a volume over a local folder;
  natively forwards to `cmdr_local` / `libc` / `std::os::unix`, in the browser build the answers of a host with none),
  `rt.rs` (the clocks, timers, and yields, over `cmdr_fs::rt`; `host/DETAILS.md`), `handle.rs` (building an `Operations`
  and reaching its parts), `scope.rs` (`OpScope`, what one operation reaches its engine through), `host/` (what the
  engine needs from the app: the runtime, the volumes, the engine-wide events, and the optional seams, § "The engine's
  host"), `manager.rs` (registry; the admission pass in `src/manager/admission.rs`, starts still being checked in
  `src/manager/preparing.rs`, "Start now" in `src/manager/start_now.rs`; what an op brings to it in
  `manager/descriptor.rs`, what it answers about the ops it holds in `manager/lookups.rs`, the snapshot and broadcast in
  `manager/snapshots.rs`, the failures it keeps in `manager/failures.rs`, what the queue window asks in
  `manager/queue_api.rs`, its request answers in `manager/wire.rs`, reordering the line in `manager/reorder.rs`, a
  task's safety nets in `manager/guards.rs`, and a retained failure's way to start again in `manager/retry.rs`, §
  "Retained failures"), `state.rs` (`WriteOperationState`, plus `state/settled_guard.rs`: the settle guard,
  `state/registry.rs`: `WriteOperationRegistry` and its walks, and `state/controls.rs`: the by-id cancel / abort / pause
  / resume / conflict-answer entry points, re-exported through `state`, and `state/activity.rs`: the one wait
  classifier, § "Naming a wait"), `outage_slot.rs` (which volume the operation waits on to come back, and how patiently:
  `src/transfer/DETAILS.md` § "Waiting out a volume that went away"), `status_cache.rs` (the status cache, the
  busy-volumes set it derives, the external drag-out seam, and `get_operation_status`), `summary.rs` (what the queue row
  says an operation acts on, § "What a row says it acts on"), `operation_intent.rs` (`OperationIntent`, `PauseGate`),
  `sync_primitives.rs` (std's sync primitives, or Shuttle's under `--features shuttle`, § "Thread interleavings
  (Shuttle)"), `human_wait.rs` (how long a person, or a volume that left, has kept the operation waiting),
  `stream_losses.rs` (the extra data streams a transfer leaves behind, § "Extra data streams" in
  `src/transfer/DETAILS.md`), `volume_streams.rs` (what a delete of a volume's file asks about them),
  `metadata_losses.rs` (per-class counts of the metadata a destination couldn't keep, for the completion's note:
  `src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata"), `metadata_walk.rs` (what Change attributes
  and Tag rename share: the walk's `Stop`, the ChangingAttributes progress frame, and the terminal event),
  `mounted_walk.rs` (keeps a walk over a volume out of a link back up its own path on a share the OS mounted),
  `mount_boundary.rs` (where a delete's walk stops: `src/delete/DETAILS.md` § "A mount is a wall"; a Change attributes
  walk steps around one instead), `home_folder.rs` (the home folder no delete, trash, move, or rename touches:
  `src/delete/DETAILS.md` § "The home folder stays"), `archive_edit/` (the zip-edit driver), `attributes/` (Change
  attributes, the recursive mode, flags, and DOS change: `src/attributes/DETAILS.md`), `tag_rename/` (renaming a Finder
  tag across files, and the dialog's count: `src/tag_rename/CLAUDE.md`).
- What a moving compress packed, for the delete of its originals: `packed_originals.rs`, `packed_attributes.rs` for what
  a server's file wears, `held_by_archive.rs` for the same question about a move into a zip
  (`src/archive_edit/DETAILS.md` § "The driver, op by op"), and `sidecar_pairs.rs` for the `._name` files that go along
  with them (`src/delete/DETAILS.md` § "Originals a compress packed").
- Which node of a local disk an entry is: `node_id.rs`, a leaf the ledgers and the stamps share (❌ no `ledger` in
  `removal/stamp.rs`: `carry.rs` asks a stamp, and that closes a module circle).
- The in-flight ledgers and what reverses them: `ledger.rs` (`CopyTransaction` and `WrittenFile`, the vocabulary of what
  an operation currently has at the destination, plus the `Drop` panic net) and `reversal.rs` (the policy over it: the
  recheck before each destructive act, and `ReversalTally`), plus `unblocked_removal.rs` (the one removal every reversal
  of a copy goes through: a Locked, `deny delete`, or Read-only copy of the operation's own is cleared through
  `Volume::clear_blockers` after its plain removal is refused, never by a volume's own `delete`, which is also F8's).
  That recheck shares `verify_snapshot` + `SkipReason` with the operation-log history engine — ❌ never a batch or a
  fork of either, so one reversal can't quietly grow a laxer rule than the other. The `Drop` net has its own, for files
  alone. The persisted leftover ledger is eleven files: `in_flight_records.rs` (what a record IS: its kind, its path
  space, and what that kind needs), `in_flight_record_lines.rs` (how a line holds one: the live tag, each shape's read),
  `in_flight_temps.rs` (the log and the store, and what an operation records), `in_flight_landing.rs` (a staged temp
  turning into a landing before its way is cleared, and back), `in_flight_parked.rs` (the items a batch rename holds
  under a private name, § "An item parked under a private name"), `in_flight_claim.rs` (the engine's one claim: the only
  code that opens, replays, and starts over a ledger file), `in_flight_log_writer.rs` (the thread that writes the log,
  so no record is file I/O on an async worker), `in_flight_sweep.rs` (what a launch and a returning drive DO with one),
  `in_flight_sweep_parked.rs` (the same for a parked item), `in_flight_sweep_put_back.rs` (how bytes get a name again,
  their own or one beside a taken name), `in_flight_keeping.rs` and `in_flight_sweep_kept.rs` (that name said in the
  record first, and by the next launch where nobody was told), `in_flight_sweep_surface.rs` (the filesystem primitives
  those rules act through), `in_flight_sweep_notices.rs` (what they tell the person), `in_flight_sweep_tally.rs` (how
  each record ended, and the wait for a launch's sweep), and `in_flight_listed.rs` (an operation's own in-memory lists).
  Two more are the crash harness's alone (`feature = "fuzzing"`, `src/fuzzing/crash/DETAILS.md`):
  `in_flight_log_tape.rs` (the log as a crash may leave it) and `in_flight_crash_seams.rs`. § "What the sweep does with
  each kind" and § "Who claims the ledger" below hold the rules; `src/transfer/DETAILS.md` § "Which path space a
  recorded partial lives in" holds the path-space decisions, and § "Testing the in-flight temp ledger" below the rules
  it imposes on tests.
- **`tests.rs` is the SHARED-vocabulary suite only**: the intent machine, the config the frontend sends, the `io::Error`
  conversion, and `no_spawn_async_sync_in_the_engine` — a fail-closed whole-tree scanner (the root must exist and at
  least 300 files must be scanned) that excludes itself by the filename `tests.rs`, so ❗ moving it to another file
  silently makes it fail on its own prose. The `sync(2)` half is clippy's (`clippy.toml`). Anything with a subject of
  its own lives next to that subject (`overwrite_tests.rs`, `ledger_tests.rs`, `delete/delete_cancel_tests.rs`).
- **The scan is four files, and only one of them knows what a write operation is.** `scan_walker.rs` holds the shared
  local-FS walk (`WalkContext`, `walk_dir_recursive`, `walk_sources_with_per_path`, and the hardlink dedup): one
  descent, parameterized by callbacks, so the copy scan and the delete scan share a symlink stance, cancel checkpoints,
  and the authoritative-listing fast path. It leaves out a link back up its own path that an OS-mounted share lists as a
  folder, and tells the caller (`on_hidden_loop`, `ScanResult::loops_left_out`): a copy or move counts it as skipped, a
  delete refuses (`crates/cmdr-fs/DETAILS.md` § "Hidden loops on an OS mount"). It names no operation type. `scan.rs`
  turns a local walk into totals (`scan_sources`); `scan_oracle.rs` totals one subtree on any volume
  (`scan_subtree_with_oracle`). `scan_source_tracker.rs` is the per-TOP-LEVEL-source bookkeeping over a flat result
  (`SourceItemTracker`, `FileVerdict`, `top_level_source_path`), which is what makes `source_item_done` fire once per
  source rather than once per file. They're flat siblings rather than a `scan/` directory, matching `scan_preview.rs` /
  `scan_cache.rs` / `scan_bridge.rs` / `scan_watchdog.rs` — and because `pub(super)` here means "visible to
  `cmdr-operations`", which a directory would silently narrow.

  The one thing the walk carries for a caller that isn't a write operation: `WalkContext::online_only`, an
  `OnlineOnlyWatch` the delete confirmation's preview arms when its sources reach into a cloud drive. It answers whether
  trashing a selected folder would pull evicted files back down from the provider, and publishes `online_only_found` on
  the scan events. Armed nowhere else, so every ordinary walk is unchanged; the rule and its rationale live in
  `src/delete/DETAILS.md` § "A trash of online-only cloud content becomes a delete".

  Every walk but a delete's also leaves out AppleDouble sidecars (`WalkContext::sidecars`, a
  `cmdr_fs::apple_double::SidecarRule`): on a volume with no native xattrs (FAT, exFAT, an SMB share without streams)
  the kernel keeps `name`'s xattrs in `._name` and serves them through `getxattr`, so the metadata copy already carries
  them, and walking `._name` too landed it on APFS as a stray 4,096-byte hidden file. Only a LISTED entry is filtered,
  never a selected source, and only when its sibling exists (an orphan is nobody's xattrs, so it copies). Because the
  filter sits in the walk, counts, bytes, the preview, and the copy agree. The cross-FS move's sweep doesn't count a
  kept item's sidecar as an arrival. Deleting the owner removes its sidecar in the kernel, so the sweep never touches
  one. ❗ A delete and its preview list each `._name` (`SidecarRule::listing_all`): one whose item left on its own goes
  along with nothing, and would keep its folder. The volume engine does the same for a local source through
  `Volume::list_directory_as_source` (`src/transfer/volume/DETAILS.md` § "A source is listed as a source", which also
  notes the same-FS merge-move edge). The rule, the kernel sources it mirrors, and why APFS and Linux never skip:
  `crates/cmdr-fs/src/apple_double.rs`.

- Scan and preview: `scan.rs`, `scan_preview.rs` (the lifecycle API, with its two workers in `scan_preview/local.rs` and
  `scan_preview/volume.rs`, and `src/scan_preview/name_tally.rs`, a transfer walk's count of the names Windows can't
  use, § "Names the destination takes"), `scan_cache.rs` (the carriers a walk produces; the engine's preview store is
  its child `scan_cache_previews.rs`, which keys a preview's sources and `per_path` typed, as the start held them: a
  volume engine asks `take_cached_transfer_scan_at`, a native one its `std::path` doors, which read the sources back
  once (`stored_key`, the store's one crossing) and hand `per_path` back keyed by the caller's own values, by position;
  so a local walk's preview still serves a volume copy off the local disk), `scan_bridge.rs` (the scan-progress seam the
  drivers feed, and `ScanPause`, the park that lets a walk honor its owner's Pause), `scan_watchdog.rs` (the inactivity
  bound on a preview), `compress_estimate.rs`, `rename_probe.rs` (whether a local move renames in place, so no preview
  is walked or waited on for it; `src/transfer/DETAILS.md` § "A rename never waits on a preview"). A preview walks for a
  `ScanPreviewPurpose`: a `Transfer` walk also builds the operation's live tree and `CachedScanResult` carries it to the
  operation the way it carries `per_path`, a `Compress` walk samples the size estimate, and a `Delete` walk keeps totals
  only. `transfer_tree/` is that tree (its own `CLAUDE.md`), installed on `WriteOperationState::transfer_tree` once a
  copy's, move's, or compress's scan is done; `tree_view.rs` answers `get_transfer_tree_view` from it, and from
  `finished_trees.rs` once the operation settled (kept until its dialog releases it, or a TTL). Conflicts and overwrite:
  `conflict.rs` (policy), `conflict_preflight.rs` (the transfer dialog's BEFORE-the-write check, § "The pre-flight
  conflict check") with `conflict_checks.rs` (its cancel registry), `unique_name.rs` (the ` (N)` namer),
  `placed_entries.rs` (what the operation placed itself, which no later item of it replaces: `src/transfer/DETAILS.md` §
  "An item the batch itself placed"), `both_places.rs` (which of those files a move finishes; how the comparison reports
  itself: `comparing_progress.rs`, § "Files in both places"), `one_file.rs` (whether two paths lead to one file, for an
  undo and for that), `manager/retry/stopped_moves.rs` (what the last stopped moves brought, § "Pasting a cut again"),
  `manager/retry/never_began.rs` (a rest canceled while it waits, § "The rest after a Cancel or a missing right"),
  `brought_before.rs` (what the stopped job this one repeats had brought over, § "The rest of a stopped job"),
  `picked_items.rs` (what the person picked for the run, which no other item of it replaces: same section),
  `same_places.rs` (which folders a move runs between turned out to be one: `src/transfer/volume/DETAILS.md`),
  `conflict_slot.rs` (the one-answer-wins slot behind `resolve_write_conflict`), `conflict_look.rs` (whether an answer
  still holds), `conflict_compare.rs` (comparing a clash's two files while its question is up, § "Comparing a clash's
  files"), `conflict_policy_cell.rs` (the policy a running copy or move reports, § "The live policy and the start time a
  row reports"), `overwrite.rs` (tests in `overwrite_tests.rs`; when one rename replaces a file,
  `overwrite_one_step.rs`), `unanswered_rename.rs` (a local rename whose answer never came: `src/transfer/DETAILS.md`),
  `look_alike.rs` (a name a byte-exact volume holds in another Unicode spelling, and where a new folder, file, or rename
  target goes; § "Look-alike names"). An agent's write (§ "An agent's write: answers at start"):
  `src/types/start_answers.rs` (`StartAnswers` and the skip list's types), `src/state/answers.rs`, `skip_list.rs` (the
  per-operation collector), `protected_check.rs` (judging one entry, and a check nobody could make), and
  `reversibility.rs` (`plan_reversibility`). `removal.rs` (questions asked right before a person's own entry goes;
  `removal/replace.rs`: whether an Overwrite would destroy what the incoming link leads to; rule in
  `src/transfer/DETAILS.md` § "A link never replaces what it leads to"; `removal/placeholder.rs`: whether the file
  holding a name for "Keep both" is still Cmdr's own empty one, and clearing it; same doc, "One rule clears a held
  name"; `removal/stamp.rs`: whether a file is still the one somebody looked at before, § "One answer to 'is this still
  the same file?'"; `removal/same_connection.rs`: whether the numbers a phone gave its files still count, same section;
  `removal/side_by_side.rs`: how many files go together on a server, and what their turns add up to,
  `src/delete/DETAILS.md` § "Originals a compress packed"). `mounted_dates.rs`: has a mounted share show a file's real
  date before either look (same section). `endings.rs` records how each item ended (§ "One ending per item"; the event's
  types are in `src/types/skipped.rs`). Cancellation and durability: `cancellable.rs`, `rollback.rs`, `durability.rs`.
  `rollback.rs` wears two hats: the history dialog's reversal, and the executor the operation-log engine injects (its
  two in-place acts, a tag undo's xattr write and an attributes undo, in `rollback/in_place_acts.rs`). `put_back.rs` (+
  `put_back_waits.rs`) tries again when something holds an original this operation set aside (`src/transfer/DETAILS.md`
  § "Putting an original back that something holds"). `trash_landing.rs` says where a trashed item is, as far as the OS
  told (`src/delete/DETAILS.md`). `dispatch_rollback` takes the Operation log tree's `RollbackSelection` (`None` = the
  whole operation, which MCP and undo always pass) and hands it to the log's gate and its executor, which normalize it
  and only drop rows from the stream (`crates/cmdr-operation-log/DETAILS.md` § "The selection"). `save_back.rs` saves a
  file edited in the person's own app back to its server, and `src/rollback/edited_file.rs` undoes that (§ "Saving an
  edited file back").
- Vocabulary and edges: `types.rs` (+ `types/events.rs`, every event payload the app broadcasts, and `types/errors.rs`,
  `WriteOperationError` with the typed payloads its variants carry, and `types/kept_aside.rs`, `RecoveredOriginal` and
  its `KeptAsideReason`, `src/types/activity.rs`, what a running transfer waits on, `src/types/questions.rs`, what a
  person is asked and what became of the answer, `src/types/trashed_items.rs`, what a trash couldn't take and what it
  may have deleted for good, `src/types/kept_leftovers.rs`, the sweep's notice, and `src/types/conflict_compare.rs`,
  what comparing a clash's files puts on the wire — all re-exported through `types`), `event_sinks.rs` (the collector
  sinks and the event builders), `host/` (the seams the app answers, § "The engine's host"), `error_classification.rs`,
  `transfer_sides.rs` (the two volumes a transfer runs between, the mount-table question, and the one boundary that
  words a stop; tests in `transfer_sides_tests.rs`), `transfer_destination.rs` (the volume and folder a transfer's files
  go into, for a wait deep inside one item), `carry.rs` (moving one entry on its own volume, file by file where the
  volume renames no folder: the asides' and the sweep's), `target_names.rs` (the new NAME a renamed source takes in a
  move, § "Renames that run as moves"), `carry_on.rs` (+ `not_sure.rs`: what goes on past a failed item, and the list of
  them, and `stayed.rs`: all of them and where they were headed, for a Retry, § "Carrying on past a file that fails";
  its wire types are `src/types/not_transferred.rs`), `mutation_error.rs` (the typed refusal an instant mutation
  returns), `instant_outage.rs` (an instant op's wait for a share that drops under its call, § "Managed instant ops"),
  `name_rules.rs` (which names a folder's filesystem takes, and the create and rename check by it, § "Names the
  destination takes"), `mutation_reply.rs` (its reply within the deadline, and the late settle, § "A slow instant
  mutation says it is still running"), `validation.rs` (+ `validation_path_length.rs`, the path and name length limits,
  and `validation_identity.rs`, whether two paths are one item), `leaf_validation.rs` (the one check of a transfer's
  `TransferLeaves`, `src/transfer/DETAILS.md` § "Named destinations"), `free_space.rs` (the copy's free-space
  pre-flight, § "The free-space pre-flight"), `eta.rs` (+ `eta_cost_model.rs`), `raised_totals.rs` (§ "A total never
  sits below what's done"). Journaling: `journal.rs` (with a volume transfer's rows in `journal_volume_transfer.rs`, and
  which original each came from in `journal_landed_from.rs`, and where a transfer's folders really lead, for its undo,
  in `journal_ways.rs`; every row's ends stored as app text through `journal_split.rs`: `journal_split` for a
  `std::path` end, `journal_split_app` for an end the volume engine joined typed, where a `\` is a name character even
  on Windows; why in `crates/cmdr-operation-log/DETAILS.md`'s escape-mark notes; a test's `root` that undoes is
  `host::testing::scratch_disk_root`, the drive on Windows, ❌ never a bare `/`; a both-local transfer between two
  volumes journals each row under a volume that reaches it, `OpScope::local_ids_for`, since Windows' `root` is the
  system drive alone, #1351; a local delete or trash outside `root`'s own root journals under the registered volume
  holding it, `local_start::one_local_side`, #1433), `journal_search.rs`, `journal_archive.rs` (an archive edit's own
  open and finalize), `journal_landed.rs` (which node each landed item is, and a volume transfer's landed dates, read
  for its rows; `crates/cmdr-operation-log/DETAILS.md` § "A landed item must still be the node that landed"). The
  scratch dir archive edits stage local bytes in: `scratch_dir.rs` (the remote edit itself is `archive_edit/remote.rs`).
  Entry points: `create/` + `create.rs`, `rename/` + `rename.rs`, `create_numbered.rs` (paste-as-file's numbered
  create), `routing.rs` (the one routing every cross-volume transfer takes: `start_volume_{copy,move,compress}`, plus
  `start_rename_by_move` (`src/routing/renames.rs`); `routing/landing.rs` is where a transfer's items land, asked before
  it starts; `routing/retry.rs` is the Retry recipe a copy, move, or extract leaves with the manager), `extract/` (§
  "Extracting a whole archive"; its wire types are `src/types/extract.rs`), `routed_writes.rs` (the refusal every
  drive-only entry point asks first for an in-zip or `.git/<category>/` path, `host/DETAILS.md`), `twin_names.rs` (the
  refusal for a name two files share) and `out_of_reach.rs` (what an operation leaves behind because no path reaches it;
  both § "Two files under one listed name"). `preflight.rs` is the start's one read of each top-level source (§ "One
  read of each source"), and `start_clock.rs` its stage-by-stage `debug` timing. `serving_root.rs` takes a start's paths
  to the root their share answers at (a Windows share at `Z:/` and at its UNC root is one volume, and the engine
  compares paths as text), so ❗ a new start asks it first. A transfer within one volume also takes both ends to the
  spelling the volume's rows carry (`transfer_root`, `landing_beside`; a phone's `/DCIM` and `mtp://…/DCIM` are one
  folder, `two_spellings_tests.rs`). A compress and a synchronize keep their paths, and compare them in that spelling
  where they refuse an overlap. `source_binding.rs` is the optional set of sources an op may touch (keyed, as
  `TransferLeaves::per_source` is, by the source's app path through `source_keys.rs`), `target_binding.rs` its twin for
  the landings (§ "Binding the targets"), and `synchronize.rs` + `synchronize/` the synchronize run (§ "Synchronize";
  `src/state/child.rs` is the per-part state it runs each driver on). `queued_sources.rs` is the check an op that waited
  in the queue runs on its sources when admitted, parking on `sources_gone_slot.rs` (a leaf the state owns, like
  `outage_slot.rs`). Layering, so the three stay out of a cycle: `source_binding` → `queued_sources` → `state` →
  `sources_gone_slot`, how a check ended the op is the leaf `check_ended.rs`, and the empty batch's completion comes
  from `Endings` like any other. `locked_sources.rs` is a move's question about Locked items and the plan its answer
  makes, parking on `locked_sources_slot.rs` the same way (§ "Moving Locked items"), and `unopenable_archive.rs` +
  `unopenable_archive_slot.rs` a compress's about an archive Cmdr couldn't open (`src/archive_edit/DETAILS.md` § "An
  archive Cmdr couldn't open"). `refused_name.rs` is a transfer's question about a name the destination refuses, asked
  through the conflict slot (§ "A name the destination refuses"); its "Skip all" latch is `refused_names_latch.rs`, a
  leaf the state owns, and `refused_destination.rs` refuses a new destination folder for its name before it's made.
  Fixtures: `testing/` (an engine a test owns, and what test cells outside the engine reach beyond its public list),
  `test_support.rs` (the placeholder conflict, the park-window wait, and the queued-operation fixture), and
  `fat_on_linux_test_support.rs` (a volume that drops trailing periods as Linux's FAT drivers do). Every server
  backend's cells through this pipeline are a test target of their own, `tests/backend_suites/` (§ "The backend
  suites"); the few that need the app around the engine are the app's
  (`apps/desktop/src-tauri/src/operations_host/DETAILS.md` § "Backend suites"). `testing/bench.rs` is the Criterion
  bench's door in: thin wrappers over six entry points, each with a no-op sink and an unregistered state on an engine
  the bench owns (`crates/cmdr-operations/benches/transfer_benchmarks.rs`; `docs/tooling/testing.md` § `criterion`). The
  same door serves `examples/smb_vs_macos_bench/bench.rs`, Cmdr's SMB path against the macOS mount on a live share,
  whose numbers back every public SMB speed claim (`docs/notes/smb-vs-macos-bench-2026-12-03.md`).

What the mechanisms DO is in the sections below: the registry, lanes, and `run_instant` in § "Operation manager"; the
zip-edit driver in § "Archive edits"; cancellation, pause, Stop-mode conflicts, safe overwrite, scan-preview caching,
and the compressed-size estimate in § "Key patterns and gotchas"; durability and the two byte totals in § "Key
decisions"; the estimator in § "ETA + throughput"; `WriteSettledGuard` in § "Settle contract"; journaling in
`crates/cmdr-operation-log/DETAILS.md` § Capture. Only the layout facts that none of those carry live here:

- **Two re-export facades are deliberate, not collapsible** (§ "Key decisions" has the why): `lib.rs` names the transfer
  and delete entry points its siblings reach at the crate root (private `use` lines, so nothing outside the crate can),
  and `state.rs` re-exports the `operation_intent` + `scan_cache` + `status_cache` names. `types.rs` has none: it is the
  vocabulary floor (§ "Why `types` imports nothing"), so a sink, a classifier, or a lifecycle name is imported from the
  module that DEFINES it. `OperationEventSink` and `ScanPreviewEventSink` are re-exported at the `cmdr-operations`
  module root for the IPC edge, which takes the app's sinks from `operations_host`.
- **Event structs and their builders live apart on purpose**: the struct definitions in `types/events.rs`, the
  `WriteProgressEvent` (`new` / `with_scan_meta`) and `WriteErrorEvent` (`new`) impls in `event_sinks.rs` beside the
  collector sinks.
- **What splits `types.rs` from `types/events.rs` is one rule**: a struct the app broadcasts as an event payload goes in
  `events.rs`, and so does an enum whose only carrier is one of them (`SourceItemOutcome`, `CancelRollbackOutcome`). A
  name two homes speak stays out of it, which is why `TransferActivity` has `types/activity.rs`: `WriteProgressEvent`
  carries it AND so does `OperationStatus`, a snapshot nobody emits.
- **`types/errors.rs` splits the same way**: `WriteOperationError` and the types that exist only as one of its variants'
  payloads (`ReadOnlySide`, `TransferRole`, `DisconnectedSide`, `TrashRefusalKind`, `RecoveredOriginal`,
  `OversizedFile`). `RecoveredOriginal` itself sits in `types.rs`, and its `new` is `pub(crate)`: its callers are the
  transfer engines. How one is built, reworded, and asked for its item is `src/types/errors/accessors.rs`. How an error
  reads in a log line (`log_detail`, its per-key marking table, and the `ErrorLogText`
  - `Display` that make its text its JSON) is the `src/types/errors/log_detail.rs` child's. A log site prints it as
    `detail={:?}` with `log_detail()`, ❌ never `{:?}` of the error (its derived `Debug` marks nothing;
    cmdr-reports#103), and an error that wraps one (`MutationError`'s `detail`, a refusal folded into a `VolumeError`)
    holds `ErrorDetail::of(e)`, ❌ never a `format!("{e:?}")`.
- **`error_classification.rs` classifies from `errno` / `ErrorKind` only, never the message**. The native copy calls on
  both platforms (`macos_copy`, `linux_copy`) share `classify_copy_io_error`, which also picks the path: a refused write
  names the destination, anything else the source. One table, so the platforms can't drift apart again. A dropped link's
  errno (`OsErrorClass::is_transport`, the set the transfer engine's retry and outage wait also ask) maps to
  `ConnectionInterrupted`.
- **A vanished DRIVE is decided by the mount table, not by the errno** (`transfer_sides.rs`). A drive pulled mid-write
  answers `ENOENT`, `EIO`, `EBADF`, or `ENXIO` depending on which call was in flight, and every one of those would read
  to the user as a missing file or a broken disk. So each transfer carries `TransferSides` (both volumes' id, name, and
  root, captured when it STARTS — a volume that vanishes is out of the volume list and the mount table before an error
  is worded), and one boundary function, `transfer_stop_event`, rewrites what an engine answered into
  `DeviceDisconnected { path, side }` when that side's root has left, and attaches `progress_at_stop` from the status
  cache while the operation is still registered. `ENXIO` joins `ENODEV` as typed device evidence. A `Cancelled` is never
  rewritten (the user stopped it), and an unreadable mount table names nobody. Every engine's terminal emit and the
  manager's safety net go through it, so the two can't disagree. The test seam answers the mount table per thread
  (`transfer_sides::test_hook`), which is how a test pulls a drive without one.
- **`validation.rs`'s `ensure_destination_dir` runs AFTER `validate_destination_not_inside_source`**, so creating a
  missing destination (and its ancestors) can never materialize a folder inside a source. The volume-aware pipelines
  mirror both the behavior and the order with `Volume::create_directory_all(dest)`; see
  `apps/desktop/src-tauri/src/file_system/volume/DETAILS.md` § "Recursive destination create".
- **A file in the way of the destination folder is `WriteOperationError::DestinationNotAFolder { path }`**, from both
  engines, refused before anything is written. `path` is the FILE, which is often a level or more above the folder the
  user typed, and naming it is the variant's whole job: as `DestinationNotFound` the dialog blamed a folder Cmdr was
  asked to create, and as an `IoError` it offered a Retry that could only meet the same file again. The volume engines
  get it from `VolumeError::NotADirectory` (`create_directory_all`, every backend); the local one looks upward for the
  file only after the OS refused (`validation.rs::file_in_the_way`), since `ENOTDIR` and `EEXIST` name only the path
  that was asked about. A destination reached through a link to a folder is a folder to both.
- **`validation.rs::validate_landings_are_distinct` refuses a copy or move two of whose top-level items would land under
  one name** (each one's `TransferLeaves::leaf_of`: the chosen name, else its own), with the typed
  `WriteOperationError::DuplicateSourceNames` (carrying the name plus both paths, so the dialog can show which two
  clashed). Two sources sharing an own name but named apart pass and land apart (`transfer/DETAILS.md` § "Named
  destinations"). Two landing under one name both want `<destination>/<name>` and neither engine has an answer: the
  cross-FS move stages both under that one name inside `.cmdr-staging-<op>/`, so the second one's children meet the
  first one's staged files instead of an empty slot and resolve as conflicts against a copy the user never put there,
  and the rename phase then hunts for a staged tree the first source already carried away. Byte-exact names only: a
  case- or normalization-only difference is the destination filesystem's call, and refusing it here would block a
  legitimate transfer onto a case-sensitive volume. (Two sources differing only in Unicode form onto a share that
  composes new names both want the one composed name; the second one's landing refuses the occupied name with
  `DestinationExists`, never overwrites it.) Runs right after the existence check (`preflight::refuse_missing`) in both
  `copy_files_start` and `local_move_start`. Pinned by
  `validation_integration_test.rs::{two_sources_landing_under_one_name_are_refused, sources_sharing_a_name_named_apart_are_allowed, sources_differing_only_in_case_are_allowed, distinct_source_names_are_allowed}`.
- **A source list that names one path twice acts on it once** (`wire_paths::distinct_sources`: first appearance and
  order kept). An app's drag list can repeat a path (wry hands the pasteboard's list on verbatim; a mail app's drop
  repeated six of 186 messages, cr#141). Without the collapse, the preview counted each repeat as another item, the
  conflict check listed its clash twice, and `validate_landings_are_distinct` refused the whole copy as two sources
  landing on one name. It runs at the TOP of every public start that takes a source list (`start_volume_copy`,
  `start_volume_move`, `delete_files_start`, `trash_files_start` with its positional `item_sizes`,
  `start_volume_compress`), in `start_scan_preview`, and in `scan_volume_for_conflicts_within` (its name-only items
  collapse by name: one name meets one existing entry), so the preview, the check, the retry recipe, and the bodies all
  read one list. Keyed by `wire_paths::start_key` (the canonical twin), so `x/` and `x` are one source; ❌ never a `..`
  or case fold, which can name different items. Different same-named sources still refuse as above. Pinned by
  `repeated_sources_tests.rs` and `wire_paths.rs`'s cells.
- **`cmdr_fs::numbered_names::numbered_name(stem, ext, counter)` is the ONE ` (N)` formatter** (`counter 0` = bare,
  `1..` = ` (N)`). `hold_unique_name`, `next_available_name`, `create_numbered.rs`, the volume namer
  (`transfer/volume/naming.rs::find_unique_volume_name`), and `numbered_file_names` (the archive name the Compress
  dialog suggests, through the app's `free_archive_path`) all go through it, so the numbering paths can't drift.
  `archive_edit/conflicts.rs::find_unique_inner` is deliberately outside this: it numbers slash-joined inner-path
  strings against an `ArchiveIndex`, and its doc comment says so.
- **Decision: the suffix is ` (N)`, everywhere, including a duplicate.** macOS Finder would name a duplicate
  `photo copy.jpg` with a per-language word for "copy", and `docs/design-principles.md` prefers platform-native over
  generic, so the pull toward it is real. It loses on two counts. One scheme for what is structurally one operation:
  numbering the duplicate path differently from the conflict path would have Cmdr generating `photo copy.jpg` on a
  duplicate and `photo (1).jpg` on a clash, which is worse than either scheme alone, and switching BOTH means
  re-reviewing the suffix in every shipped locale. And ` (N)` is language-neutral, where a translated word would owe
  `split_sequence` every one of those words before it could continue a series. Changing the scheme later is a one-place
  edit here plus its tests, which is the hedge that makes the decision cheap to revisit rather than a reason to revisit
  it.
- **`cmdr_fs::numbered_names::split_sequence(stem) -> (base, next_counter)` is the ONE sequence rule.** It reads a
  trailing ` (N)` off a stem so a search continues the series instead of nesting: duplicating `photo (1).jpg` gives
  `photo (2).jpg`, never `photo (1) (1).jpg`. What counts as a sequence is narrow on purpose, because everything else is
  somebody's filename: the separating space is required and the digits must be ASCII (`Report (final).pdf`,
  `photo(1).jpg`, and `photo (+1).jpg` are plain text); zero padding isn't preserved (`photo (007)` continues at `(8)`);
  and a number with no `u32` successor is plain text too, which keeps the returned counter always advanceable.
- **`unique_name.rs::NameCandidates` is the whole of what the ` (N)` searches share**: the parent, the base to number
  from, and the counter to try next, walked with `current()` / `advance()`. Built per item KIND, and the kind is not
  cosmetic: `for_file` keeps the extension at the end (`photo.jpg` → `photo (1).jpg`), while `for_directory` numbers the
  whole name, because a directory has none (`my.dir` → `my.dir (1)` rather than `my (1).dir`; likewise `backup.2024` and
  `v1.2.3`). The ` (N)` arithmetic runs on the native name's own encoded bytes (`OsStr`; the sequence is ASCII, so
  `split_native_sequence` cuts at a boundary `OsStr::from_encoded_bytes_unchecked` documents as sound), so a Linux
  `caf\xE9.txt` numbers as `caf\xE9 (1).txt` and `recovered_sibling` keeps the bytes too; ❌ never `to_string_lossy`
  there (#1316). `AppNameCandidates` / `recovered_sibling_app` read the name's own app spelling, so they keep the bytes
  too. `create_unique_dir` and the volume namer's `is_directory` branch pick the second, everything else the first.
  Every search walks the same candidates and differs only in how it TESTS one. `hold_unique_name` RESERVES its pick with
  an `O_CREAT|O_EXCL` placeholder and must keep advancing when it loses that race; `next_available_name` only probes
  (`path_exists_or_is_symlink`, so a dangling symlink counts as taken) and creates nothing;
  `transfer/volume/naming.rs::find_unique_volume_name` reserves only when the destination volume is local-FS-backed AND
  the item is a FILE (`local_path().filter(|_| !is_directory)`), and probes otherwise — a directory takes the probe on
  every backend, for a reason `src/transfer/volume/DETAILS.md` states as load-bearing (a placeholder FILE where the copy
  is about to create a directory makes the merge walker merge into it, and leaves rollback nothing to remove). That
  difference is exactly why there's no shared search loop to layer them on as "search, then reserve". `attempts()` (not
  the counter's absolute value) is what a search bounds its own effort by, since a name ending in a high ` (N)` starts
  the sequence there.
- **Reach for the non-reserving `next_available_name` when a file placeholder would be in the way**: a directory claims
  its name with `create_dir` instead, and an ordinary non-overwrite write would otherwise find `hold_unique_name`'s own
  placeholder sitting at the destination and raise a conflict against it.
- **`unique_name.rs::ClaimedNames` is what a probe can't have: a record of the names this operation already handed
  out**, before their bytes land. Every non-reserving picker (`next_available_name`, `create_unique_dir`, and both
  branches of the volume namer) consults it and records its own pick in one step, so two sources of one ` (N)` family
  duplicated together (`photo.jpg` and `photo (1).jpg`, which continues its series at exactly the name the first one
  took) can't both arrive at `photo (2).jpg` and turn two requested copies into one. It lives on
  `state::WriteOperationState`, so the ledger's lifetime is the operation's; interior-mutable because the volume
  engine's concurrent driver resolves several top-level sources at once. Two key spaces: the local engine claims native
  paths (`claim`), the volume engine app paths by their text (`claim_on_volume`), ❌ never a volume pick keyed by its
  `std::path` spelling, whose `Hash`/`Eq` read Windows separators (a POSIX server's `a\b (1).txt` and `a/b (1).txt` were
  one key there, so one claim or placeholder release shadowed the other). It also holds which of those picks left a
  zero-byte `O_EXCL` placeholder on disk and no write has filled yet, for the volume engine's post-loop to take back
  (`src/transfer/DETAILS.md`, the volume-side Rename reservation).
- **`create.rs` co-locates the instant listing update** (`should_emit_synthetic_diff` / `patch_listings_after_create`,
  both `pub(super)`) that lands a brand-new entry in the pane on local-FS-backed volumes, through the local backend's
  mutation patch (`MutationEvent::Created`, so the composer's index apply and badge invalidation run too).
  `create_numbered.rs` reuses both so a pasted file cursor-lands exactly like mkfile.
- **Scan-phase `expected_files_total` / `expected_bytes_total` come from the host's `OperationIndex::expected_totals`**
  (the app answers with the drive index's count) and are `None` when the index doesn't cover every source; the FE then
  falls back to a tally-only display instead of a progress bar. `scan.rs`'s walker derives `current_dir` from
  `path.parent()`, which is what lets the UI show "in directory: …" beside the filename.
- **`rename/bulk.rs` is Ask Cmdr's reviewed batch-rename driver**, and it does NOT use `run_instant`:
  `start_bulk_rename` takes only backend-owned rows accepted by preflight and runs through `spawn_managed` as one
  lane-queued operation. Its dependency planner renames independent rows directly, peels acyclic chains from their free
  destination, uses one same-directory temporary per cycle, and retains one temporary for a case-only rename on a
  case-insensitive filesystem. The local driver (`rename/bulk.rs`) and the remote one (`rename/bulk/remote.rs`) share
  the plan, so remote rename-as-copy backends don't duplicate every transfer. A batch that won't start answers a typed
  `RenameStartError` (an unregistered volume is the `WriteOperationError` a clicked copy would get, via
  `unregistered_source_error`), ❌ never a sentence. Cancellation happens between components: a started cycle finishes
  or reverses before the driver observes cancellation again. It journals one header and one final outcome per row. The
  Ask Cmdr command is the only caller, and it never receives paths or names from the frontend. On a non-root volume its
  destinations are new names: § "Look-alike names". `BulkRenameRow`'s two ends are app paths (every producer reads the
  source as an app path and joins the new name typed; Multi-Rename, whose folder is still a `std::path` value, goes
  through `BulkRenameRow::in_folder`), so the plan, the volume calls, the journal (`record_volume_leaf`), and the
  progress labels (`label_of`) read a POSIX volume's `a\b.txt` as one name on every host. The look-alike check and the
  remote fingerprint read the row's app paths; the seams still keyed by `std::path` (the local disk's calls, the local
  fingerprint, the announcements) take each local row's `StdEnds`, crossed once per row through
  `wire_paths::start_native`; a remote batch announces typed (`announce_app_on`), and the name-rules probe reads the
  folder typed (`name_rules_in`).
- **Paste-as-file (`clipboard/paste_file.rs::write_payload_to_dir` over `create_numbered.rs`) runs detached under the
  instant-mutation reply deadline** (`write_payload_replying`, § "A slow instant mutation says it is still running"),
  since the payload can be a large image landing on a slow network volume. ❌ Never a bare timeout around it: that DROPS
  the write mid-flight. Its reply and settle carry the created file (`PasteClipboardReply`, `clipboard-paste-settled`),
  which is why it uses `reply_or_hand_off`, the value-carrying core of `reply_within`. The app half takes an
  already-read `ClipboardPayload` + a `&Path`, decoupled from NSPasteboard and the IPC edge, so it's `TempDir`-testable;
  the engine's loop bumps the counter on the TYPED `VolumeError::AlreadyExists`, which the landing answers with too, so
  a name taken meanwhile keeps its file. ❗ The bytes stage on a `.cmdr-tmp-*` first (`create_numbered.rs::place`),
  unless `Volume::create_file_stages_itself`: a connection that drops mid-upload takes the backend's own clean-up down
  with it, and left half a screenshot as `pasted.png`. A volume that can't rename gets the plain create. Pinned by
  `create_numbered_tests.rs`. Pasteboard read + flavor precedence: `apps/desktop/src-tauri/src/clipboard/DETAILS.md` §
  Paste clipboard content as a file.

## Why `types` imports nothing

`types.rs` is the vocabulary floor: every other module here speaks its enums, event structs, error types, and
configuration, and it speaks nobody else's. Nothing in it may `use` a sibling (the `CLAUDE.md` rule), and that covers
`types/events.rs` and `types/errors.rs` too: a child of the floor is still the floor, so it imports from `super` and
from outside `cmdr-operations`, never sideways.

**Why the rule is absolute.** The dependency graph under `cmdr-operations` is a fan-in: 30-odd modules point at `types`,
and `types` is the sink. A single upward import from the sink closes a circle through everything that fans in behind it
— not a local mistake, a subsystem-wide one. Three such lines (`event_sinks::OperationEventSink`,
`error_classification::IoResultExt`, and `manager::LifecycleStatus`) once welded eleven modules — `analytics`,
`conflict_slot`, `error_classification`, `eta`, `event_sinks`, `manager`, `state`, `status_cache`, `types`,
`unique_name`, `validation` — into one strongly-connected component where nothing could be read, tested, or moved alone,
and it was the app crate's largest tangle. Three lines bought all of that, which is why the rule allows no exception.
Cutting them took the app crate from 121 modules in some cycle to 110 and its largest raw component from 11 to 10,
changing nothing else in the graph (cargo-modules 0.27.0, `pnpm check module-cycles`, 2026-08-23).

**Where the three names live instead.** `OperationEventSink` comes from `event_sinks` and `IoResultExt` from
`error_classification` — the modules that define them, which is where a reader looks anyway (and a `types::` alias for
either is a `use` of a sibling, so the floor rule already forbids it). `LifecycleStatus` sits in `types.rs` beside
`WriteOperationType` and `WriteOperationPhase`, because it IS vocabulary: `types::OperationStatus` carries it and it
crosses the wire to the frontend as a serde/specta enum. `manager` imports it like everyone else.

**How it stays cut.** `module-cycles` re-measures this home on every slow run and in CI, and its allowlist for
`cmdr-operations` holds no tangle at all, so any new circle here fails it. A new upward import from `types` brings the
whole eleven back. `scripts/check/checks/DETAILS.md` § "Rust module cycles" documents how to read its output, including
the ways `cargo-modules` misattributes an edge.

**Two smaller cuts keep it at zero.** Both point a lower module at what it really needs, never at a module above it. The
in-flight sweep calls `cmdr_local::rename_local_exclusive`, the primitive behind `overwrite::rename_no_replace` (§ "What
the sweep does with each kind"). Archive edits share one `EditError` leaf, where twin enums bridged by `From` impls once
sat (`src/archive_edit/DETAILS.md` § "Local vs remote: one closure, one dispatcher").

## Architecture / data flow

```
Frontend
  → WriteOperationState created (`IntentCell` intent, oneshot channel for Stop conflicts)
  → stored in the engine's registry + status cache (the state carries the op's `OpScope`)
  → operationId returned to frontend immediately (dialog opens, cancel is possible)
  → host.runtime().spawn (async wrapper, from the admission pass)
      → host.runtime().spawn_blocking (local I/O) or direct async (volume ops)
          → validate (sources exist, dest writable, dest not inside source)
          → scan phase: walk_dir_recursive, emit scan-progress events
              (delete on a volume also: `take_cached_scan_result(preview_id)` first;
               on hit, build the entry list from `per_path` — top-level files come
               straight from the cache, top-level dirs recurse via the oracle-aware
               walker; on miss, fall through to `scan_volume_recursive`)
          → free-space check (copy: `free_space.rs`, § "The free-space pre-flight")
          → execute phase: per-file copy/delete
              → throttled write-progress events (200ms default)
          → success (copy/move): flush_created_destinations() → emit write-progress (phase: flushing) → sync dests + dirs, closing device barrier → CopyTransaction::commit(), emit write-complete
          → success (delete/trash): emit write-complete (no sync)
          → cancel before a local copy's first file: emit write-cancelled, nothing left (`src/transfer/DETAILS.md` § "A stop before the first file")
          → cancel (Stopped): CopyTransaction::commit(), emit write-cancelled (rollback: notRolledBack)
          → cancel (RollingBack): rollback_with_progress() → emit write-progress (phase: rolling_back) → emit write-cancelled (rollback: what the reversal managed)
          → error: reverse_copy_transaction() (rechecks each entry, leaves a drifted one standing), emit write-error
      → safety net: start_write_operation emits write-error for unhandled handler errors, and write-cancelled for a cancel nobody said (`ending_said.rs`)
  → state removed from both caches
```

## ETA + throughput

Rates and ETA are computed in the backend (`eta.rs`) and shipped on every `WriteProgressEvent` as `bytes_per_second`,
`files_per_second`, and `eta_seconds`. The frontend renders these directly, with no client-side math or sample buffer.

**Why backend, not frontend:** one place to test, one set of fields exposed on the wire, identical behavior across
copy/move/delete/MTP/SMB/local. Putting the math in Svelte couples the estimator to dialog lifecycle and makes any
future client (CLI, menu bar app) reinvent it.

**Two rates, priced by learned costs:** the estimator tracks bytes/sec and files/sec, and learns from the phase's own
history what one file costs against one byte (`eta_cost_model.rs`, `time ≈ a · files + b · bytes`). The ETA is
`(a · files_left + b · bytes_left) / (a · files_rate + b · bytes_rate)`: a big-file copy (`a` negligible) reads as bytes
left over the byte rate, a run of tiny files (`b` negligible) as files left over the files rate, and a mix prices each
half of the remaining work at its own cost. Only the ratio `a : b` matters, so the rates keep their 3 s responsiveness.
Both single-axis readings broke on real runs: a delete of 5.4 GB / 174k files saturated the size bar in a second and a
byte ETA said ~0 s with 165k files to go; and the `max(ETA_bytes, ETA_files)` that fixed it read "2h 9m left" on 11
minutes of work deep in a folder of 1 kB files, with 1.5 GB of bigger files ahead over a byte rate collapsed to 199 kB/s
(#1146). That `max` stays as the fallback when the costs can't speak (a cost clamped to zero with only its axis left).

- **The cost fit is recursive least squares with DIRECTIONAL forgetting** (τ 10 s): it forgets only along the direction
  a sample re-measures, so a long run of tiny files (which says nothing about bytes) keeps the byte cost the big files
  before it taught, to price the big files after it. Plain exponential forgetting washed that out.
- **A weak prior in files and MiB** (5 ms per file, 10 ms per MiB, weighing one file or one MiB of evidence) settles the
  split a run of same-size files can't: kilobyte files land on `a`, gigabyte files on `b`. Weighed a thousand times
  lighter, the timing noise of kilobyte files dragged the byte cost to 15x its value.
- **A sample spans at least `MIN_FILES_WINDOW`**, so an off-cadence completion microseconds after the last emit doesn't
  read as a free file, and a stretch that moved nothing (a device barrier, a stall) is dropped: the rates already count
  it as slowness.
- **Device barriers stay out of what the costs learn.** A file longer than the 2 s barrier interval
  (`cmdr_fs::durable::BARRIER_INTERVAL`) pays a barrier each, which the counters alone read as a per-file cost: during
  big files, every small file still ahead was priced a barrier high (big-then-small overshot +96% on a disk image, +435%
  on a spinning disk; #1149). `DeviceBarriers::time_spent` counts the time its barriers take (a running one live, so a
  barrier spanning two emits isn't taken out of the second whole), each `EtaSample` carries it as `barrier_total`, and
  the cost model learns from the working time minus it. The rates keep it, since barriers are real slowness, and the
  work-per-second side of the ETA prices the barriers still ahead at the pace they've been coming; no separate term was
  needed (both shapes now land within 6.5%).
- **A pass's FILE syncs stay in what the costs learn.** On a local disk the local engine's syncs wait for the pass
  (`src/transfer/DETAILS.md` § Durability), so each pass pays the syncs of every file since the last one. That's each
  file's own cost, so `time_spent` leaves it out: counted as barrier time, the simulation priced a sync-heavy run's
  files left at half their cost. The trade that stays: the syncs land as one lump every 2 s, so the predicted finish
  wobbles more (up to ~10% of the time left on the tiny-file shape, against 4%), and a small-file tail after big files
  estimates up to ~30% short until its passes have been seen. Both rest on a guessed spinning-disk sync cost; nobody has
  measured one yet.
- **Only the local engine's barriers show** (`WriteOperationState::barriers`). A volume write onto `LocalPosixVolume`
  (MTP, SMB, or USB into a local disk) barriers on the VOLUME's tracker, shared by every operation writing there, so its
  time can't be charged to one op and still reads as per-file cost. The fix would be `write_from_stream` answering the
  barrier time its own call paid (on `StreamWritten`); worth it only if an import's tail estimates high, since those
  backends' per-file overhead dwarfs a 12–62 ms barrier.
- Pinned against a simulated device with known costs and the engine's barrier rule in `eta_workload_tests.rs` (the
  reported tiny-file shape, big files, big-then-small on both barrier costs, interleaved), the old `max` failing all
  five, plus the batched-sync cells (the tiny-file shape and big-then-small with each file's sync paid at the pass).

**EWMA, not blended overall:** `α = 1 - exp(-Δt / τ)` with `τ = 3 s` (see `EWMA_TAU_SECS`). Pure exponential decay, no
"overall average" anchor. If the network drops mid-operation, the EWMA converges to the new rate within a few τ instead
of being pulled back toward historical numbers. Time-weighted means the response is the same whether progress events
arrive every 50 ms or every 500 ms.

**A sample that moved nothing measures nothing.** The watchdog re-sends a still transfer's last event every second.
Those samples leave the window open, so the next movement is measured over the whole time since the last one. Sampled on
their own, they read a link landing 8 MB every 8 s as 2.4 MB/s, 0.2 MB/s, 2.4 MB/s, and the ETA as five minutes, then an
hour. So the rates hold during a wait; `activity.still_for_seconds` says it's one, and the frontend takes them away
(`operation-session/DETAILS.md` § "Read surface").

**The rates start over after a standstill** (`STANDSTILL`, 5 s without movement). Blended in, the wait was most of what
the average remembered, and a copy with 110 s to go still read 164 s three seconds after it moved again. The movement
that ends one sets each rate to its average since the standstill before (a bursty link's true pace), and after a second
of progress (`START_OVER_SPAN`) to what was measured since. ❌ Not on the very next sample: a chunk can arrive as two
samples 200 ms apart, and the second alone reads forty times too fast. After a wait longer than a pace can be
(`PACE_LIMIT`, 15 s) there's no ETA for that second. The cost model skips the wait. Pinned in `eta_tests.rs`
(`a_link_that_lands_a_chunk_*`, `a_chunk_that_arrives_in_two_halves_*`, `the_rates_start_over_*`).

**Files are counted between completions, not per emit.** Bytes flow continuously, so bytes over one emit interval is a
fair sample. Files land whole, so the files rate is the completions since the last measurement over the WORKING time
since it, measured only on a sample that carries a completion, with α weighted by that same span. Per emit, every
completion read as `1 / 0.2 s = 5 files/s` however long the file took, and the first post-seed sample took `1 / Δt`
straight: a thumbnail landing 57 µs after the seed put "17 629 files/s" on a 15-file video move, and with completions 45
s apart nothing pulled it back. A window shorter than `MIN_FILES_WINDOW` (150 ms, just under one emit) stays open for
the next completion. Between completions the rate holds (EWMA-ing the empty samples once decayed it to ~0 and made
`eta_files` explode to a 393 h ETA on a 22 min MTP copy). Pinned in `eta_tests.rs`
(`a_completion_right_after_the_seed_*`, `the_files_rate_follows_the_time_between_completions_*`,
`long_single_file_stream_*`).

**Warm-up:** the estimator returns `None` for ETA until it has ≥ 2 samples in the current phase AND ≥ 800 ms of WORKING
time (`MIN_SAMPLES_FOR_ETA`, `MIN_ELAPSED_FOR_ETA`). This kills the early "200 ms in, rate = 50 MB/s → ETA = 0 s"
footgun. The bytes rate populates on the first delta and the files rate on the first completion window; only the ETA is
gated.

**The rate window measures WORKING time, never wall time.** Each `EtaSample` carries the operation's cumulative
human-wait reading (`human_wait.rs`), and `update()` subtracts whatever accrued since the last sample from the elapsed
wall time. An interval that was entirely somebody's — a five-minute conflict prompt, a pause — re-anchors the counters
and leaves the rates exactly where they were, so the ETA on screen survives the wait instead of jumping. Without it the
first sample after the answer divides one file's bytes by five minutes: a QA pass watched a healthy copy report
`0.4 files/s · 409h 39m left` that way, with the queue row for the same operation saying `55m 33s left`.

- **Only a wait that isn't the transfer's speed counts**, and there are exactly three: the user's pause
  (`PauseGate::pause` / `resume`), an unanswered clash (`ConflictSlot`, which mirrors "a prompt is on screen" onto the
  clock from inside its own transitions, so no path can arm one and forget), and a volume the transfer waits on to come
  back or to answer again (`OutageSlot`, from the first waiter in to the last one out: nothing moves and nothing CAN,
  and the UI names the wait). A slow SMB read, a busy device, one file's wait while others move are all the TRANSFER
  being slow, and the ETA has to say so — `eta_tests.rs`'s `a_device_wait_still_counts_as_the_transfers_time` is the
  guard.
- **The sources are a UNION, not a sum.** The main window pauses an operation before prompting about its clash, so the
  intervals overlap; adding them would subtract the same seconds twice and leave real working time excluded afterwards.
- **The frontend hides the SPEED during those waits and keeps the ETA** (`operation-session/DETAILS.md` § "Read
  surface"). The two are one design: the speed is a claim about right now, which is nothing; the ETA is a claim about
  the work left, which this exclusion keeps true. A wait for a server carries neither (`enrich_progress`): nobody knows
  when it's back.

**Skipped work is subtracted before the sample.** `enrich_progress` feeds the estimator `bytes_done` / `bytes_total` /
`files_done` / `files_total` NET of `state.skipped_totals()`, while the event it enriches keeps the gross numbers the
bars render. A skipped file is done and both bars have to reach their totals, but nothing moved for it, so charging it
to the EWMA reads as an instantaneous burst — and a merge declining thousands of children back to back would make that
burst the whole reported speed. Remaining work is identical either way (`done` and `total` lose the same term), so this
changes the rate and never the ETA's numerator. Every skip site calls `state.note_skipped(files, bytes)`; the list and
the throttling that goes with it: `src/transfer/DETAILS.md` § "Skipped work moves the bars, and stays out of the rate".

**The bottleneck axis:** `EtaStats::bottleneck` (and `WriteProgressEvent::bottleneck`) names the axis holding the larger
share of the remaining work at the learned costs (`costed_shares`: `b · bytes_left` against `a · files_left`), the same
prices the estimate uses, so a folder bar fills as the time goes. The per-axis ETAs weigh in only when the costs price
the work left at nothing. Comparing those ETAs was the old rule, and deep in a run of tiny files it picked bytes (the
bytes ahead over a byte rate collapsed to kB/s read as hours): the bars crawled while the file count raced (#1149). It
also put a copy of four 2 GB files on files for two-thirds of the run, filling in quarters. Hysteresis (`SettledAxis`):
the other axis takes over only after its weight has led by more than 10% (`AXIS_LEAD`) for 3 s of working time
(`AXIS_HOLD`). `Bytes` while warming up, `Files` from the start for an operation that moves no bytes (a rename move).
Every folder bar in the transfer tree fills along it, so one answer serves every surface; a lead that comes and goes
inside the hold would redraw them all. Pinned in `eta_tests.rs` (`the_file_count_takes_over_only_after_*`, `a_lead_*`)
and per shape in `eta_workload_tests.rs` (`assert_axis`).

**Phase transitions reset:** `update()` reseeds on every `phase` change. Without this, the counters' reset (scanning →
copying both restart from 0) would feed a negative delta into the EWMA. Rollback is treated as a forward phase toward
target `(0, 0)`: the estimator subtracts the new counters from the previous ones and ETA = current value / decay rate.

**Wiring:** every `write-progress` emit site calls `state.emit_progress_via_sink(events, event)`. Production's sink is
the app's `TauriEventSink` (`apps/desktop/src-tauri/src/host_wiring/operations/sinks.rs`); tests use
`CollectorEventSink`. `emit_progress_via_sink` calls `enrich_progress` internally, so no caller has to remember. The
`bytes_per_second: None, files_per_second: None, eta_seconds: None` placeholders in the struct literals get overwritten
before the event reaches the FE.

**Frontend display:** every surface reads the three numbers off the operation's SESSION, which owns the one ETA smoother
that operation has in that window (a 25% gap-closure per tick, re-warmed on a phase change) and decides when there is an
honest number to print. Contract and rationale: `apps/desktop/src/lib/file-operations/operation-session/DETAILS.md` §
"Read surface".

### A total never sits below what's done

**Decision**: `enrich_progress` passes every event through `raised_totals.rs::RaisedTotals::apply` before the estimator
reads it. On the phases whose totals are a scan's count (copying, compressing, transferring, deleting, trashing, rolling
back), each axis with a real total (nonzero) is raised to at least what's done, and to at least the highest it was
raised to earlier in that phase. Outside a rollback, a raised total sets `outgrew_totals`, and the ETA goes `None`.

- **Why**: work can outgrow its count (a copy following a link the scan counted as one entry, a file growing after it
  was counted), and the dialog showed `23 GB / 6.8 GB (337%)`, `3,122 / 1,016 files`, and "0s left" while the copy ran
  on (ERR-BGEKC). With the totals raised, the remaining work reads as zero, so a countdown would say "0s"; none is
  honest. The frontend says "Found more than first counted" in the countdown's place
  (`apps/desktop/src/lib/file-operations/TransferProgressReadout.svelte`).
- **Why the high-water per phase**: a rollback's bar drains from what was done at Cancel, against the scan's total.
  Raising each frame to its own count would pin it at 100% until it dipped below the scan's total (about two thirds of
  the reporter's 25 seconds); the high-water drains it from its first frame. A new phase starts over, since a move's
  sweep counts something else.
- **Zero stays zero**: a zero total means "not counted yet" (a scan, an unsized stream), and raising it would invent a
  bar at 100%.

## Parking on a person

An operation waiting on a person emits nothing: it is holding still on purpose, between files, with no chunk callbacks
to drive a progress event. So the newest tick every window holds was measured while it was moving, and it keeps a speed
on screen over a copy that has stopped. Two pieces close that, and both live on `WriteOperationState`:

- **The wait is classified for every operation, not just the ones with an in-flight table.**
  `WriteOperationState::activity` asks the transfer probe first (`activity_for`); an operation with no probe — a local
  copy, a delete, a trash — answers from its own pause gate and question slots (`decision_wait`), in the same order
  `transfer_probe::wait_reason` uses, and reports no in-flight count and no stillness that isn't the answerer's. A local
  copy therefore says `waiting_on: Conflict` exactly as a volume copy does, which is what lets the frontend decide once,
  in one place, that a parked operation has no honest speed
  (`apps/desktop/src/lib/file-operations/operation-session/DETAILS.md` § "Read surface"). § "Naming a wait" for who
  reads it.
- **Both edges of the wait re-send the last tick.** `announce_human_wait(sink)` re-emits `last_progress` (§ below),
  counters untouched because nothing moved, and `enrich_progress` re-classifies it on the way out. Called from every
  Stop-mode dispatcher (`conflict.rs`, `transfer/volume/conflict_prompt.rs`, and the two archive prompts in
  `archive_edit/`) right after `arm` and right after the answer lands. It sends nothing before the operation's first
  tick, so a planning walk that can ask owes one first. ❌ Arm first, then announce, then prompt: a surface can answer
  synchronously from inside `emit_conflict`, and an announcement after the emit would describe a wait that is already
  over.
- **A stopped operation asks nothing.** Whoever arms the conflict slot asks `state.withdraw_question_if_stopped()` next,
  before the emit; the Locked, sources-gone, and unopenable-archive questions make the same check against their own
  slots (`locked_sources.rs`, `queued_sources.rs`, `unopenable_archive.rs`), and hand back the dead receiver so the wait
  reads as the cancel. A cancel empties the slot, but the prompt's facts take round trips (stats, entry kinds, a mount
  lookup), and a cancel landing among them empties a slot nothing is in yet: the operation then parked for good, holding
  its lanes, since a second cancel is not a valid transition. Pinned by `src/transfer/volume/conflict_cancel_tests.rs`
  (both engines), `src/archive_edit/prompt_cancel_tests.rs` (both archive prompts), `src/refused_name_tests.rs`,
  `src/locked_sources_tests.rs`, and `src/queued_sources_tests.rs`.
- **A pause needs no announcement**, because a pause changes the registry snapshot's `LifecycleStatus` and
  `operations-changed` carries that to every window on its own. A clash leaves the operation `Running`, which is exactly
  why it needs a voice.
- **`last_progress` is the one copy of "the newest tick", and it is stored WITHOUT its activity.** The transfer probe's
  stall heartbeat reads the same field (filtering to the phases where a stall means anything) rather than keeping a
  second one. So does `latest_operation_progress`, which classifies the wait afresh on the way out. Activity is stripped
  on the way in because a re-send exists precisely because what the operation is doing has changed: a stored
  `waiting_on: Conflict` replayed after the answer would hide the speed for the rest of the transfer.

❌ A new way to park an operation on a person must open the human-wait clock (§ "ETA + throughput") AND announce itself.
Miss the first and the estimate collapses on resume; miss the second and every surface lies about the speed until the
person answers. Pinned by `conflict_stop_tests.rs`.

## Naming a wait

`TransferWaitReason` is the answer to "this operation says `running` and nothing is moving — why?". Four shapes read
identically without it: a slow copy, a wedged mount, a transfer parked on a conflict prompt, and an operation queued
behind a busy lane.

**Decision: each variant names the QUESTION, never who may answer it.** `Conflict`, not `You`. Who can answer is a
property of which surfaces exist, and it moves underneath the enum every time one ships: `resolve_conflict` made the
same park agent-answerable without the operation changing at all, and a name written from the dialog's point of view was
wrong the day that landed. The rule lives on the enum itself (`types/activity.rs`), where somebody adding a variant will
read it.

**`Conflict` covers every question a RUNNING operation asks**, a move's Locked items and an archive Cmdr couldn't open
included: `WriteOperationState::is_asking` reads each question's slot, and a new question joins there. To a view they're
one state, "Needs your answer"; which question it is, the row's `pending…` block and the prompt say.

**`TransferActivity::is_held_by_a_person` is the one reading of "a person holds it"** (`Paused` or `Conflict`), for a
host that colors by it, like the app's OS progress bar (`apps/desktop/src-tauri/src/shell_progress/DETAILS.md`). A host
asks the method rather than matching variants, so a new person-held wait joins every reader at once.

**`Reconnecting` names the one device wait that has a reason of its own**: a volume the transfer runs on went away, and
the operation is waiting for it to come back (`src/transfer/DETAILS.md` § "Waiting out a volume that went away"). It
carries a name, `TransferActivity::reconnecting_volume`, set exactly when the reason is `Reconnecting`
(`state/activity.rs::reconnecting_volume`), because the queue window knows an operation's paths, not its volumes. It
ranks under a pause and a prompt (both deliberate, both named elsewhere) and above every device wait.

**`InUse` is an undo giving an item a moment** because something else holds it, for some seconds a run at most
(`crates/cmdr-operation-log/DETAILS.md` § "An item something else holds"). `TransferActivity::items_in_use` rides with
it, a name or a count, on the terms `reconnecting_volume` has. Both undos set it on the operation's state and send a
frame on each edge: `ReversalRunner::report_waiting` and `WindDown::report_waiting`. A same-disk move back reports
nothing else, so it hands over the frame to send. It ranks under a pause and is no human wait: the ETA counts it.

**One classifier, two readers.** `WriteOperationState::activity(operation_id)` is the only place a wait is decided.
`enrich_progress` puts it on every `write-progress` event; `status_cache::get_operation_status` puts it on every
`OperationStatus`, which is what `cmdr://state`'s `operations:` rows render as `waitingOn` / `stillForSeconds` /
`inFlight` (`crates/cmdr-tools/src/resources/DETAILS.md` § Resources). A poller and a subscriber therefore can't
disagree: a snapshot saying `moving` while the event stream said `destination` sends an agent down the wrong branch.

- **Classified at READ time, never cached.** The status cache echoes the last progress tick's counters; the wait is
  recomputed on every read, because a wait that is over is worth nothing and a stale one is worse than none. This is
  also why `get_operation_status` reads it OUTSIDE the cache guard, next to `lifecycle`: the probe registry and the
  state map are other locks, and that function keeps them all un-nested.
- **`None` means "can't tell", never "it's moving".** An operation that settled (the cache row outlives the state entry)
  and a backend that keeps no in-flight table with nobody parked on a decision both answer `None`, and every surface
  renders that as silence rather than a stand-in a poller would act on. Pinned by
  `status_cache_tests.rs::a_settled_operation_reports_no_activity`,
  `state_tests.rs::an_operation_with_nothing_to_say_reports_no_activity`, and
  `crates/cmdr-tools/src/tests/resource_operations_tests.rs::a_backend_that_cannot_classify_its_wait_says_nothing_rather_than_moving`.
- **`enrich_progress` leaves an activity a caller already set alone.** The stall watchdog emits from the probe it is
  stepping (`transfer_probe::emit_heartbeat`), and its copy is the one that just decided the transfer is wedged; a
  second lookup there would cost the re-emitted event the very activity it exists to carry. Pinned by
  `state_tests.rs::enrich_progress_keeps_an_activity_the_caller_already_decided`.

## Key patterns and gotchas (shared)

**All blocking work in `spawn_blocking`.** Never call blocking I/O on the async executor.

**App paths meet `std::path` at one named helper per module**: a module that hands a volume's root or an app path to
`std::path` code, a native check, or a `Path::display` text does it through one documented helper (`in_ledger`,
`shown_root`), never an ad hoc `std::path` crossing per site. A local volume's root reaches the native engines at
`wire_paths::native_root` (`AppPath::to_native_row`, the row door's exact inverse: the registry read the mount point at
`from_native_row`), and a local path under it at `wire_paths::os_key_under`. The volume transfer engine, the volume
delete, the rollback executor, and the archive edit hold app paths end to end: a text exit reads
`transfer::volume::failed_path_text`, an OS call `AppPath::native_if_any` (or `to_native`), and a local archive's
working copy crosses at the start's `wire_paths::start_native` (a canonical local path at its plain native spelling,
`os_key`: `C:\x` on Windows, each name as it is). A native body's text exit reads `wire_paths::engine_text` (the app's
wire spelling, `C:/x` on Windows; the frontend's error copy shows it through `pathHtml`, so a person reads `C:\x`), ❌
never `display()`. The rollback executor's `InverseAct` carries the planner's app paths, so `rollback.rs` crosses only
for the callees that still speak `std::path` (the trash bookkeeping, the listings seam, which keeps `Path::parent` as
its key).

**❗ Open a held native path through `cmdr_fs::disk`, ❌ never `std::fs`** (#1842): on Windows a held `C:\x\notes.`
opens its neighbor `C:\x\notes`, so a delete through `std` takes the wrong file. `disk` has the same calls and goes
verbatim where a name needs it; `clippy.toml` refuses `std`'s, and `Path`'s own (`exists`, `is_dir`, `canonicalize`), in
production code on every OS. Rationale: `crates/cmdr-fs/DETAILS.md` § "Names Win32 rewrites". Every operation is pinned
by `src/windows_literal_name_tests.rs`.

**❗ Key by the plain native spelling, open by `to_native`** (Gotcha/Why, 25 Windows CI cells): `to_native` and
`native_if_any` answer the verbatim `\\?\D:\x`, which no walk, watcher, or mount table reports, so a Locked plan, an
announce, a reservation, or a preview compare keyed by it silently finds nothing. Key by `wire_paths::os_key` /
`os_root_key` (`to_native_reported`). A scratch path the OS reported reads back at `wire_paths::os_reported` (the row
door, then the canonical twin), ❌ never the row door alone. And `native_if_any` refuses a non-canonical value, which a
volume's root can be (`local_folder` keeps a trailing `/`): cross a root at its canonical twin (`to_canonical()` first),
or a Locked plan, a reservation, or a quarantine read silently finds nothing.

**`OperationIntent` state machine.** Replaces the old `cancelled: AtomicBool` + `skip_rollback: AtomicBool` pair with a
single atomic-backed enum, held in an `IntentCell`: `Running → RollingBack` (user clicks Rollback), `Running → Stopped`
(user clicks Cancel or teardown), `RollingBack → Stopped` (user cancels the rollback). `Stopped` is terminal.
`IntentCell::is_cancelled` returns true for both `RollingBack` and `Stopped`, so the 40+ cancellation check sites call
`state.intent().is_cancelled()`. The cell has no raw `store`: its only writers are `request_stop` (a click) and
`stop_for_teardown` (which can only produce `Stopped`).

**Cancel vs Rollback: distinct behaviors:**

- **Cancel (`Stopped`)**: Stop immediately. Keep all fully-copied files. Delete only the last _partial_ file (a
  half-written file is corrupted data, not useful to keep). Reports `rollback.outcome: notRolledBack`.
- **Rollback (`RollingBack`)**: Stop copying, then reverse what this operation wrote, newest first, with progress events
  (`phase: RollingBack`). Each entry is rechecked before it goes, and one something else changed since is left alone and
  reported (`src/transfer/DETAILS.md` § "What a reversal does with that identity"). The progress bars drain, and reach
  zero whatever the reversal managed. The user can cancel the rollback (→ `Stopped`), which keeps whatever hasn't been
  reversed yet. Reports `rolledBack` or `partiallyRolledBack`.
- Both are triggered from the same `cancel_write_operation` IPC call, distinguished by the `rollback` parameter.

**Two-layer cancellation.** `IntentCell` (`OperationIntent`) for fast in-loop checks in local file operations. Volume
operations (MTP, SMB) use the same intent checks but run on the async executor (no `spawn_blocking`). `run_cancellable`
wraps blocking local operations (for example, network-mount copies that may block indefinitely) in a separate thread,
polling the flag every 100 ms via `mpsc::channel`.

**Stop-mode conflict resolution.** Creates a per-conflict `tokio::sync::oneshot` channel, **arms `state.conflict_slot`
with the sender BEFORE emitting the `write-conflict` event**, then blocks on the receiver (`blocking_recv()` inside
`spawn_blocking`; the volume path `await`s instead). Arm-before-emit is load-bearing: a responder can only answer a
conflict it has observed, so if the event reached `resolve_write_conflict` (or a test responder sink) before the slot
was armed, the answer would land on nothing and the recv would hang. The type holds it: `ConflictSlot::arm` returns the
only `ArmedConflict`, the one thing `OperationEventSink::emit_conflict` accepts. Arming also MINTS the clash's
`ConflictId`, which is why every emit site arms before it builds the event: the id rides out on it. Frontend calls
`resolve_write_conflict(operation_id, conflict_id, resolution, apply_to_all)`, which answers through the slot.
`cancel_write_operation` calls `conflict_slot.abandon()`, dropping the sender so the receiver returns `Err` (interpreted
as cancellation, and carried to the loop's CANCELLED ending, never a failure: `src/transfer/transfer_driver/DETAILS.md`
§ "A `Cancelled` from any closure is a cancel, ❌ never a failure"). No polling, no safety timeout, immediate unblock on
cancel. Pinned by `conflict_stop_tests.rs` (local) and the `ConflictResponderSink` suites (volume).

**Answering a conflict is arbitrated, the answer NAMES the conflict it is for, and the arbitration is REPORTED.**
`write-conflict` broadcasts to every webview, so several surfaces can render one prompt and each of them can be answered
(the progress dialog and the main window's `operation-conflict.svelte.ts` host today). `conflict_slot.rs` is a
three-state machine — `Idle` / `Awaiting { id, sender, prompt }` / `Answered { id }` — under one `std::sync::Mutex`, and
`answer(conflict_id, response)` performs the whole transition inside it, so exactly one answer reaches the parked
operation.

**The armed state holds the QUESTION, and `arm` builds it.** `arm(tx, |id| event)` mints the id, calls the builder with
it, stores the event, and hands it back for the caller to emit, so the id on the wire, the id the slot is armed with,
and the id `answer` requires back are one value by construction. That question is then readable through `pending()` /
`Operations::pending_write_conflict(op_id)` for anyone who arrives after the broadcast: `write-conflict` only ever
reaches whoever was listening when it went out, so `cmdr://state`'s `pendingConflict:` block (the surface an AGENT
answers from) has no other way to know what is being asked. ❌ Don't add a second way to arm that skips the question: an
operation parked on something nobody can read back is answerable only by a surface that happened to be listening.

**The id is what makes an answer belong to a question.** An operation raises its clashes one at a time, but an answer's
round trip (broadcast out, a person, IPC back) can outlast the clash it belongs to: the operation takes an answer,
carries on, hits the next clash, and parks on it, all before the answering surface's IPC call has returned. Without an
identity that late answer is indistinguishable from an answer to the clash now on screen, and it silently decides a
question nobody was shown. `ConflictSlot::arm` mints a `ConflictId` (a per-operation counter, minted under the same lock
as the state transition so an id can never belong to two questions), the `write-conflict` event carries it, and
`resolve_write_conflict` requires it back.

What each caller gets back is the `ConflictResolutionOutcome` that state produced: `Resolved` (this answer is the one
the operation carried on with), `AlreadyResolved` (someone answered THIS SAME clash first; nothing changed),
`StaleAnswer` (this answer names a clash the operation has left behind — it reached nothing, and whatever is parked now
is untouched), `NoPendingConflict` (the operation is live but isn't asking — never raised a conflict, a cancel abandoned
the pending one, or the waiting task stopped listening), or `UnknownOperation` (nothing is registered under that id). It
crosses IPC (`bindings.ts`) because a surface that can't tell it lost leaves its prompt up over an answer that did
nothing, which is the state the user reads as "I clicked and nothing happened". ❌ Don't collapse `AlreadyResolved`,
`StaleAnswer`, and `NoPendingConflict` into each other: "someone beat you to it", "your question is over and there's a
new one", and "this operation isn't asking anything" mean different things to a caller, and the FE logs them apart. ❌
Never let a stale answer report `Resolved`: that is the confidently-wrong shape the id exists to remove. A mismatched
answer leaves the parked sender in place, untouched — the person the live clash is on screen for hasn't clicked yet.

Every transition also mirrors "a prompt is on screen" onto the operation's human-wait clock (§ "ETA + throughput"),
derived from the state it just wrote rather than remembered alongside it.

**And the operation announces the clash as OVER, naming it** (`write-conflict-resolved`, emitted through the sink from
the same three Stop-mode dispatchers, right where the answer lands and only on `Ok`). The verdict above reaches exactly
one surface: the one whose own IPC call returned. Every other surface showing the same broadcast prompt — the queue
window's copy, the main window's host, anything at all when an AGENT answered over MCP (`resolve_conflict`) — would keep
asking a question with no answer left to give, and being a modal, block every new operation behind it. The FE drops only
the clash the event NAMES (`operation-conflict.svelte.ts`, `operation-session.svelte.ts`), because the operation raises
its next clash the moment it takes an answer, so the retraction for the old one routinely lands with the new one already
on screen. A cancel emits nothing: it leaves no answer, and the prompts go because the operation itself does.

The state machine exists so the take, the id, and the "was it answered?" bookkeeping are ONE transition; a `bool` (or a
counter) beside an `Option<Sender>` can desync from it. Pinned by `conflict_slot.rs::tests` (per-transition, including
the retired-clash refusal) and the `resolve_write_conflict` block in `state_tests.rs` (through the public path). The
frontend half of the same contract — a session clears only the clash it answered, so one that arrived mid-answer
survives — is `apps/desktop/src/lib/file-operations/operation-session/DETAILS.md` § "Answering a clash is a delegation".

**Conflict-dispatch mutex (folder merges).** `WriteOperationState::conflict_dispatch_lock` (a `tokio::sync::Mutex`, next
to `conflict_slot`) serializes the whole Stop-mode dispatch for an operation: there is exactly one human and one oneshot
slot, so two tasks both hitting a Stop-mode clash at once — the concurrent volume-copy spawn loop, or two parallel deep
directory merges — must queue rather than race to emit a `write-conflict` and clobber each other's sender. The dispatch
sequence under the lock: check `is_cancelled` (bail with `Cancelled` so a queued task can't emit a prompt no one will
answer after the dialog tears down — a hang), re-check the apply-to-all latch (a prior "…all" answer collapses the
queued prompt), emit + await, store the latch, release. Released on every exit, NEVER held across the subsequent file
write. Volume-side only today (the local-FS engine's per-file conflicts surface serially inside one `spawn_blocking`).

**`cancel_write_operation` does state transitions.** `rollback=true` → `Running → RollingBack`, `rollback=false` →
`Running → Stopped` or `RollingBack → Stopped`. First caller's decision wins; subsequent calls with different intent are
no-ops (unless transitioning from `RollingBack → Stopped`). `cancel_all_write_operations` always transitions to
`Stopped` (teardown should never silently roll back without visual feedback). Both go through `IntentCell`
(`request_stop` and `stop_for_teardown`), one `try_update` that checks `OperationIntent::may_become` (the whole table)
against the value AT THE WRITE. A load-validate-`store` let a Rollback click that read `Running` overwrite quit's
`Stopped` landing in its gap, deleting the partials quit meant to keep; the `intent_write_gap` test seam parks a writer
there (`state_tests.rs` § "two stops racing on one intent").

**Scan preview volume pick.** `start_scan_preview` takes the source volume's id and picks what reads the sources itself
(`scan_source_volume`), so no door repeats it and the demo's host gets it too: a first source a route serves
(`routes_over_its_parent`, then `resolve` and `is_routed`) scans through that read-only volume; the host's local disk id
takes the `std::fs` walk; any other id scans through the volume the host holds for it, or is refused up front with
`ScanPreviewRefusal::SourceNotConnected` (❌ never walked on the Mac). The routed `resolve` runs before the preview
exists, so the scan watchdog can't bound it: it keeps its own 15 s bound (`ROUTED_PICK_LIMIT`) and degrades to the
parent volume, which reaches a terminal outcome the ordinary way. The home-folder refusal for a `Delete` preview comes
first, so the guard costs no I/O. Pinned by `scan_preview_routing_tests.rs` (fakes) and the app's
`apps/desktop/src-tauri/src/operations_host/scan_preview_routing_tests.rs` (a real `.zip`).

**Scan preview state.** `Operations::start_scan_preview` registers one entry in its engine's `ScanPreviews`
(`scan_cache_previews.rs`, a child of `scan_cache.rs`) and spawns a walk that holds the engine until it settles. The
`preview_id` is the CALLER's: the dialog mints it before it asks, so its Cancel can free the preview while the start's
IPC (every source path, seconds at 200k files) is still on its way. A cancel for an id nothing registered leaves a
tombstone (`cancel_unregistered`, a settled `Cancelled` entry the TTL ages out), and the late start's `register_preview`
refuses it and walks nothing. The same goes for an operation that asks for a preview nothing registered: the window
sends a copy right behind its dialog's preview (#1975), so `claim_preview` answers `Unknown`, the operation walks for
itself, and the id is noted as `NotNeeded` in that same write, so the late start walks nothing: ❌ never two walks of
one tree. It isn't a `Cancelled` entry on purpose: a second operation naming the id would read that as its own walk's
cancel. An operation that ends without claiming its preview (refused by its checks, canceled during them, or a move that
renames in place) leaves the same note through `let_go`, since the dialog that handed the preview over frees it no more:
a walk under way stops, its result is dropped, and a start still on its way walks nothing. ❗ Not `cancel_scan_preview`,
which drops the tombstone of an earlier cancel. `register_preview` also refuses an id that's already live, ❌ never
overwriting a running walk's entry. The entry is either in flight or settled, and a settled one carries WHY: complete
(with its `CachedScanResult`), errored (with its message), or cancelled. `copy_files_start` / `delete_files_start`
consume a completed result via `preview_id` in `WriteOperationConfig`, skipping a redundant scan. An entry is freed by
three paths: (1) `take_cached_scan_result(preview_id, sources)` at op start (the consume path), (2)
`cancel_scan_preview(preview_id)` on dialog teardown — it sets the in-flight cancel flag AND drops the entry, so a
dialog dismissed after the scan completed doesn't leak the result — and (3) a TTL safety net: `settle_preview` first
evicts settled, UNCLAIMED entries older than `SCAN_RESULT_TTL` (5 min). The TTL is a backstop for a caller that forgets
both (1) and (2); the pure `expired_scan_result_ids` helper is unit-tested. A `CachedScanResult` can hold tens of
thousands of `FileInfo`, so none of these paths is optional.

**The cache is bound to its request, and says so when it's incoherent.** A `preview_id` proves the frontend once asked
for a scan. It proves nothing about WHICH scan, and three of the six consumers act on the cached file list without ever
re-reading their own `sources` again, so an id pointing at a preview of a different selection makes each of them fail
differently: the LOCAL delete walker (`delete/walker.rs`) deletes the previewed tree instead of the requested one, with
no rollback and no progress line naming it; the LOCAL copy (`transfer/copy/mod.rs`) writes the previewed tree to the
destination while its bulk-skip set still reads the requested one; the LOCAL move (`transfer/move_op/cross_fs.rs`)
stages the previewed tree and then fails in Phase 3 looking for the requested name in staging, a half-staged move. The
VOLUME delete and both `transfer/volume/preflight.rs` sites were already source-bound (they iterate `sources` and fall
through per-source on a miss), so they degrade to a rescan rather than acting wrong.

Two mechanisms close it at the choke point, and both live in the preview store (`scan_cache_previews.rs`):

- `CachedScanResult::sources` records what the preview was asked to walk, and
  `take_cached_scan_result(preview_id, requested_sources)` compares it SET-wise against the operation's own list. A
  mismatch is a cache miss: the entry is dropped, a warn names both lists, and the caller takes the fresh-scan fallback
  it already had. The local delete walker alone also takes PART of what was walked ("Delete the others"), and gets the
  lists cut down to it (`Taken::walked_more`, `ScanResult::only`). The comparison normalizes nothing on purpose. A path
  that differs only by a trailing separator is an IPC-edge bug; a lenient comparison here would just be another belief.
- `settle_preview` carries a coherence canary: a completed walk with `file_count > 0` and an empty `per_path` warns and
  trips a `debug_assert!`. That's the shape that let a LOCAL preview hand the copy drivers an empty `source_hints` map,
  which they read as a confident `is_directory: false`. It's one-directional (a volume batch legitimately caches empty
  `files` with a populated `per_path`), and it's a `debug_assert!`, so a release build still admits the entry and the
  drivers still have to survive it (`transfer/volume/copy_source_hint_tests.rs` is that defense's proof, seeding past
  the canary via `seed_incoherent_scan_result_for_test`).

The map is a private field of `ScanPreviews` so neither can be walked around: its methods (`settle_preview`,
`take_cached_scan_result`, the claims, the read-only totals and cost facts, `release_preview`) are the whole surface,
and the store reads `CachedScanResult`'s private fields only because it's `scan_cache`'s child. A reachable map is a
choke point in name only. A panic that poisons the map makes the store forget every preview and carry on
(`ScanPreviews::write`): an entry a panic interrupted can't be trusted to bind a delete, and a forgotten one is a miss,
which rescans. Pinned by `scan_cache_tests.rs` (both mechanisms, and the poison answer),
`delete/preview_binding_tests.rs` (the destructive one, plus a volume-side regression fence), and one binding test each
in `transfer/copy/copy_tests.rs` and `transfer/move_op/move_op_tests.rs`.

**A completed preview always carries `per_path`, whichever walk produced it.** Both `run_scan_preview` (the LOCAL
`std::fs` walk, via `scan.rs::walk_sources_with_per_path`) and `run_volume_scan_preview` (SMB / MTP) cache one
`CopyScanResult` per top-level source: its type, file/dir counts, and byte totals. That map is the ONLY thing that tells
a cross-volume copy whether each selected item is a file or a folder without paying a stat probe per source, and it's
what a volume delete's fast path reads for top-level file sizes. Downstream code treats a source that isn't in the map
as **unknown** and probes (`src/transfer/volume/DETAILS.md` § "A missing source hint means unknown"); ❌ don't add a
preview path that completes without filling it — an empty map costs one round trip per source on SMB/MTP, and any
consumer that guesses instead of probing is a data-safety bug waiting to happen. Per-source accounting is a before/after
snapshot of the shared walk counters, so hardlink dedup still spans all sources (a later source's `dedup_bytes` share
can read low; informational only). Pinned by `scan.rs::tests::walk_reports_type_and_totals_per_top_level_source`.

**Decision**: `scan_sources_internal` does NOT collect `per_path`, and `ScanResult` / `CachedScanResult` stay two
structs. **Why**: `scan_sources_internal`'s result goes straight back to its caller and never enters the preview cache,
so its empty `per_path` can't be read by a consumer that would mistake it for "these sources are files". Filling it
would buy a symmetry that only exists on paper, at the cost of a per-source counter bracket on the local
copy/move/delete hot path. The uniformity worry underneath is real, though: an empty `Vec` is doing the job of "not
collected", which is the same anti-pattern as `SourceHint::default()` one level up. **The elegant fix, when someone
wants it, is a named enum** (`PerSource::NotCollected` / `PerSource::Collected(...)`), so "empty because there were no
sources" and "empty because this walk doesn't collect them" stop being the same value. That has real reach (six
consumers plus two crates' worth of `BatchScanResult` plumbing) and deserves its own decision rather than riding along
on a safety pass. Until then the contract lives on `scan_sources_internal`'s doc comment: if that result ever starts
crossing the cache, it has to collect `per_path` first.

**Compressed-size estimate (Compress dialog).** When `start_scan_preview` runs with `sample_for_estimate` set (Compress
mode only), the LOCAL walk feeds a cheap deflate-sampling estimator (`compress_estimate::CompressEstimator`) that
predicts the zip's output size, shown live-ish in the dialog beside the scanned byte total. Mechanics and invariants:

- **Local-FS walk only; remote is suppressed.** The per-file `WalkContext::on_file` hook fires only from
  `walk_dir_recursive` / `walk_cached_entries` (the `run_scan_preview` path). `run_volume_scan_preview` (SMB/MTP) never
  samples and never guesses — the estimate is simply `None`. Sampling a remote source would do real network reads and
  defeat the oracle's zero-I/O short-circuit, and an extension-only guess is unbounded (a single mistyped file →
  8×-wrong), so an absent estimate is the honest choice. **Don't add sampling to the volume/oracle path.**
- **Off the walk thread.** The hook is a push on a deliberately UNBOUNDED channel (a `sync_channel` would block the walk
  when the sampler falls behind, e.g. an oracle-cached fast walk of a huge tree — the transient queue of
  `(PathBuf, u64)` is the accepted cost, and post-budget the worker drains via cheap lookups; don't "fix" this into a
  bounded channel). The worker thread deflates a 32 KiB head window per file at reference level 6 under an 8 MiB total
  byte budget, so the sampling CPU never lands on the walk's critical path and worst-case added time is ~105 ms
  regardless of tree size. Media-heavy trees cost near zero (an incompressible-extension table shortcuts the read).
  Files under 4 KiB, budget-exhausted files, and unreadable files take a running-average ratio. The worker cancels with
  the scan (shared `cancelled` flag) and is joined before the complete event; a sampling panic degrades to `None` and
  never fails the scan.
- **Per-class subtotals, scaled on the FE.** The estimate ships as three `CompressedSizeEstimate` subtotals of estimated
  **level-6** bytes, bucketed by each file's sampled compressibility class. The frontend re-scales to the user's
  selected deflate level via a baked per-class curve (`compress-estimate-scaling.ts`) with no re-scan, so moving the
  level slider updates the shown number arithmetically. Level 6 is the reference (shown value = sum of subtotals). It
  rides `scan-preview-complete` only; while scanning the dialog shows a loading affordance.
- Parameters (window, budget, tiny threshold, extension table, level curve) and their measured accuracy/cost:
  `docs/notes/compress-size-estimate-spike.md`.

**Progress throttled to 200 ms.** Each operation tracks `last_progress_time` and skips emitting if under the interval.

**Temp files use `.cmdr-` prefix.** Enables recoverability (recognizable leftover files after a crash).

**Symlinks never dereferenced.** All stat calls use `symlink_metadata`. Symlink loop detection uses a `HashSet<PathBuf>`
of canonicalized paths.

**Every local write lands via temp + rename** (`overwrite::stage_and_land_file`). Steps: write the bytes to
`dest.cmdr-tmp-<uuid>` (a sibling, so the landing rename is same-directory and therefore atomic), then rename temp →
dest. That rename replaces a file or a link in ONE step; where it can't (below), rename dest → `dest.cmdr-temp-<uuid>`
(the aside) before it, and delete the aside after. Both scratch names are shortened to fit a name near the filesystem's
limit (`crates/cmdr-fs/DETAILS.md` § "Scratch names fit in 143 bytes"), so a final name the destination can't hold is
refused by the landing rename, which keeps it typed as `NameTooLong`. The original is intact until the landing rename
completes, and the destination name never holds a partial at any observable moment. The aside covers file→folder
overwrites (existing dest folder renamed aside, then the source file lands at the original path). A folder→file
overwrite has two shapes, because the aside can only go once the new content is complete: `safe_overwrite_dir` where the
closure finishes the job (the symlink branch, the move engines), and `displace_with_directory` where it doesn't — the
copy's parent-creation site, whose subtree lands leaf by leaf, hands the aside to the `CopyTransaction` and lets commit,
a reversal, or a failure answer for it (a failure keeps it as a ` (recovered)` sibling, since the half-filled folder
keeps the name). `src/transfer/DETAILS.md` § "Cross-type overwrites" holds the why.

**When an Overwrite takes two steps** (`src/overwrite_one_step.rs`). In one step the name always holds the whole old
file or the whole new one, also after a crash; in two there's a moment it holds nothing, and the aside's record puts the
original back. Two are for:

- **A folder in the way**: no rename replaces one with a file.
- **A disk that doesn't promise the replace** (`local_disk::replaces_in_one_step`, an allowlist): FAT32 and exFAT have
  no journal, and through a mounted share the server may put the file where a link at the name leads (#2298).
- **A name stored in other capitals or another Unicode form**: a replacing rename on APFS keeps the OLD spelling
  (verified on macOS 27.2.1, `rename(2)`, 2026-12-27), and an Overwrite has always given the new file's.
- **A refusal about the replacing itself**: a file another program holds open on Windows, a Locked one, a filesystem
  without the call. The two steps then land it or word the refusal (`FileInUse`). ❌ Never after a full disk or a
  failing drive, which could refuse the second step with the original already off its name.

On Windows a file held open goes by what its holder shares. One that shares deleting (most readers) should be replaced
in one step: where the plain call is refused, `std::fs::rename` asks again with POSIX semantics, which replace a file
under its open handles (read in `std`'s source, 1.90 and `main`, 2026-12-27; no test tells the two ways apart). One that
doesn't share it refuses the replace and the aside alike, so the Overwrite ends as `FileInUse` with the file in place.

Other hard links of the replaced file keep the old bytes, and a replaced link's target stays, both ways. Pinned by
`src/overwrite_one_step_tests.rs`, which looks at the disk right before the rename.

A copied LINK over a file or a link lands through `overwrite::stage_and_land_link`: the link is made at a tracked
`.cmdr-tmp-*` sibling, then one rename puts it over the destination. Gotcha/Why: the branch used to delete the
destination and then make the link, so any refusal (a drive or share with no link operation, Windows today, Linux's
exFAT and FAT, an immutable folder) came after the person's file was gone. The refusal is typed at the link's creation
(`error_classification::classify_link_creation_error`): only `Unsupported`, `ENOTSUP`/`EOPNOTSUPP`, and `ENOSYS` become
`LinksNotSupported`. `EPERM` is ambiguous (Linux's exFAT and FAT answer it, and so does an immutable folder everywhere),
so it means that only when the mount under the link is one of those two (`cmdr_local::refused_by_a_fat_driver`), and
keeps the permission-style refusal otherwise. What a copy or move does with a link the drive can't hold:
`src/transfer/DETAILS.md` § "Links a drive can't hold". macOS's own FAT32, exFAT, and HFS+ make links fine, and its
`chflags uchg` APFS folder answers `EPERM` (verified on macOS 27.0.1, `symlink(2)` on `hdiutil` images and a locked
folder, 2026-11-19; macOS SMB unverified). Undo is unchanged: the item settles as the same overwrite it always did.
Pinned by `src/transfer/copy/link_landing_tests.rs` (the `EPERM` cell included), which arms the scope's `refuse_links`
test seam.

The four copy mechanisms (`copy_strategy::LocalCopyStrategy`) each hand `stage_and_land_file` a closure that puts bytes
at a path, so the landing is written once rather than once per branch. ❌ Don't add a mechanism that writes straight to
`dest`. Details and the no-clobber rule: `src/transfer/DETAILS.md` § "Local copies stage".

**Conditional conflict policies (`OverwriteSmaller` / `OverwriteOlder`)** reduce per-file. The user picks "Overwrite all
smaller" / "Overwrite all older" either upfront (TransferDialog radios) or via the per-file conflict dialog's
apply-to-all buttons. Each conflict re-evaluates against its own source/dest metadata: `OverwriteSmaller` overwrites
only when `dst.len() < src.len()`, `OverwriteOlder` overwrites only when `dst.modified() < src.modified()`. Equal sizes
/ equal mtimes / unknown metadata all reduce to `Skip` — strict comparison so a borderline file is never silently
overwritten. Implemented by `conflict::reduce_conditional_resolution` (sync, local FS) and
`transfer/volume/conflict.rs::reduce_volume_conditional_resolution` (async, volume backends). Both log a
`target: "conflict_resolution"` info line on every Skip with the reason (not-strictly-smaller, not-strictly-older,
missing metadata), so users running an MTP/SMB copy who picked one of these can see in the operation log why their
conflicts got skipped instead of being puzzled by silence. **The apply-to-all storage saves the _original_ conditional
variant**, not the reduced one — subsequent conflicts re-run the comparison against their own files.

- **Decision: a stat that FAILS while deciding a conditional fails the item; ❌ it is never "unknown metadata".**
  Unknown means the side answered without the fact (a backend that doesn't surface `modified_at` or a size) or isn't
  there (`NotFound`: nothing to compare); both still skip. Any other failure is the item's reported failure, named on
  its side: the volume engine asks through `through_outages` first (a dropped share is waited out and the stat asked
  again), then fails the item with the `PathedVolumeError`; the local engine (`conflict.rs::reduce_with_stats`) fails it
  with the classified `io::Error`. **Why**: reading a failure as unknown skipped a file the person had approved for
  overwrite, reported only as one more skip among many (#1694, found by the generated-sequences harness as a session
  blip on one file's stat under `OverwriteOlder`). Pinned by
  `transfer/volume/conflict_conditional_tests.rs::{a_conditional_whose_source_stat_fails_fails_the_item_instead_of_skipping, a_conditional_whose_destination_stat_fails_fails_on_the_destination}`,
  `conflict_conditional_tests.rs::a_conditional_whose_source_stat_fails_fails_the_item_instead_of_skipping`, and
  `fuzzing/judge_tests.rs::a_conditional_overwrite_rides_out_a_blip_on_its_stat`.

**Replacing one kind of entry with another needs a person's consent, per SHAPE.** `Overwrite`, `OverwriteSmaller`, and
`OverwriteOlder` all say "the entry at the destination is stale, put the source there", which is an answer about two
FILES. Across types the act is a different one — replacing a folder with a file discards the folder, replacing a file
with a folder discards the file — so `conflict::resolution_for_clash` reduces any of the three to `Skip` unless somebody
was actually asked, and the item reports as an ordinary skip. All three engines call it, so the rule is one rule: local
(`conflict.rs`), cross-volume (`transfer/volume/conflict.rs`'s up-front lookup and `conflict_prompt.rs`'s under-the-lock
re-check), and in-archive (`archive_edit/conflicts.rs`, both `ConflictMode` arms).

What counts as consent, and what doesn't:

- **Refused**: the configured `conflict_resolution` (nobody picking a policy in the transfer dialog was shown either
  kind), and a same-kind apply-to-all carry reaching across types. The latch alone can't defend this — a config policy
  that IS `Overwrite` walks straight past it.
- **Honoured**: a plain `Overwrite` answered on a Stop prompt for THAT shape, _*and the "* all" carry it latched_*. The
  dialog names both types (`build_conflict_event`'s `source_is_directory` / `destination_is_directory`) and relabels its
  apply-to-all button for the act ("Overwrite folders with files"). Refusing the carry makes that button a trap: the
  first item replaces, every one after it is skipped, and the local engine's per-file skip isn't even visible in the
  toast.
- **Refused whoever asked**: `OverwriteSmaller` / `OverwriteOlder`, including straight off the prompt. The dialog offers
  both on a cross-type prompt, but neither label names the act and neither can ask its own question here — a directory's
  `len()` is its own inode's, so every ordinary file looks "bigger" and "Overwrite all smaller" deleted destination
  folders wholesale. The Stop arm has to run its answer through `answered_resolution_for_clash` BEFORE
  `reduce_conditional_resolution`, or the reduction does that comparison against a directory.

`ClashKind` (same-kind / file-over-folder / folder-over-file) is what makes "per shape" real: `ApplyToAll` holds one
bucket each, a cross-type answer only ever fills its own, and a first-clash cross-type "* all" spreads to same-kind but
never to the other cross-type bucket. A destination that won't stat classifies as same-kind: an unanswerable type is
never grounds for a destructive act.

**Who says what's arriving.** `resolve_conflict` takes an `IncomingItem` rather than stat'ing the source path, because a
stat follows links: the engines move and copy a link as a leaf whatever it points at (`validation::is_real_directory`
holds the why), so a link facing a real directory is a cross-type clash. The move engines pass
`IncomingItem::of_local_source`; the copy engine knows from its own branch. A destination that won't stat is treated as
neither type: an unanswerable question is never grounds for a destructive act.

**The prompt names the kinds the clash was classified as, and the real incoming item.** Consent is only consent if the
prompt tells the truth, so `build_conflict_event` takes its `source_is_directory` / `destination_is_directory` from the
same `IncomingItem` and `symlink_metadata` answer `ClashKind` reads, ❌ never from the link-following stat its sizes and
mtimes come from. And every caller hands over the pair that's really meeting: the copy engine's folder→file branch finds
the blocking file while creating a CHILD's parent, so it maps the file back to the source folder that lands there
(`incoming_folder_for`) and the prompt asks "replace this file with this whole folder?", with the folder's size from the
drive index like any folder side. Pinned end to end per engine and shape in `transfer/conflict_prompt_sides_tests.rs`.

**Validation runs inside `spawn_blocking`.** The `*_files_start` functions return an `operationId` immediately, before
any filesystem I/O. Validation (the pre-flight pass, `validate_destination_writable`, etc.) runs inside the handler
closure on the blocking thread pool. This keeps the Tauri IPC handler non-blocking, so the frontend can always open the
progress dialog and offer cancel, even if a network mount is stalled.

## One read of each source (`preflight.rs`)

A local copy, move, delete, or trash reads each top-level source ONCE, first thing in its handler, and every pre-flight
question takes its answer from that read (`SourceEntry`: the `lstat`, or why it failed): existence (`refuse_missing`),
gone versus unreadable (`already_gone`), real folder or link, the device (`shares_filesystem`, a link's own, the
destination read once), the destination-inside-source guard (`validate_destination_not_inside_sources`), and a move's
Locked flags (`cmdr_fs::metadata::removal_lock_of`, so only the ACL is a second syscall). A move asks its two extras in
the same pass (`src/transfer/move_op/preflight.rs`: the self-landing probe and the lock). A folder holding 256+ of the
sources has its entries' ACL presence read in ONE `getattrlistbulk` pass first (`cmdr_fs::metadata::FolderAcls`, capped
at eight entries per source so a few items in a huge folder ask one by one, and stopped by a cancel between batches), so
a source that wears no ACL costs no ACL read: at 200,000 sources that read was ~30% of the pass (#1968).

- **Why**: at 200,000 sources a move ran seven such passes, each 2–4 s, with no cancel check and no event, so the dialog
  sat on zeros and a Cancel took ~13–25 s to land. One pass now takes ~3 s and a Cancel ~3 ms
  (`docs/notes/move-start-200k-2026-12-13.md`).
- **It's cancellable and it reports**: `Preflight` checks `stop_or_park_sync` every 64 sources (a stop emits the op's
  own `write-cancelled`: nothing was touched) and emits `Preparing`, sources checked of all of them, on the progress
  interval. The rename loop reports its own count (`Copying`, items) the same way.
- **❌ No second per-source pass before the work**: a new pre-flight question takes its answer from the `SourceEntry`,
  or joins the pass. The work itself still re-reads each item right before acting on it (the ledger's identity and the
  journal row's size and mtime): that's a fresh answer the pass can't give, and an undo or a cancel's reversal checks
  the landed item against it. A same-disk move asks nothing else per item: its rename refuses an occupied name itself
  (`transfer/DETAILS.md` § "A move's landings refuse an occupied name").
- **The destination-inside-source guard asks file identity, on every OS**: each existing level of the canonical
  destination is read for its id, and a source folder is inside exactly when its id is one of them. It sees through a
  link, a firmlink, and a Windows share beside its drive (#1639), and costs a file source nothing; a folder whose
  filesystem gives no id falls back to comparing canonical paths.

**`start_write_operation` emits `write-error` for handler errors.** The spawn wrapper matches on the handler's `Result`:
`Ok(Ok(()))` is a no-op, `Ok(Err(Cancelled))` says `write-cancelled` if nobody did (below), `Ok(Err(e))` emits
`write-error` as a safety net ONLY when the handler emitted none itself (`ErrorHeard` notes one), and `Err(join_error)`
handles panics. A second emit wasn't harmless: each `write-error` is a WARN line in the app's log, a retained failure,
and a frontend event, and every refused trash in ERR-J3GAK logged its reason twice. Pinned by
`a_handler_that_emits_its_own_error_gets_no_second_one`.

**Every managed start owns the last word on a cancel** (`ending_said.rs`: `local_start.rs`, the volume copy, both volume
moves, the volume delete). An engine that landed or removed anything says `write-cancelled` itself, with what stayed; a
step that only prepares (a scan, an agent's walk, a wait for a share while the destination folder is made) answers
`Cancelled` bare, and `EndingSaid::say_cancelled` says it, nothing processed. **Why there**: each such `?` is one line
in an engine, and one that sent nothing left the dialog on "Canceling…" for good. Pinned by
`cancel_while_preparing_tests.rs`.

**A volume-aware op never turns its own `Cancelled` into a `write-error`**: the outer arm orders
`WriteOperationError::Cancelled` first (`transfer/volume/copy_start.rs`, `local_start.rs`'s safety net, the archive-edit
driver). Re-emitting would show the user a failure for something they asked for, and the retained-failure list would
have to filter it back out (§ "Retained failures" excludes `Cancelled` by typed variant for exactly this reason).

**`cancel_all_write_operations` is the quit teardown's first move, and its ONLY caller is the quit gate.** ❌ A window
going away is not a reason to stop work: an operation outlives the view watching it, so nothing in the frontend may
reach for this. `crate::quit::tear_down_and_exit` calls it with keep-partials semantics, waits up to 1.5 s for the
operations to answer, and only then escalates. `crate::quit::DETAILS.md` § "The teardown's order".

**`abort_all_write_operations` is the second tier, and is ❌ NOT this.** It fires `WriteOperationState::backend_abort`
on top of a cooperative cancel, which makes the cross-volume streaming path stop WAITING for a backend rather than
asking it to stop — buying a bounded wind-down at the cost of the backend's own partial cleanup. That is a trade only a
deadline holder may make, so the caller is the quit gate and nothing else; a teardown that can still afford to wait
stays on `cancel_all_write_operations`. Mechanism, cost, and the invariant it must not break: `src/transfer/DETAILS.md`
§ "Two tiers of cancel". The per-operation `abort_write_operation` is `#[cfg(test)]`: a deadline always aborts
everything, so production has no use for the narrower form.

**A local blocking read or write cannot be given a timeout, which is why there is no tier 2 for the local path.** The
chunked engine checks the cancel before each 1 MiB read (`transfer/chunked_copy.rs`), which is near-instant on a
responsive filesystem and unbounded on a hung one: the `read` and `write_all` themselves are plain blocking calls, and
nothing can put a clock on them. `O_NONBLOCK` is specified not to apply to regular files, a hung SMB or NFS client
blocks down in the VFS whatever the descriptor says, `pthread_kill`-to-`EINTR` is defeated by macOS restarting most
filesystem syscalls, and unwinding a thread mid-`write_all` is not something we can make safe. (Reasoned from POSIX and
documented macOS syscall-restart behavior, not measured, 2026-08-20.) ❌ So don't add a "timeout" here. The only
available move is to stop WAITING for the thread, which is what the quit deadline does, and what
`deadline::blocking_with_timeout` already does elsewhere: the blocking thread runs on, the caller gives up. Abandoning
it costs nothing because every local write stages, so a wedged worker is only ever filling a `.cmdr-tmp-*` nobody will
rename.

**Special files skipped.** Sockets, FIFOs, and device files are filtered out during scan. The walk names each one
(`ScanResult::special_left_out`), the preview of a dialog as well as an operation's own, and a copy or a staged move
counts and lists them (`SkipCause::SpecialFile`, `SkipReason::SpecialFile`), as it does a link back up its own path
(`copy/settle.rs::leave_out_unwalked`, `move_op/cross_fs_endings.rs::left_out_by_the_scan`). So the window's completion
says what stayed, and `cmdr copy a b && rm -r a` stops. ❗ The sweep after a move takes none for a newcomer
(`ScanResult::unwalked`). A move that renames takes a pipe along.

## Comparing a clash's files

While a file-over-file question is on screen, the engine compares the two files by itself when that's cheap, and says
what it found beside the facts (`conflict_compare.rs`; reading the bytes is `cmdr_fs`'s, `crates/cmdr-fs/DETAILS.md` §
"Comparing two files' contents"). Both engines' Stop arms do the same three things: ask `ClashCompare` what the prompt
offers, arm with its files (`ConflictSlot::arm_comparing`), and call `conflict_compare::start` right after the emit.

- **`compare_offer` alone decides**, from both sides' `SideFacts`. Two plain files (asked of the entry, so ❌ never a
  link, a folder, or a pipe) offer the compare window: the event's `compare_volumes`, on any volumes. The engine also
  compares by itself (`comparing`) only when both sizes are known and equal, both files sit on this machine's own disks,
  and neither is a cloud stub. Two empty files qualify and are opened. Archive edits and refused names arm without
  either.
- **"On this machine's own disks" is the filesystem's answer** (`local_disk::is_on_own_disk`), ❌ never "it goes through
  the local engine": a share under `/Volumes`, a FUSE mount, and a cloud mount all do. A mount nobody can tell is a no.
  It's `mount_is_local_disk` minus every FUSE type, since that rule takes any `/dev/…` source for a disk and FUSE
  drivers name their own device there. A disk image stored on a share attaches as a disk, so it counts as one.
- **Sizes first.** The disk and cloud questions run before the prompt, so only two plain files of one size are asked
  them.
- **A cloud stub is asked about, ❌ never read** (`cmdr_fs::cloud_files::is_online_only_at`): reading one downloads it,
  and nobody asked for that. The person still can, in the window.
- **The verdict can't overtake its question**: the comparison starts after `emit_conflict` returns. A surface that
  answers inside the emit leaves the slot idle, so nothing starts.
- **It belongs to its clash.** The slot holds the comparison's stop handle, so whatever ends the question (an answer, a
  cancel, a rollback, a sibling's failure, the next clash) stops it in the same transition, and a stopped one says
  nothing. Verdict and answer take one lock: a verdict that comes second is dropped. One that comes first goes out after
  the lock is let go (no engine lock spans a seam call), so it may trail the answer by a moment; it names its clash, and
  a surface matches on that id.
- **It never holds the operation up**: it runs on the host's runtime, ❌ never in the resolver's future, and a stop only
  drops the receiving end of its reads. An answer that lands mid-read therefore acts while one last chunk may still be
  read.
- **A pause doesn't stop it.** A pause holds the operation's own reads and writes; the question is still on screen, and
  the person reading it is who the verdict is for.
- **One `write-conflict-compared` per run**: `same`, `sameExceptTags`, `sameExceptMetadata`, `differs`, or `unreadable`
  with its side, ❌ never "differs" for a read that didn't work. Only an unreadable one may run again
  (`Operations::retry_conflict_compare`); the rest are final. Progress goes out every 200 ms, so a small pair's
  comparison sends none.
- **Equal bytes get one more question: do the tags and other metadata match?** (#2209: someone who trusts "Same
  contents" and skips would leave a tag or a custom icon behind.) `cmdr_fs::metadata::compare_local_metadata` answers
  (desktop only: the browser has no local disk); what counts is its call (`crates/cmdr-fs/DETAILS.md` § "Comparing two
  files' metadata"). Two real paths only: a side that isn't a folder on this machine, or can't say, leaves the verdict
  at `same`, which claims nothing beyond the bytes. It runs on a blocking thread, only once the bytes match, for at most
  `METADATA_PATIENCE` (2 s, which only a huge resource fork or a silent disk reaches; past it, `same`), and stops at its
  next read when the clash ends.
- **Both events are engine-wide** (`EngineEvents`), ❌ not the operation's sink: a retry starts from a command that
  holds no sink, and every surface showing the question needs them.
- **The verdict isn't kept with the question.** `pending_write_conflict` is read by agents only, and no surface of the
  app opens late on it.
- **A host with no local disk offers nothing**: the browser demo, which has no compare window to open.

## Who speaks `MutationError`

Four command families answer with it, so every instant-mutation surface matches ONE exhaustive union: `rename_file`,
`check_rename_permission`, and `move_to_trash` (`commands/rename.rs`); `create_directory` / `create_file`
(`commands/file_system/write_ops.rs`); `check_rename_validity`, whose own answer is a typed `RenameValidityResult` so
the only `Err` it can produce is the deadline or a panicked task; and `paste_clipboard_as_file`, which is a managed
`CreateFile` op under the hood and refuses the way one does (`create_numbered.rs`). A volume's own refusal rides through
`MutationError::Volume` carrying the whole `VolumeError`. Full rules: `docs/guides/error-handling.md`.

## A slow instant mutation says it is still running (`mutation_reply.rs`)

`create_directory`, `create_file`, and `rename_file` answer within `MUTATION_REPLY_DEADLINE` (2 s) with a
`MutationReply`: `Done`, or `StillRunning { pendingId }`. A refusal inside the deadline stays the command's
`Err(MutationError)`. Past it, `reply_within` keeps the work's join handle (`deadline::race_detached`) and a follow-up
task emits `mutation-settled { pendingId, outcome }` when the work ends: `Landed`, or `Refused { error }` with the same
typed refusal an in-time reply carries (a panicked task is `Unexpected`). The frontend's `awaitMutation`
(`apps/desktop/src/lib/tauri-commands/mutation-reply.ts`) listens BEFORE invoking, since the event can overtake the
reply.

`paste_clipboard_as_file` follows the same contract with the created file riding along: `PasteClipboardReply` /
`clipboard-paste-settled`, built on `reply_or_hand_off` (the value-carrying core `reply_within` wraps), awaited by
`awaitClipboardPaste`. The frontend shows a "still pasting" toast past the deadline, and a late landing only toasts the
filename: no cursor land, no auto-rename, since the person may have moved on.

**Why not `TimedOut`.** The deadline never bounded the work, only the reply: on a busy NAS a new folder took 7–12 s, the
dialog said it timed out, and the folder appeared anyway, sometimes (ERR-AREUV, 2026-10). An answer the user sees
disproven is worse than "still working".

**Why 2 s.** The deadline gives up on nothing; it only decides when the person hears the volume is slow, so it sits just
above a healthy share's create or rename (well under a second). ❌ Don't stretch it with `io_budget`: a longer wait only
keeps the dialog silent longer.

**Why no hard limit behind it.** A session's transport already ends a dead server's work (smb2 declares it dead and the
request errors), and a kernel mount that blocks for minutes really is still working for those minutes. The frontend
keeps saying so, and the person can close the dialog; the work was never cancelable mid-syscall anyway.
`MutationError::TimedOut` stays for the reads and the trash path that still use it.

## Names the destination takes

`name_rules.rs` answers which names a folder's filesystem takes and which it warns about
(`cmdr_fs::validation::NameRules`, keyed on its `FilesystemKind`, `crates/cmdr-fs/DETAILS.md` § "Name rules"). The local
disk and any volume with a `local_path` are probed at the folder (one `statfs`, on the blocking pool; a folder still to
be created answers for its nearest existing ancestor), so an exFAT stick or a Finder-mounted share answers for its own
format, with the host's path API limit and, on Windows, never weaker than Win32's refusals
(`NameRules::for_host_local_disk`; Windows reads the format through `GetVolumeInformationW`, a network drive stays
`Other`); an SMB backend is a share whatever the server's disk, with SMB2's path limit; every other backend answers
`POSIX` with no path limit and leaves the rest to the device or server (#1228).

- **The engine enforces it, not only the editor.** `check_new_name` runs in `create_directory_core_on`,
  `create_file_core_on`, `rename_managed`, and Ask Cmdr's bulk rename (`rename/bulk.rs::refused_rows`, one lookup per
  batch, a refused row `Failed` in place), before any I/O, refusing with `MutationError::NameNotAllowed { reason }` (or
  `NameEmpty`). A name it TAKES with a `PortabilityWarning` goes ahead: the editors showed the warning before the
  commit. ❗ A `.` / `..` new name is caught on the sender's TEXT, before any reading normalizes it: a typed app path
  drops a `.` name (`/docs/.` reads as `/docs`), so a check on the typed target never fires, and a forced rename "to"
  `/docs/.` became a rename onto its own parent. `rename_managed` takes a `RenameTarget` (`src/rename/target.rs`), whose
  only constructor, `RenameTarget::read(text, host_reading)`, refuses the dot name first, so the desktop's command, the
  demo, and a cell (`testing::rename_target`) all meet it. The bulk run's typed rows can't end in `.` (the typed read
  drops it, and a producer's typed join refuses `.` and `..`), and `name_rules::ends_in_dot_name` still refuses a
  row-spelled value's `..` (#1229).
- **One resolver for every hint.** `Operations::naming_in_folder` (blocking) is the host's door: the `get_name_rules`
  IPC command for the rename editor's, New folder's, and the transfer dialog's checks, Multi-Rename's session at open,
  Ask Cmdr's rename review (its preflight blocks `nameNotAllowed` and warns `notPortable`), and the MCP `multi_rename`
  tool. A second copy app-side would let the field read a name fine that Enter refuses.
- **A transfer keeps its sources' names, and warns about them upfront.** The scan preview's walk counts the names
  Windows can't use (`src/scan_preview/name_tally.rs`: three counters and a few examples per class, ❌ never a list, so
  a million names cost three counters; the local walk counts over the file list it already holds after the walk, the
  volume walk through its `ScanRecorder`, which forwards to the tree's). The tally rides `ScanPreviewCompleteEvent` only
  (the preview cache keeps no copy), destination-blind; the dialog reads it against the destination's rules. A subtree
  the volume walk counts without listing (the fresh-listing oracle) contributes only its own name: an undercount, never
  an invention. A name the destination's rules REFUSE is refused per item before any write (§ "A name the destination
  refuses", "Refused by the rules"); the transfer's own pre-check otherwise refuses only a name past every filesystem's
  limit (`over_every_name_limit`) or a local path past the host's.
- **❌ Not `supports_local_fs_access`** for "probe this path": it defaults to `true`, so an in-memory or demo volume
  would statfs a path that isn't there (and a paused-clock test times out on the blocking hop). `local_path` says it.

## The rename pre-flight, and who it applies to

`check_rename_permission_for_volume` (`rename/preflight.rs`) is what the inline editor asks before it opens: parent
writable (`access(W_OK)`), not user-immutable, not SIP-protected. All three are local syscalls, so **whether the check
applies at all is the volume's answer, ❌ never the shape of its id**: it runs when `volume_id` is `"root"` or a
registered volume reports `supports_local_fs_access()`, and returns `Ok` untouched otherwise, an id that resolves to no
volume included (an unmount race is the rename's to word, and it does). It takes the typed path and crosses it down once
(`native_if_any`) only where it runs; a path with no native form there answers `NotFound`.

A volume serving its own I/O spells its paths with a scheme (`sftp://root@host:22/srv/data/x.xml`), which
`symlink_metadata` can't open, so running the check there doesn't answer the question — it manufactures a `NotFound`
carrying the URL. ERR-KVERS was exactly that: the frontend gate skipped only `mtp-`-prefixed ids, so SFTP, WebDAV, and
ADB each inherited a rename that refused before anything was attempted, and the user saw "There's nothing at "sftp://…"
any more" four times in 45 seconds. Skipping costs nothing: `rename_managed` is the authority and refuses with the
backend's own typed answer.

**Both refusal points log, and say which one they are.** `log_rename_refusal` takes a `RenameStage` (`rename pre-flight`
/ `rename`) and writes one line at `target: "volume"` — `debug` for an ordinary typo (`AlreadyExists`, `NameEmpty`, …),
`warn` for anything technical, where the `Display` carries the errno. Without the stage a reader can't tell which half
answered, and without the line at all a refusal reaches the error-report bundle over an empty log: that was ERR-8RFN4,
and the pre-flight kept that blind spot for one release after the rename closed it. Only the file log chain is `Debug`
unconditionally, so both levels land in the bundle.

## The item a replace was asked about

Between "already exists" and the person's answer another program can save a new file under the name, and a yes to the
one on screen is no yes to that. So the validity check hands out a token for the item it showed
(`ConflictFileInfo.seen`, `rename/seen.rs::SeenItem`), and a confirmed replace brings it back:

- `Operations::trash_single_journaled` looks again right before the move to the Trash, and `rename_managed_as` before a
  forced landing. Another item is refused with `MutationError::ReplacesAnotherItem`, and the dialog asks again with the
  new facts. A free name goes through: there's nothing left to lose.
- **A file replace runs as a move and can wait in the queue**, so the move looks once more when it decides the clash
  (`TopLevelClash::asked_about`, `transfer/volume/conflict.rs::is_the_one`). By then nobody is there to ask, so another
  item stays, and the renamed file is left out as `SkipReason::TargetChanged`. ❗ A folder that took the name never
  takes a renamed folder in either (`FolderClash::Skip`): a merge under Overwrite replaces files inside it.
- The token is read BEFORE the facts the dialog shows, so a change between the two reads asks once too often, ❌ never
  once too seldom. A caller with no token (an agent, a batch) replaces as it asked to.

**What a drive can tell.** The token holds the kind, the size (❌ not a folder's), the date, and what numbers the item.
A local disk: a sub-second date and the file id. NFS: its file id. WebDAV and S3: the ETag, where the server sends one.
A phone over USB: the object number, which is new on every connection, so a replug asks again. SFTP, SMB, Android over
ADB, and WebDAV without ETags give the size and a whole-second date alone, so a same-size save within the same second as
the old one looks like the old one there.

## The item a clash was asked about

A transfer's clash question can stay open for hours, and an answer given to the file on screen is no yes to one saved
since. So both resolvers look once more when the answer is in (`conflict_look.rs::AskedAbout`, on the same `SeenItem` a
rename's question uses), and where another item has the name by then they decide the clash afresh from what's there now:
`decide_conflict` and `decide_volume_conflict` answer `Decided::Again`, and their callers loop.

- **An answer for one item** (Overwrite, or a comparing one from an agent) holds for the item it was about. Another one
  asks again, with the new facts and `WriteConflictEvent::destination_changed`, as often as it takes. ❌ Never a
  failure: the rest of the transfer goes on.
- **An item that's gone** leaves nothing to compare or to consent to, so any Overwrite goes ahead without a second
  question, onto a FREE name (`Onto::FreeName`, `DestinationNow::Gone`): nothing is set aside, and whatever comes back
  to the name refuses the landing. ❗ Only the clashing item's own name is made: a destination folder that went as well
  (a drive that was pulled) fails the item, whose original stays.
- **An "all" answer** was never about one item. It's latched before the look, so the next round finds it and applies it
  to what's there now: "Overwrite all" replaces it, "all older" and "all smaller" compare it, and a folder that took a
  file's name is asked about, since no "all" crosses types (`resolution_for_clash`).
- **A folder that took the name while an incoming FOLDER was asked about** is never replaced: between volumes the two
  merge, as any two folders do, and on the local disk, whose resolver can't merge, the incoming one stays and is
  reported as skipped.
- **Skip and Rename** replace nothing, so they take no second look.
- **Between volumes, the look at the answer comes LAST**, after the comparison and the entry's type: each of them can
  wait out a dropped share for minutes, and a folder that took the name in between would go aside unseen.
- **The look comes BEFORE the facts the question shows** (the entry's type, asked again after it, included), so a change
  between the two asks once too often, ❌ never once too seldom. Between volumes the question shows a fresh stat, ❌
  never the caller's size hint, which can be a listing from the start of the operation. "Smaller" and "older" stat the
  destination too, for the same reason.
- **A task that queued behind another's question** (`conflict_dispatch_lock`) and finds an "all" answer there decides
  afresh as well: what it read before that wait is as old as the person took.
- **Cost**: a clash that asks nobody takes no look, and a name that's free none either.

What the look can tell apart: § "The item a replace was asked about".

**What it doesn't cover**: the time between the answer and the landing. A big file is staged first and then replaces
what has the name, whoever saved it meanwhile. ❗ Questions that aren't about an item at the destination take no look:
two sources that want one name in a new archive (`archive_edit/fresh_plan.rs`), and an entry of an open zip, where a zip
saved over ends the edit instead (`archive_edit/DETAILS.md` § "Another app saves the zip during an edit"). A compress
over an existing archive never asks mid-operation: the dialog's confirm is the answer, and nothing looks again.

Pinned by `src/transfer/conflict_look_tests.rs`, on both engines, copying and moving.

## Renames that run as moves

**Decision**: every caller of `Volume::rename` asks `Volume::rename_work` first, and an entry that renames by copy (an
S3 folder, or an object past the 64 MiB part floor) is never handed to `rename`: it runs as a same-volume move with a
new NAME (`target_names.rs`) through `routing::start_rename_by_move`. **Why**: each caller assumed one cheap call (F2
waits 5 s on an instant op; a bulk rename hops name by name), while on an object store a folder rename is one copy and
one delete per object, which needs a scan, byte progress, pause, cancel, conflicts, and journaling. The engine side:
`src/transfer/volume/DETAILS.md` § "A same-volume move whose renames copy".

- **F2** (`rename_managed`): an entry that copies starts the background move and answers `Ok` once it has started, the
  way an in-zip rename answers once its edit driver is running; the sink is the global one the archive route uses. The
  progress chip shows it. Before that, `check_rename_validity_impl` reports `by_move` (`RenameByMove`: files and bytes
  from a bounded count, at most `SMALL_RENAME_FILES` + 1, and `confirm_first`), and the frontend opens the Move dialog
  prefilled with the new name instead of renaming when `confirm_first` is set (past 100 files, a count that couldn't
  finish, or an estimate that doesn't round to zero); it confirms through the `rename_by_move` command. The estimate
  prices the count's own files (`s3_costs::estimate_rename`, no extra request), which is what catches Wasabi billing a
  young object's remaining days on even a one-file rename. The engine doesn't price: the check returns a
  `RenameValidityCheck` carrying the complete count as `ScanCostFacts`, and only `priced(costs_something)` turns it into
  the editor's `RenameValidityResult`, so the IPC layer (`commands/rename.rs`) can't forget the cost and the engine
  needs no data dir. The dialog's scan preview then feeds the cost line it shows
  (`apps/desktop/src-tauri/src/s3_costs/DETAILS.md`); a rename that starts without the dialog costs nothing worth a
  line.
- **The `initiate_rename` tool** opens F2's editor, so it takes F2's route; `dialog_confirm rename` answers a
  `StillRunning` reply as `stillRunning`.
- **Bulk rename and Ask Cmdr's proposals** go through `start_renames`: every row's `rename_work` is asked (eight at a
  time; free on a volume that renames in one call), and a batch with any copying row runs as ONE move with the new names
  (`rename/bulk/by_move.rs`): the executor's dependency order (a chain moves its last link first), conflicts skipped (a
  name something outside the batch holds keeps its owner, the executor's answer too), the sources bound to their
  preflight fingerprints. ❗ Skip alone covers files: a folder would still merge into one that took its new name since
  the check, and undo couldn't separate the two. So the batch's names carry `target_names::FolderClash::Skip`, whoever
  started it: that folder stays where it is, in the skip list. It's carried by itself, ❌ not as a `StartAnswers` for a
  person's batch, which would also change how links, protected files, and Locked items are answered. An agent's tool
  passes its own `StartAnswers` to `start_renames`, so its batch never waits for a person, and refuses a folder that
  holds protected entries before anything moves (§ "An agent's write: answers at start"); a review approved in the app
  passes none. A single rename a person starts (`rename/as_move.rs`, or the dialog's `start_rename_by_move`) keeps its
  config's policy, and merges; one with an agent's initiator answers for itself and never merges
  (`rename/single_as_move_tests.rs`), and `rename` sends its lone copying row through `start_renames` too. ❗ A swap
  (`a ↔ b`) is left out: it would need a temporary name, and a move onto a FOLDER that's still there merges into it.
  `RenamesStarted::swaps_left_out` counts its rows; the review's apply (`apply_bulk_rename`) hands the count to the
  thread's result line ("Skipped 2 renames that swap names…"), while an approval through the suggested-ops bridge only
  logs it. An all-one-call batch keeps the executor.
- **A same-volume move** routes itself (`move_same.rs`), and so does the **operation log's undo**: a same-volume restore
  whose rename copies goes back through the staged per-file move (`rollback.rs`). So does one the kernel refuses as
  `EXDEV` (`OsErrorClass::CrossDevice`), unless forced: the local engine journals a move from a Mac's `/` onto a drive
  under it with both ends on `root` (`OpScope::local_ids_for`, as every shipped macOS row has it), and a rename back
  across filesystems can't run. Before that fallback every file of such an undo skipped as `Failed` (seen on macOS 27.0,
  2026-11-22; pinned by `transfer::real_image::undoing_a_move_onto_another_drive_puts_every_item_back`).
- **A confirmed replace** (`rename_managed` with `force`) reads its target once (`rename.rs::forced_landing`) and goes
  where that sends it. A FILE (or link) there: a move under Overwrite through `start_rename_by_move`, answering `Ok`
  once started, like a copying rename. The move sets the original aside until the landing and journals `Overwrote`, so
  the undo refuses honestly. **Why** (#2100): a plain `rename(2)` replaced the file with nothing set aside, and the
  `Rename` row (whose eligibility ignores a row's `overwrote`) promised an undo that came back "done" with the replaced
  file gone. A FOLDER there stays an instant rename (`Landing::MayReplace`): a move would merge into it, and the rename
  refuses a folder holding anything (`Volume::rename`, `ENOTEMPTY`); what it does replace is gone, so it notes
  `Overwrote` by hand, as does a target nothing could read. The entry itself (a case-only respell: same inode locally,
  `validity::lands_on_itself` on a volume) stays an instant self-rename, and a free name an exclusive one, so a file
  created in between is refused, ❌ never replaced. Pinned by `src/rename/replace_tests.rs`.

## Links a share hides

Samba lists a link to a folder as that folder, and the OS's mount passes it on: through the mount nothing on this
computer can tell. A delete or a move there went into the link and took files nobody picked (#2298). Only the server can
say, over Cmdr's own connection, so `share_links.rs` settles that before anything is removed.

**What a start gets** from `share_links::way_into(host, volume_id, paths, accepted)`:

- `AsAsked`: no share is involved, nothing selected is a folder, or no connection can be asked and the person said to go
  on.
- `Direct { volume_id, volume }`: the share's direct connection now serves the id, so the VOLUME engines run, which ask
  the server about each folder right before they go in (`hidden_links.rs`, § "A link is a leaf" in
  `src/delete/DETAILS.md`). A link goes as a link. ❗ Run on this `volume`, ❌ never on whatever serves the id a moment
  later. Also where the server can't tell every link and the person said to go on: it gives most of them away
  (`crates/cmdr-smb/DETAILS.md` § "Which servers name a link"), and the mount none.
- `FoldersMayBeLinks { why }`, before anything is removed. `why` is a `LinkDoubt`: a switch that's off
  (`is_switched_off`) can't be accepted away; the rest (`ServerTooOld`, `SameFolder`, `SignInNeeded`, `NotReachable`)
  can, with `accept_hidden_links`, which only a person's press sets. An agent's answers clear it
  (`held_to_its_answers`).

The app answers three questions for it (`host::OperationVolumes`): `share_at`, from memory, which share a path is on,
whatever volume id it was addressed with; `mounted_share_at`, off the mount table, for a share no volume serves yet; and
`connect_share`, which connects if the switches allow it (`connect_share_soon` is that for a picked file, and never
refuses). The backend says whether its server can tell at all (`Volume::tells_links_apart`), and whether one of the
picked folders may still be a link to the one beside it (`Volume::undecided_folder`): then the refusal names the two
(`SameFolder`, `path` and `same_as`), since a vague warning before every folder teaches people to click it away (#2439).

**A share is a share however it's reached.** `~/nas -> /Volumes/photos` names no share in its text, and a delete through
it went into the share's links unasked. So a local path no share is known at is asked for its mount (one `statfs` per
folder, nothing more on a local disk), and followed only off a mount that isn't a local disk. Over the direct connection
the items go by the share's own name (`by_the_shares_name`), but where a source binding, chosen names, or a compress's
record know them as they came: those get the doubt.

Where each operation asks (files under `src/`):

- **Delete**: `write_start.rs` and `delete/volume_start.rs`. After a pause or a dropped session, each folder on the way
  once more, since the walk is as old as the wait (`delete/after_a_wait.rs`).
- **Move off the share, or into an archive**: `src/routing/move_links.rs`, and an archive's again in
  `archive_edit/copy_into.rs`.
- **A compress that moves its originals** ("Move into the archive", a new one): `start_volume_compress`, before it
  packs. Its delete takes only what was read over the same connection (`src/delete/DETAILS.md` § "Originals a compress
  packed"), so connecting only at the delete would leave every original behind. A server that's too old doesn't hold the
  packing up: it removes nothing, no connection would tell more, and the delete asks. Asked before as well, a protected
  archive had no way on, since its password isn't kept for a second start.
- **Move on the share, or a rename that runs as a move**: `src/routing/move_links.rs`, only for a folder that meets a
  folder, since anything else is one rename that carries the link along. A merge that only shows up mid-way asks again
  (`FolderRemoval::for_a_merge`, `rename_merge.rs::direct_way_through`). A move ONTO a share asks nobody: its staged
  tree is its own.
- **Overwrite of a folder**: `overwrite.rs` and `transfer/volume/displaced_destination.rs`, before the swap.
- **Synchronize**: `synchronize/start.rs`, about every folder on the way to a delete (`way_into_parts_of`), and each
  delete's own path again in `run_real_folders.rs`. A type replacement asks about every folder of the old entry as it's
  looked at again, and about each one above an item right before that item goes from the aside (`run_replacement.rs`):
  the listing the person reviewed had a link's contents in it, and the removal is file by file. It goes over the
  connection the set-aside settled on (`DisplacedDestination::way_out`), also where that came up after the run started
  on the mount.
- **The leftover sweep** asks nobody and dials nothing, so the record says it instead: an item moved to a name of Cmdr's
  own (an aside, a parked item) that may be a link its volume's listings hide is recorded so
  (`TrackedItem::hidden_link`, `hidden_links::may_be_a_hidden_link`), and waits while its share is only mounted. Put
  back through the mount, the file or folder it leads to would take its name. Anything else goes back right away.

- **Asked twice.** An operation can wait in the queue while a file becomes a link or a switch goes off, so whatever
  still runs through the mount asks again as it starts (`still_as_asked`, `still_as_asked_on_disk`), and refuses if it
  would now need the connection. Over the direct connection the walk itself is the second question.
- **Switched off while it waits, or as it's asked**: an operation that started on the direct connection ends with
  `DirectConnectionOff`, as it does anywhere (`src/transfer/DETAILS.md` § "A direct connection switched off"), and asks
  nothing. A start that meets the switch at the question refuses with it (`tells`): ❗
  `VolumeError::DirectConnectionOff` is ❌ never "not reachable", which a person's yes goes past.
- **A synchronize deletes by path**, off a plan a person reviewed a while ago, so a folder on the way that has become a
  link leads to a file that can look exactly like the one reviewed. `RealFolders` asks about each folder between the
  root and the item, and keeps an answer for five seconds.
- **"Couldn't ask" is never "it's a folder"**: an item that won't say counts as a folder in the selection, and a folder
  that won't say on the way of a synchronize keeps its item.
- **The person's yes travels in the config** (`accept_hidden_links`), and every place that makes one config out of
  another carries it, ❌ or the engine asks the same again, forever.
- **What stays as it was**: what a copy reads, local disks, and trash (no share has one).
- ❗ **A picked item can be a link itself, a file among them**: through the mount, Samba 4.20 and later delete the file
  it leads to, and a rename or a move on the share takes that file or folder away (`crates/cmdr-smb/DETAILS.md` § "Which
  servers name a link"). So where `way_into` has nothing to ask about, a start still puts the share on its direct
  connection if that's allowed and comes up soon (`OperationVolumes::connect_share_soon`): a delete, a move, a rename
  (one or a batch), a synchronize, and a compress before it packs; an undo, before it puts anything back. ❗ Nobody is
  asked anything, and where there's no connection the item goes through the mount as ever, unless the mount gives the
  link away (next point): a question for every file on such a share would be worse. ❌ Never before the delete of a
  compress's originals, which takes only what was read over the same connection. Through a link on this computer
  (`~/nas/file.txt`) only a delete goes over the connection, by the share's own name; a move or a rename there goes as
  ever, since its other end would need the new name too.
- ❗ **A file that gets replaced can be a link as well**, so a copy, a move, a synchronize, and a compress that LAND on
  a share connect the same way, before either end's volume is taken (both can be that share). Over the connection, Samba
  4.22 and later still swap a file in where the link LEADS, so its target's bytes went there too: a landing asks what
  sits at the name first (`hidden_links::replaces_in_one_step`) and sets a link aside. ❗ Not for a zip edit, which
  saves into the archive the link leads to, as the local one does. Through the mount, setting the link aside moved its
  target, the new file landed where the target was, and macOS then wrote over it: a move there lost both files and
  reported done (`crates/cmdr-smb/DETAILS.md` § "Which servers name a link"). Without a connection, the next point is
  what stands in the way of that.
- **A link the mount gives away is left alone, target and all** (`LinkOnMount`, `refuse_links_given_away`). macOS does
  that on some Samba shares (same section), and on every one of them a delete, a rename, or a replace lands on the
  target, so there's no safe way to act on the link and the person's "go on" doesn't count. Asked only where the
  operation goes through the mount, about each picked item right before the first of them goes (delete, move, rename),
  and about each file or folder an Overwrite replaces, before a byte is written (`apply_resolution` and its volume
  twin). One small read per item, one after the other. A synchronize leaves the item and carries on, and a mirror keeps
  an old entry that is or holds one. An edit of a zip is refused as well: saved through the mount, the archive the link
  leads to would hold nothing but an attribute. ❗ No answer is ❌ never "no link": a share without named streams keeps
  it to itself, and there an item still goes as ever.
- ❗ **And the call itself refuses** (`cmdr_fs::dir_read::hidden_loops::refuse_acting_through`, behind every rename,
  removal, mode change, and tag write of `cmdr_fs::disk` and `cmdr-local`'s volume): one round trip lies between that
  question and the act, where a big copy or a long delete lies between the first one and the act. It's also what covers
  an undo, an original put back, the sweep, and a link below a folder the person went on with, so ❌ no new route has to
  remember to ask. A lost connection there is the call's error, ❌ never "no link". A delete asks about each folder on
  the way too (`delete/after_a_wait.rs`, `delete/walker.rs`), since below a link every item is a plain one.
- **A link that only the server can change** (`LinkActsOnTarget`): the call's own refusal, and Samba 4.20 and 4.21's
  over the direct connection. ❌ Never `PermissionDenied`, which sends the person after rights that change nothing. It's
  met at the item, so a delete of the folder around it has removed others by then. Where the mount refused,
  `share_links::name_the_way_out` turns a delete's into `LinkOnMount`, since connecting may do better.

- **Change attributes** still goes through a hidden link on a share without a direct connection
  (`src/attributes/DETAILS.md`): nothing is removed, and History takes it back. A tag does only where its value lands
  beside the target's content, ❌ never in place of it (`crates/cmdr-smb/DETAILS.md` § "Which servers name a link").
- **A link that leads back up its own path** has a refusal of its own, `LinkLeadsBack`, with the folder it leads to:
  through the mount nothing can remove it. `SymlinkLoop` stays for a tree too deep to walk.
- **What nobody closes**: a server too old to say, once the person goes on; a link to a folder beside it that the share
  keeps out of its listings, with `wide links` or on Samba 4.18 and 4.19 (same section); and a folder swapped for a link
  between the server's answer and the listing after it. That last one is a moment, about one round trip per folder: SMB
  names what to list and what to delete by path, so no client can hold the folder it asked about.

Cells: `share_links_tests.rs` (every row, over a played share with and without its connection) and
`share_links_go_on_tests.rs` (after the person's answer, and the other ways onto a share), `share_links_mirror_tests.rs`
(a replaced folder), `share_links_put_back_tests.rs` (the sweep), `share_links_picked_tests.rs` (a picked file or link),
`share_links_given_away_tests.rs` (one the mount gives away), `share_links_at_the_door_tests.rs` (the call's own
refusal), `share_links_mount_tests.rs` (real mounts, by hand), `src/transfer/move_op/move_hidden_link_tests.rs` (the
copy-then-remove move, which needs two disks to be reached from a start).

## Look-alike names

`look_alike.rs` answers one question for every write that makes a name: does the folder already hold it under another
Unicode spelling? A byte-exact volume (an SMB share, SFTP, a phone) keeps `café` composed and decomposed as two entries
and finds each only by its own bytes, so without this a write asking in the other spelling hears "free" and stands an
identical-looking twin beside the user's entry.

- **Only a difference in FORM counts** (`cmdr_fs::name_fold::differ_only_in_form`): a person can't tell the two apart.
  Case differences read as two names, and a case-sensitive volume keeps both on purpose.
- **It costs a listing only when it can matter**: never for an ASCII name, never on a volume whose lookups match any
  form (`Volume::matches_names_in_any_unicode_form`, APFS), otherwise one listing of the folder after the exact lookup
  missed.
- **A pane's listing stands in for that read where a person is waiting on a name**: new folder, new file, rename (and
  its live validity check), and bulk rename build `ListedFolders::with_pane_listings(volume, volume_id)`, which asks the
  fresh-listing oracle (`Listings::authoritative_listing`, `EveryWriter` coverage only) before listing. **Why:** the
  folder being named into is almost always the one the pane shows, and on a busy NAS re-reading a 3,340-entry share
  folder per new name cost a second or more (ERR-AREUV, v0.50.0). **Why it's safe:** the oracle's debounce can lag
  another client by ~200 ms, which risks only a missed twin: a second, look-alike entry, never an overwrite, since the
  volume holds the two spellings as two names, and an exact clash stays the backend's to refuse as before. A
  `ThisMachineOnly` watch (an OS-mounted share) doesn't qualify: the twin this check exists for is usually another
  client's spelling. The transfers, compress, and the dialogs' existence probe still list (`ListedFolders::new`,
  `look_alike_in`): a transfer asks mid-write, while its own landings may not have reached the cache yet. Both paths log
  at DEBUG under target `look_alike`, the read with its duration. Cells: `look_alike_tests.rs`.
- **New names take the volume's spelling** (`Volume::spell_new_name`; SMB, SFTP, and WebDAV compose). `place_new_entry`
  is the instant ops' door: a new folder or file is refused as `AlreadyExists` beside a look-alike; a rename's target is
  refused the same way unless the user confirmed replacing it, which then replaces the look-alike under ITS spelling
  (one entry). A rename whose look-alike is the entry being renamed is a respell, which is free. The rename editor's
  live check (`check_rename_validity_impl`) reports the look-alike as the conflict, and so does a typed name whose
  composed spelling the folder holds exactly (the rename itself refuses that one with the backend's `AlreadyExists`).
  Every folder + name join on these paths goes typed or by text, never `Path::join`: a new name (the spelled path, a
  forced rename's look-alike, the validity check, a create, a bulk rename's hop temp) through `wire_paths::app_child`, a
  listed or minted one (a compress landing, the respell compare) through `unique_name::sibling_in`; on Windows
  `Path::join` put a `\` into a remote `/share`, which a store keyed by app paths reads as ONE name in `/`. Every split
  of such a path into folder and name goes by the app path too (`look_alike.rs::folder_and_name`,
  `twin_path::folder_of_app` for the bulk rows, their names via `label_of`): on Windows `Path` read a POSIX volume's
  `/share/a\b.txt` as `b.txt` in `/share/a`, so a rename or bulk rename to it landed in that other folder, a bulk row to
  it was refused as changing folders, and a share that refuses `\` passed it. Local root renames skip all of it. A
  target that matched the SOURCE in another case (Samba and a QNAP fold case) is settled from the same listing
  (`ListedFolders::entries_in`): source's name listed, target's not, so it's a case-only rename of one file and F2 asks
  nothing.
- **❗ A name a person TYPED reads through the literal door** (Decision/Why, #1236): a new folder's or file's name and a
  numbered create's stem go through `wire_paths::typed_child` (`AppNameBuf::from_typed`, in the volume's alphabet,
  `Operations::namer_of_volume`), a rename's through `RenameTarget::edited_name` (resolved in `rename_managed`,
  `AppNameBuf::from_edit` over the source's own name), so a pasted escape-range character lands as that character, ❌
  never a live escape naming another byte (`app_child` is the door for a name a LISTING spelled). The create keeps that
  typed path, ❌ never the look-alike check's `std::path` one read back, and a respell (`look_alike::spelled_new_path`,
  the bulk plan's `spelled_new`) re-enters its native text through the native door (`look_alike::spelled_new_path_at`,
  `from_native_text` in the host's alphabet): read as app spelling, `x\u{10FEE9}` became `x\xE9`. Pinned by
  `typed_new_name_tests.rs`.
- **A local rename hands the pane its names in app spelling** (`rename.rs::notify_rename_in_listing`, the single and the
  bulk rename): each end's `AppName::wire()`, ❌ never the native name's `to_string_lossy`. The volume's patch re-stats
  the name it's handed, so a lossy spelling (`caf\u{FFFD}.md`) stat'ed another file, found nothing, and left the pane
  stale until the watcher re-read it. Pinned by `rename_listing_patch_tests.rs`.
- **Respelling can land on an exact name.** `place_new_entry` answers `Free(spelled)` when the folder holds the SPELLED
  name byte for byte (`among` treats an exact entry as "no look-alike"); a create or rename then hears the backend's
  `AlreadyExists`. A write that would REPLACE silently instead must ask `look_alike_in` with the ASKED name, which finds
  that entry (compress does).
- **Bulk rename (`rename/bulk/plan.rs`)** respells every destination once, in `start_bulk_rename`, before the plan, the
  run, and the journal see it (non-root volumes only), typed (`plan.rs::spelled_new`, `spelled_new_path`'s answer for an
  app path). `settle_remote_conflicts` then treats a destination held under another spelling like an exact clash: the
  row is `Skipped` (`Ambiguous` too), a listing failure fails it, and a look-alike that is the row's own source is a
  respell. It uses `ListedFolders`, so a batch lists each folder once. Rotation safety: the check only runs for
  destinations no active row vacates (`rows_with_unclaimed_destination`, keyed on `normalize_for_comparison`, which
  folds form on macOS), so a look-alike another row moves away is never a clash and the planner orders the two rows. Off
  macOS that key is exact, the vacating row goes unseen, and the row is refused rather than landing beside the entry it
  waits on. Rotation temporaries are `.cmdr-bulk-rename-<numeric id>-<uuid>`, ASCII, so they have one spelling. Cells:
  `rename/bulk/look_alike_tests.rs`.
- **Compress (`archive_edit/compress.rs::archive_landing`)**: on a remote parent, the exact stored spelling is
  overwritten; else ONE look-alike (either direction) is replaced in place, under its stored spelling, and counts as
  "existed" (not rollbackable, like any overwrite); else the target is a new name, spelled the parent's way. Two or more
  look-alikes are refused as `DestinationExists` before anything is seeded. Replacing is safe because the dialog warned:
  its overwrite warning asks `destination_exists` (`transfer-dest-exists.svelte.ts`), which counts a look-alike via
  `held_in_another_spelling`. Cells: `archive_edit/compress_remote_tests.rs`,
  `apps/desktop/src-tauri/src/commands/file_system/destination_exists_test.rs`.
- **The dialogs' existence probe**
  (`apps/desktop/src-tauri/src/commands/file_system/path_checks.rs::destination_exists`) is the look-alike-aware twin of
  `path_exists`, which stays byte-exact for the panes (a remembered path and the eviction poll then LIST the path, and a
  "yes" for a look-alike would send them to a miss).
- The transfers apply the same rule through `transfer/volume/landing.rs`: `src/transfer/volume/DETAILS.md` § "Look-alike
  names and new-name spelling". Extract lands through the same merge levels. Instant-op cells:
  `look_alike_instant_tests.rs`; Docker: `smb_look_alike_test.rs`, `sftp_look_alike_test.rs`, and
  `webdav_look_alike_test.rs`.
- **Not covered, on purpose**: paste-as-file (`pasted (N).<ext>`, ASCII), rescue names (` (recovered)` off a name the
  landing already spelled; an error path that never overwrites), remote archive-edit temps (`.cmdr-tmp-<uuid>`), and
  undo (it restores an entry's own stored bytes).

### Two files under one listed name (`twin_names.rs`)

A share macOS mounted can list two files under ONE path, and every lookup of it reaches the composed one, whichever row
was picked (`crates/cmdr-fs/DETAILS.md` § "Two Unicode forms of one name"). A delete, move, rename, or copy of the other
row took the wrong file and reported done, and a person tidying up a "duplicate" lost a file (#2229).

- **A picked one is refused, before anything is touched** (`SharesItsName`): delete, trash, copy, move, both renames,
  and compress. There's no way to the right one: macOS composes every lookup, and the share has no path by inode. A
  direct SMB connection reaches both, which the message says.
- **Its mirror at a destination**: a folder holding only the decomposed file answers "free" for the name, so a write
  added a look-alike without asking, and no Overwrite reaches the first. Refused as `NameOutOfReach` (in both
  `WriteOperationError` for a copy, a move, a bulk rename, and an archive's own name, and `MutationError` for a create
  and a rename), ❌ never as `DestinationExists` / `AlreadyExists`: their advice is to try again, and it can't be
  deleted from here. The way on is another name, or a direct connection, which Cmdr offers and ❌ never opens by itself.
- **Told by the folder's listing alone** (`crates/cmdr-local/src/twin_names.rs`): one spelling listed twice. ❌ A `stat`
  can't tell. Costs nothing for an ASCII name or on APFS, else one name-only listing per folder, on the blocking pool. A
  folder that can't be read refuses, since nothing then says which file goes.
- **An undo isn't refused**: it finds the item its operation left through the same lookup and verifies it first.

**Deeper down, the item stays and the operation goes on (`out_of_reach.rs`, #2283).** Refusing a folder of 100,000 files
over one pair in it helps nobody. The rule every engine holds: what no path reaches stays where it is, its folder stays
with it, everything else is done, and the completion names the item and says why (`WriteCompleteEvent::out_of_reach`).

- **A walk hands out each path once.** `cmdr_fs::dir_read`'s `Walk` (the local scans) and `Volume` rows through
  `transfer/volume/unreached_rows.rs` drop a repeated row (`cmdr_fs::listed_once`: a set lookup per non-ASCII name,
  nothing for ASCII) and count it as unreached. A listed file whose own lookup says `NotFound` counts too
  (`listed_once::out_of_reach`), ❌ never as vanished. It has to be proven: the folder lists the name and a second
  lookup still says `NotFound`, and a repeated row repeats when the folder is read again (`still_repeated`). A refusal,
  a folder that doesn't answer, and an item that vanished or came back are each met as everywhere else, ❌ never left
  out as a look-alike. ❗ A new loop over a volume's rows owes `take_out_unreached`: without it a move copied the
  reachable file twice and removed it, and only the listing knew of the other.
- **A staged tree holds none.** What a cross-filesystem move staged is its own copy, so a row of it that no lookup finds
  ends the move (`move_op/local_merge.rs`, `LocalMerge`): left out, its original would be removed though nothing landed.
- **A name taken by one is left out, not written beside.** A landing in a folder that was there before asks
  `UnreachedItems::holds_name` (one memoized listing per folder, none for an ASCII name, confirmed afresh): a merge's
  incoming item stays at its source (the local copy's half: `transfer/copy/unreached_landing.rs`). A folder of that name
  is left out whole and named once.
- **A delete or move never says "done" over what's left.** The folder pass reports `source_removed: false` for the
  folders above an unreached item. A folder that stays for no such reason ends a delete as `FolderStayed`, after
  everything else went (`delete/DETAILS.md`).
- **The counts**: each unreached or left-out item is one of `files_skipped`, and `OutOfReach::skipped_files` says how
  many of those are these, so no wording calls them "already there". `named` holds the first three per reason.
- **A sync leaves the step out** (`synchronize/run_out_of_reach.rs`), since its paths come from an earlier comparison: a
  delete of a shared name (either file could be the paired one), an item only its listing shows (❌ never "already
  gone"), and a copy whose landing is taken. A copy of a shared name takes the file that opens. Its parts share the
  run's list (`state/child.rs`), so the one completion names them all.
- **Compress** packs the reachable file once; into an existing archive too, and a move into one then keeps its
  originals.
- **Picked itself for a copy, a move, or a compress, a lone unreachable item is refused as what it is**
  (`ItemOutOfReach`), ❌ never as missing. Asked only once a start found it missing (`source_entry.rs::refuse_missing`,
  `or_picked_out_of_reach`, `or_missing_out_of_reach` after a preview), so a pick that's there costs nothing.
- **Still not covered**: a rename or a copy into a zip of a lone unreachable item says it isn't there. A delete that
  ends on a folder that stayed for another reason doesn't name the items out of reach (the error event has no field for
  them); its message says only that Cmdr deleted what it could.
- Cells: `twin_names_tests.rs` (each start, over a pretended listing), `deep_twins_tests.rs` and
  `synchronize/look_alike_tests.rs` (each engine, over `cmdr_fs::testing::PlayedTwin`, a folder that really lists it)
  and, hand-run over a real mount, `mounted_twins_test.rs`.

**Decision**: new names Cmdr creates on SMB, SFTP, and WebDAV go out composed (NFC); MTP, ADB, and local volumes keep
the name as given. Names that already exist on the server are never rewritten, an operation on an existing entry (read,
delete, overwrite, merge, same-server move, navigation) uses the exact bytes the server listed, and a download keeps the
server's bytes. **Why**:

- **SMB**: a decomposed name on a share is one that Finder over the kernel mount (which composes on lookup), Windows,
  and Linux clients list and then can't open (`ERR-VETBX`, `crates/cmdr-smb/DETAILS.md` § "SMB names are opaque bytes").
  Apple's own SMB client composes too.
- **SFTP and WebDAV**: the server is usually Linux, which stores a name's bytes as sent, and web servers, PHP, and
  scripts there match bytes. macOS hands out many local names decomposed, so an NFD `café.jpg` uploaded as-is looks
  right in every listing and breaks every link and script that spells it the usual (composed) way.
- **What other tools do** (as surveyed 2026-09-23): Cyberduck NFC-normalizes every local path it sends
  (iterate-ch/cyberduck#5162), FileZilla sends NFC, and Git on macOS precomposes (`core.precomposeUnicode`). OpenSSH
  `sftp`/`scp` and `rsync` send bytes as they are, which is how decomposed names end up on servers.
- **MTP and ADB** never composed, and nothing measured says their clients expect it.

Look-alike detection is what makes composing safe: an incoming composed name finds a decomposed entry the server already
holds as taken, so it's a conflict (or an in-place overwrite), never a second identical-looking entry. Changing a
backend is one `composes_new_names` override.

## Naming the folder that refused a write

`PermissionDenied` carries three things beyond its path and the OS's sentence: the raw `errno`, a `refusal` derived from
it, and `refused_folder`. `WriteOperationError::permission_denied` is the only thing that builds the variant, so
`refusal` can't contradict the errno it came from.

**Why the errno has to travel.** Rust folds `EACCES` and `EPERM` into one `ErrorKind::PermissionDenied`, and they are
opposite advice: `EACCES` is a folder's own permissions, which an administrator could change, and `EPERM` is macOS
itself (SIP, an immutable flag, a privacy protection), where administrator rights change nothing. Sending someone to
chase permissions for the second is a wrong answer they'd act on. `PermissionRefusal` is that distinction as a value,
and it's what `docs/specs/elevated-file-operations.md` decision 12 branches on when the root helper lands.

The errno survives the volume layer too: `VolumeError::PermissionDenied { path, raw_os_error }` carries it from
`VolumeError::from_io_at`, and `map_volume_error` hands it to the constructor, so a volume-routed refusal (a
cross-volume move's source delete hitting a Finder-locked file, cmdr-reports#17) gets the same advice as a local one and
the details block shows the OS's sentence rather than the path twice. A backend that words its own refusals (SMB, and
also ADB, whose errno is the DEVICE's) carries `None`. A path whose scheme names its backend (`refuser_of_path`) takes
its refusal from there, errno or not (`WriteOperationError::refused_by`, so NFS's `EACCES` isn't read as this Mac's
folder permissions): `Phone` and `Server`, whose advice can't mention this Mac, and `ObjectStoreAccount`, where the
key's permissions or a provider that paused the account (a usage cap, a billing hold) answer alike, so its advice names
both. A mounted SMB, AFP, or NFS share has no scheme, so `WriteOperationError::permission_denied` asks
`tcc_paths::mounted_share_refused` (the mount table, with TCC ruled out, the same answer the pane's
`RemotePermissionDenied` gives): it's `Server` too, whatever the errno, and names no folder, or a refused delete sends
someone to Finder's Locked box for a file on a NAS. The rest with no errno stays `Unclassified`.

**Why the folder is PROVED, never inferred.** A `rename(2)` needs write access to both parent folders, a `unlink(2)` to
the one it removes from, and a `create_dir_all` to the deepest ancestor that exists; no errno says which refused. So
`validation::refusing_folder` asks the OS on the refusal path: the entry's parent first (its write bit is what governs
creating, removing, and renaming an entry), walking up past ancestors that don't exist yet, then the entry itself when
it's a folder. `access(W_OK)` evaluates ACLs as well as the mode bits on macOS, so it's the honest question.

❗ `None` when every candidate answers "writable" (an ACL the probe and the write read differently, a race, a read
refusal rather than a write one), and the copy then falls back to its per-operation sentence. ❌ Never fill it in from
the operation's shape: ERR-4TEMD was a same-volume move out of a folder the user's macOS account can't change, and the
copy told them to check the destination, which was fine. They finished the job with `sudo` in Terminal.

❗ **A source that can't be read says so, ❌ never "here".** A native copy call answers one errno for both ends, so
`classify_copy_io_error` opens the source once more after a refusal: when that is refused too, the error names the
source, with `PermissionSide::Source` and no folder. A folder the scan can't list is the source's as well
(`refused_by_the_source`). A copy's and a move's message then name the item it stopped at, as `ReadError`'s does.

**A folder of the person's own needs no administrator.** An `EACCES` from a proved folder that this account owns is
`OwnFolderReadOnly` ("The folder is yours, but it's read-only", and where to turn write access on), as a delete says it
(`delete/unwritable_folders.rs`). A folder behind a link, one on Windows, or a refusal with no folder proved stays
`FolderPermissions`, whose text says "may": there nobody knows whose it is.

The probe runs on the REFUSAL path only, so the happy path pays nothing: at most two `access(2)` calls plus the walk's
stats, on a path the failing syscall just answered for. Backends that word their own refusals (MTP, SMB) carry no errno
and no folder, since nothing there proved one.

## Cmdr-own-write hook (downloads watcher)

Every write-op driver MUST announce its destination BEFORE issuing the syscall. The host's answer registers it with the
downloads watcher's ignore set (`host_wiring/operations/own_writes.rs` → `downloads::note_pending_write_for_cmdr`),
which is what makes the watcher silently suppress events Cmdr itself caused, so the user doesn't see a "Downloaded
foo.bin" toast when they just used Cmdr to copy 100 files into `~/Downloads`.

**Contract:** call `state.scope().host().announce(&dest_path)` (`EngineHost::announce`, the one way engine code reaches
the `OwnWrites` seam, `host/own_writes.rs`) immediately before the write syscall (or the volume-trait equivalent:
`Volume::write_from_stream`, `Volume::create_file`, `Volume::create_directory`, `Volume::rename`, `Volume::delete`).
Once per path per file landing, never per chunk: the seam's `dyn` call sits beside a syscall, which the dispatch rule
allows. The writers that create or rename onto a path take that destination as the returned `Announced`
(`overwrite::stage_and_land_file` and the copy strategies above it, the local move's `rename_onto_free_name` and
`move_resolved_into_place`, and the volume engine's `StagedWrite::begin`, which announces its own temp), so calling one
unannounced doesn't compile. Removals, creates through `Volume::create_*`, the archive mutator's `note_pending` hook,
and rename SOURCES still announce by hand.

Three writes that are easy to miss announce too, each pinned in `own_write_announce_tests.rs`: an overwrite announces
the aside (`<dest>.cmdr-temp-<uuid>`) before renaming the person's original onto it, a Keep-both copy announces each
numbered placeholder before its `O_CREAT|O_EXCL` create (`unique_name::hold_unique_name` takes the host for it), and a
fresh compress announces its zip and temp (`StagedWrite::begin_generated` takes the zip as an `Announced`).

**Locked-in scoping:** the prefix check lives INSIDE the downloads helper (and the underlying
`IgnoreSet::note_pending`). Call sites invoke unconditionally; paths outside the resolved Downloads root silently no-op.
**Don't add `if path.starts_with(downloads_dir)` guards at call sites**: centralizing the scope in the helper keeps it
from drifting across call sites (the downloads watcher's ignore-set design lives in the `downloads` module docs).

**No-op when the watcher is dormant.** If the FDA gate is closed (or the watcher is still arming), no watcher is
installed and the helper is a cheap no-op (one mutex lock and a state check). Production write ops fire freely.

**Renames register both halves.** A rename moves a file out of one location into another. The Cmdr-own-write contract
requires registering both the source path (so a rename-OUT-of-Downloads is also suppressed via the watcher's
rename-from-ignored-source branch) and the destination path (so the rename-arrival event is suppressed). See
`commands/rename.rs::rename_file` and `transfer/move_op/` for the pattern.

**Cross-volume writes that land on a local FS** (MTP→Local, SMB→Local) announce via
`EngineHost::announce_app_on(volume, path)`, which anchors the path on `volume.local_path()`
(`wire_paths::os_key_under`) and skips when the destination isn't a local-FS-backed volume (MTP/SMB/InMemory) — those
paths can't trigger the watcher anyway.

Example placement:

```rust
// In `copy_single_item` (transfer/copy/single_item.rs), just before `copy_file_with_strategy`:
let announced_dest = state.scope().host().announce(&actual_dest);
let outcome = copy_file_with_strategy(state, source, announced_dest, ..)?;
```

See also: `apps/desktop/src-tauri/src/downloads/CLAUDE.md` for the watcher architecture, ignore-set internals, and the
FDA-gated lifecycle. End-to-end safety net for the contract lives in
`downloads::runtime::tests::note_pending_write_for_cmdr_suppresses_watcher_event_end_to_end`. Each write path's exact
announce sequence (which paths, in what order, and whether each existed yet) is pinned in `own_write_announce_tests.rs`,
each cell on an engine of its own whose `OwnWrites` is `host::testing::RecordingOwnWrites`; a new write path gets a cell
there. That the app's answer reaches the downloads hook is pinned beside it, in `host_wiring/operations/own_writes.rs`.

## The engine's host

What the engine needs from the app around it (the runtime, the volumes, the engine-wide events, the per-op sinks, and
the optional seams), what each seam's contract is, and where Cmdr answers it: `src/host/DETAILS.md`.

## The public surface is capped

`index-crate-isolation` holds this crate to 153 root promises, 83 `Operations` methods, one public module (`host`), and
28 public items inside it (`scripts/check/checks/index-crate-isolation-ceilings.go`). The numbers are exactly what the
crate exposes, measured with no headroom, so an addition has to be argued for. Everything counted exists for a named
caller.

Root promises (153), by who needs them:

- **The handle** (3): `Operations`, `OperationsBuilder` (from `Operations::builder`), and `AlreadyClaimed` (a second
  `claim_ledger`'s refusal).
- **What a quit answers** (2): `QuitOutcome` and `QuitAnswer`. The gate is the app's (`quit/`), and the agent tools'
  crate reads its answers, so they sit beside the `OperationSnapshot` they carry.
- **The event sinks** (3): `OperationEventSink` and `ScanPreviewEventSink`, which the app's Tauri sinks implement
  (`host_wiring/operations/sinks.rs`), and `ArmedConflict`, the only thing `emit_conflict` takes.
- **The queue** (7): `OperationSnapshot` and `OperationsChanged` (`operations-changed`'s payload, which the app wraps
  for the wire and the MCP state resource reads), and `PauseOutcome`, `PauseAllOutcome`, `QueueMoveDirection`,
  `QueueMoveOutcome`, and `StartNowOutcome`, the queue controls' typed answers the IPC commands and the MCP `queue` tool
  return.
- **The transfer tree's window** (6): `TransferTreeView`, `TransferTreeViewRequest`, `TransferTreeRow`, `TreeRowKind`,
  `TreeRowState`, and `TransferTreeViewError`, for `get_transfer_tree_view` and `cmdr://state`.
- **Instant mutations** (12): `MutationError` (the typed refusal every instant command returns), the
  reply-within-a-deadline contract the IPC commands answer through (`reply_within`, `reply_or_hand_off`,
  `MUTATION_REPLY_DEADLINE`, `Replied`, `MutationReply`, `MutationSettled`), and rename's batch and validity vocabulary
  (`BulkRenameRow`, `RenameStartError`, `RenameValidityResult`, `RenamesStarted`), which `commands/rename.rs`,
  `multi_rename`, and the agent's suggested renames speak, and `RenameTarget`, `rename_managed`'s destination, whose
  only constructor refuses a `.` or `..` new name on the sender's text (#1229).
- **Pre-flight and undo** (10): `SourceItemInput`, `VolumeScanError`, and `CONFLICT_CHECK_BUDGET` (the engine's conflict
  check), `ScanCostFacts` (the S3 estimate prices a preview's counts), the source binding a reviewed batch supplies
  (`ExpectedSources`, `LocalContent`, `RemoteContent`, `SourceFingerprint`, for the agent's approved ops, and
  `SourceUnread`, why a source gave no fingerprint, so an approval left with nothing says gone or unreadable), and
  `UndoReport` (`undo_operations`' answer).
- **Synchronizing two folders** (6): the plan `start_sync` takes (`SyncRun`, `SyncStep`, `SyncSide`, `SyncDeleteHow`),
  `TargetExpectation` (what a landing held when the plan was reviewed, the target twin of `SourceFingerprint`), and
  `SyncStarted` (the run's id and its parts' ids, for an undo of the whole run). One run is one managed operation over
  two folders, which no existing start can be: several starts would be several queue rows, pauses, and cancels, and
  couldn't order deletes before copies or re-check each item right before it acts (§ "Synchronize").
- **The Change attributes request** (4): `AttributeChangeRequest`, `AttributeFlag`, `AttributeDos`, and
  `AttributesInsideChoice`, the wire twin the app's command and the agents' `change_attributes` both build.
- **A copy's or move's id before its checks** (2): `EarlyTransfer`, what the window hands over (its `begin_copy` and
  `begin_move` are associated fns, so they cost no promise), and `PreparedAs`, how the checks ended (§ "An id before the
  checks").
- **Changing attributes** (2): what `start_change_attributes` takes, `AttributesConfig` (hosts build it from the request
  above, so `AttributesInside` stays unnamed), and the dialog's read before it, `AttributesSummary`
  (`attributes_summary`'s answer, which `get_attributes_summary` passes through; its `BitSummary` too). One recursive,
  journaled operation with its own scan and access-ordered write (`src/attributes/DETAILS.md`); the per-bit change
  itself is `cmdr_fs::metadata::AttributeChange`, so it costs no promise here.
- **Engine-free helpers the IPC edge asks** (9): `trash_routing_for_selection` and its `TrashRoutingAnswer` (F8's
  trash-or-delete question), `trash_dir_for_path`, `move_to_trash_sync` (the bare, unjournaled trash move, for the
  open-with reaper's changed copies, which no undo should list; a second objc trash call app-side would fork the refusal
  classification), `held_in_another_spelling` (`destination_exists`'s look-alike half), `same_local_file` (rename's
  case-only check), `resolve_dest_path` (anchoring a volume-relative destination), `local_move_is_rename` (the Move
  dialog's "does this local move rename?", the same probe `local_move_start` asks, so the dialog and the engine never
  disagree on which moves skip the scan; `src/transfer/DETAILS.md` § "A rename never waits on a preview"), and
  `LandingClash`, the typed answer of `TransferLeaves::check_landings`: the start's per-source name rules, asked AHEAD
  by the agent's proposal so a bad name refuses while the model can still fix the call. The alternative was a second
  copy of the rules app-side, which is how a proposal and the start would come to disagree; the function itself is an
  associated fn on the already-public `TransferLeaves`, so it costs no promise.
- **The wire vocabulary** (53): the payloads, configs, and typed outcomes from `types` that cross IPC unchanged
  (`WriteOperationConfig`, `VolumeCopyConfig`, `WriteOperationError`, the `Write*Event` and `ScanPreview*Event`
  payloads, `ConflictResolution`, `LifecycleStatus`, `OperationStatus`, …). The Locked-items question added three (its
  event, `LockedSourcesAnswer`, and `LockedSourcesAnswerOutcome`), the same shape as the sources-gone question's, and
  the unopenable-archive one four (those three and `AskedAboutArchive`, what its completion says). A move's undated
  originals take two, the person's answer and what became of it (`UndatedOriginalsAnswer`, `UndatedOriginalsOutcome`):
  the question itself is a count on the completion. `MayBeDeletedItems` is what the app's `move_to_trash` command
  returns, and `RenamedItemBack` what the host tells the person when the sweep gave a batch rename's item its name back.
  `KnownSize` (exact, or only a floor) is `WriteConflictEvent`'s two sizes and `OperationIndex::recursive_size`'s
  answer, so the app's index adapter and the MCP state resource name it; a bare `u64` plus a flag would let a reader
  take a partly counted folder's floor for its size, which is how a 40 GB folder read as 12 KB on the replace prompt
  (#528). `TransferLeaves` is the type of both transfer configs' `leaves` field: on the wire it's the single
  `destinationName`, and the per-source map only Rust builds (the agent's approval bridge, and the app's SMB and MTP
  filing cells) needs its constructor named. `HomeFolderAction` is `check_home_folder_guard`'s argument (the home-folder
  guard below). `LinkDoubt` is what `OperationVolumes::connect_share` refuses with. `CompressEncryption` is
  `compress_files`' own argument, beside its config rather than in it: the config is `Debug` and rides retry recipes,
  and this carries a password (its `ArchivePassword` has a redacting `Debug` and no `Serialize`, and is reachable only
  through the field, so it costs no promise). `ipc.rs` registers them; `bindings.ts` is generated from them, so none can
  go private without the frontend losing a type.
- **An agent's write, answered at start** (13): `plan_reversibility`'s vocabulary (`ReversibilityQuery`, `PlannedWrite`,
  `Reversibility`, `ReversibilityUnknown`), the start config that never parks on a person (`StartAnswers`,
  `ClashAnswer`, whose two answers make `Stop` and the Overwrite family unrepresentable, and `AgreedGround`, exactly
  what a person's yes covered), the skip list `write-settled` carries (`SkippedItems`, `SkippedItem`, `SkipCause`,
  `DestinationEntry`), which the path-addressed tools read typed, and `protected_a_move_carries`' answer
  (`CarriedProtected`): the engine owns which moves rename and the walk it repeats after admission, so the tools'
  question names what the engine would refuse (#1993, § "An agent's write: answers at start"), and `LeftBehind`,
  `a_move_leaves_behind`' answer: what a move that copies won't take, and whether the look covered everything (#2276).
- **Extracting a whole archive** (2): `ExtractLanding`, where `start_extract` puts it, and `ArchiveExamination`,
  `examine_archive`'s answer (§ "Extracting a whole archive").
- **Saving an edited file back** (10): what a save takes (`SaveBack`, with `EditEntry` for its journal entry), reports
  (`SaveProgress`), and answers (`StartedSave`, `SaveOutcome` with `SaveLanded` and `SaveRefusal`), `OriginalLook`,
  which the host keeps across restarts, and the undo's `EditUndo` and `EditUndone` (§ "Saving an edited file back").
- **Renaming a Finder tag across files** (2): `TagRenameConfig` and `TagRenameReach` (`src/tag_rename/CLAUDE.md`).
- **Comparing a clash's files** (4): `CompareVolumes` (`WriteConflictEvent::compare_volumes`), `ConflictCompareVerdict`,
  and the two payloads `EngineEvents` takes (`WriteConflictCompareProgressEvent`, `WriteConflictComparedEvent`).
- **What a crash cut off** (1): `InterruptedJob`, the one message at the next start (§ "Telling the person what a crash
  cut off").
- **`host`** (1): the public module below.

`Operations` methods (83), grouped by caller below. The two `testing`-gated ones (`render_live_transfer_dump` and
`route_archive_copy_into`) count apart. Each IPC command, MCP tool, and quit step is a one-line pass-through, so the
verbs read one-to-one:

- **Building and lifecycle**: `builder`, `host` (the MCP rollback takes its sink factory), `operation_log` (the startup
  pin proves the engine journals into the app's log), `claim_ledger`, and the quit gate's `cancel_all_write_operations`,
  `abort_all_write_operations`, and `flush_in_flight_temps`. `take_interrupted_jobs` is the start's one read of what the
  last run never finished.
- **Starting an operation**: `delete_files_start`, `trash_files_start`, `start_volume_copy`, `start_volume_move`,
  `start_volume_compress`, `start_extract`, `start_rename_by_move`, `start_renames`, `start_sync`,
  `start_change_attributes`, `start_tag_rename` with `tag_rename_count` (its dialog's count), `save_back`,
  `save_beside`, and `undo_edit` (§ "Saving an edited file back"), `dispatch_rollback`, `undo_operations`,
  `undo_operations_announced` (the same, telling each reversal's id as it starts), `rollback_gate` (the gate a dispatch
  runs, asked alone so a caller refuses or asks a person before anything is set `rolling_back`: `operations_rollback`'s
  plan), and `trash_single_journaled` (the single-item trash command in `commands/rename.rs`).
- **Instant mutations**: `create_directory_managed`, `create_file_managed`, `create_numbered_file` (macOS paste as
  file), `rename_managed`, `check_rename_validity_impl` (priced app-side into the wire answer), and
  `check_rename_permission_for_volume`.
- **Previews and pre-flight**: `examine_archive` (the extract dialog's look), `start_scan_preview`,
  `cancel_scan_preview`, `get_scan_preview_totals`, `cached_cost_facts`, `find_stream_left_behind` (the transfer
  dialog's word about extra data a FAT stick can't hold: only the engine holds a finished preview's paths, and the look
  ends when an operation takes them), `scan_volume_for_conflicts_within`, the agent bridge's `resolve_source_volume` and
  `unregistered_source_error`, `attributes_summary` (the Change attributes dialog's read of the selection: the volumes,
  routes, and home-folder rule it needs are engine-side; `src/attributes/DETAILS.md`), and `home_folder_guard`: whether
  a delete, move, or rename would be refused for the person's own home folder, asked BEFORE its confirm dialog or the
  rename editor renders (`home_folder.rs`), and `hidden_links_guard`, the same for folders that may be links (§ "Links a
  share hides"). No verb answers that without starting something, and a frontend copy of the rule would drift from what
  MCP meets. And `name_rules_at`: which names a folder's filesystem takes (`name_rules.rs`), the one resolver behind the
  engine's own create and rename refusals, which the rename editor's and New folder's keystroke hints
  (`get_name_rules`), Multi-Rename's preview, and the MCP `multi_rename` tool ask too, so a share's `CON` can't read
  fine in the field and then be refused on Enter. And `plan_reversibility`: whether a write would be fully rollbackable,
  asked before it starts, with `protected_a_move_carries` (what an agent's renaming move would carry whole),
  `a_move_leaves_behind` (what one that copies would leave, information a yes changes nothing about, so it's ❌ not an
  answer of the first), and `move_merges_folders` (whether its folders merge at all) (§ "An agent's write: answers at
  start").
- **The queue and one operation's controls**: `list_operations`, `operation_left_the_list` (an ended operation leaves
  the list a moment after its end is announced: `operations_rollback` waits for it), `latest_operation_progress`,
  `get_operation_status`, `operations_need_volume`, `cancel_operation`, `cancel_write_operation`, `pause_operation`,
  `resume_operation`, `pause_all`, `resume_all`, `move_queued_operation`, `place_queued_operation`,
  `start_queued_operation_now`, `retry_failed_operation`, `dismiss_failed_operations` (one or all), `kept_operation`
  (one that's over: a kept row, or a canceled job's way on), `resolve_write_conflict`, `pending_write_conflict`,
  `retry_conflict_compare`, `continue_without_gone_sources`, `pending_sources_gone`, `answer_locked_sources`,
  `pending_locked_sources`, `answer_unopenable_archive`, `pending_unopenable_archive` (the three parked questions, each
  an answer plus a read for a surface that arrives late), `answer_undated_originals` (what becomes of the originals a
  finished move left for want of a date), and `transfer_trees` (a facade: `view` a window, `release` a settled one's
  kept tree).
- **Busy volumes and the sink adapter**: `busy_volume_ids` (Eject's guard), `register_external_volume_op` /
  `release_external_volume_op` (drag-out's busy volume, macOS), and `retain_failure` (the app's sink adapter keeps a
  failed op on the queue).

An entry point production reaches only from inside the engine (a routed start like `archive_edit_start` or
`copy_between_volumes`, the raw pause gate) stays `pub(crate)`; a server suite or an app-side cell drives it through a
`testing`-gated door that forwards to it (`testing::copy_between_volumes`, or the gated
`Operations::route_archive_copy_into`).

Every public verb that names an operation takes `&OperationId` (or `&[OperationId]`), so a volume id, a preview id, or a
path can't pass for one. The IPC commands and MCP tools wrap the incoming `String` once, so the wire (`bindings.ts`)
still carries plain text. Inside, the control plane holds the type too: the manager's records, line, and guards, the
state registry, a preview's claim, and the scan bridge. So does the progress path below it: the drivers, the status
cache, the probe registry, and the packed-originals store. It becomes text in the event structs, which cross IPC, and an
id read back off an event or a row re-enters through `OperationId::from_wire`. The `bare-operation-id` check fails on a
bare one.

`host` (28 items): the seam traits the app answers (`OperationVolumes`, `EngineEvents`, `OwnWrites`, `OperationIndex`,
`Pacing`, `NameOrder`, `ProtectedEntries`, `KeptOriginals`, and the two event sinks, re-exported there too), their value
types (`Grounds`, `OperationErrorReport`, `AsideAttempt`, `TreeFailure`, `InstantMutationFact` and its `InstantOp` /
`InstantOutcome` / `InstantTarget` tokens, `ExpectedTotals`, `BufferedLeaves`, `Leaf`, `Announced`,
`UnregisteredVolume`, `VolumeAnswer`), `OperationSinkFactory`, and `EngineHost` with the methods a caller reads it
through. The seam files are private; a host names a seam only as `cmdr_operations::host::X`.

`testing` is gated behind the `testing` feature and counts apart: an engine of a cell's own, the fakes it reads back,
the internals the backend suites and the app's routing cells drive, and the Criterion bench's door (`testing::bench`).
It's the host's test surface, never a promise to a shipped build.

## An agent's write: answers at start

#1993's path-addressed tools start writes with no window and nobody to ask, so an agent's start carries every answer up
front, settles with a list of what it left out, and can learn before it starts whether undo covers it. Canonical
analysis: `docs/notes/agent-access/rollbackable-before-start.md`; the plan: `docs/specs/agent-access-tools-plan.md` §
M8a.

- **`StartAnswers`** rides `VolumeCopyConfig` and `WriteOperationConfig` as `answers` (`#[serde(skip)]`: ❌ never on the
  wire, so no dialog sends it; `None` is a person's operation, which asks as always). Its clash answer is `ClashAnswer`
  (`Skip` or `KeepBoth`, the engine's `Rename`): `Stop` and the Overwrite family aren't representable. Every public
  start calls `held_to_its_answers` first, which sets the config's policy from the answer, a shortfall to `Refuse`,
  `ask_finder_to_trash` off, and drops a dialog's `preview_id` (its walk ran without the protected check) and
  `pre_known_conflicts` (each clash is then met, so the skip list names it). The both-local facades carry `answers` into
  the local config (❗ or a local copy forgets it has them).
- **Each question that parks on a person answers itself** off `WriteOperationState::answers` (`src/state/answers.rs`):
  `refused_name::decided_without_asking` skips; `locked_sources::ask` answers `Skip` (❌ never unlocks: that's a
  person's consent) and names every item that stays, system-locked ones too; `queued_sources::plan` carries on without
  the gone sources; `unopenable_archive::may_ask` says no, so the compress stops; each clash resolver passes its
  resolution through `conflict::without_a_person` right before its Stop arm, which only a person's latch could still
  reach. Answered in the state the start built, ❌ never from inside a sink callback.
- **The skip list** (`skip_list.rs`): each place that DECIDES a skip records it with a typed `SkipCause`: a clash that
  resolved to Skip (`conflict::resolve_conflict` and `transfer/volume/conflict.rs`'s wrapper, naming the destination's
  kind and size from facts the resolver already has; a compress's duplicate top name), `protected`, `locked`, `link` (an
  agent's walk that would have to follow one, and any transfer's link whose target is gone, `stream_pipe.rs`),
  `linkToDestination` and `linkUnverifiable` (an Overwrite by a link that kept both, `src/transfer/DETAILS.md` § "A link
  never replaces what it leads to"), `sourceGone`, `nameRefused` (whether a person skipped it, their "Skip all" did, or
  nobody was there to ask), `specialFile`. Capped at `SKIP_LIST_CAP` (100) named, counted past it. A protected folder is
  one entry that says how many files it holds (`SkippedItem::files_inside`), since it stays with all of them.
  `WriteSettledGuard:: reporting_skips` carries it on `write-settled` for a copy, a move, and a fresh compress, with how
  many items a copy or move didn't do, whyever (`SkippedItems::not_done` from `Endings::not_done`: a stopped one's list
  names what it chose to leave, ❌ never what it didn't reach), and what it was never given: an archive's links and a
  batch rename's swaps, which its caller left out (`VolumeCopyConfig::archive_links_left_out`, `swaps_left_out`). None
  of these crosses the wire; every other operation's `skipped` is `None` (it keeps no list), ❌ never a wrong zero. A
  person's copy records too: the field is additive (`null` on the wire when `None`; specta's unified mode can't express
  `skip_serializing_if`).
- **The leave-out hook**: `host::ProtectedEntries`, the app's sensitive rules (`host_wiring::operations::install` takes
  it from `lib.rs`, answered by `cmdr_tools::hosted::content_gate`), two questions per entry, each answering the kinds
  of ground (`host::Grounds`: private, autostart, Cmdr's data): `sits_in` (where it sits) and `lands_in` (where it would
  land). It's asked per LISTED child (a folder before it's entered, a file before it lands; a link judged as the link,
  by name), ❌ never of a selected source (the tools' `ContentGate` refuses those) and ❌ never per chunk: the local
  scan walk (`scan.rs`, which maps each entry to its landing under the destination), the volume merge walk
  (`transfer/volume/merge.rs`, which judges `name.under(join_dir)`), and fresh compression's plan walk
  (`archive_edit/fresh_plan.rs`, source side only). `leaving_out_protected` sets `WriteOperationState::protected` only
  for an operation with answers; every copy's, compress's, and move's start chains it. A move that copies (across
  volumes or filesystems, or a volume whose renames copy) sweeps a ledger, so a left-out child stays in its source
  folder (`created.record_skip`, so nothing reads as "appeared"). On the volume engine the backend's scan ran without
  the check, so the totals hold a left-out folder's files: `merge_left_by_agent.rs::leave_folder_out` counts them (one
  scan, only for such a folder) and credits them as skipped, so the counts add up to the plan. A Cancel ends that scan
  at once, and `COUNT_FOR` bounds it: past it the folder's count is `None`, and `not_done` still has its files, since
  the plan does.
- ❗ **A check nobody can make is no answer** (`protected_check.rs`): the host looks at the entry's real place, so with
  a share gone it says `Grounds::no_answer` or `refused`, ❌ never a kind it might be. Read as "private", it once ended
  a move as done with whole folders left out (#2594). Nothing passes on it, and nothing is called protected for it:
  - The volume walks (`merge_left_by_agent.rs`, `rename_carries.rs`, `fresh_plan.rs`) wait for the share
    (`transfer/volume_outage.rs`) and ask again. A wait that ends without it (Cancel, the budget, a switched-off
    connection, a sign-in, access refused) ends the operation with that reason. `stays_out` asks again off the async
    thread, so a hung mount never holds a Cancel.
  - While an end's connection is down, even a clean answer counts as none: a mount that went away reads as a folder
    nobody made yet, judged by its name alone.
  - The local engine has no share to wait for: its scan (`scan.rs`) and its rename walk (`carried_local`) ask again for
    `PATIENCE` (a sleeping disk needs about ten seconds to spin up), then fail before anything moves. The plan-time
    looks say they couldn't tell (`CarryUnchecked`, `complete: false`).
  - What the name says is enough: a `.ssh` stays out without an answer.

  Pinned by `src/transfer/volume/agent_move_outage_tests.rs`, `unchecked_ground_tests.rs`, and
  `protected_check_tests.rs`.

- **A landing is judged against what the person agreed to** (`WriteOperationState::landing_stays_out`): an entry landing
  in protected or autostart ground stays out unless `StartAnswers::agreed` (an `AgreedGround`, the places and kinds the
  question named) covers that place and every kind there; Cmdr's data always stays out. Only a repository's hooks
  (`Grounds::repo_hooks`) are exempt in a folder this operation made (the merge walk's `level_made_here`, the scan's
  parent check, the rename walk's): a fresh repo keeps its own hooks. Every OS autostart place counts wherever it lands
  (the OS reads `~/.config/systemd/user` by path whether or not `systemd` existed a moment ago), and so does private
  ground, except a carried private entry relocating into a fresh folder in a rename (the same data, already a question).
- **A move that renames walks first** (`carried_protected.rs`): a same-filesystem rename (`move_op/same_fs.rs`) and a
  same-volume rename (`transfer/volume/move_same.rs`) carry folders whole and can't leave a child behind, so after
  admission and before anything moves they walk every folder source with both questions and refuse on the first entry
  the agreed ground doesn't cover (`WriteOperationError::HoldsProtected` where it sits, `LandsProtected` where it would
  land), ❌ never acting partially. A link is a leaf and never entered (a rename carries it as the link); a folder it
  can't list fails closed. `Operations::protected_a_move_carries` runs the same walk for the agent tools' plan,
  collecting every hit (only when `move_shape` says the move renames and no source's `Volume::rename_work` copies, since
  that move leaves them out whatever anyone agreed to), so the question can name them and the yes cover exactly them; A
  RENAME that runs as a move by copy is walked too (`transfer/volume/rename_carries.rs`, sources under their new names):
  leaving `.ssh` out there would split one folder over its old and new names, so the whole call refuses. Its copy leaves
  out what sits in protected ground whatever was agreed, so only an agreed landing counts there. A plain move by copy
  still leaves such entries out and names them. `Operations::move_merges_folders` says whether an agent's move merges
  folders at all (only the per-file move between two non-local volumes does), so the question says what the move does.
  **An agent's trash walks the same way** (`local_trash_start`, before `trashItemAtURL`: it takes a folder whole too),
  with no landing to ask about (`carried_local` takes `destination: None`); `protected_a_move_carries` with no
  destination is its plan-time twin, and `agent_trash_tests.rs` pins both.
- **A move that copies says what it leaves before it starts** (`left_behind.rs`, `Operations::a_move_leaves_behind`,
  #2276): between two volumes or disks, or in a bucket, private entries, links, and landings in protected ground stay
  whoever agrees, so the question names them. It judges with the move's own rules (`AgreedGround::keeps_out`,
  `ProtectedEntries`) and the answers a yes would start it with, so a landing the question asks to let through is ❌
  never named as staying, and a top-level folder its taken name keeps whole isn't walked (the clash line says so). ❗
  Information only: nothing of it reaches the engine. **Bounded** (`WalkLimits`: 10,000 listed entries, 3 s), since a
  person waits and S3 bills each listing: it looks near the top first, and a limit or an unreadable folder answers
  `complete: false`, "more may stay", ❌ never a refusal or a "nothing". Pinned by `left_behind_tests.rs`, which runs
  the real move and compares.
- **No link inside an agent's tree is dereferenced, on any backend** (`merge.rs`, per entry): once the entry's
  `link_target` is known, a link with none (a source that can't read targets: SMB, NFS, ADB, git, archives; a
  destination whose proof fails or that holds none; a copy inside one volume; every move, which carries no links) stays
  at the source, counted `SkipCause::Link`. It's decided from the ENTRY's own type, ❌ never from a volume capability.
  Where listings hide links (`BackendKind::listings_mark_links` false: Samba lists a link as what it points to), each
  level's entries, files included, are asked by their own stat first (`hidden_links::mark_every_hidden_link`, one
  `entry_kind` per entry there, none elsewhere). Some links a Samba names to nobody: an accepted limit
  (`docs/threat-model.md` § "8. Cloud AI providers and prompt injection"). The native engines never follow one: the scan
  treats a link as a leaf, and the copy lands it as a link or leaves it out, counted `SkipCause::Link`, on a drive that
  holds none.
- **A folder meeting a folder, on a move, is skipped when the start's answers say so**
  (`StartAnswers::skips_folder_merges`, default true; ❌ never inferred from the answers existing, so a windowless
  operation that isn't an agent's says false and merges as a person's does; a batch rename skips too, by a rule of its
  own, § "Renames that run as moves"; `ReversibilityQuery` carries the same bit, and `verdict_for` reads a person's Skip
  over a merge as `DirectoryMerge`. A person's move has no answers and merges as it always did, pinned by
  `move_journal_tests.rs` and `rename_merge_tests.rs`). It's the clash it is: the skip list names the source with a
  `folder` destination, the source stays, and nothing journals a merge. One check per engine, where each used to merge:
  `same_fs.rs` (right after the rename refused), `transfer/volume/move_same_item.rs` (at the item itself, so a folder
  born after the resolver's look skips too), `transfer/volume/move_cross.rs` (the same closure check, and once before
  the scan, only when both ends are one volume: a move whose renames copy, an object store's), and `cross_fs.rs`'
  phase 3. The per-leaf move between two volumes still merges its folders' files (a copy's rows, rollbackable).
- **`requires_rollbackable`** makes every act that would end the undo a refusal BEFORE it's made (invariant 9 of
  `docs/specs/agent-access-tools-plan.md`). Phase 3 of a staged move (`cross_fs.rs`) meets a clash born after the check:
  it leaves the source out (`leave_staged_source`: the staged copy goes, Phase 4 keeps the original) and TAKES BACK the
  rows phase 2 journaled for it (`journal::retract_sources`, `cmdr-operation-log` DETAILS § "A staged write records
  where the file will LIVE"), so a Skip stays rollbackable (a retraction that took zero rows for a source phase 2 staged
  a file for matched nothing, so it counts as unconfirmed); a kept-both clash is skipped, not renamed aside (phase 2's
  rows can't follow the new name). If the log can't confirm the retraction, the op is noted `StagedConflictResolved` as
  ever. A swap over an original (`staged_write_landing::land`, `ReplacesOriginal`) and a remote zip edit
  (`archive_edit/remote.rs`, before the pull) stop with `DestinationExists`: no policy an answered start can carry
  reaches either, so they're guards. Without the flag an answered op does what a person's would (except a clash, which
  it skips or keeps both, and a folder merge, per its bit) and notes what it couldn't undo. Two more guards sit at the
  start, before any byte: `routing.rs` refuses a copy or move into or out of an archive
  (`refuse_zip_edit_when_rollbackable`), and `archive_edit/compress.rs` refuses a compress onto an archive that appeared
  after the check (it would replace it); both answer `DestinationExists`. Local archive edits (rename, delete, new
  folder) take no answers, so none can carry the flag. Left alone on purpose: `journal.rs`' `TrashLocationUnknown`
  (Linux only, known after the act; `plan_reversibility` answers `Unknown`, so a flagged op never trashes there) and a
  forced rename (`rename.rs`, an instant op with no answers; the tools never force, and the preflight says
  `Not(Overwrote)`, #2100).
- **`plan_reversibility`** (`reversibility.rs`): `FullyRollbackable`, `Not(reason)`, or `Unknown(why)`, from routing (an
  archive on either end, or a move out of one, is `ZipEditUnsupported`), the engine a move would run on (one volume or
  one local filesystem renames: a top-level folder meeting a folder is `DirectoryMerge` unless the query's
  `skips_folder_merges` bit is set (an agent's), when it's skipped, so rollbackable, under Skip or KeepBoth; a local
  move across filesystems stages: any top-level collision is rollbackable under Skip (the rows are taken back) and
  `StagedConflictResolved` under KeepBoth; two non-local volumes copy and delete per file, like a copy), the policy (the
  Overwrite family and `Stop` are `Overwrote` on any collision), the conflict pre-flight (read only where the verdict
  depends on it, on its budget, with an unread source assumed a folder, which can only add a merge), `has_trash` plus
  the trash platform seam's `REPORTS_WHERE_IT_LANDS` (Linux: `Unknown(trashLocationUnreported)`), and a compress's
  positive existence probe (`ArchiveOverwrite`). A forced rename is `Not(Overwrote)`, whatever its journal row says
  today (#2100). Create and tag are rollbackable, a create inside an archive excepted. ❌ Not `RollbackSupport` (cancel
  only).

Pinned by `start_answers_tests.rs` (both engines, end to end), `reversibility_tests.rs` (the note's table),
`src/types/start_answers_tests.rs`, `skip_list.rs`, and the answered cells in `refused_name_tests.rs`,
`locked_sources_tests.rs`, `queued_sources_tests.rs`, and `src/archive_edit/fresh_plan_protected_tests.rs`.

## Events emitted

- **`write-progress`**: Every ~200 ms during copy/move/delete/trash
- **`write-conflict`**: Stop mode hit a conflicting destination file. `compare_volumes` and `comparing` say what it
  offers for two plain files (§ "Comparing a clash's files").
- **`write-conflict-compare-progress`** / **`write-conflict-compared`**: how far comparing the pending clash's files has
  got, and what it found (§ "Comparing a clash's files").
- **`write-complete`**: Operation finished successfully. A cross-volume copy or move also carries `metadata_left_behind`
  when the destination couldn't keep something a source item had (`metadata_losses.rs`), and a local copy carries
  `durability_unconfirmed` when its closing flush couldn't confirm the files are on the disk (`src/transfer/DETAILS.md`
  § "Durability"). A move that left Locked items in place carries `locked_kept` (§ "Moving Locked items"). A copy or
  move counts what it left out per typed reason in `skip_reasons` (`LinkNotHeld` and `NameRefused`, plus
  `LinkToDestination` and `UnverifiablePrecondition` for a link that kept both sides, `Locked`, `LinkLoop`, and
  `AlsoPicked`; on volumes also `NoContent` and `BrokenLink`), and a synchronize run does for every reason it has (§
  "Synchronize"); the rest of a copy's or move's `files_skipped` met a clash. ❌ Never word `files_skipped` alone as
  "already existed".
- **`write-cancelled`**: Operation cancelled. Carries `rollback: CancelRollback` — the three-state outcome
  (`notRolledBack` / `rolledBack` / `partiallyRolledBack`), how many items the reversal undid, and what it left behind
  grouped by `SkipReason`.
- **`write-error`**: Operation could not complete. Carries only `error: WriteOperationError` (typed, word-free); no
  rendered prose crosses IPC. The FE renders the title/explanation/suggestion + category from this typed error via
  `transfer-error-messages.ts` in `TransferErrorDialog` and applies category-based colors.
- **`write-settled`**: Emitted once per op after the spawned background task fully returns. See
  [Settle contract](#settle-contract).
- **`volumes-busy-changed`**: The set of volume IDs with an in-flight op changed (an op started or finished). Payload is
  `string[]`. See [Busy-volumes set](#busy-volumes-set).
- **`operations-changed`**: The operation registry's membership or lifecycle status changed. Thin snapshot
  (`{ operations: OperationSnapshot[] }`), NOT 200 ms progress. See [Operation manager](#operation-manager).
- **`write-locked-sources`**: A move found Locked items in what it moves and waits for an answer before any byte moves.
  See [Moving Locked items](#moving-locked-items).
- **`write-unopenable-archive`**: A person's compress would make an archive Cmdr couldn't open, and waits for an answer
  before it packs anything. `src/archive_edit/DETAILS.md` § "An archive Cmdr couldn't open".
- **`write-source-items-done`**: Top-level source items are finished with, and how (for gradual deselection and the
  search-snapshot purge). Every engine emits one `source_item_done` per item (`OperationEventSink`), the volume ones
  included; the app's sink sends them a frame's worth per event (`apps/desktop/src-tauri/src/host_wiring/DETAILS.md` §
  "Batched per-item events"). See [Per-source outcomes](#per-source-outcomes).
- **`scan-preview-progress`**: During `start_scan_preview`
- **`scan-preview-complete`**: Preview scan finished
- **`scan-preview-error`**: Preview scan failed
- **`scan-preview-cancelled`**: Preview scan cancelled

### One answer to "is this still the same file?"

`src/removal/stamp.rs`: a `Stamp` is how a file looked, by its own `lstat` on a local disk or by its volume's row, and
`Stamp::compare` holds it to how it looks now. Three answers (`StillThe`):

- **`Same`**: every field agrees, and there's a size and a date for a save to show in.
- **`Changed`**: a field differs, or one look has a field that the other lacks.
- **`CantTell`**: nothing differs, but the size or the date is missing. Two missing dates are equal and say nothing. ❗
  It keeps the file, unless the caller writes down beside the call why it may go.

Epoch 0 on a server's row is a missing date. On a local disk's it's a date, and so is none at all, which there means
before 1970 (`Stamp::of_source`). A link needs no size: a local disk gives it none, and it holds nothing but where it
leads. A missing node number is none of this: most servers have none, so it only counts when one look has it.
`compare_with_a_stat` allows for a stat that has none where the listing did (SMB).

**A phone's number for a file counts only on the connection that gave it** (`Stamp::numbered`,
`src/removal/same_connection.rs`): another file of the same size and date has another one, but every connection numbers
the files anew, and another device can come up under the same volume id. A look kept past its operation (a compress's
originals) is compared with the number while `SameConnection::still_serves`, and by size and date alone after that. ❌
Never by the number on both sides of a replug: every untouched file would read as changed.

A local row gives a file's inode only while the file has several names. So once a move has deleted the others, the last
one's row has lost it, and `Stamp::of_source_since` asks the disk which file is there. ❌ Never let the missing inode
pass by itself: a save by rename takes it away too.

`Stamp::shows_a_save_after` is a second question: whether the date is old enough that a later save can't land on the
same step of the clock. A compress asks it, for its delete may come hours later.

**On a share the OS mounted, a file is opened right before each look** (`src/mounted_dates.rs`, #2538). macOS shows a
file saved through its own mount with a date it made up, and swaps it for the server's at the next open (10 to 110 ms
off), so the copy's own open made an untouched file look saved. A save of the same length doesn't show at all until
then, or for about three seconds, so a last look by `lstat` alone could delete it. Opening is enough, without a read,
and the date then stays. A direct connection (SMB included) always says the server's own dates.

- **Decision/Why open before the read, ❌ not take the date from after it**: between two looks around a read, a save of
  the same length in place and macOS's correction are the same change (another date, the same size and file number), so
  whatever forgives one loses the other. With the look between the open and the read, nothing has to be forgiven: a save
  before the look is in the bytes, and one after it shows.
- A file that won't open at the last look stays, as unproven: a save may be hiding.
- **A mount is whatever isn't a known local disk** (`cmdr_local::filesystem_kind::path_is_on_network_mount`, links on
  the way followed): SMB, NFS, WebDAV, and FUSE, a cloud drive's own mount included. ❌ Not a USB stick, a disk image,
  or a File Provider folder (iCloud Drive, Dropbox): those are on a local disk, so nothing online-only is opened there.
- Only a plain file is opened, ❌ never a pipe, a device, or a link.
- **What it can't see**: an app on this Mac that saved and still holds the file open (macOS shows that date up to three
  seconds later, whoever opens or syncs the file), and a save on the server itself in the last three seconds, which even
  a read doesn't show. Another SMB client's save shows at the open.
- (All verified on macOS 27.2, `smbfs` over the Samba fixture, `lstat` around each step, 2026-12-26.) Pinned by
  `mounted_dates_tests.rs` and each engine's own cells over a played mount, and over a real one by the hand-run
  `mounted_dates_mount_test.rs`.

Who asks, and what "can't tell" means there:

- **A compress's originals** (`packed_originals.rs`): the file stays, as unproven.
- **A move between volumes, or into a zip** (`src/transfer/volume/source_sweep.rs`): the original stays, as unproven.
- **A move between local drives** (`src/transfer/move_op/source_sweep.rs`): the same.
- **A Cancel taking back a copy that something held** (`src/transfer/volume/held_file.rs`): the copy stays
  (`UnverifiablePrecondition`), since whoever held it may have saved it. A copy nothing held goes by its size.

Who has a comparison of their own, and why:

- **A Cancel's ledger** (`WrittenIdentity`): it has no date on purpose (`src/transfer/DETAILS.md` § "What the in-flight
  ledgers record"), so a stamp could never say `Same` there.
- **The history's undo** (`verify_snapshot`, `FileLook`): it lives in `cmdr-operation-log`, below this crate, and its
  looks are stored. A gap keeps the file there too.
- **What a person reviewed** (`TargetExpectation`, `SourceFingerprint`): a size or date the review didn't have isn't
  compared, or a phone without dates could take no synchronize at all.
- **The zip a remote edit swaps** (`src/transfer/original_look.rs`): a size or a date is enough, and with neither the
  zip there stays. A server without dates could take no zip edit otherwise.

### One ending per item

Every engine says how each item ended once, and nobody counts beside it (#2528). `endings.rs` holds both halves:
`ItemEnding` (landed, and whether its original stayed; in place already; left out, and why; out of reach; removed) and
`Endings`, the record on `WriteOperationState` that sums them. `Endings::completion` makes the completion event's
counts, reasons, and top-level tally, `Endings::landed` and `removed` what a stopped one says it did, and
`Endings::header` the history's three totals. ❌ Never from the progress status: it moves on throttled frames, and shows
a staged move files that never arrive.

- **A skip has to name its reason to compile.** `LeftOut::AlreadyThere` is the clash, the one reason the event leaves
  out of `skip_reasons` (the frontend words the rest of `files_skipped` as "already existed"); anything else is
  `LeftOut::Because(SkipReason)`. A step deep in an engine answers a `NotLanded`, which its caller settles with the
  bytes. A clash that a synchronize's review holds back has the target binding's reason (`transfer/volume/conflict.rs`),
  and what an agent's transfer may not take has its own two (`Protected`, `LinkNotFollowed`).
- **Totals only.** 200,000 files are a few counters; which files they were is the journal's and the skip list's.
- **Units are the engine's own**: files for a copy and a staged move, picked items (plus one per skip inside a merge)
  for a rename move. `Endings::plan` says how many there are, in the same unit. A folder a rename move couldn't take
  whole counts as the items of it that moved: one that was merging when the move stopped (`merge_broke_off`), and one
  that something in it kept.
- **A folder that something in it kept isn't one that moved** (`TopLevelSkipped::folders_kept`): part of it landed, and
  it still stands, for a reason of its own (a link the destination can't hold, a Locked file). A clash doesn't count:
  "skipped N" says it.
- **A stopped operation's history counts what landed**, less what its own rollback took back (`taken_back`), ❌ never
  what it skipped or found in place already (`ItemEnding::InPlace`). For a move that copies first, ❌ nor what landed
  and still stands in its old place (`Endings::only_went`, `moved`): "Moved 300 items, then canceled" stood over a move
  that had taken 30 (#2570). Its message, its history, and an agent's `filesDone` say that one number. `took_effect`
  keeps counting every landed copy, since those are there. **The undo reads the journal's rows, ❌ never these counts**,
  and a move between two local disks has a row for every file that landed: stopped partway, History's button counts more
  than it moved, and the undo leaves alone each file whose original still stands. Between volumes only what went has a
  row (`transfer/volume/held_sweeps.rs::journal_what_went`). A finished one counts what it did, the number its message
  says, with what it left out apart (`HeaderCounts::items_skipped`), and 0 when it changed nothing (all left out, or as
  asked already), since the history says that beside the count. A rollback that comes after the last item ends as
  canceled too, on every engine.
- **A delete counts files.** One that only took empty folders counts those (`folders_removed`), or it would say 0.
- **Whether History offers an undo comes from here too**: `Endings::took_effect` goes to the journal beside the header's
  counts, which holds it against the rows (`crates/cmdr-operation-log/DETAILS.md` § "The decisions the capture layer
  owns"). So an item that needed nothing is `InPlace`, ❌ not landed: a Change attributes run where every item was right
  already has nothing to undo.
- **What no item's ending can say goes in as `Endings::something_unaccounted`**: an original that's still under another
  name, new bytes kept under one, a call whose reply never came (`transfer/cut_off_call.rs`, a batch rename on a drive
  that left, a delete by `Endings::delete_unanswered`, which a stopped one's event counts), a failure that says so
  itself (`WriteOperationError::may_leave_a_change_untold`). No count or message hears of it. It counts as one more in
  `took_effect`, so with no row to undo the history says that its record isn't complete, ❌ never "This operation didn't
  change anything" beside a file under a ` (recovered)` name.
- **A staged move settles after Phase 3**, when each file is where it stays. Before that, a stop landed nothing.

A driver that runs as one step of a compound operation speaks for that call alone: a synchronize part's state starts its
record over for each (`Endings::start_over`), a move out of a zip passes on its extract's completion
(`Endings::said_by`), and a remote source's pull into a zip records nothing and hands back what it left out
(`pull_path_to_local`). **A new engine**:

1. `state.endings.plan(items, bytes)` once it knows its totals (`plan_removal` for one that takes items away).
2. `state.settle(ending, items)` where an item ends (it keeps the out-of-reach count in step), and
   `state.endings.sources_left_out` for picked items that landed nothing.
3. Emit `WriteCompleteEvent { what only it knows, ..state.endings.completion(id, kind) }`.
4. Finalize with `journal::finalize_op_recorded`. An operation of one item with no engine state (a rename, a new file or
   folder, a single trash) says its ending to `journal::finalize_one_item` instead.

Pinned by `src/transfer/endings_tests.rs`, `src/transfer/volume/endings_tests.rs`, `src/delete/endings_tests.rs`,
`src/archive_edit/endings_tests.rs`, and `src/finished_header_tests.rs`.

**MCP consumer note**: the MCP server records each op's terminal outcome into a bounded ring (`ui_state::terminal_ops`)
at the `TauriEventSink` emit sites for `write-complete` / `write-cancelled` / `write-error`, so its
`await operation_complete` and `operation_status` can report a settled op's status (the ring's change signal, bumped on
each settle, park, and `operations-changed`, and on the progress of an operation somebody follows, lets
`operation_status` wait without polling). It has to tap these terminal events specifically: `operations-changed` fires
AFTER removal-on-terminal, so a completed or cancelled op leaves the snapshot entirely. A FAILED op is the one exception
— it stays on the snapshot as a retained row (see [Retained failures](#retained-failures)) — but the ring still owns
`Completed` / `Cancelled`. See `crates/cmdr-ui-state/DETAILS.md` § State stores.

## Operation manager

The full model and the why behind each decision are captured in this section. Design history is in git (former
`docs/specs/2026-06-21-transfer-queue-pause-plan.md`).

`manager.rs` is the single coordinator every write op flows through. It exists because there were FIVE independent spawn
paths (`start_write_operation` for local copy/move/trash + local delete; the volume-delete branch in
`delete_files_start`; `copy_between_volumes`; `move_between_volumes`; `move_within_same_volume`), each hand-rolling its
own `tokio::spawn` + state-insert + status-register + `WriteSettledGuard`, and an op always spawned immediately. The
manager unifies them behind `spawn_managed(descriptor, state, deferred)` and adds a registry with real lifecycle states
plus **lane-based admission** that can serialize ops which would thrash a shared device.

### Lanes and `Volume::lane_key()`

Each op touches the [`LaneKey`](../../apps/desktop/src-tauri/src/file_system/volume/CLAUDE.md)s of its source and
destination volumes (same-volume ops touch one). Lane keys come from `Volume::lane_key()` (in `volume/mod.rs`), NEVER
from parsing a `volume_id` string. Per backend: `LocalPosixVolume` → the volume root (the trait default; each local
mount is its own `LocalPosixVolume`, so the root IS the mount root); `MtpVolume` → `device_id` (one USB pipe per device,
so every storage on a device shares its lane); `SmbVolume` → its `volume_id` (already
`smb_volume_id(server, port, share)` — server+share granularity); `InMemoryVolume` → a `with_lane_key(key)` builder,
defaulting to root so the ~169 existing `new(...)` sites are untouched and tests opt into same-lane vs different-lane.

The both-local branches of `copy_between_volumes` / `move_between_volumes` compute the two lane keys from the live
volume handles and pass them into `copy_files_start` / `local_move_start` as `Some(lanes)`. The test-only
`move_files_start` (`local_move_entry.rs`) passes `None`, so the entry point derives a lane from `volume_ids`
(`local_lanes`): empty → the `root` lane, else one lane per id; a boot-disk move (the window's, through
`start_volume_move`) takes the volume's live lane AND `root`, so it waits for copies and for local deletes and trashes,
which don't wait for each other. This is a faithful proxy for `lane_key()` on the path where no `Volume` handle is
threaded through — it uses each id as an opaque whole, with no substring parsing.

### Admission — global FIFO, atomic multi-lane reservation

The manager keeps one ordered queue (`order`) plus a `lane_use` table (lane → in-use count; budget 1 per lane in v1, a
lane is free iff its count is 0; a `HashMap` not a set so v2 budgets > 1 reshape nothing). An admission pass walks
pending ops front to back (registration order unless the user reordered the line, § "Reordering the line") and admits
the first whose EVERY lane is free, reserving all its slots atomically, flipping it to Running, registering its volumes
busy, and spawning its deferred start. It loops so one pass can admit several disjoint-lane ops. A two-lane op can't
starve behind churn on a single lane — there are no per-lane queues, so the multi-lane op is always considered at its
FIFO position against the whole lane table.

### An id before the checks (`manager/preparing.rs`, `routing/early.rs`)

A copy or move reserves its id first and runs its whole route under it, so the person sees it, and can cancel it, while
the checks still read the selection (#1975; at 200,000 files they take about half a second).

- **❗ No check moved.** The route is the one it always was, and it asks everything. A few cheap questions are asked
  once more ahead of it, for the window's sake. So a new check goes into the route, and is safe there by itself.
- **The reservation** is a record on the list: `Running` (it works for the person and waits for nobody), no lane, no
  busy volume, no state in the registry, and no deferred start. It only reads, so an eject may go ahead, as before.
- **`spawn_managed` hands over**: the route's descriptor, state, and start take the reservation's place, id and position
  in line included, and it's admitted like any other, waiting its turn if it has to. The six spawns a route can end in
  take their id from `Operations::starting_id`: a handle that speaks for one start carries the reserved one, and gives
  it out only while it's reserved.
- **A Cancel in between** (`cancel_if_preparing`, asked first by `cancel_write_operation`, and by the quit's stops) ends
  it on the spot, whichever Cancel it was: `write-cancelled` with nothing done, off the list, `write-settled`. The route
  may still be running; `spawn_managed` finds its id in `canceled_starts` and drops the start. No history row, and a cut
  stays a cut. The rest of a stopped job is that job's again (§ "The rest after a Cancel or a missing right").
- **A Cancel right as the checks end** (`cancel_before_it_runs`) asks "being checked?" before "waiting?", the order an
  operation goes through them, so it always finds one that hasn't run and takes it off the list. ❌ The other way
  around, the row would wait for its lane only to stop. One dropped while it waits is broadcast as `Queued` first: the
  progress dialog closes on a row that left the list only if it had seen it wait, since no `write-cancelled` comes then.
- **A Pause in between** holds: it starts `Paused`, with its lanes. Resume works while it's being checked and while it
  waits.

Two doors:

- **The window's, `EarlyTransfer::begin_copy` / `begin_move`**: answers with the id, and reads the list and checks it on
  the host's runtime. The caller hands over the first few sources, the count, and `with_id`: it hears the id before the
  row is out, takes what the operation has to hold from then on (a pasted cut), and answers how to read the rest.
  - **Refused before the id**, so the dialog hears it as the start's answer: a volume that's gone, a destination that
    isn't there, takes no writes, or can't be told, a move out of a snapshot, a filter on a move, a bad path among the
    first few.
  - **Refused as the operation's own ending** (`write-error`, then `write-settled`; no history row): the home folder,
    several volumes, links a share hides, two files under one listed name, an archive onto itself, names picked for a
    route that can't give them, a bad path further on. The progress dialog shows both kinds in the same error dialog. A
    kept row of one has no Retry: nothing of it is known to go on from.
  - A folder into itself, a link that leads back into it, a missing source, and a destination that can't be written were
    the running operation's before too (§ "One read of each source").
  - **With `VolumeCopyConfig::answers_after_checks`** it's the same start, its row and its Cancel included, but the
    command answers once the checks end, so every refusal is typed and nothing is emitted. The frontend sets it for a
    start no dialog shows (F2 in the setup dialog) and one an agent waits for: they'd hear "started" and then nothing. A
    job the person sends to the background while it's being checked has answered already: a refusal is its failed row
    and toast.
  - It says `Preparing`, 0 of all of them, right after the row is out. ❌ No count of its own while the route runs: the
    pass that follows counts the same items, and a number that falls back to zero is a lie.
- **Everyone else's, `start_volume_copy` / `start_volume_move`** (an agent, the shell's `cmdr move`, an approved
  suggestion, a Retry): waits for the checks, so a refusal comes back typed to whoever asked, and nothing is emitted.
  The row is on the list meanwhile. One canceled there answers as started: it ended as canceled.

`Reserved` frees the reservation however the checks end, a panic or a dropped caller included. Pinned by
`routing/early_tests.rs` (each refusal through both doors, nothing touched) and `manager/tests/preparing.rs`.

### Reordering the line (`move_queued` / `place_queued`)

The user can move a WAITING op one place earlier or later (the queue window's ⌥↑ / ⌥↓,
`move_queued_operation(id, direction)`), or drag it straight to a place (`place_queued_operation(id, position)`, 1-based
among waiting ops, clamped to the line). Both go through one `reorder` in `manager/reorder.rs`. `order` is then
admission order rather than strictly registration order.

- **Only waiting ops move, and only among each other.** The waiting ops are rewritten into the `order` slots waiting ops
  already hold, so a running or paused op between them keeps its slot. Its slot decides nothing anyway: it already holds
  its lanes. A step trades places with the nearest waiting op on that side; a placement shifts the waiting ops in
  between by one. A running, paused, settled, or unknown id answers `NotQueued` and changes nothing.
- **It answers with the new place** (`QueueMoveOutcome::Moved { position, waiting }`; `AtEdge` for a step off the front
  or back; `Unchanged` for a placement where it already is), counted among waiting ops, 1-based. The window announces
  that answer, so a screen reader hears where the op really is. Only `Moved` broadcasts.
- **No admission pass.** Every pass leaves no admittable waiting op behind, and a reorder frees no lane, so the pass
  would admit nobody. What a reorder changes is who goes FIRST when a lane frees, which is the whole feature
  (`manager::tests::reorder::the_op_moved_to_the_front_is_the_one_admitted_next`).
- **A new way to reorder is a new `Target` in `reorder.rs`**, ❌ not a second ordering mechanism.
- Tests run on an engine they own (`TestOperations`): "the nearest waiting op" is a question about the WHOLE line, which
  only a line no other test queues on answers.

### Starting one now (`start_queued_now`)

A person can start a WAITING op past the lane rule (the queue window's "Start now", N,
`start_queued_operation_now(id, confirmed)`): it runs beside whatever runs or is paused on its drives, as many of them
as asked for. Nothing else is paused or canceled. `src/manager/start_now.rs`.

- **It reserves its lanes like any admitted op**, so a lane's count passes 1 and stays above 0 until its LAST holder
  settles. ❗ That's what keeps the next in line waiting when only the started one ends, and when only the first one
  ends
  (`manager::tests::start_now::{a_third_op_does_not_start_when_the_one_started_now_ends, a_third_op_waits_for_the_one_started_now_too}`).
  No admission pass, since a start frees nothing, but one that an eject sends back in line: it held its lanes for a
  moment, and a pass that ran right then passed over whoever needs one.
- **The line keeps its order**: the started op keeps its slot, like one admitted from it.
- **Nothing starts under an eject**, asked for or not: `DriveEjecting`, through the same second look after the busy mark
  that admission takes (`launch`, shared by both).
- **It waited, so it looks at its sources again** (`queued_sources.rs`), like any op that left the line.
- **In the log it's a running operation**, with nothing about how it started; after a restart there's nothing to undo.

**Order can matter for files, so it asks first.** Each descriptor carries a `Footprint` (`src/manager/footprint.rs`):
what the op reads, whether it changes that, where it writes, and the names it lands there. Unconfirmed, a start answers
`SharesFiles` and changes nothing when the op depends on its order with an unfinished one ahead of it (running, paused,
or waiting in front): one writes where the other reads, both land one name or one lands inside what the other does, or
one changes what the other reads. The caller asks a person and sends it again `confirmed`; the MCP `queue` tool never
confirms.

- **Different names into one folder don't ask**: that's what the button is mostly for (a small copy past a big one), and
  a landing refuses a taken name anyway. A chosen name counts (`TransferLeaves`, a rename that runs as a move), ❌ never
  the source's own. Nor do two that only read the same files.
- **A move out of a zip changes the whole zip**, ❌ not the entries it takes: it rewrites the archive, and two rewrites
  of one zip end with the later one refused (`ArchiveChangedMeanwhile`).
- **An undo can't tell** (`Footprint::unknown`: its places are in its journal rows), so it answers `MayShareFiles`, and
  so does anything that would start beside one. Same question, other words. Not an edit's undo, which knows its one
  file. A drive whose root changed between the two (a share opened directly, then mounted) can't tell either: one place
  has two spellings.
- ❗ **Two that rewrite one file never run side by side**, ❌ not even `confirmed`: both landing at the same instant
  could lose one's change, and the second gains nothing. `RewritesSameFile`, before any question, while the other runs
  or is paused. It counts whatever puts a new version of a file in place, made from the one there
  (`Footprint::rewriting`):
  - for an archive, an edit in it (delete, rename, new folder or file), a copy or move into it, a move out of it, a
    compress over it, and a save of a file in it (with that edit's undo);
  - for a file edited in the person's own app, a save back, a copy saved beside it, and the edit's undo. One lane keeps
    these apart in line, and "Start now" skips lanes, so `save_back.rs::turn_at_edited_file` hands out the lane and the
    footprint together (§ "A save's lane").

  A copy out only reads, so it asks like anything else, and so does a copy over the file or a delete of it. One that
  still waits ahead rewrites nothing yet, so that's the question about order. No other undo counts: none of these can be
  undone (`ZipEditUnsupported`, `ArchiveOverwrite`), and undoing a compress deletes the archive it made. It's asked
  under the lock that admits, since it's two short texts per op. A share spelled by its mount in one and by its address
  in the other is one archive here; one reached through a link, or by two servers' names, isn't seen.

- **In line, only the lanes keep two such ops apart**: every road into an archive reserves its drive's `lane_key()`, and
  an edit in it the `zip_lane` too (a save reserves that one alone), and a lane holds one op. An archive two registered
  volumes reach (a cloud drive's folder, also reached through the boot disk; a share mounted and opened directly; one
  server over two protocols) has two lanes, so there both can start by themselves. The landing's look at the archive
  (`ArchiveChangedMeanwhile`) is what guards that case.
- ❗ **Every op ahead is compared before the lock that admits**: the comparison runs outside it, and meanwhile one can
  move ahead, start from behind, or settle for another file (`now_goes_to`). What wasn't compared goes round again, or
  an agent would start what a person has to decide.

- **Text only, no I/O**: case and Unicode form fold, a link that leads into the other's folder isn't seen. The compare
  costs both lists' length, ❌ never their product, and runs outside the manager's lock and off the main thread.
- **An instant op is `Footprint::nothing`**: it never waits, and it's over before anyone answers.
- **A new spawn path states its footprint** (a struct literal), as it states its rollback verdict.

**Two ops on one drive never take each other's new name.** Each streams into a `.cmdr-tmp-<uuid>` of its own and lands
with a rename that refuses a taken name, whatever the policy: Overwrite consents to what was there when the op looked.
The later one stops with the clash and leaves the first one's file (`transfer/volume/started_beside_tests.rs`). The
stale-temp reap skips what the ledger records, so a long-paused op's temp survives a started one, and a zip edit's reap
skips a temp somebody still writes (`cmdr_fs::staging::is_staging_temp_in_flight`).

**Free space is counted once per op, at its start**, so two that each fit can fill the drive together. The one that runs
out stops with that.

**What a paused op holds, and whether a started one waits on it.** Locks are per call, not per op, and a streamed
transfer parks between chunks, so a paused one holds up nobody on a local disk, SMB (writers and downloads multiplex
over one transfer session), SFTP (one channel, windows per stream), S3, WebDAV, NFS, or ADB (a socket per op): read off
the backends' code and docs, and pinned over in-memory volumes. ❗ **A phone over MTP is the exception**: one upload, or
one read the device can't split, holds the phone's lock for its whole file. A started op waits there between the other's
files, and one that meets the same lock for 300 s (`DEVICE_LOCK_WAIT_SECS`, a copy TO the phone paused mid-file, or one
huge file) stops with a timeout.

### Deferred start, not "spawn then block on a semaphore"

A queued op holds only DATA describing how to begin: a boxed `FnOnce(Operations) -> Pin<Box<dyn Future + Send>>`
(`DeferredStart`). The manager spawns it only on admission, handing it the engine (the manager keeps a `Weak` to it and
upgrades there), so a queued start owns nothing that keeps a dropped engine alive. Blocking a spawned op on a lane
semaphore would pin a `spawn_blocking` pool thread idle per queued op — a leak that can deadlock the finite pool under
many queued ops. Each deferred future owns the op end-to-end (the `WriteSettledGuard`, the actual transfer/delete, the
terminal-event emit) and ends by calling `ops.manager().on_settled(id)` on the engine it was handed.

### Dequeue on settle — explicit, NOT in `Drop`

`on_settled(id)` (the happy path) frees the op's lane slots, removes it from the registry, cleans the state registry +
the status cache, and runs an admission pass (which may spawn the next op). It's sequenced after the terminal event,
exactly where the old per-site cache cleanup ran. The `ManagedTaskGuard` is the panic safety net: held by each spawned
task, its `Drop` frees lanes + cleans caches but NEVER spawns (no admission pass). Spawning during the previous op's
unwind would re-enter the manager mid-panic (abort) or deadlock on a lock held up-stack. So a panicking op still
releases its lanes, but the next op is admitted only on a healthy settle (the next registration's admission pass, or
another op's `on_settled`, picks it up). The happy path calls `task_guard.disarm()` right before `on_settled` so its
now-redundant Drop is a no-op. Pinned by `manager::tests::panicking_op_releases_its_lane_without_spawning_next`.

### Observing an admission pass (`admission_passes`)

Admission is otherwise invisible from outside: a pass that walks the queue and admits NOBODY changes no status, emits no
event, and touches no lane. The negative assertions ("B must still be Queued after A settles") need exactly that moment,
and without a signal for it a test can only guess at a wall-clock span.

`OperationManager::admission_passes` is an `AtomicU64` bumped ONCE at the end of `run_admission_pass`, read by
`admission_pass_count()` (test-only). A test reads the count, triggers the settle, and waits for it to grow: an advance
means a pass walked the whole FIFO queue and either admitted the waiting op or declined to. Three properties make it
work:

- **Bumped LAST, and on every exit.** The signal means "the pass finished", so a new early `return` inside
  `run_admission_pass` that skips the bump would hang every waiting test. Nothing in production reads the count, so the
  bump is pure signal, never a decision input.
- **`SeqCst` on the bump and the load,** not `Relaxed`. The waiter reads the count, acts, and waits for it to advance,
  so the bump has to be ordered against the admission work it claims finished; a `Relaxed` counter buys a rarer, harder
  flake than the sleep it replaces.
- **Global count, global queue.** A pass triggered by an unrelated concurrent test is equally good evidence, because a
  pass considers every registered op, not just its trigger's.

`Notify` would be wrong here and `watch` is second-best: the settle path runs the pass BEFORE a test could await, so
`notified()` created afterwards is a guaranteed lost wakeup. Prefer a monotonic counter for any future "background work
reached a point" signal.

A test in `manager::tests` calls the private `run_admission_pass()` inline (it returns when the pass is done) for the
paths production never runs one on: `set_paused` admits nobody, so
`paused_running_op_does_not_admit_a_queued_same_lane_op` runs its own pass and asserts B is STILL Queued. Admission
flips a record to Running before it spawns, so a Queued status after a completed pass also proves the deferred start
never ran. The waits themselves use `cmdr_fs::testing::wait_until_async` (`docs/testing.md`).

### The admission pass spawns admitted ops on the APP runtime, not the caller's

The admission pass (from `spawn_managed` or `on_settled`) spawns each admitted op's deferred start on **the engine
host's runtime (its `VolumeHost`'s), deliberately NOT `tokio::spawn`**. `tokio::spawn` binds to whatever runtime is
current when the pass runs — and the pass can run on a runtime that has nothing to do with the op it's admitting.
Admission is global and there is a lock-free window between an op's registration (`spawn_managed` inserts it Queued,
drops the lock) and its own admission pass: a CONCURRENT op's `on_settled`, running on a different runtime, can reach
the pass first and admit the freshly-registered op. So the runtime that spawns an op is racy, not "the op's own caller".
The host's runtime pins every op to the one process-global runtime that outlives them all: the app's own
(`host_wiring::operations` passes `volume_host::host()`, whose runtime is Tauri's), or `cmdr-fs`'s shared fallback in a
test binary. ❌ Never a `Handle::current()` captured at setup: that's a caller's runtime again, one level up.

In production this is a no-op (there is exactly one long-lived app runtime, so ambient and app runtime are identical).
**The guard exists for the process-global-manager + per-runtime-caller topology**, which is the test harness: every
`#[tokio::test]` runs on its own runtime, and with a bare `tokio::spawn` an op admitted by a runtime that is then torn
down is orphaned — it never runs, never settles, and leaks its lane forever, wedging later ops (the observed
nondeterministic `wait_until` timeouts). Pinned by
`manager::tests::admitted_op_runs_even_if_the_admitting_runtime_is_dropped` (a throwaway runtime admits an op and is
dropped without driving it; the op must still complete). This race is lane-INDEPENDENT — it hit even unique-lane ops —
so a hermetic-lanes-only test fix could not close it; the guard is the actual fix.

Independently, the archive-edit tests still give each op its OWN lane (`archive_edit::test_support::unique_lane_id`, and
`InMemoryVolume::with_lane_key`), matching the `manager::tests` discipline ("unique operation ids + lane keys"). That's
for test ISOLATION and parallel speed — a shared global lane serializes unrelated tests and couples their timing — not
for orphan-safety, which the guard now owns. The one behavior that needs a `"root"` id (a root parent settling with
`None`) is pinned by `move_out_tests`, whose lanes come from the volume objects, so it passes a `"root"` settle id
WITHOUT reserving the `"root"` lane.

### Lifecycle status and `operations-changed`

`LifecycleStatus` (Queued/Running/Paused/Done/Cancelled/Failed) lives on the manager record. The snapshot also carries
`rollback_support` (see below), `error` (see [Retained failures](#retained-failures)), and `items` (see
[What a row says it acts on](#what-a-row-says-it-acts-on-items)). Admission and settle set Queued/Running and
removal-on-terminal; the pause/resume path sets the `Paused`↔`Running` flip (see [Pause / resume](#pause--resume)). It
is distinct from `WriteOperationPhase` (the progress phase) and `OperationIntent` (the cancel/rollback machine). The
`operations-changed` typed event carries a THIN snapshot (`Vec<OperationSnapshot>`: id, type, status, source/dest
summary), emitted from `spawn_managed` / `on_settled` / `cancel_if_queued` / `set_paused` / the two dismiss commands. It
deliberately excludes 200 ms progress — the queue window reads the per-file `write-progress` stream for live bars. The
manager reports it as an engine-wide fact (`EngineEvents::operations_changed`, § "The engine's host"); the app emits it.

**The last snapshot the host hears is the current one.** Broadcasts race: a quick operation settles on the runtime while
its own registration is still broadcasting on the caller's thread, so a snapshot read first can reach the host second.
Landing last, it would leave every queue view showing a finished operation as running until something else changed the
queue. So `emit_changed` numbers each snapshot under the records lock and sends under a `sent` lock that guards nothing
else, dropping one older than what the host already heard. **Why drop rather than read the snapshot under `sent`**: a
lock held across `list()` would order itself before the records, registry, and status locks for every caller of a
broadcast; a lock around the host call alone is a leaf. So a snapshot can go unsent, and ❌ a count of snapshots heard
is not a count of changes (`emit_count` counts attempts). An operation that settles before its registration reads its
snapshot is never listed at all; ask `list_operations` whether it's still there, ❌ never the event history.
`src/manager/tests/broadcast_order.rs` pins the order. (Found as a 0.1% failure of the demo's selective-rollback test
under 256-way load, 20 in 20,000 runs on macOS, 2026-11-12: half were a stale snapshot landing last, half a reversal no
snapshot ever listed.)

A live RECORD only ever holds `Queued` / `Running` / `Paused`: `Done` and `Cancelled` are declared but never assigned,
because `on_settled` deletes the record before anything could set them. `Failed` and `PartlyDone` are the terminal
statuses that reach a snapshot, and only through the retained-failure list below, never on a record.

**One lifecycle answer, and the query API carries it too.** `OperationStatus` (`get_operation_status`, the
progress/detail query) reports the manager's `LifecycleStatus` in its `lifecycle` field, read through
`manager().lifecycle_status(id)`. ❌ Never re-derive a lifecycle from the state registry's `contains` or any other
presence test: `spawn_managed` inserts the state entry BEFORE admission and a paused op keeps it, so presence means
"exists and hasn't been torn down" and is true for queued, running, and parked alike. A boolean in that spot reported a
parked copy as running, which is what the pause/resume toggle steers by. `lifecycle` is `None` only in the window
between an op settling and its status-cache row being unregistered. Pinned by
`status_cache_tests::a_paused_operation_reports_paused_not_running` and `a_queued_operation_reports_queued`.

`lifecycle_status(id)` reads live RECORDS only, so `None` means one thing: the manager no longer tracks this id. It
deliberately does not consult retained failures, which it cannot reach anyway — a failure is retained from the same
cleanup that unregisters the status-cache row, so `get_operation_status` has already returned `None` by then.
`snapshot()` is the one place the two sources are joined.

⚠️ **Lock order**: `get_operation_status` asks the manager BEFORE taking the status-cache read lock. That is the only
place the two locks meet, and the busy-volume recompute already runs cache-lock-then-out, so nesting the manager lock
inside the cache lock would close a cycle through data-safety code.

### What a row says it acts on (`items`)

`OperationSummaryText::items` (an `OperationItems`, riding to `OperationSnapshot::items`) is what lets the queue row say
"Copying 2 folders and 1 file Dropbox → cmdr-s3-test/target/folder": the top-level `count`, its split into files and
folders (`kinds`), the first 20 names for the row's tooltip, and the `from` / `to` folders as location text. Built once
at registration by `summary.rs` (`path_summary` for local ops, `transfer_summary` for a local transfer between two
drives, `volume_items_at` for volume ones), with no I/O. `from` is the deepest folder that holds every source
(`folder_holding_all`), ❌ never the first one's when they were picked in several: the row and a stopped move's "still
in “Photos”" are both said of all of them.

- **Location text**: a path on the Mac's own disk with the home folder as `~`; a path on any other volume as
  `<volume name>/<path inside it>`, stripped of the volume's `root()` by whole names (`location_on`). It's app text, the
  wire spelling every typed carrier sends (`D:/Data` on Windows, an escape kept), and the row shows it through
  `shownLocation` (`shownPath`, then U+FFFD for an escape), so its last-folder split (`locationName`) cuts at `/` on
  every host. A local engine's native path reads at `from_native` first. A name stays the lossy text a person reads (no
  separator in it).
- **Decision: the file/folder split rides the start config (`ItemKinds`, `source_kinds` on both configs), it isn't
  stat'ed here.** **Why**: only the starter knows it for free (the pane's listing), and a `stat` per source is a network
  round trip each on a share. A caller that doesn't say (MCP, compress) gets `None`, and the row says "3 items". A split
  that doesn't add up to `count` is dropped rather than shown.
- **Why it's allowed on the thin snapshot**: it's static for the operation's life and bounded (20 names), so it changes
  only when membership does, like `reverses`. `None` on a rename, a create, and a reversal, where the row keeps the two
  short names.
- **An edit of a zip says what it does** (`zip_edit`: delete, copy, move, rename, create), because its type,
  `ArchiveEdit`, says only that a zip changes. Its `from` is the zip itself, whichever folder of it holds the entries
  (`zip_entry_items`); what goes in names the folder inside it as `to` (`into_zip_items`).
- **An extract says so** (`extracts`), a person's and an agent's, since its type says only that it copies. The start
  that extracts sets it (`VolumeCopyConfig::is_extract`); a copy of files picked inside an archive stays a copy.

### Retained failures

**The exception to removal-on-terminal.** Nothing else can hold the failure of an operation that was backgrounded: the
record is deleted on settle, and `write-error` only reaches a window that is listening at that moment — and the queue
window being closed is the exact scenario this is for. So the manager keeps a bounded list of failures OUT OF BAND —
`ManagerInner::failures`, a `VecDeque<RetainedFailure>` (the row plus its way to start again, `manager/retry.rs`) capped
at `FAILURE_CAPACITY = 20` (`manager/failures.rs`), oldest evicted first — and `snapshot()` appends them after the live
rows.

- **`free_and_remove` is untouched.** Admission, laning, the busy-volumes set, and settling behave exactly as before: a
  failed op frees its lane slots, cleans its caches, deletes its record, and admits the next op on the same `on_settled`
  it always did. Retention is a separate structure the settle path never consults. Pinned by
  `manager::tests::a_failed_op_frees_its_lane_and_admits_the_next_exactly_as_before`.
- **Recorded at the emit site.** The app's `TauriEventSink::emit_error` calls `Operations::retain_unfinished` through
  `terminal_effects::error` (`apps/desktop/src-tauri/src/host_wiring/operations/terminal_effects.rs`), after the
  `ui_state::terminal_ops::record` line and before the emit (order pinned by `terminal_effects_tests.rs`). ❌ Not in the
  `OperationEventSink` trait and not in `CollectorEventSink`: test sinks stay side-effect-free.
- **An operation that carried on past failures and went through is kept the same way**, as a `PartlyDone` row
  (`retain_partly_done`, from `emit_complete`): with no `error`, and with `OperationSnapshot::not_transferred`, the
  event's own list (500 items at most, `files` counting all) and its tally. A `Failed` row of a copy or move that
  carries on has one too, with an empty list where nothing had failed before it stopped. ❗ `operations-changed` sends
  it without the items (`NotTransferred::numbers_only`), or 20 kept rows are megabytes in every update;
  `list_operations` has them, and the app's `get_kept_operation` asks for one row. A canceled operation gets no row (§
  "The rest after a Cancel or a missing right"). ❗ A `PartlyDone` row never offers the whole recipe, which transfers
  what landed again: its Retry takes what stayed (§ "Retry of what stayed"). Whether a row can still do something is
  `LifecycleStatus::is_live`, ❌ never membership in the list.
- **⚠️ A failure whose record is still LIVE is filtered out of the snapshot.** `emit_error` runs inside the op's own
  task, before `on_settled` removes the record, so for a moment the op is both running and failed. Emitting both rows
  would put one `operationId` in the list twice, and the queue window's keyed `{#each}` throws on a duplicate key.
  `retain_failure` therefore stays silent whenever the record is live; the row surfaces on `on_settled`'s existing
  `emit_changed`, which is the honest moment anyway. It DOES emit on the other branch, where the record is already gone:
  no duplicate is possible without a record, and no `on_settled` is coming, so the row would otherwise sit unbroadcast
  until some unrelated emit — no toast, no chip, nothing until the queue window next opens. Pinned by
  `a_failure_with_no_live_record_broadcasts_itself`.
- **Not every `write-error` is a failure.** `WriteOperationError::Cancelled` (some volume paths emit it) and
  `ArchiveNeedsPassword` (a recoverable prompt the frontend answers and retries) are excluded by TYPED variant match,
  never by message text. A synchronize run's password stop is retained: the prompt starts a transfer again, never a run.
- **First error per id wins.** A local op's safety net stays quiet once its handler emitted (`local_start.rs`), but a
  volume path may still send two, and the first one is what actually stopped it.
- **A retained row reports `rollback_support: Settled`** and reuses the live record's source/destination summary, so it
  reads like the running row it replaces. If the record is already gone, it falls back to the event's own
  `operation_type` and no summary.
- **Only an explicit action clears one**: `dismiss_failed_operations` (one or all), or a Retry that started. ❌ Never a
  timer, ❌ never a window close, ❌ never "the next operation starting". A 40-minute copy that failed while the user
  was away has to still be there.
- **A retained failure can keep a way to start again** (`RetainedFailure::retry`, a `manager::StartAgain`), which the
  queue row's Retry runs through `retry_failed_operation(id)`. The routing entry every cross-volume copy and move takes
  attaches it right after the start (`routing/retry.rs::RetryRecipe`, captured from the start's own arguments), to the
  live record or, for an op that already failed in between, straight to its failure; `retain_failure` carries it from
  the record onto the failure. `OperationSnapshot::can_retry` says a row has one (whether the ERROR is worth retrying is
  the frontend's `offersRetry`, the error dialog's own rule). A started retry dismisses the row; a refused one leaves
  it, Retry and all, and returns the typed error. A second click while one is starting finds `retrying` set and gets
  `NothingToRetry`, so a double click can't start the transfer twice.

### Retry of what stayed

A `PartlyDone` row's Retry is an ordinary start, narrowed (`routing/retry.rs::narrowed_to`): the items that stayed are
its sources, each headed for its own place below the first one's destination (`TransferLeaves::headed`,
`src/transfer/DETAILS.md` § "Named destinations"). So it's ONE new operation, however many folders that is, with the
first one's policy and "Only some files", that meets clashes afresh, and a move's stays a move.

- **The destination stays the job's own**, also when everything was headed for one subfolder of it: a Retry of a Retry
  then has the same base, and the list, the journal, and the row name what the person picked.
- **An item goes under the name it was to have**, its own or the chosen one, ❌ not one a clash gave it. The FOLDERS
  above it are the ones the first run landed in, a clash's name included (`photos (1)`).
- **❗ A folder that changed since is never guessed** (`src/transfer/headed_folders.rs`, right before the engine touches
  the destination): one that's gone, or is a file or a link now, keeps its items out, on the new operation's list
  (`DestinationNotFound`, `DestinationNotAFolder`), originals and all. With no item left the operation ends with that
  reason, and its row's Retry looks again. The destination itself may be a link, as for any transfer.
- **Only a folder the first run hadn't made is made** (`Headed::may_make`: how many right above the place). A volume
  engine makes a folder before anything in it, so its count is 0; a local copy makes one with its first file, so a
  folder whose only file failed was never there. Looked at again when the job ends (`headed_folders::look_again`).
- **An extract's Retry is a copy of the entries that stayed** into the folder it made, ❌ never the archive again, which
  would land a second folder beside the first.
- **No Retry** where the place of an item isn't known (`Stayed::Unknown`), or where no reason on the list is one a
  second try can help (`types/not_transferred.rs::a_retry_may_help`: damaged in its archive, for one).
- **`stayed.rs` has every item**, ❌ never the capped list: a Retry of the listed 500 would end as done with the rest
  missing. It holds the END place, ❌ not the one a move stages at (`failed_local.rs`).
- **What's gone by then is on the new operation's list from the start** (`already_gone`, asked by `Volume::presence`): a
  scan that meets a missing source refuses the whole start on most backends, and what's there would wait for it. When
  every item is gone the Retry refuses with `SourceNotFound`, and the row stays.
- **❗ No Retry replaces what the operation it repeats landed**, a `Failed` row's whole start again included. Two picked
  items can share a name (`/one/x.txt`, `/two/x.txt`): when the first failed and the second moved, that landed file is
  the only copy, and a fresh operation knows nothing of it. So the manager hands `StartAgain` the ended operation's
  `PlacedEntries` (`WhatStayed::landed`), the recipe keeps the entries its items may meet, and the new operation starts
  with those as its own (`VolumeCopyConfig::landed_before`, `WriteOperationState::goes_on_from`):
  `src/transfer/DETAILS.md` § "An item the batch itself placed" does the rest. Each run hands on what it was handed too:
  the landed file's own source is gone by then, so a third start can't tell that two items shared its place. Pinned by
  `carry_on_retry_attack_tests.rs`.
- **A local move looks at an item's folders again right before its rename** (`headed_folders::still_there`), since a
  clash above it can wait an hour for its answer, and a rename follows a link in its path. A folder that changed ends
  the move there. A local copy walks every level itself. A volume engine looks once: another trip for each item would
  cost more than the rest of a small file.
- **How a row starts again is worked out off the manager's lock** (`manager/retry.rs::starts_again`): it goes through
  everything that landed.
- **The new operation's kept row knows the whole job** (`NotTransferred::retry_of`: how many files it had, and how many
  had made it before), through a Retry of a Retry too, so its summary can say "699 of 700 files are now there".
- **`operations.retried_as` ties the two** in the history (`crates/cmdr-operation-log/DETAILS.md`), for every Retry that
  started, a failed operation's too.
- **A "not sure" item never gets here**: it stops its operation, so it's on a `Failed` row, whose Retry is the whole
  start again (§ "The rest of a stopped job") and meets that item as a clash.
- A move's Retry leaves the source folder the items were in, emptied or not: it isn't one of its sources.

### The rest of a stopped job

A `Failed` row's Retry ("Copy the rest", "Move the rest") is the whole start again (`sparing_what_landed`), so it meets
every file the first run landed. Each that hasn't changed since on either side stays as it is, whatever the policy: no
question, no second copy, no ` (1)` beside it (`brought_before.rs`). One that changed is a clash like any other, and so
is a file the first run never landed.

- **Its ending is `LeftOut::BroughtBefore`**, one of `files_skipped` and `items_skipped` and counted apart as well:
  `WriteCompleteEvent::files_brought_before`, `TransferTally::brought_before` (❗ not in the tally's `skipped`), the
  log's `items_brought_before`, and `TreeRowState::AlreadyThere`. Nobody chose to skip it, so the notice and the
  finished dialog say that it had arrived before the copy stopped, and a move's that it's still in both places. The
  numbers of a stopped job say "already there". An agent's list keeps it as a conflict.

- **What's known**: which file landed where, by source AND place (`types/landed_before.rs::Brought`, noted by
  `PlacedEntries::note_from` / `note_app_from`), through a Retry of a Retry too. By place alone, a second picked item of
  the same name, size, and date would read as the one that landed. A landing route that notes only the place, like an
  extract's, leaves its files to the policy. A staged local move notes each file of a folder once Phase 3 is over
  (`cross_fs.rs`, `note_landings`), at its end place, also when that phase stops halfway.
- **"Unchanged"**: both are files of one size, and the landed one has the original's date as near as its disk keeps it.
  Links on the local disk compare where they lead. Without a size or a date nobody can tell, so the policy decides.
- **A link that a volume copy or move carries** is unchanged when the one that landed still leads to the same place. A
  copy leaves it "already there". A move has nothing to compare byte by byte, so its walk counts the link as moved
  (`merge_leaves.rs::take_landed_link`): the sweep takes the original by its usual rules, and the history has it, so an
  undo brings it back.
- **❗ Not after a drive was pulled out or didn't confirm a write** (`landed_whole`): the name, the size, and the date
  can be there with the bytes lost, so the policy decides there too.
- **❗ It only ever leaves both alone**: a size and a date are no proof that an original may go. A move goes on to
  compare the two (next section).
- It's asked in the two clash resolvers, right before the policy (`conflict.rs::decide_conflict`,
  `src/transfer/volume/conflict.rs::decide_volume_conflict`), and by a staged local move before it stages a file, so
  none is copied twice. Pinned by `brought_before_tests.rs`.

### The rest after a Cancel or a missing right

Both leave a move's files in both places as any stop does, and both go on by the same road (#261, David's decision): the
whole start again with its `LandedBefore`, through `retry_failed_operation`.

- **A missing right** (`brought_before.rs::is_a_missing_right`): the job's own `PermissionDenied`, or the refusal behind
  a `SourceNotRemoved` or a `NewFilesKept`, so a read-only folder at either end counts. Its `Failed` row has the recipe
  like any other. What's particular is who may use it: ❌ not an agent's job, whoever pressed a Retry in between
  (`StartAgain::is_an_agents`), and ❌ not once either volume was registered anew (`is_served_as_before`).
- **A Cancel leaves no row in the queue**: it's no failure to read about. What the clipboard goes by
  (`manager/retry/stopped_moves.rs`) keeps the way on beside it, for a copy as well, and `Operations::kept_operation`
  answers it as a `Cancelled` snapshot whose `can_retry` says whether it still counts. The progress dialog asks for it.
- **❗ No way on after a Cancel** when the job hadn't begun or has nothing left (`TransferTally::stopped_midway`), when
  the record is in doubt, once a Rollback was asked for, even one that was stopped
  (`WriteOperationState::was_asked_to_roll_back`), for an agent's job, for an extract (its second start lands in a
  folder of its own, beside the first), or when either volume was registered anew.
- **One rest, started once** (`manager/retry/starting.rs`). A press and a paste of the same cut both claim it under the
  manager's lock, for the id their operation will have. From then on exactly one thing settles it, under the same lock
  as what happens to that id: `spawn_managed` takes the operation on (the record points at it,
  `StoppedMoves::went_on_as`), a Cancel ends it while it's checked, or the start ends any other way and drops its
  `ClaimedRest`. ❌ Nobody asks afterwards how a start went: by then its operation may have waited, ended, or been
  canceled. ❗ The claim sits on the record (`StoppedMoves::claim`), since a row can be dismissed while its rest is
  starting, and a paste may have looked before a press and claim after it. While that one runs, a paste of the cut knows
  nothing and asks, and when it stops, the paste goes on from what both brought.
- **A rest that stops before it did anything has a way on too**, since the job got somewhere before it:
  `TransferTally::goes_on` says so (the frontend's `gotAnywhere` reads it), and one that never knew its destination
  hands on what it was given (`StartAgain::goes_on_from`). A move's Cancel then says that copies are at the destination
  (`EndingSaid::over_move`), whichever engine and wherever it stopped. Its Cancel, a copy's too, carries
  `CancelRollback::goes_on`, since its own count leaves out what came before it. ❗ Only where something did come
  (`WriteOperationState::is_a_rest`): a paste after one that brought nothing speaks as a first run, and has no button
  until it brought something itself. What a local move only staged isn't brought (`settle_landed_leaf`).
- **A rest that's canceled before it runs never began** (`manager/retry/never_began.rs`): the row, the canceled dialog's
  button, and the cut's next paste are as they were before the press or the paste that asked for it. While it waits in
  the queue, what that takes is kept on its record. While it's being checked, the Cancel itself gives the rest back, ❌
  not the end of the checks, which can be a while. Whoever asks by the rest's own id gets the job before it
  (`StoppedMoves::stands_for`), which is how its dialog has the button back. The history hears of no Retry.
- **Known limit**: a paste learns that it's a rest only once its whole list is read. One canceled before that says so as
  a first run does, with no button of its own. The job before it and the next paste keep theirs.
- **An extract has no rest after a missing right either.** Its Retry does the whole again, and its dialog and row offer
  it as they do after a full disk (the frontend's `offersRetry`).
- **A press before the right is back** ends as the first stop did, once everything else is through: with the same
  reason, the row, and the button (`BothPlaces::may_not_go`, `first_refusal`). ❗ Only for an original that was
  compared, is the same as its copy, and that a missing right alone keeps. One that differs or is in doubt stays with no
  error, and so does one its side refuses for another reason.
- Pinned by `manager/retry/rest_button_tests.rs`, `still_refused_tests.rs`, `still_waiting_tests.rs`, and
  `still_checked_tests.rs`, between disks and between servers.

### Files in both places

A stopped move can leave a file at both ends: it copied it, and stopped before the original went. "Move the rest" (or a
Retry of it) finishes those: it compares the two and removes the original when they're the same. "Copy the rest"
compares nothing.

- **What has to hold** is the list on top of `both_places.rs`. Any doubt keeps both, and the file stays "already there":
  other bytes, a side that can't be read, a file whose bytes a cloud provider would have to download, other tags or
  attributes, a drive that won't sync the copy, or a delete the volume refuses.
- **A link has no bytes**, so between disks it goes when it and its copy lead to the same place by their own words, are
  two links, wear the same tags and attributes themselves, and the copy's folders are synced
  (`move_op/both_places.rs::check_link`), and ❗ never anything behind it. A volume move takes its links on its walk (§
  "The rest of a stopped job").
- **What the two wear** is compared too: on this computer by `cmdr_fs::metadata::wears_what_its_copy_does`, where a
  failed read is a no, and with a server by what the two streams report, as a copy asks them. What the copy's side has
  no place for goes with the original, and `metadata_losses.rs` tells the person: the stopped run never did.
- **❗ Never through a link to a folder.** A volume move copies what's behind one, and the sweep then takes the link
  alone, since nobody picked the files there. A pair's path leads right through it, so each folder from the picked item
  down has to be a real one, asked before the comparison and again after it. Such a file and its link both stay.
- **A move that stops in Phase 3 puts on what waits for a landing** (`cross_fs.rs`, `put_on_landed`: ACLs, flags, folder
  modes), or the copies would lack for good what only the originals wore.
- **Each is a small move of its own whose copy was there already.** ❗ No delete of its own: the volume engine hands the
  look taken before the comparison to `sweep_carried_source`, and the local one asks what its sweep asks before every
  original (the destination's drive, streams, Locked, `remove_landed_file`). It gets its own `rollback_unit` row, so an
  undo brings it back, and `Endings::finished_from_both_places` turns its ending from "already there" into moved.
- **One file or two** is asked three ways, since a wrong yes deletes the only copy: one node at both paths (a hard link
  too, which is no second copy), `one_file.rs` with links followed, and, where that can't tell, a scratch file put
  beside the copy that must not show in the original's folder. It's asked after the bytes were read, so a folder that
  turned into a link meanwhile counts.
- **A folder that holds one whose original stays is never tried** by the local sweep (`SourceSweep::holds_one`): it
  can't be empty, and a read-only folder refuses to give one up before anybody looks whether it is. That would end the
  move there, with the files after it still in both places.
- **When**: at the end, after the barrier. In a folder, what this move copied goes first, then the pairs, then the
  emptied folders, so a Cancel during a long comparison finds the rest moved. A folder the move left out keeps its
  pairs.
- **Its stage** is `WriteOperationPhase::ComparingBoth`, in bytes of one side, since the two are read together. A file
  counts whole once it's dealt with, however early the two differed.
- **A Cancel deletes nothing.** On the volume engine a Pause lets go of both files and starts that pair again on Resume,
  since what it had read may be hours old by then; the local one waits in place, and its last look covers the pause.
- **What it costs**: one full read of both files. It's as slow as the slower side, about 200 seconds for 10 GB from a
  server at 50 MB/s.
- **Durable** means every folder above the copy on its drive too (`both_places.rs::folders_to_sync`): the stopped move
  never got to its closing flush, and a disk without a journal loses a new folder with its entry.
- **Known limits**: permissions, an ACL, or a flag that somebody changed on the original since its copy was made don't
  show, and go with it. The scratch file proves two places only where the source's folder shows it at once
  (`src/transfer/volume/DETAILS.md`, "One folder behind TWO volumes"). A copy on a server is as durable as that server
  says, since no sync reaches further. On a mounted share that stops answering, a local read can't be cut short, as in
  every local copy.
- Pinned by `both_places_tests.rs` (both engines), `src/transfer/move_op/move_both_places_tests.rs` (folders, and
  undoing both moves), and `src/transfer/volume/both_places_tests.rs` (one file by two routes).

### Pasting a cut again

⌘V after a canceled or stopped paste of cut files goes on as "Move the rest" does (#2681), through the same record and
the same comparison. The clipboard's cut knows its last paste.

- **The record is the `LandedBefore`** that a stopped row's Retry would start with (`RetryRecipe::landed_before`), kept
  by operation id with the places the job ran between (`manager/retry/stopped_moves.rs`, the last eight, and a name
  somebody still goes by is the newest again, `still_in_use`). The app's sink reports a stop or a Cancel through
  `retain_unfinished`, as for a row.
- **The next start names the operation** (`LandedBefore::go_on_from`), and `start_volume_move` puts the record in its
  place (`going_on`). From there on nothing knows it was a paste.
- **❗ It only counts for the same job**: the same two volume ids and the same folder, by its text, once each path is at
  its share's root. Anything else starts with nothing, so every clash asks.
- **No record** after a pulled drive or an unconfirmed write (`landed_whole`, and for a Cancel, which can hide either,
  `is_in_doubt_about_what_landed`). Nor when either volume was registered anew since (`Served`): a drive that was pulled
  out after the Cancel and came back is another one. A server that reconnects in place stays the same volume.
- **A move that ended before its recipe was attached** (`attach_retry`) has no record either, so its next paste asks.
- **Which paste is the same cut's** is the app's to say: `apps/desktop/src-tauri/src/clipboard/DETAILS.md` § "Pasting it
  again".
- **A copy has none**: nothing follows ⌘C'd files from one paste to the next, so pasting them again after a Cancel asks
  about each that arrived.
- **Known limit**: a volume is told apart by its registration. A drive reached under another volume's id (a mount no one
  listed) can leave and come back unnoticed. The comparison still reads both files whole before an original goes.
- Pinned by `manager/retry/stopped_moves_tests.rs`, between disks and between servers.

**Decision: retention lives in the manager, not the frontend. Why.** The failure has to reach two separate webviews, and
it can land while either is closed. A store in the queue window misses it outright (that window is closed in the exact
scenario this exists for); a store in the main window can't be read by the queue window and would need a hand-rolled
state server over `emitTo`, inverting the dependency. The operation log (`journal.rs`) is the durable history and stays
that, but it records an `ExecutionStatus`, not the typed `WriteOperationError` the frontend's message pipeline needs,
and browsing the past is a different job from a live notice. The manager already owns membership and already broadcasts
it to both windows, so retention there needs no new event, no new listener, and seeds correctly through the existing
`list_operations` on window open.

**Decision: the Retry recipe lives in the backend, not the frontend. Why.** The foreground error dialog retries from its
birth context (`dialog-state.svelte.ts::retryPropsFrom`), but a background job's row sits in a separate webview that
never saw how the job began, and the window that started it may be gone, or the start may have come from an agent. The
manager already outlives both and broadcasts to both. The recipe resets the same five things `retryPropsFrom` does (no
preview, no pre-known conflicts, the user as initiator, no source binding, no warning about lost data), and
`routing/retry.rs` says so where both are visible; ❌ keep the two in step. It's held as a `StartAgain` trait object,
never the routing type, so the manager never names the routing it would re-enter (one module cycle fewer). Only copy and
move carry one: delete, trash, compress, and a local same-volume move show Dismiss alone.

**Decision: runtime-only, capped at 20. Why.** The cap and its reasoning mirror `ui_state::terminal_ops::CAPACITY`:
enough that a user returning from lunch still finds what went wrong, bounded so a long batch session can't grow memory
without limit. A restart clears the list, which is consistent with the rest of the manager's state and correct in kind —
the operation log is where a failure lives permanently; this list only exists to make one visible right now.

### Naming a reversal on screen (`reverses`)

`OperationDescriptor::reverses` is `Some(original.kind)` on exactly one construction site, `rollback.rs`'s
`spawn_managed_inverse`, and `None` everywhere else. It rides to `OperationSnapshot` (a static per-operation fact, so it
belongs on the thin registry snapshot rather than the 200 ms tick) and is the only thing that tells a window "this
running operation is an UNDO of a finished one, of THIS kind".

**Why the ORIGINAL kind and not the inverse.** `write_op_type(inverse_kind(kind))` is what the op RUNS as, and it can't
say what the user gets: `Move` covers both undoing a move and undoing a trash, and `Delete` covers undoing a copy, a new
file or folder, and a compress. ❗ `write_op_type` falls through to `Delete`, so every inverse kind that isn't a removal
has its own arm (`Tag`, `Attributes`), or its undo would show in the queue, `cmdr://state`, and the quit prompt as a
delete (pinned by `rollback/runner_tests.rs`). The frontend feeds `reverses` to the same `OpKind` → variant map that
worded the confirmation the user just answered, so the running bar cannot promise something different from the question
(`apps/desktop/src/lib/file-operations/DETAILS.md` § "The running reversal is named from the SAME variant").

**Why not a phase.** `WriteOperationPhase::RollingBack` is NOT the signal: a cancelled copy cleaning up its own partials
wears that phase too, and there the existing "Rolling back..." wording is honest, because it really is deleting. Reading
the phase instead of this field is how a history reversal of a MOVE ends up telling someone their files are being
deleted.

A retained failure keeps the field (`retain_failure` copies it off the live record), so a reversal that stopped early
still reads as a reversal on the row that explains why.

### The live policy and the start time a row reports (`conflict_policy`, `started_at`)

Two snapshot fields aren't on the descriptor, because they aren't fixed at registration. `OperationManager::list` joins
them in after it releases the records lock, for live rows only (a retained failure reports `None` for both):

- **`conflict_policy`**: what a copy or move does with a name already taken at the destination, as it runs NOW. It lives
  on the operation's state (`conflict_policy_cell.rs`), starts on the confirmed policy (`with_conflict_policy`, set by
  the local, cross-volume, and same-volume starters; `None` for everything else), and changes when a person answers a
  Stop prompt with "… all". Both Stop arms record the answer through `conflict::record_answer`, which latches it and
  hands the SAME-KIND bucket to the cell (`ApplyToAll::blanket`). The cross-type buckets stay out on purpose: they
  answer narrower questions a one-line caption can't word, and they never widen the policy for ordinary clashes. A
  change re-broadcasts `operations-changed` once (the cell holds a `Weak` to the manager, attached in `spawn_managed`);
  a repeat of the same answer says nothing. Why the snapshot and not the start config: a progress dialog ADOPTED from
  the queue never saw the config (`apps/desktop/src/lib/file-operations/transfer/DETAILS.md` § "The conflict-policy
  caption").
- **`started_at`**: Unix ms when the manager admitted the operation, which is the status cache's existing
  `OperationStatus::started_at` stamp (`StatusCache::register` runs at admission). `None` while queued. The progress
  dialog's done state times the operation off it, so an adopted dialog can say how long it took too.

### Rollback availability (`rollback_support`)

`OperationDescriptor::rollback_support` (a `types::RollbackSupport`) says whether cancelling this op can also UNDO what
it has written (`cancel_write_operation(id, rollback = true)`), and when it can't, WHY. It rides through to
`OperationSnapshot` so the queue window can offer Rollback on exactly the rows the progress dialog would. It's on the
snapshot because the operation queue window is its own webview: it never sees the source/destination volume ids the
dialog decides from, and two surfaces disagreeing about whether an operation is reversible is the kind of drift that
ends with a button that lies.

A symlink a volume copy landed is `WrittenIdentity::VolumeLink`: its target IS its content, since a link has no size
worth comparing, so `reversal::recheck_volume_link` removes it only while it still holds the target it landed with, and
the journal's read-back dates it. The landing: `src/transfer/volume/DETAILS.md` § "A copy carries a link as the link".

Every construction site states its own verdict (a struct literal, so a new spawn path can't forget to decide):

- **`Supported`**: local copy/move via `start_write_operation` (`CopyTransaction` deletes the copies it made;
  `MoveTransaction` renames them back), volume copy (`volume/cleanup.rs` deletes the destination copies), and a compress
  into a NEW archive.
- **`CrossVolumeMove`**: copies and deletes the source per file, and its driver treats `RollingBack` exactly like
  `Stopped`, reporting `notRolledBack`.
- **`SameVolumeMove`**: a server-side rename-merge that stops without reversing (also where the volume's renames copy,
  `moves_by_copy`, decided only once the task runs).
- **`ArchiveRewrite`**: a zip edit, a copy or move into one, or a compress over an existing one (all-or-nothing
  temp+rename rewrites). **`ArchiveMoveOut`**: the archive drops entries only after every one extracted.
- **`WholeFileSave`**: an edited file saved back to its server: it lands whole or not at all.
- **`NothingToPutBack`**: delete and trash. **`InstantChange`**: rename, bulk rename, new file/folder. **`IsReversal`**:
  the operation-log rollback's own inverse op (rolling back a rollback would re-apply what the person just undid).
  **`Settled`**: a retained failure row. **`AttributeChange`**: a change of attributes (mode, flags, DOS): a cancel
  stops before the next item and keeps what changed, and History undoes each item exactly
  (`crates/cmdr-operation-log/DETAILS.md` § "An attributes change restores the exact prior state").

**Decision**: a reason, not a bool. **Why**: the disabled Rollback button explains itself, and with only a bool the
frontend had one sentence for every blocked case, so a move from the Mac to a NAS was told Rollback "is not available
for same-volume moves". The enum makes each site name its reason, and the frontend's
`file-operations/reversal-wording.ts` (`rollbackBlockedTooltipKey`) maps it to copy that says why and what Cancel still
does; a new variant is a compile error there.

Both surfaces read it. The progress dialog blocks Rollback whenever the verdict isn't `Supported`; its own props-only
same-volume-move rule blocks too, for the frames before the first snapshot lands, and never contradicts it.

The verdict is a property of the op's STRATEGY, so it never changes over the op's life. Whether Rollback is offered
_right now_ is the UI's call on top of it, and both surfaces ask the same three questions: a running/paused op, not
already rolling back (read from the live `write-progress` phase, since rollback is an `OperationIntent`, not a
`LifecycleStatus`), and not past the point where a reversal can still do anything. That last one is the local cross-FS
move: `cross_fs.rs` commits its transaction before Phase 4, so a Rollback pressed during the `Deleting`-phase source
sweep reverses nothing and only stops the sweep. The frontend names that window in one place,
`file-operations/reversal-wording.ts`'s `reversalWindowClosed`, which the dialog and the queue row both call.

### IPC

`list_operations` (the thin snapshot), `cancel_operation(id)`, `cancel_operations(ids)` (the queue window's "Cancel
selected"), `pause_operation(id)` / `resume_operation(id)`, and `pause_all` / `resume_all`. Cancel routes through
`cancel_operation`: a Queued op is dropped from the registry without ever spawning (`cancel_if_queued`), which the host
hears as `EngineEvents::queued_operation_canceled` since no sink emits for it, and a queued reversal gives the operation
it claimed back as it goes (`rollback.rs::UnrunReversal`), a journal write that waits its turn behind whatever a big
copy is journaling, so both cancel commands run off the main thread; a Running/Paused op falls through to the existing
`cancel_write_operation(id, rollback=false)` keep-partials path. Pause/resume flip BOTH the live `WriteOperationState`
pause gate (so the driver parks) AND the manager record's `LifecycleStatus` (so the UI shows Paused), via `set_paused`,
and both RETURN a `PauseOutcome` (`Applied` / `AlreadyInState` / `NotApplicable`) that rides out through `bindings.ts`
([Pause / resume](#pause--resume)). Plus `dismiss_failed_operations(only)`, which drops retained failures and re-emits,
and `retry_failed_operation(id)`, which starts one again and answers a `RetryOutcome`
([Retained failures](#retained-failures)). And `move_queued_operation(id, direction)`, which reorders the line and
returns a `QueueMoveOutcome` ([Reordering the line](#reordering-the-line-move_queued)). And
`start_queued_operation_now(id, confirmed)`, answering a `StartNowOutcome`
([Starting one now](#starting-one-now-start_queued_now)). And `latest_operation_progress()`, the newest `write-progress`
tick of every live operation that has emitted one (`state/registry.rs`), its wait classified at read time: a queue
window that opens while an operation is paused seeds its rows from it, since a parked operation emits nothing.
Registered in the `ipc.rs` manifest; `OperationSnapshot` / `LifecycleStatus` / `OperationsChanged` ride into
`bindings.ts`. No capability change: manager commands go through the invoke handler, not the ACL.

`get_transfer_tree_view(id, request)` answers one window of a running copy's, move's, or compress's live tree
(`tree_view.rs` over `transfer_tree/`; no new event: views pull it on each `write-progress` tick). Its typed refusal is
`TransferTreeViewError` (`unknown_operation`, `not_a_transfer`); a queued or scanning operation answers `ready: false`.

### Pause / resume

The paused bit has TWO homes, kept in sync by the IPC layer: a `PauseGate` on `WriteOperationState` (the runtime gate
the drivers honor) and the manager record's `LifecycleStatus::Paused` (what the UI sees in `operations-changed`). Pause
is **orthogonal to `OperationIntent`** (which stays the cancel/rollback machine) — it never perturbs the validated
`Running → RollingBack/Stopped` transitions — and it is **not a `WriteOperationPhase`** (a paused op may be
mid-`Copying`).

- **`PauseGate`** (`operation_intent.rs`): a `paused: AtomicBool` plus a `std::sync::Condvar` (for the sync driver,
  which parks inside `spawn_blocking`) and a `tokio::sync::Notify` (for the async volume drivers). `pause()` sets the
  flag and opens the operation's human-wait clock; `resume()` clears the flag, closes the clock, and wakes both waiters;
  `wake()` wakes both WITHOUT clearing the flag (the cancel path uses it) but DOES close the clock — the operation is
  winding down, so nobody is being waited on any more, and a clock left open would make the rollback that follows
  measure no rate at all. `wait_while_paused_sync(&intent)` parks while `paused && !cancelled`; the
  `*_until(&should_stop)` pair (sync and async) parks while paused and the caller's predicate is false. Ordinary loops
  reach them through `stop_or_park_*` below (which stop on `work_stopped`, so a failure drain stops them too), and a
  mid-file checkpoint through `park_while_paused`.
- **One question per boundary: `WriteOperationState::stop_or_park_sync()` / `stop_or_park_async()`.** `true` means stop,
  `false` means carry on with the next item. It owns the whole contract, so no loop can spell it wrong: cancel is read
  FIRST (a stopping op never parks, and nothing destructive runs between the two reads), only a live op parks, and the
  intent is re-read after the wake, so a cancel landing WHILE parked is answered at that same boundary instead of one
  item later. A caller whose reading of "stop" ISN'T `work_stopped` — a reversal running under `RollingBack`
  (`WindDown`), the history reversal (`rollback.rs`), a detached scan preview watching its own flag — drives
  `PauseGate`'s `*_until` helpers instead and names its own predicate.
- **Gate placement: exactly where the loop already observes cancel, and only there** ([The park](#the-park) has the
  reasoning). Every serial loop that can spend real time asks: both transfer drivers' per-source loop tops
  (`transfer_driver/{sync,async}_driver.rs`), both delete walkers' delete-phase file and dir loops (`delete/walker.rs`,
  `delete/volume_walker.rs`), trash's per-item loop (`delete/trash.rs`), all of `move_op/`'s per-item loops
  (`src/transfer/DETAILS.md` § "Pause in the local move engine"), the copy's scanned-dirs pass
  (`transfer/copy/scanned_dirs.rs`), the two cross-volume merge walks and the sequential extractor's member loop
  (`src/transfer/volume/DETAILS.md` § "Pause in the volume walks"), the archive mutator through
  `MutationHooks::wait_if_paused`, and every SCAN boundary that already observes cancel. The cross-volume streaming copy
  path ALSO parks BETWEEN CHUNKS via the `CheckpointStream` wrapper in `transfer/volume/stream_pipe.rs` (the sync
  per-chunk `on_progress` callback can't `.await`, so the async stream decorator owns mid-file parking + a `yield_now`),
  so a paused single large file (e.g. MTP→local) stops mid-stream holding only its `.cmdr-tmp-<uuid>`. The local-FS
  chunk loops (`chunked_copy.rs`, Linux's `linux_copy.rs`) ask `stop_or_park_sync` per chunk, so a local copy to a
  system-mounted share parks mid-file too. Only a copy made in one call pauses at a file boundary, having no chunk to
  park between: the APFS clone, and a server-side copy such as SFTP's `copy_within`
  (`transfer/volume/server_side_copy.rs`'s `try_server_side_copy`); one made in pieces (S3's parts) parks between them,
  at `ServerCopyProgress::checkpoint`. Full rationale + scope: `src/transfer/DETAILS.md` § "Pause reaches between
  chunks".
- **Cancellation always wins over pause.** `cancel_write_operation` / `cancel_all_write_operations` flip the intent AND
  call `pause_gate.wake()`, so a paused, parked op unblocks, observes the non-`Running` intent, and bails through the
  existing keep-partials path (keeping already-copied files, deleting only the last partial). Without that wake a paused
  op parked on the condvar would never see the cancel.
- **A paused Running op keeps its lane slots** (`set_paused` never touches lanes), so a same-lane Queued op isn't
  admitted and then fights it on resume; only a person's "Start now" runs one beside it. Resume runs NO admission pass
  (the op never freed its lanes). Pausing a Queued op is a v1 no-op (it isn't touching a device yet; it stays Queued and
  admits normally when its lanes free). Pinned by
  `manager::tests::{set_paused_flips_running_op_to_paused_and_keeps_its_lane, paused_running_op_does_not_admit_a_queued_same_lane_op}`.
- **The request reports what it did**, as a `PauseOutcome`: `Applied` (the record flipped), `AlreadyInState` (asked for
  what it already is, so the caller's intent holds and a retry isn't a refusal), `NotApplicable` (queued, over, or
  unknown — nothing changed and nothing is remembered). It travels the whole way out: `set_paused` → `pause_operation` /
  `resume_operation` → the IPC commands → `bindings.ts`. The MCP `queue` tool is the consumer that needs it, since an
  agent acts on the answer; the queue window ignores it and reads the live status from `operations-changed` instead.
- **A sweep reports counts, not a verdict.** `pause_all` / `resume_all` ask every eligible op, so they fold the per-op
  outcomes into a `PauseAllOutcome` (`applied` / `already_in_state` / `not_applicable`) and hand that out the same way,
  through the IPC commands into `bindings.ts`. "No operation was running", "three parked", and "two were already paused"
  are three different situations, and a flat "OK" for all three is what sent an agent on believing a device had gone
  quiet. From a sweep, `not_applicable` can only be the settle race (the snapshot named an op that finished before the
  call landed) — a queued op never enters the walk. The fold is `impl FromIterator<PauseOutcome> for PauseAllOutcome`,
  which is what makes it testable without touching the process-global manager
  (`manager::tests::a_sweep_counts_every_outcome_it_collected`); ❌ never drive a real `pause_all()` from a test, it
  would park a sibling test's operation.
- **Concurrent copy path.** `copy_volumes_with_progress`'s concurrent path has no single between-files boundary, and its
  per-file `on_progress` callback stays cancel-only (pinned by
  `transfer_driver::concurrent_tests::concurrent_per_file_callback_is_cancel_only_not_pause_aware`). But its in-flight
  files stream through the shared `stream_pipe_file`, so each parks between chunks via `CheckpointStream` when paused;
  the admission loop adds no new files while everyone is parked, so the batch effectively halts. Serial paths (local
  copy/move, cross-volume serial, delete) honor pause between files; the cross-volume paths additionally park between
  chunks. See `src/transfer/volume/DETAILS.md` § "Pause and the concurrent copy path".
- **Accepted resource asymmetry** (principle 5): `wait_while_paused_sync` parks the op's `spawn_blocking` pool thread
  for the whole pause — the same thing the deferred-start design avoids for _queued_ ops. A paused Running op
  legitimately holds its lane and is rarer than queued ops, so v1 accepts this; many simultaneously-paused local ops
  could pressure the blocking pool. v2 may bound concurrent paused-and-parked ops if it proves real.
- **Connection-idle caveat** (document, don't fully solve in v1): a long pause holds SMB/MTP connections idle and may
  hit server/USB timeouts. v1 accepts that resume may surface a normal transient error (SMB already reconnects; MTP
  stale-handle has a one-shot retry). v2 adds keep-alive / explicit reconnect-on-resume.

### Existing single-op flow is unchanged

When nothing else touches the op's lanes (the common case), `spawn_managed` admits it on the registration's own
admission pass — effectively an immediate spawn. The "register + return `operationId` immediately" contract holds:
registration and the id return happen before any I/O, so the dialog opens even on a stalled mount. Every pre-existing
write-op test passes through the manager path unchanged.

### Managed instant ops (`run_instant`)

Rename, make-folder, and make-file (`WriteOperationType::Rename` / `CreateFolder` / `CreateFile`) are **scan-free,
near-instant, result-returning** metadata ops. They flow through `OperationManager::run_instant(descriptor, state, op)`
instead of `spawn_managed`, so the "every write op goes through `spawn_managed`" framing above applies only to the
streaming transfer/delete ops.

- **No lane, no admission queue — deliberate.** `run_instant` registers a `Running` record and marks its volumes busy,
  but reserves NO lane and runs NO admission pass. Lanes exist to stop two big _transfers_ thrashing one device; a
  metadata syscall must never queue behind a multi-minute copy. An inline rename that hangs until its IPC timeout is
  worse than useless, and the MTP/SMB connection layer already serializes physical device access. It even ignores any
  lanes in its own descriptor (pinned by `manager::tests::run_instant_does_not_reserve_a_lane`). **Don't "clean this up"
  into `spawn_managed`** — that silently reintroduces lane-queuing for metadata syscalls, the regression this design
  forbids.
- **Runs inline and returns the op's result.** Unlike the fire-and-forget spawn path, `run_instant` awaits `op` inline
  and returns its `T` to the caller. The inline-rename editor and the new-file/new-folder dialogs need the result
  synchronously (new path for cursor placement / editor-open; conflict/timeout/success for the rename flow). The command
  layer wraps `run_instant` in its own IPC timeout; nothing inside spawns. Instant ops emit no `write-complete` /
  `write-error` (the command return is the result channel) and no completion analytics (explicit no-op arms in
  `analytics::emit_completion_analytics`). Their only `write-progress` is the outage wait's (next bullet).
- **RAII cleanup on drop/panic is mandatory, not happy-path only.** The command wraps `run_instant` in a
  `tokio::time::timeout`, so a slow op that exceeds it makes the timeout **drop the `run_instant` future
  mid-`op.await`**; the async volume path can also panic. Either exit MUST still free the record AND unregister the busy
  status — else the eject guard sticks ON forever (the volume can never be ejected again) and a phantom `Running` row
  lingers. An `InstantTaskGuard` held across the `op.await` guarantees this: its `Drop` calls `free_and_remove` (record
  removal + `StatusCache::unregister` → `recompute_and_report_busy_volumes`) and re-emits `operations-changed`. The
  happy path calls `free_and_remove` + `emit_changed` explicitly, then `guard.disarm()`s so the Drop is a no-op. No
  admission pass on completion (instant ops reserve no lanes, so nothing waits on them). Pinned by
  `manager::tests::run_instant_releases_busy_and_record_when_{dropped_midflight,op_panics}`.
- **It's journaled inside `op`**, finalize included, ❌ never after `run_instant` returns: the Operation log re-reads a
  row the moment `operations-changed` stops listing it, and finalize blocks until the ending is durable. A managed op
  gets the same from finalizing before `on_settled`. Pinned by `journal_before_queue_tests.rs`.
- **A state, for the outage wait alone.** An instant op has no driver, but its one volume call waits out a share that
  drops under it (`instant_outage.rs`, #571), and that wait reads its budget, Cancel, and Pause from a
  `WriteOperationState` (`Operations::instant_state`). `run_instant` registers it beside the record and the registry
  forgets it with the record, so the queue row's Cancel, a Pause, and the quit's stop reach the wait. Outside a wait
  nothing reads it: a Cancel can't call back a syscall already sent. A call asked again after a wait is dropped five
  seconds after a Cancel (`transfer/DETAILS.md` § the outage wait's "Cancelable at once"). A wait can last the outage
  budget (15 minutes); past the reply deadline the person already reads "still working" (§ "A slow instant mutation says
  it is still running").
- **The wait says so, under an id the caller named.** No transfer probe speaks for an instant op, so the managed op
  hands `ride_out_drops` an `OutageAnnounce` (`instant_outage::instant_announce`, over the host's operation sink): the
  wait's start goes out as a `write-progress` with phase `InstantChange`, zero totals, and the activity `Reconnecting`
  naming the volume, and its end as one with no activity. A server that reads connected and doesn't answer is still
  waited for while the call is asked again (`WaitBudget::for_one_call`): that hung ask is most of the wait, and the
  dialog's left button is Cancel only while the wait is said. The command layer mints the operation id up front
  (`create_directory_managed_as` / `create_file_managed_as` / `rename_managed_as`; the plain names mint their own), and
  `reply_within` puts it on the `StillRunning` reply, so the new-entry dialog binds that operation's session to show the
  wait and cancel it, and the queue row shows the wait line (`apps/desktop/src/lib/file-operations/DETAILS.md` §
  "Mutation refusals"). A rename inside an archive keeps the named id. A create inside one, and a copying rename, run
  under an id of their own; the named one then never speaks, and the dialog reads it as only slow.
- **Queue surfacing.** They appear as a `Running` snapshot row that goes away almost immediately (the store prunes
  terminal/removed rows). A ~50 ms local rename may never render before it's pruned; a slow MTP rename shows a label +
  spinner with no progress bar (`fraction` is null). Local `root` ops cause NO busy-set churn (`root` is excluded), so
  inline-renaming local files won't flicker the eject menu; only volume ops mark busy.

## The scan-wait

A confirmed transfer is registered with the manager immediately, before its `TransferDialog` preview has finished
walking. That is what gives it an `operationId`, a queue row, its lanes, a busy-volume entry, and a place in the quit
gate from the moment the user confirms — the whole point, because before this a user could not background a scanning
transfer at all and the scan died with its dialog. The wait itself moved into the operation's own task
(`scan_bridge::await_claimed_preview`). Transfers wait before opening the journal so a stopped preview records no work.
For the in-zip delete exception, see `src/archive_edit/DETAILS.md` § "The driver, op by op".

**Claims, and why exactly one.** An operation claims its `preview_id` inside `spawn_managed`, before the record is even
inserted. The claim is what lets the progress bridge forward the walk's counts under the operation's id, what exempts a
settled result from TTL eviction while its owner sits Queued behind a busy lane (with `LANE_BUDGET = 1` that can be well
past five minutes), and what stops `cancel_scan_preview` from freeing a result an operation is about to read. A SECOND
operation naming the same id is refused and falls back to its own walk: `take_cached_scan_result` REMOVES what it reads,
so two claimants would race for one consumable result and the loser would silently get nothing. Not hypothetical — the
archive-password retry re-dispatches a new operation over the same sources, which is why `dialog-state.svelte.ts` clears
`previewId` on that path.

**The terminal outcome, not a completion pulse.** Both preview workers used to remove their in-flight state before
publishing a result, so an operation looking the preview up could find nothing and had four indistinguishable reasons:
complete-and-consumed, errored, cancelled, and never-existed. With `LANE_BUDGET = 1` "nothing there" is the common case,
not the rare one. `settle_preview` replaces the entry in one write with a `ScanOutcome`, readable afterwards. ⚠️
`Cancelled` comes from the worker's own cancel FLAG at its exit, ❌ never from which event fired: a genuinely cancelled
walk returns an error (the local walk's `on_cancelled`, the volume path's `VolumeError::Cancelled`), so classifying on
the event would reach the operation as a failure, and recovering the truth from it would be guessing on the control
path. Both workers' arms match.

**A failed walk hands its operation a typed failure that names the item.** `ScanOutcome::Error` carries the
`WriteOperationError` the waiting operation reports unchanged: the local walk classifies each `io::Error` with
`classify_io_error` against the entry it stopped on, and the volume walk maps the backend's `VolumeError` through
`map_volume_error` (a `NotFound` keeps its own path; anything else names the one source, or the selection's folder). The
watchdog's timeout names the first source (`ScanTarget`). ❌ Don't flatten it back to a string: that's what sent
`ERR-VETBX` to the user as `Copy error: Path: ; Error: No such file or directory`, a missing file reported as a nameless
I/O failure. The dialog's `scan-preview-error` reads only `timed_out`; its `message` is the failure's technical form,
for the log. Pinned by `scan_failure_tests.rs`. One exception: a delete or trash steps past its preview's
`SourceNotFound` (`scan_bridge::MissingSource`) and lets its own probe decide, since the absence is its goal:
`delete/DETAILS.md` § "An item that's already gone is done".

## The park

Pausing during the scan is the case Pause exists for: the scan is the minutes-long part of a big transfer, so it is when
somebody realizes they picked the wrong destination. `scan_bridge::ScanPause` is the one primitive that makes it real,
for both scans — the detached preview worker, and the scan an operation runs for itself when it has no result to
consume.

**Where it parks: exactly where the walk already observes cancel, and only there.** A walk that stopped less often than
it can be cancelled would make Pause the weaker of two buttons that mean the same thing to a person; one that stopped
more often would need park points the volume backends don't offer. So every gate sits immediately after the existing
`is_cancelled` check (cancel outranks pause, and a cancelled walk must never park on its way out), and pause inherits
cancel's granularity for free:

- **Local walk** — per entry, via `WalkContext::park_while_paused` in `walk_dir_recursive` and `walk_cached_entries`.
- **Oracle-aware volume walk** — per entry, in `scan_subtree_with_oracle`.
- **Cold-cache volume group** — per source group in `run_oracle_aware_batch_scan`, and then per entry INSIDE the
  backend's own walk, through the `ScanBoundary` that call hands it.
- **An operation's own VOLUME scan** (`transfer/volume/preflight.rs`, the path a programmatic or MCP-started transfer
  takes when it has no preview to consume) — inside the backend's walk, same way, through a boundary armed with the
  operation's own stop.

**How a stop reaches inside a backend.** A backend crate can't name a `WriteOperationState` (`crates/` carry no
`tauri`), so the vocabulary is `cmdr_fs::volume`'s: a `ScanStop` handle over a `ScanStopSignal` the owner implements.
`WriteOperationState`'s impl forwards to `stop_or_park_sync` / `_async`, and `ScanPause`'s carries the preview's two
routes to "stop" — so neither can end up with its own reading of cancel-outranks-pause. The walk never touches the stop
directly: it threads a `ScanBoundary`, where reporting an entry and asking the boundary are one call
(`boundary.file(size).await?`), which is what makes a walk that counts entries without ever asking unwritable.
Per-backend granularity, what a stopped scan returns, and why it's an error rather than a partial result:
`crates/cmdr-fs/src/volume/scan_stop.rs` and `Volume::scan_for_copy_batch_with_boundary`'s doc. Cost measured at ~2 ns
per entry for the stop check, against ~1–3 µs for the syscall or round trip the entry already costs.

Two shared assertions in `volume::conformance` keep it honest per backend, since a scan that ignores its boundary still
returns the right numbers and nothing else in the suite would notice: `assert_batch_scan_stops_when_told` (all backends)
and `assert_batch_scan_asks_inside_the_walk` (the ones that walk a real tree).

**Why the owner is resolved lazily.** A preview walks detached from the operation that will consume it: the walk holds a
`preview_id`, the gate hangs off the operation, and the claim joining them lands when the user confirms — possibly after
the walk started. So `ScanPause::resolve_owner` runs at the walk's PROGRESS TICK, which is already off the per-entry
path, and a `OnceLock` keeps the answer for life (a claim is one-shot, and the `Arc` outlives the record). ❌ Don't move
the lookup onto the per-entry path: what makes this free is that an unpaused entry costs one atomic load, the same as
the cancel check beside it.

**The park's exit names every way the walk can be told to stop**: the operation's intent (which `cancel_write_operation`
sets BEFORE it wakes the gate) and the preview's own `cancelled` flag (which `abandon_claim` sets). ❌ Dropping either
leaves the thread on a gate nobody will open — the async volume walk parks on `wait_while_paused_until`, the local one
on the sync twin `wait_while_paused_sync_until`, and neither re-checks on a timer.

**The walk stops on the same answer the park exits on.** Both preview workers (`scan_preview/local.rs`,
`scan_preview/volume.rs`) ask `ScanPause::told_to_stop` per entry AND when deciding whether they settled as cancelled,
❌ never the preview's flag alone. The flag rises only when the operation's task reaches `abandon_claim`, after the
cancel has already woken the walk, so a walk reading only the flag could finish the tree in that gap and publish a
complete result for an operation that's over (#869;
`scan_pause_tests::a_woken_walk_stops_on_its_owners_cancel_before_the_claim_is_abandoned` holds the gap open).

**The watchdog has to know.** A paused scan counts nothing, which is precisely what `ScanWatchdog`'s 60 s inactivity
bound fires on, so holding Pause would have ended the scan with "stopped responding" — the user's own click reported
back as a dead share. `note_parked` suspends the budget; `note_resumed` restarts the clock from now, so the pause is
never charged against it.

## Bounding the scan

A preview had no bound of any kind. That is survivable while a walk can only end, and it stops being survivable the
moment the volume under it can stop answering: a `stat` on a wedged kernel mount blocks until the mount is forced down,
observing no cancel flag and returning nothing, so the preview stayed in flight forever. The pre-confirm dialog spun on
`0 bytes / 0 files / 0 dirs`, and a transfer already confirmed waited with it, because it parks on the same preview.

**Why inactivity, not duration.** A legitimate scan of a large tree over SMB runs for minutes, so any total-duration cap
either cuts real work or is too generous to catch a wedge. What separates "slow but working" from "dead" is whether the
walk is still COUNTING: every entry a backend hands back is proof the far end answered. `ScanWatchdog::note_progress`
records that proof from both workers' progress paths (fed BEFORE the emit throttle on the volume path — the throttle is
a UI rate limit, not evidence about the device), and the watchdog fires only after `SCAN_INACTIVITY_LIMIT` (60 s) with
nothing counted.

**Why 60 s.** It sits above every bound the layers below own, so their better message wins whenever they have one: a
direct-SMB request gives up after ~50 s (20 s to the socket, then 30 s of server silence), and the IPC scan deadlines
are 30 s. What's left underneath is the case with no bound at all, and that's what this catches.

**Why the watchdog publishes.** It can't ask a wedged walk to stop and report, so it settles the preview
(`ScanOutcome::Error`) and emits `scan-preview-error` with `timed_out: true` itself, leaving the walk detached behind
it. It also sets the cancel flag as a courtesy: a walk that is merely slower than we believed reads it and stops working
for a dialog that has moved on. `claim_outcome` is the one-shot CAS both the watchdog and the worker pass through, so
exactly one publishes and a late walk can't contradict a timeout the user has already been shown. ❌ A new terminal path
in either worker owes that claim: skip it and two publishers race, which is the whole failure this CAS exists to make
unrepresentable.

**What it reaches.** The pre-confirm dialog renders an honest notice with a retry
(`src/lib/file-operations/transfer/DETAILS.md` § "When the dialog can't find out"). A CONFIRMED transfer's wait already
turns `ScanOutcome::Error` into that operation's failure (`await_claimed_preview`), so the same bound also ends the
post-confirm hang — with the watchdog's message, which is why that message is written for a person to read.

**The log is the other half.** `grep scan_preview` over the reporting user's multi-megabyte log returned nothing: the
module had two `debug!` calls, neither at scan start. Every preview now logs one INFO at start (sources + volume), a 5 s
DEBUG heartbeat with counts and time since the last one, and an INFO (or WARN, on a timeout) at the end, all under the
`scan_preview` target, so the next hang answers "did it start, did it progress, how did it end" without guessing. Those
lines name the first source as a quoted `path=` field (`ScanTarget::log_label`), while the timeout message keeps the
plain `label`: bare, a report's redactor read the ` trip` of `Summer trip on volume root` as prose and shipped it.

**A completed preview logs the WALK's totals, not the watchdog's counters** (`note_completed`, which takes a
`ScanTally`). The counters only move on the progress tick, and that tick is on the
`fileOperations.progressUpdateInterval` timer, so a scan finishing inside one interval never feeds them: the settle line
read `0 files, 0 dirs, 0 bytes` over a fully walked tree, which is what every preview in a production log said,
three-file folders included, and it sends whoever reads it chasing a phantom scan bug. ❗ The cancelled and gave-up arms
keep reading the watchdog's own counters on purpose (`note_settled`): there are no totals, and "how far we got before
stopping" is the number worth having.

**Testability.** `ScanPreviewEventSink` (mirroring `OperationEventSink`) keeps both workers off `tauri::AppHandle`, so
`scan_watchdog_tests.rs` can point a real walk at `test_support::WedgedVolume` — every future parks forever — and watch
the preview settle anyway. A network drop isn't repeatable; a volume that never answers is exactly repeatable and
reaches the same code.

**Trash is the one operation that doesn't wait.** `trashItemAtURL` is atomic per top-level item, so a trash walks
nothing: there is no second walk to serialize against and no cached result to consume, and waiting would be pure delay —
a long one on a big tree. `trash_files_start` therefore passes no `preview_id` and frees the preview outright, because
nothing downstream will read it and the dialog deliberately skips its own cleanup after a confirm (on the DELETE path
the operation DOES consume it). Pinned by `a_trash_frees_its_preview_instead_of_waiting_on_it`.

**Misses are always a re-walk, never a hang.** An unknown `preview_id` (evicted, or stale from a reloaded window) and a
refused claim both leave the operation with no claim at all, so it proceeds straight to its own foolproof scan.

**The progress bridge.** `scan-preview-progress` is keyed by `previewId` and carries no `operationId`, and nothing else
emits for an operation that is only waiting, so without a bridge every scan-phase surface would render zeros rather than
live counts. Each preview tick for a CLAIMED preview is republished as the owner's `write-progress` in
`phase: 'scanning'` (`scan_bridge::forward_scan_progress`), alongside — never instead of — the preview event, since a
pre-confirm dialog may still be watching the same preview by id. `files_total` / `bytes_total` stay 0 through the scan;
the index expectation rides `expected_*`, which every surface already treats as a hint.

⚠️ **The opening tick's ORDERING is load-bearing.** `row.progress` must stop being `null` immediately rather than at the
next `progress_interval_ms` boundary, which on a preview near its end may never arrive. But `spawn_managed` inserts the
record, runs admission, and only THEN calls `emit_changed()`, while the frontend store's `applyProgress` early-returns
for an id with no snapshot row yet. A tick that beats its own `operations-changed` is discarded and the row stays blank
— exactly the case the tick exists for. So `emit_initial_scan_tick` fires AFTER `emit_changed`, for a `Queued` row as
much as a `Running` one (the queued row renders the scan line too, and its task may not spawn for minutes).
`scan_bridge_tests` asserts the ordering against the manager's broadcast counter, not merely the tick's existence.

**Pause is NOT a special case here.** A scan-waiting operation is `Running`, and it pauses like any other `Running`
operation: the record flips to `Paused`, the gate is set, and the walk it is waiting on parks on that same gate
([The park](#the-park)). ❌ Don't reintroduce a refusal. The refusal that used to live here answered "it pauses the
moment it starts writing" and then let an 80,000-file move run to completion, because the scan is the minutes-long part
of a big transfer and nothing parked during it. The gate also carries the request across the handover: whatever sets it
during the walk is still set when the driver takes over, so `pause_all` issued mid-scan cannot be lost.

**Two leaks the wait creates, and their hooks.** (1) Every exit from the scan-wait has to reach `on_settled` or the row
leaks and its lane stays reserved; the operation's task owns that, not the detached scan worker, and `free_and_remove`
also abandons any claim still held (the panic / quit-drop net). (2) `cancel_if_queued` removes a Queued record WITHOUT
ever running its `DeferredStart`, which is where the wait and its cleanup live — so it calls `abandon_claim` explicitly.
A `Queued` op cancelled before admission is the ordinary case on a busy lane, and without the hook its walk would keep
going for an operation that no longer exists while its result sat until a TTL sweep. These are separate leaks and no
single test catches both.

**The lanes are reserved from confirm**, and this is the one genuinely contested decision here. For: with
`LANE_BUDGET = 1` a transfer confirmed while another runs on the same lane is admitted as `Queued` and the existing
auto-queue path backgrounds it with no new code; and admission is oldest-first, so operations run in the order the user
confirmed them, which they did NOT before (A dispatched only after its scan, so B, confirmed second with a finished
scan, took the lane first). Against: an operation scanning for three minutes holds a lane it is not writing to, so a
destination device can sit idle. Matching confirm order is a correctness property and better utilization is an
optimization, so reserve from confirm. Two-phase reservation (scan without lanes, request them at write start) costs the
invariant that `Running` means "admitted and holding its lanes" and adds a second admission point that can leak a lane:
reach for it only if the idle-device cost shows up in practice.

**Two behavior changes worth naming.** Eject is disabled from confirm rather than from first byte (the operation is
committed, so that is right, but it is new). And an operation confirmed onto a busy lane is `Queued` from registration,
so the progress dialog's one-shot `listOperations()` seed sees `queued` immediately and the auto-queue path mounts and
unmounts the modal within a frame or two, with a toast and a queue window. That flash is not new, only more frequent;
fixing it properly means moving dispatch out of the dialog.

**Archive routes await but do not reuse.** `copy_into_plan.rs` plans its changeset with its own `dir_read::walk` and
never calls `take_cached_scan_result`, so `preview_id` is threaded through `route_archive_copy_into`, `compress_start`,
and `route_archive_delete` for the WAIT alone: it restores the serialization the frontend's scan-wait used to provide.
Without it, ⌥F5's sampling preview and the planner's walk would run down the same tree at once, which is what costs on
MTP and SMB. The duplicate walk itself is pre-existing and out of scope; teaching the archive changeset planner to seed
from a `CachedScanResult` is real work with its own correctness questions.

**Testing the scanning window.** E2E fixture trees are deliberately tiny and `data-scan-state` signals "counting done",
the opposite of what a scanning-phase test needs to hold, so `set_test_scan_preview_delay` (an IPC override behind the
`playwright-e2e` feature, falling back to `CMDR_E2E_SCAN_PREVIEW_DELAY_MS`) holds every worker at its starting line for
a set number of milliseconds. Per-test rather than per-process, so one spec's window doesn't slow the whole run.

## The pre-flight conflict check

`conflict_preflight.rs` is the transfer dialog's "which of these would already collide at the destination?" check:
`VolumeScanError` (the refusal vocabulary), `SourceItemInput` (the FE's per-item input), and
`scan_volume_for_conflicts_within`, the whole budgeted check. `commands/file_system/volume_copy.rs`'s
`scan_volume_for_conflicts` is a thin `#[tauri::command]` wrapper that calls it with the production
`CONFLICT_CHECK_BUDGET` (30 s); the split exists so a test can hand the inner function a budget it can wait out
(`conflict_preflight_tests.rs`, `#[path]`-attached the way `conflict.rs`'s test suites are).

Distinct from `conflict.rs` (which resolves a clash a write has already hit) and from `scan.rs` / `scan_preview.rs`
(which size a transfer rather than check for collisions).

**A check the dialog no longer wants stops.** The dialog mints a check id; the command holds a
`ConflictCheckRegistration` (`conflict_checks.rs`) for the run and passes its token in, and `cancel_conflict_check`
(dialog closed, or target changed) cancels it. Every leg races the token (`unless_cancelled`, biased to the cancel) and
the source-stat fan-out stops pulling new paths, answering `VolumeScanError::Cancelled`; a leg already talking to a
device finishes detached, as on a timeout. A cancel that beats its check leaves a cancelled token the check picks up on
arrival. A closed dialog's 200k-path check used to run on for 10.9 s beside the next one (dev log, 2026-12-12, #1950).

**One budget for every leg, not one per leg.** Two volume resolves (a `.zip`-crossing path probes the network), the
source batch stat, and the destination scan can each reach a device that has stopped answering, and each takes what's
LEFT of `deadline` rather than a fresh timeout, because four legs with their own timeouts add up to a promise nobody
wrote down.

**The destination answers first, by name; the source is read only for what collided.** A backend matches names alone (an
item's kind and size only ride into its collision), so the check scans the destination with the caller's name-only
items, then reads the source side of each COLLISION (`correct_source_sides`). A paste into a folder holding none of its
names reads no source at all: 200,000 items into an empty folder answer in 175 ms in a release build, where stating
every source first took 2.6 s and the 20-clash case 19.5 s (`crates/cmdr-operations/examples/conflict_check_bench.rs`,
macOS 27.2 APFS, 2026-12-13, no pane holding the source).

**The optional source-stat leg gets a sub-budget, never the whole deadline.** When `source_volume_id` + `source_paths`
are supplied and something collided, `stat_source_paths` resolves each colliding source's real `is_directory` + size. A
watched pane listing answers first (`Listings::authoritative_listing`, one lookup per parent folder), because a paste's
sources almost always sit in a folder a pane shows and a stat isn't always cheap: MTP lists the whole parent per stat,
so 16 concurrent stats of a 101-photo paste queued sixteen 818-entry listings of `/DCIM/Camera` (`ERR-44S2Q`). The rest
take one `Volume::get_metadata` per top-level path, `SOURCE_STAT_CONCURRENCY` (16) in flight, strictly O(top-level
items) and never a subtree walk. ❌ Don't swap this back to `scan_for_copy_batch`: a batch of exactly one path takes a
fast path straight into `scan_recursive` on SMB and SFTP, so a single directory source would walk its whole subtree (a
119k-file folder ate the entire 30 s check budget, `ERR-AYVM4`). This leg runs on
`deadline.fraction(SOURCE_STAT_BUDGET_DIVISOR)` (3, so it gets 10 s of a 30 s budget) because its failure is non-fatal —
a fallback to the FE's name-only items — while the destination scan is not: sharing one deadline would let a wedged
source spend everything (when it ran first, the destination scan then failed instantly and the user read a timeout
blamed on a device the check never asked). `merge_source_sides_from_stats` folds the stats over each collision's source
side so dir-vs-dir collisions classify as silent merges; back-compatible when the caller omits the source volume. For a
single named transfer it binds the destination-name hint to the explicit original source path, taking type and size from
that source's stat; batch hints match by basename. The destination leaf contract: `src/transfer/DETAILS.md` § "Named
destinations".

**`drop_self_collisions` removes the collisions naming a source itself**, so a same-folder paste (a duplicate, which
both engines auto-rename silently instead of asking about) doesn't announce every item as its own conflict. It answers
with `routing::landings_on_a_source`, the engines' own predicate batched by hashing each side's identity once (❌ never
pairing every source with every clash: 20 clashes against 200,000 sources took 19.5 s, 100,000 never finished), off the
async workers, which is what keeps the dialog and the write agreeing about which clashes are real (canonical:
`src/transfer/DETAILS.md` § "Self-collision (duplicating in place)").

## Routing a transfer

`routing.rs` answers the two questions every cross-volume transfer asks before it starts, and owns the fork it takes
from the answers. It exists because that whole shape used to live inside the three `#[tauri::command]` bodies in
`commands/file_system/volume_copy.rs`, which build a `TauriEventSink` at the edge — so it was reachable only from a
window, and a backend caller (an approved suggestion group starting an op with its own injected sink) could reach it
only by duplicating it.

- **`resolve_source_volume(volume_id, first_path)`** routes a batch that a ROUTE serves to that read-only volume, and
  returns which route it was as an `Option<RoutedKind>`. Two routes qualify: an archive-inner batch goes to its
  `ArchiveVolume`, and a path inside a repo's virtual `.git` trees goes to the repo's `GitPortalVolume`. The first path
  decides, because `one_source_volume` refuses a batch that straddles a route first (next bullet). A cheap string
  pre-filter (`volume_registry::app_path_routes_over_its_parent`) keeps a plain path off the parent-aware resolve
  entirely, and it is deliberately narrow at the edges: the `.zip` FILE itself is a plain file copied through its parent
  volume, and a `.git` path counts only while the portal is switched on.
- **`source_on_another_volume` looks at every source, but asks each folder once** (`src/routing/source_routes.rs`). A
  repo's `Browse snapshots` row and its real files share one folder, so no folder answers for its items: a move of the
  mix would end half-done. What a folder can say is `OperationVolumes::routes_in_folder`: every name in it routes
  (inside an archive), exactly these names do (`Browse snapshots`), or ask each path (a `.git`). `SourceGate` keeps that
  for a run of paths in one folder, reads each name, and asks a path spelled in a way of its own by itself, so the
  answers are `routes_over_its_parent`'s own. It lives for one pass, ❌ never across operations. **It tells routes
  apart, not disks**: a plain path is the named volume's, whatever is mounted or linked there. A share reached that way
  is `share_links.rs`'s question.
- **A routed source is the whole point of the routed shape.** Neither namespace has an inode, so a source left on its
  parent volume takes `copy_between_volumes`'s both-local fast path against a path `std::fs` can't stat: the scan finds
  nothing, the preview caches zero files, and the transfer dialog sits on "Verifying before copy" until it ends in
  "Couldn't finish copying". Routed, both read with `open_read_stream` and walk with `scan_for_copy` on the cross-volume
  engine. The same generalization runs in `Operations::start_scan_preview` (`scan_preview.rs`, `scan_source_volume`),
  which sizes the transfer before it starts.
- **`RoutedKind` rather than a bool, because the two routes part ways on a MOVE.** An archive can delete its source
  entries after the extract lands (the compound move-out op), a snapshot cannot: a file in a branch snapshot has no
  inode to remove. So `start_volume_move` refuses a `GitPortal` source with the typed `ReadOnlyDevice`, named for the
  source volume, before the destination is even resolved. A `GitPortal` DESTINATION is refused the same way in both
  `start_volume_copy` and `start_volume_move`: every mutation on that volume answers `NotSupported`, so a drop onto a
  snapshot would otherwise start and die on its first write. A `.zip` destination is NOT this case; it routes to the
  archive-edit driver, which really does write.
- **`resolve_dest_path(dest_volume, dest_path)`** expands `~` for LOCAL volumes only (on a share, `~` is an ordinary
  folder name) and then root-anchors, typed (`cmdr_fs::volume::anchor_at_root`, an `AppPathBuf` answer: a Windows
  `Path::join` put a `\` into a POSIX volume's destination). The transfer dialog's box is volume-relative (`/photos`,
  with the volume in a dropdown beside it) while a pane sends the absolute path it displays; the anchor is idempotent,
  so neither caller has to know which it holds. A local volume's destination the OS spells (`C:\x\dst`) reads as
  machine-handed outside text (`from_external_text`) and anchors again. Text naming another volume, or holding a `..`
  (the app resolves one on its volume before a start sends the box), is refused, a start's as `DestinationNotFound`; the
  text is app spelling (escapes live), so an escape in it is the prefill's own address. Skipping it is what made a 360
  GB move into an SMB subfolder fail instantly (ERR-XCP5Q): `SmbVolume` read `/photos` as a path outside its mount and
  answered `NotFound`. A copy or move anchors BEFORE its destination resolve (`routing::destination`), since a `.zip`
  boundary is confirmed at the place the path names: unanchored, `/z/box.zip` on a drive rooted at `C:/` (or a folder
  volume below `/`) confirmed nothing, and a copy into the zip fell through to the local engine as
  `destination_not_a_folder` (#1369; `routing::tests::a_volume_relative_destination_still_routes_into_its_zip`).
- **`start_volume_copy` / `start_volume_move` / `start_volume_compress`** are the three entry points (the window's copy
  and move come in through `EarlyTransfer::begin_copy` / `begin_move`, § "An id before the checks"); extracting one
  whole archive has its own (§ "Extracting a whole archive"). Between them they cover the plain cross-volume engine,
  copy/move INTO a zip (one `{ add }` changeset), move OUT of one (the compound extract-then-delete op), and compress
  (seed an empty archive, then copy into it). Each takes an injected `Arc<dyn OperationEventSink>`; the IPC commands
  build the sink and pass it in, nothing more.

**A route that cannot hold a binding refuses the transfer rather than running it unbound.** The archive-changeset routes
(copy or move INTO a zip, move OUT of one) plan their work from their own `dir_read::walk` instead of the per-source
engine, so they have nowhere to apply an `ExpectedSources`. Dropping one silently would be the exact failure a binding
exists to prevent, and nothing downstream would ever say so, which is why `route_cannot_hold_a_binding` turns it into an
error the caller sees. Extract itself is unaffected: it resolves to an `ArchiveVolume` SOURCE and runs through
`copy_between_volumes`, which is bound.

**Decision: an extract has no operation type of its own.** **Why**: pulling entries out of a `.zip` is a copy whose
SOURCE volume happens to be an `ArchiveVolume`, which `resolve_source_volume` arranges. `ArchiveSubkind::Extract` is an
operation-log label describing what a copy was for, not a second driver. A `WriteOperationType::Extract` would need its
own lane rules, its own conflict handling, and its own progress accounting, all of which already exist and already work.
Extracting a WHOLE archive is that copy too; what it has of its own is a start (`Operations::start_extract`), because
its sources and the folder's name are only known once its turn comes (next section).

**Decision: a compress over an existing archive overwrites it, and this module does not refuse.** **Why**: the seed is
unconditional and the prior bytes aren't retained, which makes it the one transfer here that can't be reversed at all.
That is a fact to DISCLOSE before someone commits to it (the review surface's job), never a refusal in the engine: if a
person can do it from the dialog, an operation they approved does the same thing. Same rule as § "Binding the sources".

## Extracting a whole archive

`extract/` (#728). `Operations::start_extract` takes one archive FILE and a destination folder, and registers an
ordinary copy of the archive's root with a planner aboard (`src/transfer/volume/sources_at_turn.rs`,
`SourcesAtTurn::Planned`). Once the copy is admitted, `src/extract/plan.rs` reads the archive and settles which copy it
is:

| Landing                                                    | Sources                    | Name                                  |
| ---------------------------------------------------------- | -------------------------- | ------------------------------------- |
| `OwnFolder`, the archive holds one folder and nothing else | that folder                | its own, counted up when taken        |
| `OwnFolder`, anything else (a single file too)             | the archive's root, as ONE | `archive_stem`, counted up when taken |
| `Loose`                                                    | every top-level entry      | their own, clashes per the policy     |

A link beside the only folder is something else: it needs a place too, and it may well lead to that folder.

- **Decision: the plan is made at the turn, ❌ never at the start.** **Why**: a queue can hold two archives named the
  same. Both starts would see "photos" free, and the second extract would merge into the first one's folder. The archive
  can also change, go, or be unlocked meanwhile. So the start only finds the volume that serves the archive.
- **`OwnFolder` is one source with `TransferLeaves::single`**, so the merge walk makes the folder and journals it, and
  an undo takes it away. ❌ Never `create_directory` beside the copy: no row would name that folder.
- **The folder is always a new one, ❌ never a merge** (`src/transfer/volume/free_folder_name.rs`;
  `WriteOperationState::root_must_be_new`, set at the turn). A file, a folder, or a dangling link takes a name, and a
  destination that can't say whether a name is taken ends the operation. The serial driver counts the name up in its own
  look (`landing.rs::name_at_destination`), so no clash comes up and no policy is asked. A scan, a space check, or a
  pause can still pass between that look and the walk's create, so a create that answers "already there" for that folder
  ends the walk before its first write (`CreatedPaths::take_root_is_taken`), and the driver walks again under the next
  free name. Only while something is there, and for 100 names at most: a WebDAV server that makes no folders answers
  MKCOL with the 405 of a taken name every time, and then the create's own answer ends the extract. A drop that runs the
  level's prepare again finds the folder this walk made (`CreatedPaths::made_folder`) and carries on in it. One that a
  dropped server made without saying so counts as taken, and stays there empty.
- **An own folder whose name the destination refuses lands under the archive's name** (`Trip: Rome/` out of `trip.zip`,
  onto a stick that takes no `:`). With that one refused too, the person is asked, as about any refused name (§ "A name
  the destination refuses").
- **A top-level link lands as any link of an archive does** (`src/transfer/volume/DETAILS.md` § "An archive's links land
  last"): with the root as the source the walk notes it, and `Loose` picks it as a source of its own. Where the
  destination holds no links it's a counted skip there.
- **What stays in the archive wherever it lands is a counted skip**: a name no folder takes (`NameRefused`).
- **The password is asked for before the folder is made** (`ArchiveVolume::check_password`, the first locked file). The
  copy would find out too, with a "photos" already there, and the next try would land in "photos (1)". A stored file
  bigger than 16 MiB only shows a wrong password at its end, so there the copy does find out.
- **An archive with nothing in it completes** with zero files. One that left while the extract waited ends as any queued
  copy whose sources left does (`queued_sources.rs`), asked of the folder holding it: the archive's own volume can't
  tell a file that's gone from one that doesn't open.
- **A stop doesn't wait for the read**, which runs on a task of its own and finishes behind it. A parse has no stop of
  its own, so a big compressed tar keeps a thread until it's through.
- **A Retry calls `start_extract` again** (`RetryStart::Extract`), so it reads the archive anew and picks a new free
  name: what the first try landed stays where it is.
- **Decision: a destination inside an archive refuses** (`ReadOnlyDevice`, side destination), though a zip takes a copy.
  **Why**: that driver plans its own walk of sources known up front and has no turn to settle a name in.
- **A file that turns out to be no archive refuses with `ArchiveEntryDamaged`**, naming it: the one existing refusal
  about the file's contents.

**`Operations::examine_archive`** (`src/extract/examine.rs`) answers what an extract WOULD do, for the dialog, from the
same index and the same naming rule (`plan.rs::own_folder`). It answers `Unknown` where the contents list means fetching
the whole archive from a server (`ArchiveVolume::listing_fetches_it_whole`, an OS-mounted share included). It has no
deadline of its own; the command has (`apps/desktop/src-tauri/src/commands/file_system/extract.rs`).

The agent's `extract_archive` shares `ArchiveVolume::top_level` and ❌ not this start: it extracts a folder inside an
archive too, always loose, binds its sources, and refuses by its own rules (`crates/cmdr-agent-tools/DETAILS.md` §
"`extract_archive`").

## Binding the sources

`source_binding.rs`. An operation decided against files as they looked at review time can execute much later — an
approved op sits queued behind a forty-minute copy on the same lane, and a suggestion waits until somebody clicks
Approve. In between, a source can be edited, replaced, or swapped for a different file under the same name.

**`SourceFingerprint` is what lets an operation notice.** `Local { device, inode, content }` uses the identity the
kernel maintains; `Remote { normalized_path, content }` stands in for it where no inode exists (SMB, MTP, an archive).
Comparison is derived equality against a fresh capture, so a caller never writes the comparison itself.

**Decision: `LocalContent` / `RemoteContent` are `File { size, modified }` or `Directory`, not `Option`s.** **Why**: a
directory's own size and mtime move with every child write, so binding a proposed `delete ~/projects/cmdr/target/` to
yesterday's directory mtime would refuse it after any build — while `(device, inode)` plus "still a directory" is a real
identity worth holding it to. Two variants also make the two reasons a field could be empty impossible to confuse: "it's
a folder, so there are no bytes" and "the backend didn't report a size" are different facts, and an `Option<u64>` doing
both jobs is the same anti-pattern as `per_path`'s empty `Vec` (§ "Key patterns", the `scan_sources_internal` decision).
A directory that became a file mismatches on the variant alone.

**Decision: the EXPECTATION picks the namespace a source is checked in, not the call site.** **Why**: one entry point
can take two routes. `copy_between_volumes` hands a both-local transfer to `copy_files_start` and everything else to the
Volume engine, and a caller that fingerprinted its sources a week ago cannot know which route the operation takes when
its turn finally comes. Dispatching on the variant the caller actually holds keeps one binding correct on both routes,
and leaves the capture rule a single sentence: **fingerprint with `capture_local` when the source volume has a
`local_path()`, and with `capture_remote` when it does not.** The asymmetry that remains is honest: a `Local`
expectation is settleable anywhere, while a `Remote` one needs the backend that owns it, so the sync local-only path
drops it rather than guessing.

**The pre-flight runs INSIDE the operation's own task, not at approval.** `retain_bound_sources` (local, sync),
`retain_bound_sources_on` (Volume-backed, async), and `retain_bound_sources_with_sizes` (trash, whose `item_sizes` is
positional against the sources and has to be filtered in lockstep) sit at the top of the four starters' handlers, after
admission. The whole point of a fingerprint is to close the window between checking and acting; checking at approval and
acting an hour later would reopen it as wide as it goes.

- **Binding is all-or-nothing.** A source the binding doesn't name is dropped, not waved through: a caller that supplies
  a partial map has a bug, and guessing "probably fine" means acting on a file nobody reviewed. A caller that wants no
  checking passes no `ExpectedSources` at all rather than an empty one.
- **A check that ends the operation says how** (`CheckEnded`): `NothingLeft`, or `Cancelled` when the person cancelled
  while the sources were looked at (here or at the sources-gone question). Its terminal event is already out, so the
  caller emits none, and finalizes the journal from `CheckEnded::outcome`: ❌ never `Done` on sight, or the history
  calls a cancelled operation done. Pinned per route by `source_check_cancel_tests.rs`.
- **An operation the binding empties completes; it does not fail.** Every source already went out as a `Skipped` item,
  so the caller has its per-source answers, and a failure dialog on top would be the engine editorializing about a
  decision the person is entitled to make differently.
- **`journal_snapshot()` lives on the fingerprint** because the journal's mtime column is Unix SECONDS while a local
  fingerprint holds nanoseconds. Journal the nanoseconds and every undo reports drift and refuses (silently disabling
  undo); journal nothing and identity rests on size alone, so a same-size replacement gets renamed back in place of the
  original. A directory answers `(None, None)`: it has no bytes of its own to be held to.

**Nothing in the engine asks who started an operation**, and a test holds it there. `expected_sources` is an `Option` a
caller may supply; an unbound operation gets its sources back untouched, which is every user-started copy, move, delete,
and trash. `approved_op_parity_tests.rs` pins the consequence: the same transfer run bound and unbound agrees on the
destination tree, the completion counters, and every per-source event — a missing destination folder is created either
way, an Overwrite overwrites either way, a Skip skips in the same place either way.
`only_a_source_that_changed_is_treated_differently` states the one permitted difference positively, so the parity cases
can't be read as "the binding does nothing".

## Binding the targets

`target_binding.rs`, the twin of § "Binding the sources" for the place an item LANDS. A synchronize run is decided
against both trees as the person confirmed them, and runs later, item by item; meanwhile the file it would overwrite can
be edited, or something can appear where the plan saw nothing.

**`TargetExpectation` is `Absent`, `File { size, modified }`, or `Directory`**, read through the volume
(`Volume::fresh_metadata`, since a phone answers a plain stat from a listing up to five seconds old; a link reported as
a link), so a local disk and a share answer in one set of units: bytes and whole Unix seconds, the units the listing
that built the plan gives. A field the expectation leaves `None` isn't compared (MTP has no times); one it names that
the live entry can't answer is a mismatch, ❌ never a match. A folder is only "still a folder", for the reason
`LocalContent::Directory` is; that's safe for a synchronize run's folder delete only because the run never deletes a
folder recursively: it removes one only once it's empty (§ "Synchronize"), so a file that appeared inside since the
review keeps it.

**Decision: the check sits INSIDE the cross-volume conflict resolver, right after the policy is reduced and before any
write.** **Why**: a clash is the only moment a landing can be destroyed, and the resolver is the last code that runs
before the write, so the window between checking and overwriting is one stat. `resolve_volume_conflict` asks `gate_on`,
through the destination volume, by the landing's app path. The binding rides on the operation's state
(`expected_targets`, shared with every part of a run), so no driver signature changed and every caller that passes none
resolves its clashes exactly as before.

**Decision: only the cross-volume engine runs a target binding.** **Why**: its one caller, the synchronize run, drives
the cross-volume copy engine for every pair, both-local included, and the local engine's resolver holds OS paths, so a
gate there would cross back to app paths for no caller. The local `resolve_conflict` `debug_assert!`s that no binding
reached it; a caller that binds the native engines adds the gate there first.

- **An `Absent` expectation skips ANY clash, whatever the configured policy.** "There was nothing there" is the only
  thing the person agreed to write over; a configured Overwrite never reaches something that appeared since.
- **All-or-nothing, like sources**: a clash at a landing the binding doesn't name is unverifiable and skips.
- **A skip keeps its typed reason** (`SkipReason::TargetChanged`, or `UnverifiablePrecondition` for an unnamed or
  unreadable landing) in the binding, keyed by landing, so the operation that owns it can put the reason on the item's
  `source_item_done` (`skip_reason`). The reason vocabulary is the rollback's `SkipReason`, extended, ❌ never a
  parallel enum: a person meets one set of "why we left it" answers. The source binding's own skip reads the source once
  more to say `Drift`, `SourceGone`, or, for one that can't be read, `UnverifiablePrecondition`.
- **Dir onto dir never reaches the gate**: it merges without a clash (`transfer/volume/CLAUDE.md`), and every clash
  inside the merge is at a landing the binding doesn't name, so it skips. Whoever holds a folder to `Absent` re-checks
  it before the transfer starts, as the synchronize run does per item.

## Synchronize

`synchronize.rs` + `synchronize/` (`start.rs`, `plan.rs`, `run.rs`, `parts.rs`, `part_sink.rs`, `retry.rs`). One managed
operation (`WriteOperationType::Sync`) that carries out a reviewed plan of copies and deletes between a left and a right
root on any two volumes. The plan is the app's (`cmdr-sync`, mapped onto `SyncStep`s); the engine's half adds order, a
per-item re-check, and one queue row, progress stream, pause, and cancel. It writes nothing itself.

**Decision: every item goes through the driver its kind already has.** **Why**: each driver already holds the hard parts
(per-file streaming, cancel and pause inside a file, conflict handling, the temp+rename overwrite, the volume delete's
walk and mount wall, the OS trash's refusal vocabulary), and a second copy of any of them would drift. Copies run
through `copy_volumes_with_progress` (for EVERY pair, both-local included: the cross-volume engine reads any volume),
permanent file deletes through `delete_volume_file_read_as`, trashes through `trash_files_with_progress` on the blocking
pool, and a set-aside through `move_within_same_volume_with_progress`.

**❗ Nothing comes between a file's re-check and its delete on a volume without links** (a phone, an object store):
`delete_volume_file_read_as` hands the walk what the re-check read, so the walk asks nothing again. **Why**: on a phone
that question lists the whole folder, seconds in which somebody can save the file. A file of a replaced entry gets a
look of its own where it was set aside (`run_replacement.rs::remove_old_file`). Pinned by
`src/synchronize/remembering_phone_tests.rs`.

**Decision/Why: a run never deletes recursively.** A delete step is a FILE (or link), which goes by its route, or a
FOLDER (`TargetExpectation::Directory`), which goes only once it's empty, through `Volume::delete_directory` whatever
the side's route (an empty folder holds nothing to trash or set aside, and isn't journaled). Every backend refuses that
call for a folder holding anything, by contract (`conformance::assert_delete_leaves_a_non_empty_dir_intact` runs on
local, SMB, NFS, SFTP, WebDAV, S3, MTP, ADB, and the in-memory volume): the local kernel refuses atomically
(`ENOTEMPTY`), WebDAV and S3 list first and refuse (`NotEmpty`, or S3's `HoldsUnlistedItems` for keys it can't address),
MTP's manager refuses a non-empty folder, so the window there is the backend's own check-then-delete. A folder still
holding something is reported kept (`Skipped`, `SkipReason::DirNotEmpty`), never failed, judged by the error's class or
a listing that still finds an entry, ❌ never the message. A backend with no delete of its own (`NotSupported`) leaves
the folder, kept (`UnverifiablePrecondition`); any other refusal fails only that item. Why: the app's plan is the files
the person reviewed, and a recursive delete reaches what they didn't (entries the walk left out, a file that appeared
since, a child they skipped). `crates/cmdr-sync/DETAILS.md` § "Decisions" holds the plan's half.

**Order: every file delete first (in plan order), then every folder delete deepest first, then copies batched per
(direction, destination folder, overwrite)**, each batch ONE call into the copy engine, in the order each batch first
appears in the plan, then the type replacements, one after the other. A replacement's copies expect `Absent`, so a copy
never meets a cross-type clash, which no configured policy may resolve (`conflict::resolution_for_clash`).

**Decision/Why: a type replacement is ONE unit** (`SyncStep::{Copy, Delete}::replacement`, the replaced entry's path on
its side). Before any delete, the run re-checks the unit's copies' sources: when none still holds (or the unit has no
copy), every removal in it is skipped (`Drift`), since removing the old entry with nothing to put in its place is a
delete nobody asked for. A unit whose every holding copy is one the copy would leave out is held back whole the same
way, for that copy's own reason: an item no path reaches (`UnverifiablePrecondition`), a link this drive can't hold
(`LinkNotHeld`), a link that leads nowhere, or a folder holding only those (`run_removal.rs::replacements_held_back`,
asking `link_carry.rs::copy_would_land_nothing`, whose walk of a folder ends at the first file). **A file or link that
can't be READ ends the run there, before any delete** (no permission, a server that's out past the wait), but for a link
that would be stored as itself, which needs no reading. Pinned by `src/synchronize/broken_link_tests.rs`. A copy into a
unit whose place isn't empty (a removal held back, a folder kept) is skipped as held back (`TargetChanged`) and counted
in the run's `files_skipped`, ❌ never run into the file still there (the copy engine would fail the part on the file in
its way).

**Decision: what's real stays (#2388).** A run never replaces an entry with a link that leads nowhere, or with a folder
holding nothing but such links, whether the other side could store the link or not. **Why**: the link may be broken only
because a drive isn't plugged in, the entry may be the last copy, and a dead link is never worth it. **The cost**: the
two sides never match there, so every later mirror lists that row and skips it again; whoever does want the link deletes
the entry first. One file, one empty folder that replaces, or one link that works, and the replacement goes ahead, dead
links included. With nothing in its place, a broken link still arrives as a link. A plain copy or move where the person
picks Overwrite is their choice and never asks.

What counts as leading nowhere, and the reason the end of the run gives:

- **Its target is gone, or it leads to itself**: `BrokenLink`. So is one that has a target only beside its new place.
- **It leads back up its own path**, from where it is or from its new place: `NoContent`. Followed, it would land
  everything around it once more.
- **It leads to what the removal takes**: `LinkToDestination`: the entry itself, something in it, a place whose way goes
  through it, or, for a link the copy follows, a folder holding it (`photos` moved to a backup drive with a link left
  behind, then mirrored there: the only copy went, and a link to nothing took its place). Asked twice over, where the
  two sides' paths share a namespace (`replaced_by_link.rs::share_one_namespace`): by where both ends really are
  (`Volume::resolved_path`, folded names), and with the question every Overwrite asks (`replaced_by_link.rs`, #2436),
  which tells the entry by its node and walks each name on the way. ❗ A replacement needs that one itself: it clears
  the place first, so the resolvers never meet a clash. **Not covered**: a direct SMB connection with no mount on this
  machine, and a link INTO the entry on an NFS export. Neither can store a link, so the copy opens it while the old
  entry is aside, finds nothing, and the entry comes back; one sent to the dated folder stays there.
- **It works where it is, and stored as it is it wouldn't from its new place** (`../shared` with no `shared` beside the
  other folder, a full path of this Mac's on a server): `BrokenLink`, or `LinkToDestination` when it would lead to the
  entry itself or through it. Asked only at the replacement's own turn, since what it leads to may be something this run
  copies, and answered by the drive: a link holding that text is made beside the entry on a tracked temp, followed, and
  removed (`leads_nowhere_from`). That temp is recorded on a state of the question's own that names the volume, ❌ never
  on the run's, which writes to two: nothing would clear a link the drive kept, or a crash left. "Somewhere" is all it
  checks: a full path that names another file on the server replaces. ❗ For a link in an archive or a snapshot this is
  the only question that counts: it leads nowhere from in there, and opening it only shows that it's an entry
  (`src/synchronize/archive_mirror_tests.rs`).
- **Nobody can say**: `UnverifiablePrecondition`, for a target that won't open and whose place the volume can't name. A
  target nobody may read is there, so its link replaces.

**What no check can catch**: a target that goes between the look and the landing (the old entry is listed again in
between, `run_replacement.rs`), one that a later replacement of the same run takes away, and one on a drive that's
unplugged tomorrow.

**A link may lead into what a later replacement brings** (`Headers` into a new `Versions/Current`), so one that leads
nowhere at its turn is asked once more after the others (`run_removal.rs::replace_each`). A longer chain may need the
next mirror, and says so among the skipped.

**Decision: a link stays a link in a run, within one drive too (#2338)**, wherever the drive can hold it: the link lands
as itself and nothing behind it is read, counted, or needs room (`src/transfer/volume/DETAILS.md` § "A copy carries a
link as the link"). A folder it replaces goes entry by entry where the settings say. The comparison reads two links by
what they hold (`crates/cmdr-sync/DETAILS.md` § "Decisions"), so the next run finds nothing to do. Pinned by
`src/synchronize/one_drive_link_tests.rs` and the app's `sync/one_drive_link_test.rs`.

Pinned by `src/synchronize/dead_link_tests.rs` (both sides on a disk, for good and through the dated folder), and on a
live SFTP server, both ways, by the app's `sftp_transfer_safety_test.rs`.

**Decision: however a run ends, the old entry of a replacement or its full replacement is there under its name
(#2350).** `src/synchronize/run_replacement.rs`, for every unit whose removal is permanent
(`plan.rs::Replacement::for_good`). **Why**: the removal used to run with the other deletes, so a cancel, a full disk,
or an unreadable later file left neither.

1. **Whether it would land anything is asked again** (`why_it_lands_nothing`): the run may have copied for hours since
   the start, and a link may lead into the old entry by now, or nowhere.
2. **The old entry is listed again, whole.** Anything the review didn't name in it, or that changed since, holds the
   unit back, and none of it goes (`TargetChanged`; the folder holding something unknown reads `DirNotEmpty`). So does
   an item no path reaches (`UnverifiablePrecondition`, § "Two files under one listed name").
3. **It goes aside** (`DisplacedDestination`, recorded on disk first). A volume that can't rename it at all holds the
   unit back (`UnverifiablePrecondition`).
4. **Its copies run**, however many batches. The run holds the old entry itself, ❌ never in a copy call's
   `DisplacedLedger`, which settles at the end of that one call. Their verdicts wait until step 5 (`withheld`).
5. **Complete**: each reviewed file goes where it is now, checked once more and journaled under its own path, then each
   folder once it's empty, ❌ never the tree. What's left is kept as ` (recovered)` (`KeptAsideReason::LeftOfReplaced`).
   **Not complete**: the old entry goes back, and the part of a folder that had landed moves beside it as
   ` (unfinished)` (`ReplacementUnfinished`), ❌ never removed: Cancel isn't Rollback. A FILE at the name never moves:
   one of the run's own lands whole or not at all, so it's the full replacement or somebody else's, and the old entry is
   kept as ` (recovered)` (`NameTaken`).

- **Complete means as full as it can get there.** A step left out for good (a broken link, a link or a name the drive
  can't store, no contents) doesn't count against it; one left out because the review no longer holds
  (`NOT_AS_REVIEWED`), a step never reached, or a run that ended on a failure does. A cancel after the last copy landed
  finds it complete.
- **A cancel during the clean-up removes nothing more**: the replacement stays, and what's left of the old entry is kept
  as ` (recovered)`.
- **Units run last, one at a time**, so whatever ends the run before them leaves their old entries untouched, and at
  most one is out of place.
- **An entry that goes to the trash or into the dated folder goes first, then the copies land**, in the unit's own turn
  (`Runner::replace_by_route`), after the same question as step 1. Why not aside: both journal the path each file left,
  which History needs to put it back, and a set-aside entry would arrive there under its scratch name. It's never lost,
  but after a stop it's in the trash or the folder, not in place.
- **An object store renames no folder, and no object past 64 MiB** (`Volume::rename_work`), so there the entry moves
  file by file with server-side copies (`src/carry.rs`), each original going only once its copy is there, and only while
  it's still what the person reviewed (`Along::asks_again`) and wasn't saved during its copy (which takes minutes for a
  big one). `Volume::rename_as_listed` holds a file to its reviewed row with the look its rename starts from. For a big
  object, or one that doesn't match, its row is listed again, and a save in the one round trip between that row and the
  copy's own first look isn't seen. A move that stops halfway is gathered back the same way, by the run or by a sweep.
  **The cost**: one object at a time, a copy and a delete each on the way aside (a listing request more past 64 MiB),
  then a look and a delete each (or the way back). The person sees each file (`run_replacement_moves.rs`): named under
  the run's own numbers on the way aside, counted under `RollingBack` on the way back, which can't be stopped. On a
  store that gives no dates, nothing proves that a big file wasn't saved, so it stays and the run holds that item back.
- **A copy's row in History names the path it landed at**, also when its folder then became ` (unfinished)`. An undo
  finds nothing of the run's there and leaves the old entry alone.

Pinned by `src/synchronize/replacement_moment_tests.rs` (the run stopped after every single call to the drive), and
beside it `replacement_tests.rs` (every ending, both ways round, on the local disk, a server, and an object store),
`replacement_review_tests.rs`, `replacement_guard_tests.rs`, `replacement_sweep_tests.rs`, and
`replacement_progress_tests.rs`. On live servers: `tests/backend_suites/network_mirror_test_support.rs`.

**The room is checked before the first delete** (`src/synchronize/run_space.rs`), since the copy engine's own check
comes with each copy, after the deletes. The run walks its steps by the plan's sizes and finds the moment it needs the
most: a permanent delete frees its bytes, an overwrite needs its new file beside the old one, and a replacement needs
all of the new entry beside all of the old. The trash and the dated folder free nothing. ❗ A sync has no "anyway"
button, so the check never guesses against the person: a unit that's held back needs nothing, a side that can't or won't
say how much room it has isn't checked, and two sides that report the same size and free space are one pool, so what a
delete frees on one counts on the other. A folder copied as one step carries its files' sizes
(`apps/desktop/src-tauri/src/sync/steps.rs`). `SpaceShortfall::Proceed` skips it all, as for a copy.

**The per-item re-check, right before each item acts.** A delete's item against its expectation (gone already is `Done`,
`source_removed: true`, as `delete/already_gone.rs` answers, unless its folder still lists it, § "Two files under one
listed name"; changed is `Skipped(TargetChanged)`). A copy's source against its fingerprint
(`SourceFingerprint::still_holds_on`, the expectation picking the namespace, so capture it with `read_local` on a volume
with a `local_path()` and `read_remote` otherwise, on the full path) and its landing against its expectation, both for
every item of a batch right before the batch starts, together with the folders the batch lands in
(`src/synchronize/run_landing_folder.rs`: each one the review saw, or one still to make). The window that leaves before
a later item of a big batch writes is closed at the write itself: the target binding (§ "Binding the targets") is on the
run's state, so every clash asks again inside the resolver. A source that changes after its batch started is copied as
it is then; that writes newer bytes, never over anything unreviewed. A mismatch skips the item with its typed
`skip_reason`, and the run goes on. A skip the copy engine decided keeps the engine's own reason (`NameRefused`,
`NoContent`, `BrokenLink`, `LinkNotHeld`). Without one, a file reads as `TargetChanged` (the engine skips one with no
reason only for a clash at its landing), and a folder only when the binding skipped a clash inside it. Any other folder
says no reason (`None`): its children stayed behind for several, and nothing there changed.

**Decision: each part runs on a state of its own that obeys the run's controls (`WriteOperationState::child_of`).**
**Why**: a state carries its journal (through its `OpScope`) and the per-transfer facts the drivers read off it: the
journal volumes, the destination's name rules (resolved once), the entries placed, the policy cell. A run copies both
ways, so one state can't hold one direction's facts for both. A part SHARES what a person or the engine reaches the run
through by id: the intent cell, the pause gate, the conflict slot, a "Skip all" about refused names, the outage wait,
the human-wait clock, the target binding, the items no path reaches, and child cancel tokens of the run's. So Pause and
Cancel on the run's row reach whichever part is running at its own boundaries, and a part's failure drain stays inside
the part. ❌ Never a conflict slot of the part's own: a run's policies are Skip and Overwrite only, so no clash prompts,
but a refused name asks whatever the policy (§ "A name the destination refuses"), and with its own slot neither an
answer nor a cancel reached it. Pinned by `synchronize/control_tests.rs`.

**Decision: a run journals no row of its own; each kind of work journals as the ordinary operation it is.** **Why**: the
rollback planner picks a row's inverse from its operation's KIND (`cmdr-operation-log`'s `action_table.rs`), so one
`Sync` row holding copies beside trashes would need a per-row kind, a planner that reads it, and a schema step. As
parts, today's eligibility rules hold untouched: new copies (`Copy`), trashes (`Trash`), and set-asides (`Move`) are
undoable; permanent deletes (`Delete`) aren't; and an overwrite makes only its own part un-undoable, because overwriting
copies are a part of their own (`PartKind::Copy { overwrite }`). Up to one part per kind and side. `start_sync` returns
every part's id in apply order (`SyncStarted::part_operation_ids`), minted before admission so the caller holds them at
once, for `undo_operations` (which reverses newest first). ❗ Every part's row says when the run's FIRST part opened, so
the start times tie and both that undo and History's list fall back to the reverse of the apply order: a plain copy
opens the copy part before a replacement's old entry goes aside, and undone by its own later start, that entry met the
replacing copy still at its name (`synchronize/undo_tests.rs`). A part's row opens when it first acts, so a part whose
every item was skipped journals nothing, and an undo reports its id as unknown. The run's own id is its queue row's; it
has no `OpKind`, and `journal::op_kind_of(Sync)` is `None`.

**One progress stream.** A part's driver counts from zero; `part_sink.rs::PartSink` carries each frame onto the run's
counters (`Rebase`: what finished parts counted, plus one item and its size hint per step not yet reached) and emits it
through the RUN's state, so the run's ETA, `last_progress`, and stall watchdog read the run's numbers. A part that was
stopped or failed counts what it did, and its rest stays to do (`Rebase::stop`). It withholds a part's terminal events
(the run emits one `write-complete`, `write-cancelled`, or `write-error`, then `write-settled`) and its per-source
verdicts (the run reports each STEP, with the reason only it knows). Accepted gaps: the status cache row between frames
shows the part's own counts until the run's next tick, and the live transfer tree is the part's, so the run's row shows
none.

**Stopping and failing.** The run parks and stops before every item, and a part's driver inside itself. A cancel keeps
what was done (`RollbackSupport::Synchronize`: deletes and overwrites can't be put back mid-run; History undoes the
parts). A failed part ends the run with that part's error; a refused trash fails only its item, as in a trash batch, and
the completion carries `refused`.

**What the completion counts.** One per step, plus the files the copy engine left out inside a folder that copied as one
step: that folder reads as `Done` when anything landed, so without them a skipped file would be in no count at all.
**Why each was skipped is counted the same way** (`skip_reasons`, `src/synchronize/tally.rs`, #2289): a step's typed
reason, plus the engine's own reasons for files inside a folder that copied as one step, ❌ never both for one item. A
clash inside such a folder counts as `TargetChanged` (`clashes_inside`), since the review saw nothing there. What's left
without a reason is in `files_skipped` alone. WHICH items is #261's. A step that couldn't be done (an empty folder that
wouldn't go) is left out as `Failed`, ❌ never counted as synchronized; what the trash refused is in neither count, only
in `refused`, as in a trash batch. The tally goes into the run's `endings` once nothing can be undone any more. A part
keeps a record of its own for its history header (`parts.rs`), in steps: its state's one is a single driver call's, in
files, and starts over with each (`Endings::start_over`).

**The start's refusals are the engine's last line of defence** (the app's `cmdr-sync` guards run first): an unregistered
volume; roots where one is or holds the other on the same storage (the same volume, or two whose paths are both this
machine's own), compared by root and folded names, as given and where they really are (`Volume::resolved_path`: a root
can be reached through a link) (`DestinationInsideSource`: a mirror would delete what it just copied, or the archive it
copies from; a drive that names no place for a link's end, `RealPath::CantSay`, is asked for nodes instead, and where a
root lies behind a link and they don't settle it, a run that removes anything is refused:
`start.rs::may_overlap_unseen`, and a connection that goes while it's asked starts nothing); a side the run writes to in
a root a route serves (`ReadOnlyDevice`: a zip, a repo's `.git`, a restic snapshot) or that takes no writes
(`DestinationNotWritable`); a step or set-aside path that isn't plain names under its root (`InvalidName`, so no delete
reaches outside its root); a trash on a side with no trash (`TrashNotSupported`); and the home folder or a folder
holding it (`HomeFolder`). Each refuses the whole run before anything is queued.

**A side the run only reads may be in a route**, and the run reads it through the volume that serves it
(`serving_volume` in `src/synchronize/start.rs`), as the comparison did. The drive underneath finds no entry of an
archive, so every copy would read as changed since the review. ❗ The overlap check still asks the DRIVES
(`where_it_really_is`): an archive can't say where links lead on the way to it.

**A retry runs the same reviewed plan, binding included** (`src/synchronize/retry.rs`), unlike a copy's retry. The
binding is what makes a run safe at all, and it makes the retry converge: what the failed run did no longer matches its
expectation (a copy now sits where the plan saw nothing; a delete left nothing), so it reads as skipped or done and only
the rest runs.

**Set-aside** (`SyncDeleteHow::MoveAside`): the "keep in a dated folder on the target" choice for a side with no trash.
The item moves on its own volume to `<root>/<folder_rel_path>/<rel_path>`, keeping its place under the folder, the
folder's parents made first. The caller names the folder (the app dates it).

**Undoing a part after the run removed its emptied folders works, and needs nothing of its own.** The folder removal
isn't journaled, so the undo of a trash or set-aside part meets a missing parent. Every `InverseAct::Restore` makes the
destination's parent first (`rollback.rs`, `create_directory_all`: it only adds, so it can't take anything away), the
same step a plain trash of a file whose folder was deleted later takes, so a run's folder comes back with its files. The
folder returns as a plain new folder: its own mode and dates aren't restored. Pinned by
`crates/cmdr-operations/src/synchronize/undo_tests.rs` (set-aside, everywhere; the Trash twin is macOS-only, like the
other trash cells). The cells need the log OPENED (`TestOperationLog::opened`), as the app's is: an undo reverses
through the log's writer, which the journal-only `TestOperationLog::new` lacks.

**Known limit**: a step names one `rel_path` for both sides, so a pair the plan matched across spellings (`Foo.txt` with
`foo.txt` on a case-sensitive side) lands in the source's spelling.

## Sources that left while an operation queued

`queued_sources.rs`. An operation that auto-queued behind a long one on the same lane can wait many minutes, and the
person keeps working meanwhile. ERR-962JD: a queued move of 22 mp3s whose files the person had moved by hand was
admitted four minutes later and stopped on the first one with a bare `SourceNotFound`, nothing having said the queued
job still had plans for those files.

- **Only an operation that WAITED checks.** `spawn_managed` marks the state (`note_waited_in_queue`) when its own
  admission pass leaves the record `Queued`. One admitted at once runs against sources its dialog looked at a moment
  ago, and keeps the engine's own typed refusal (`a_move_admitted_at_once_is_not_checked`).
- **It rides the binding's seam.** `retain_bound_sources*` already sits at the top of every starter, after admission, so
  an UNBOUND operation runs the queue check there (`kept_after_queue_local` / `kept_after_queue_on`); a bound one
  already drops a changed or vanished source on its own terms. A copy or move into a zip, a move out of one, and a
  compress ask it through `archive_edit/sources_left.rs`. A zip edit with no sources outside the zip (a delete, a
  rename, a new folder) has nothing to check.
- **One probe per top-level source, ❌ never a walk**, through the source `Volume` on a volume route. Only a POSITIVE
  absence counts (`symlink_metadata` NotFound locally, `VolumeError::NotFound` on a volume, ❌ never `Volume::exists`,
  which says `false` for an unreachable source too): a dead connection must never read as "all your files were moved". A
  source that can't be looked at stays for the engine to report.
- **Some gone: it asks.** `write-sources-gone` (`AwaitingAnswer`, with the honest `gone_count` / `total_count` and the
  first few paths), and the operation parks on `state.sources_gone` (`sources_gone_slot.rs`), holding its lanes like a
  conflict prompt. `continue_without_gone_sources` carries it on: each gone source is reported `Skipped` with
  `source_removed: true`, and the narrowed source list misses the stale scan cache, so the rest is re-scanned honestly.
  Cancel is the ordinary cancel path, which abandons the slot; the operation emits `write-cancelled` with nothing
  processed. The local starters block their `spawn_blocking` thread on the answer, the volume ones `.await` it.
- **All gone: it says so and completes.** Each source `Skipped`, `write-sources-gone` (`NothingLeft`) so the person
  learns why, and the empty batch's `write-complete`. ❌ Not a `write-error`: nothing went wrong, so nothing is retained
  as a failure. One cancelled while its sources were looked at says `write-cancelled` instead, with no notice, and so
  does a bound operation whose binding kept nothing.
- **When all had left, the notice is the whole story**: the completion carries `nothing_left`, and the frontend shows no
  finished message beside it.
- **It's told at the end too.** Each one is recorded as `SkipReason::SourceGone` (`Endings::source_never_started`; a
  bound source that changed as `Drift`), so the completion says "1 item was gone by the time this started." and the
  counts leave it out. The history's header doesn't count it as done either: "Copied 0 items (1 skipped)". Its kind is
  `TopLevelSkipped::kind_unknown`, since nobody can look at it any more; the binding knows what was reviewed, so it says
  file or folder.
- **No human-wait clock edge.** The question comes before the write phase's first progress sample, so no rate window can
  straddle it.
- **Observable and answerable by an agent**: `cmdr://state` renders the parked question as `pendingSourcesGone`, and the
  `queue` tool's `continue_without_gone` answers it (`cancel` is the other answer).
- `OperationEventSink::emit_sources_gone` has a default no-op so the many single-purpose test sinks needn't spell it
  out; a sink that WRAPS another implements `SinkDecorator`, which forwards it by default (`src/host/DETAILS.md`), or,
  app-side (the suggestion bridge's `ProposalReportingSink`), forwards it by hand: a dropped one leaves nobody asked and
  the operation waiting until cancelled.

Pinned by `queued_sources_tests.rs`. The frontend half: `apps/desktop/src/lib/file-operations/DETAILS.md` § "Sources
that left while an operation queued".

## Moving Locked items

`locked_sources.rs` (#408). A move has to rename or delete the user's ORIGINAL, and Finder's Locked (`uchg`/`uappnd`) or
an ACL entry denying `delete` / `delete_child` refuses both (`EPERM` / `EACCES`). A copy only reads the original, so it
never asks. Before this, a same-drive move of a Locked file failed outright, and a cross-drive one copied everything and
then stopped in Phase 4 with every original kept: the files in both places and an error.

- **Asked once, before any byte moves.** Each engine classifies what it will take away
  (`cmdr_fs::metadata:: removal_lock`): same-drive, the sources plus, for a folder that MERGES, each child the merge
  renames on its own (`LockedScan::of_rename_sources`, the sources' own flags off the start's one read; a folder that
  lands by one rename carries its contents untouched, so nothing inside it is asked about); cross-drive, every scanned
  item (`of_paths` over the scan result, a cached preview's included); cross-volume, a local walk of the source trees on
  the engine's blocking pool (`plan_locked_on_volume`), since the copy's walk lists through the `Volume` and carries no
  flags. Only a source with a `Volume::local_path` can wear Locked; any other plans nothing. Cost: an `lstat` plus one
  ACL read per item, beside a copy that already reads every file's ACL.
- **Some Locked: it asks.** `write-locked-sources` (the honest `locked_count`, the first few paths), the move parked on
  `state.locked_sources` (`locked_sources_slot.rs`) with the `LockedQuestion` human-wait clock open and announced like a
  conflict. `answer_locked_sources` resumes it with `MoveAnyway` or `Skip`; cancel is the ordinary cancel path, which
  abandons the slot, and the move emits `write-cancelled` with nothing processed. Local engines block their thread on
  the answer, the volume engine `.await`s it.
- **Move anyway** becomes a `LockedPlan` that unlocks each item right before the act that needs it, and only then:
  same-drive, before its `rename`, locked again where it landed (`Unlocked::landed_at`); cross-drive and cross-volume,
  right before the sweep deletes the original (a Locked folder before its children leave it, locked again if it stays).
  The copy already landed Locked, so nothing goes back on at the destination. An `Unlocked` that is dropped (the act
  failed, a `?` on the way) puts the blockers back where the item still is.
- **Skip** keeps each Locked item where it is with everything under it: same-drive like a conflict Skip, cross-drive by
  pre-seeding the copy's `skipped_subtrees` (and leaving those folders out of staging and the sweep), cross-volume by
  the driver's pre-skip set for a top-level item and `MergeCtx::locked` for one deeper down. `files_skipped` counts the
  skipped files, and `WriteCompleteEvent::locked_kept` counts the Locked items left in place.
- **System-locked** (`schg`/`sappnd`): only root can clear them, so no answer could move them. Never asked about, always
  skipped, counted in `locked_kept.system_locked`.
- ❌ **Clearing never happens inside `LocalPosixVolume::delete` / `rename`** or anywhere without a plan built from an
  answer: F8 and F2 run through those and must never silently unlock a user's file.
- **Accepted gap**: a same-drive move clears, renames, then re-locks. A crash between the clear and the re-lock leaves
  the item unlocked at whichever path it's at, the same gap a copy's landing accepts (`crates/cmdr-fs/DETAILS.md` §
  "`metadata`: what a copy keeps, and when it goes on").
- **Not covered**: a cancel-with-rollback of a same-drive move renames a re-Locked item back and is refused, so it stays
  at the destination and the reversal reports it (nothing lost). A move INTO a zip (`archive_edit/copy_into.rs`) sweeps
  with an empty plan, so a Locked original stays and the move reports it. A `0500` folder still refuses its children's
  removal on a cross-drive move after its lock is lifted: a mode, which no Locked answer covers.
- **Windows (#1331)**: a FILE's read-only attribute is Locked (`removal_lock`, cleared and put back by `clear_blockers`
  / `apply_landed`), the same attribute a permanent delete and an Overwrite refuse as `FileLocked`
  (`local_disk::locked_against_removal`). A folder's read-only bit is Explorer's customization marker, so it's never
  asked about; Windows has no system-locked kind. Decision: ask the same question as macOS even though Windows itself
  renames a read-only file and `std::fs::remove_file` deletes one, since both would carry a lock off with no word. With
  the OS refusing nothing, the local cross-drive sweep (`move_op/source_sweep.rs`' `remove_landed_file`) and
  `LocalWindowsVolume::delete` refuse a read-only file still wearing the attribute (it had no consent, since Move anyway
  cleared it just before), standing in for macOS's `EPERM`. A cross-drive Move anyway lands the copy read-only again, as
  macOS's lands Locked: a copy carries the attribute as the Locked flag (#1352, `crates/cmdr-local/DETAILS.md` § "The
  Windows sibling"). Pinned by `src/transfer/move_read_only_windows_tests.rs`.
- **Observable and answerable by an agent**: `cmdr://state` renders the parked question as `pendingLockedSources`, and
  `queue_move_locked` (`DevOnly`, since it clears the lock) and the `queue` tool's `skip_locked` answer it.
- `OperationEventSink::emit_locked_sources` defaults to a no-op; a wrapping sink forwards it (`SinkDecorator` does by
  default), as a dropped one leaves nobody asked and the move waiting until cancelled.

Pinned by `locked_sources_tests.rs`, the move cells in `src/transfer/metadata_matrix_tests.rs`, and
`src/transfer/volume/move_locked_tests.rs`. The frontend half: `apps/desktop/src/lib/file-operations/DETAILS.md` §
"Locked items in a move".

## A name the destination refuses

`refused_name.rs` (cmdr-reports#83). A destination that can't store an item's NAME (too long for an eCryptfs-backed
Synology share, a reserved `CON`, a character its filesystem can't hold) fails that one item, and every other item in
the batch still has a good name. So the transfer parks on the person, per item: Skip, Skip all, or Stop.

- **It IS a `write-conflict`, ❌ not a parallel prompt.** The same `ConflictSlot`, ids, `write-conflict-resolved`,
  dispatch mutex, human-wait clock, `cmdr://state` `pendingConflict`, and `resolve_conflict` answer, with
  `WriteConflictEvent::refused_name` set. Every surface that answers a clash answers this one with no new plumbing.
- **Skip** leaves the item out, counted in `files_skipped`. On the volume engines its source's `source_item_done` says
  `NameRefused` (§ "Per-source outcomes"). **Skip with apply-to-all** latches `RefusedNames` (`refused_names_latch.rs`),
  its OWN latch (❌ never the clash one: "Skip all" here says nothing about clashes). **Any other resolution** is Stop:
  the operation ends with the refusal as its error, as before. The dialog's Cancel / Rollback are the ordinary cancel.
- **Only a typed refusal asks**: `WriteOperationError::NameTooLong` or `InvalidName` (`refusal_reason`), ❌ never a
  message. A landing refused as `InvalidName` for a name longer than `MAX_SCRATCH_NAME_BYTES` reads as `NameTooLong`,
  since the temp in the same folder (at most that long) was accepted (`transfer_error.rs::from_landing`). The name is
  the app path's last one, measured whole on every host (a POSIX server's `a\b.txt`, where Windows' `Path` measured
  `b.txt`).
- **Who asks is whoever may wait on a person** (`transfer/volume/refused_item.rs`): the merge WALKER for its leaves (a
  leaf hands back `LeafEnd::Refused`, since a leaf may never wait on one), and the top-level dispatch for a source whose
  OWN name was refused (the concurrent driver's spawned task, the serial closures, the local `copy_single_item`). Each
  asks only about a refusal AT the item it owns, so a deep refusal answered Stop isn't asked again on its way up, and a
  folder that already landed something is no longer one refused item.
- **A lookup the volume answers with `InvalidName` is an answer: nothing can be there** (Samba and a local disk refuse
  the name before looking). `landing.rs::where_it_lands` reads it as free, and a synchronize run's last look as absent
  (`TargetExpectation::read_landing`, ❌ never for a delete, where absent means "already gone"), so the write meets the
  refusal and the person is asked. As a probe that couldn't answer, it ended a transfer or left the file out silently.
- **A synchronize run asks about a refused FOLDER itself when its rows land one by one**
  (`src/synchronize/run_refused_folder.rs`): the folder is then a batch's `dest_parent`, which the copy engine makes
  before any item, so its refusal ends that call unasked. One entry the comparison left out (a `.DS_Store`) is enough to
  get there. The question names the folder whose name it is, and a Skip leaves out every batch under it. Pinned by
  `src/synchronize/refused_folder_tests.rs`. The name rules are asked first (the next bullet), before the run looks at a
  landing or makes any folder.
- **A destination FOLDER the rules refuse is refused before it's made** (`refused_destination.rs`), at every level of
  its path: by all three volume engines ahead of their `create_directory_all`, by the local copy and move ahead of
  `ensure_destination_dir`, by a compress for its archive's folder, and by a synchronize run, which asks about it.
  **Why**: a new destination folder is no item, so nothing checked its name, and Linux's vfat and exfat drop a trailing
  period with no error, so `dir.`'s files landed in `dir`, where the next mirror deletes them as strays (#2296, measured
  on real images: `docs/notes/fat-folder-names-on-linux-2026-12-23.md`). ❌ Never decide by whether the folder exists:
  the driver answers for `dir`. A refused name passes only when it opens a node its stripped name doesn't
  (`is_its_own_folder`), as a folder above the mount point does. For the same reason a run doesn't look at a landing
  whose own name is refused. NTFS on Linux is left out (`name_rules.rs::answers_for_a_refused_name`): ntfs3 makes `dir.`
  as asked or refuses it out loud. ❗ A run asks per batch, ❌ never once per side: a stick can be mounted inside the
  synchronized folder. An item INSIDE a copied tree is still held to the rules of the folder the copy lands in, so a
  tree merged over a mounted stick isn't covered. Windows is left out: NTFS keeps the name `cmdr_fs::disk` gives it, and
  what a FAT stick's driver makes of it there is unmeasured. Pinned by `src/refused_destination_tests.rs`,
  `src/synchronize/refused_by_rules_tests.rs`, and by hand on a mounted stick `src/synchronize/real_fat_tests.rs`.
- **Data safety**: nothing of a refused item is at the destination (the failed landing took its temp back), and it is in
  no rollback ledger. A move keeps its source: a deep skip is `record_skip`ed (which the source sweep spares) and taken
  off the carried-source ledger; a top-level skip returns before the sweep; the local cross-FS move deletes only what
  its transaction recorded.
- **A refused FOLDER** (its `create_directory`, deep in a volume walk) asks from its parent level
  (`merge_leaves.rs::skip_if_folder_refused`); a Skip leaves its whole subtree out, counts every file under it (one
  `scan_for_copy` of the source subtree, paid only then), and records the folder as one skipped source, which the sweep
  spares whole. It reads as `notAllowed`: a refused folder create carries no evidence its length is why, so that copy
  names length among the reasons.
- **Refused by the rules, before any write** (`name_rules.rs::DestinationNames`, resolved once as the transfer starts:
  `copy_files_with_progress`, the cross-FS move, `copy_volumes_with_progress`, `move_volumes_with_progress`). A Windows
  class the destination's tier REFUSES (a character, a device name, a trailing space or period) never reaches the
  landing, because a driver may take it with no error: Linux's vfat strips `dup.` to `dup`, so it would land on a
  sibling, merge a folder `dir.` into `dir`, and under "Overwrite all" replace the sibling. A POSIX server's
  `12:00 notes` or `a\b` is no refusal of its own: the volume walk keeps it one name (`transfer/volume/DETAILS.md` §
  "Listed names are untrusted"), so a remote destination holds it and a local NTFS one refuses it here, by its rules.
  The local engine checks every segment of a file's destination below the root
  (`single_item.rs::refuse_a_refused_segment`: the file asks as a file, a folder as a folder, whose Skip leaves it out
  whole through `skipped_subtrees`); the volume walk checks each child before anything is made for it (`merge.rs`), and
  a top-level name skips the probe and the resolver (`landing.rs::destination_refuses`) and is refused at the top of
  `copy_single_path`, where every driver asks. Length stays the destination's to answer. macOS needs none of it: its
  drivers warn (they store a stand-in, so `dup.` and `dup` stay two names), and a case-only twin is a look-alike
  `landing.rs` already settles. Pinned by `src/transfer/copy/refused_class_tests.rs` and
  `src/transfer/volume/refused_class_tests.rs`. **On Windows, NTFS takes a trailing period or space and a device name
  from the local engines** (`DestinationNames::resolve_local`): the source holds that name already, NTFS keeps it, and
  `cmdr_fs::disk` writes it exactly, so the item lands as it is, unasked (#1842). FAT, exFAT, and a disk the probe can't
  name still ask, and so does the volume engine, whose sources come from elsewhere. So does a copy under a name somebody
  chose (`TransferLeaves`): that's a new name, and the dialog sending a single item's own name along isn't one. ❗ A
  move on one drive checks no chosen name against the rules (`move_op/same_fs.rs`), so it lands what was typed.
- **Not covered**: on the LOCAL engine, a folder the destination refuses at its `create_dir` (with no rule saying so)
  still ends the copy (a refused file asks).

Pinned by `refused_name_tests.rs` (the question) and `transfer/volume/refused_name_tests.rs` (every volume driver,
including the move keeping each skipped source), plus `transfer/copy/copy_tests.rs` for the local engine.

## Per-source outcomes

`source_item_done` carries a `SourceItemOutcome` (`Done` / `Skipped` / `Failed`) beside `source_removed`, and a
`skip_reason` (the rollback's `SkipReason` vocabulary) where the engine knows one: the source binding's `Drift`; a
synchronize run's `Drift`, `TargetChanged`, `UnverifiablePrecondition`, or `DirNotEmpty`; and the cross-volume copy's
and move's `NameRefused`, `NoContent` (`VolumeError::NoContent`: a link or a special file with no contents to copy), and
`BrokenLink` (the same error for a link whose target is gone, told apart by `FailureCause::LeadsNowhere`), which a
synchronize run passes on. `LinkNotHeld` comes from every engine (a link on its way to a drive that can't hold one). The
local copy and move say every reason they have (`endings.rs`), and a folder's is the one all it left out shares, or none
(always none for one a rename merged, whose children say theirs). `None` for a clash, and for every skip an engine has
no reason for; `write-settled`'s skip list names the item either way.

A folder is `Skipped` when no file of it landed and something was left out (`CreatedPaths::left_anything_out`: a skipped
child, or a refused folder, even an empty one). Its reason is the one every skip in it shares, or none
(`CreatedPaths::skip_reason`), its own name being fine. So the frontend's sentences say "a name" and "a symbolic link or
special file", ❌ never "its name".

**Decision: the outcome rides on that event rather than a sibling one.** **Why**: "this source is finished with" and
"how it ended" are one fact. Split across two events, every consumer wanting a per-source verdict — the queue's gradual
deselection, the search-snapshot purge, the suggestion store writing `proposal_ops.status` — would have to join two
streams and decide what a missing partner means.

**The LAST event a source gets is the verdict**, and both directions are pinned. A cross-filesystem move speaks twice
for one source: `Done` when it finishes staging, then `Done` again when the source-delete phase removes it, or `Skipped`
when the rename phase left it standing. Staging succeeding says nothing about where the item ended up, so a consumer
recording a per-source status OVERWRITES rather than accumulating. `move_op_tests.rs`'s
`a_cross_fs_move_that_{skipped_the_item_ends_on_skipped_not_done, took_the_item_ends_on_done}` pin both directions, so
the rule can't degrade into "the second event is always a skip".

⚠️ **`source_removed` is a separate question from the outcome**, and it is the one the search-snapshot purge steers by
(`apps/desktop/src/lib/search/snapshot-purge.ts`). A source skipped BECAUSE it vanished under the operation reports
`Skipped` AND `source_removed: true`; a source that merely couldn't be stat'd reports `false`, because "we couldn't
look" is not evidence a file is gone and a wrong `true` drops a row for a file the user can still open.

⚠️ **Both move sweeps ANSWER it with an `lstat`, never by assuming the sweep took the item.** A directory move can leave
the source standing two ways: a same-FS MERGE whose child hit a conflict, and a cross-FS sweep that deletes the tree
around a skipped descendant (`delete_dir_preserving_skipped`). The skipped-source list only rules out a skipped
TOP-LEVEL item, so it can't answer for either. One `lstat` per top-level item is nothing beside the move, and it is the
only honest answer; the purge now drops every snapshot row UNDER a path this reports gone, so a wrong `true` on a
directory costs a whole subtree of rows rather than one. Pinned by `move_op_tests.rs`'s `a_{same,cross}_fs_merge_that_*`
cases.

Where each non-`Done` outcome comes from — every one a place the engine already knew and used to say nothing:

- **The binding's pre-flight** (§ above) reports `Skipped` per dropped source, for all four verbs.
- **Trash reports `Failed` per item**, on both failure paths (a source it can't stat, and `trashItemAtURL` refusing).
  Trash is per-item by nature: one failure leaves the batch running, so the operation's own terminal event says nothing
  about that item.
- **A bulk-skipped copy source reports `Skipped`.** Those leave `scan_result.files` before `SourceItemTracker` is even
  built, so nothing downstream would otherwise speak for them.
- **A cross-FS move's rename-phase skip reports `Skipped`** in phase 4, which is what makes the last-event rule
  load-bearing rather than decorative.
- **A skip decided MID-FLIGHT reports `Skipped`**, via `scan::FileVerdict` returned from `copy_single_item`. This is the
  one the pre-flight can't see: the local engine resolves per-file conflicts as it walks (a cross-type refusal, a Skip
  on a clash inside a folder, a source that already IS its destination), long after the bulk-skip pass has run.
  `copy_single_item` used to return `Ok(())` for both outcomes, so the driver counted every one of them as a transfer —
  the operation reported "Copied 2 files." having copied one, `files_skipped` stayed 0, and the `had_conflicts`
  analytics proxy (`files_skipped > 0`) missed the whole class.

**A source is `Done` if ANY of its files landed.** The skip is per file, so one refused child inside a folder doesn't
make the folder a skip; `SourceItemTracker` tracks "landed something" per top-level source and only reports `Skipped`
for one that landed nothing.

**The volume engines report it too** (the cross-volume copy's serial and concurrent drivers, the cross-volume move, and
the same-volume rename move), so a transfer to or from a share deselects gradually. Whoever DECIDES a verdict reports
it:

- **The async driver** (`transfer/transfer_driver/async_driver.rs`, `DriverConfig::report_source_outcomes`) reports the
  ones it decides: `Skipped` for a bulk pre-skip, a top-level Skip, or a closure's `Skipped`, and `Failed` for an error
  on that source. ❌ Never for a `Cancelled` (nothing was decided) or a `SourceNotRemoved` (the copy landed; the closure
  already said `Done`).
- **The closures** report `Done`, because only they know whether anything landed (a folder whose every file was declined
  is `Skipped`, as on the local engine) and whether the source is gone. The concurrent driver reports from
  `record_success` / `record_failure` and its own pre-skip and Skip paths (`copy_concurrent*.rs`).
- **A cross-volume move speaks twice**, like the local cross-FS one: `Done` (source kept) once the copy landed, then
  again after the sweep with `source_removed` answered by the sweep's own account of what it kept (a Skip, a newcomer,
  or a changed file keeps the source standing), ❌ never inferred from "it was a move" and ❌ never a fresh probe: on an
  object store every probe is a billed request the S3 estimate suites count. Pinned by
  `transfer/volume/copy_tree_rows_tests.rs`.
- **A same-volume rename move** reports `Done` per renamed item (`move_same_item.rs::landed_whole`). A plain rename that
  returned `Ok` took the item whole (`source_removed: true`); a rename-merge asks the volume, since it leaves the source
  folder standing around a skipped child.

⚠️ **`FileVerdict` says what the POLICY decided, never what is on disk**, and a destructive act must not read it. The
cross-FS move's phase-4 delete set is decided by the LEDGER (`transaction.created_files()` growing across the call),
because that records what actually got written; the verdict feeds reporting only, where being wrong costs a wrong label
instead of a file. Delete passes `CarriedOut` unconditionally: it has no Skip, so reaching the tracker means the entry
is unlinked.

The injected sink is the seam: a caller that wants per-source statuses wraps the sink it passes in, and the engine never
names the assistant at all. The crate boundary holds it: `cmdr-operations` depends on neither `cmdr` nor `cmdr-agent`,
so naming `cmdr_agent::` fails to compile instead of costing every session a line it might ignore.

## Carrying on past a file that fails

A copy or a move can go on without an item that fails for good, and list it in its result. **Only an engine built with
`OperationsBuilder::carrying_on_past_failures` does**, which the app's is: without it the first failure ends the
operation, which is what the browser demo and a test engine get. `carry_on.rs` holds the switch, the list, and the
decision; `src/state/carrying_on.rs` asks it, adding what only the whole state knows (a stop, a drive that left).

- **Only a copy, a move, and a move out of a zip take the switch** (`state.carrying_on_like_its_engine()` at the start).
  Compress, delete, synchronize, and a rename that runs as a move stop at the first failure.
- **One question, one `match`.** Every route asks `WriteOperationState::goes_on_without(FailedItem)`, and `after` sorts
  the typed error with no wildcard: about this item alone (its rights, name, or bytes) goes on; about every item, about
  something the person has to hear now, or unclear stops. **Decision/Why unsure means stop**: stopping never lost
  anybody a file.
- **"Not found" goes on only when a look shows that the item alone left**: it's gone, its folder stands, and its mount
  is still in the mount table. A source that left as a whole answers the same.
- **A file its drive can't read is `SourceDamaged`**, apart from every other I/O failure, by the code's class
  (`OsErrorClass::Io`: `EIO`, Windows' `ERROR_CRC` and `ERROR_IO_DEVICE`). It goes on the list while the file and its
  folder still answer on a mount that's listed. ❗ The third in a row (`BAD_SPOTS_IN_A_ROW`) is a drive that's dying,
  and stops the job whatever it answers: only a file read whole since then starts the count over, ❌ not an empty one,
  nor one a second worker began before. Without the switch nothing makes this type.
  - The local engines read the source once more, from where the copy got to (`transfer/bad_spot.rs`): one call copies
    from one drive to another, so its `EIO` can be either's. A read that goes through the second time is unclear, and
    stops. The volume engines have the read apart from the write already (`source_reads.rs`).
  - ❌ Never for a server, a phone, or a share the OS mounted: they pass an I/O failure on for reasons of their own, a
    connection that's going among them. Those stop.
  - An archive on this computer's disk has it for an entry it can read apart from the others (a zip), and looks at the
    archive's own file, since its listing answers from memory. One read as a single stream stops. A move that renames
    reads no file, so it never meets one.
- **Cmdr's own copy loop types what each side refused** (`transfer/chunked_copy.rs`, every copy to another drive or a
  mounted share): `error_classification.rs::classify_refused_read` and `classify_refused_write`. ❌ Never a bare
  `ReadError` / `WriteError` for an answer that names its reason: those two mean "unsure" here, so one unreadable file
  stopped a copy to a USB stick while the same copy within one disk went on. The read is typed as the open is: a
  cloud-only or protected file on macOS can open and refuse only the read.
- ❗ **A missing right that is the whole destination's stops** (`failed_local.rs::refuses_every_file`): the folder
  everything goes in, or one the operation made there, takes no files any more, so all the rest would fail alike. A
  folder of the person's in there keeps only its own files out. The volume engines don't ask this: a server or a phone
  refuses single files for reasons of its own.
- **What else stops**, whatever the error: a cancel; an original that was to be replaced and isn't there; a failure
  inside a folder that took a file's place (`note_replaced`: only a stop gives the person their file back); and a
  landing that left something at the destination that only a stopped operation's message names.
- **What it says stands at the destination is the person's own**: something this operation put there itself
  (`state.placed`), a folder made before its own listing failed for one, is no original.
- ❗ **The first "stop" latches** (`stopping`), also from a route that can't name the item. A failure climbs through
  several folders and drivers on its way out, and none of them may take it for one of its own.
- **A moved folder's link that can't be made at the destination** is on the list too, though nothing failed
  (`leaves_link`): `src/transfer/DETAILS.md` § "Symlinks are opaque to a move".
- ❗ **A failed item is an item left out** (`NotLanded::FAILED`), and takes a Skip's way through every engine: it's in
  no ledger of what was carried, so the source sweeps keep it and every folder above it, no row says it landed, and the
  undo has nothing of it to reverse. ❌ Never a way of its own: a sweep that doesn't know about it deletes the only
  copy.
- **Who asks is whoever knows the ONE item it's about**: the merge walk for a leaf or a folder it couldn't open, a
  driver's closure for a picked source, the one-pass extract for a member. ❌ Never a frame further up. The looks each
  side needs are in `transfer/volume/failed_item.rs` and `transfer/failed_local.rs`.
- **A folder the scan has no rights to open** is one item of the list, and nothing of it is copied, moved, or removed;
  any other failure of the scan stops the job. ❗ Nobody saw what's in it, so the item says so (`holds_uncounted`), as
  does a folder above it that is listed whole, and its `files` is ❌ never read as a count of what it holds.
  - Locally the walk leaves it out (`ScanResult::unreadable`), and `leave_out_unreadable` puts it on the list before
    anything is written. A staged move also hands it to its source sweep as a failed item, or an EMPTY one would go with
    an `rmdir` that nothing refuses.
  - Between volumes the backend's scan goes on past it (`ScanBoundary::going_on_past`), and the transfer's own walk
    meets it again and lists it. So one that opens by then is transferred after all, and one that doesn't has an empty
    folder at the destination, which the walk makes before it lists. A phone over MTP and an archive have a scan of
    their own, which stops.
  - A move that renames opens only the folders it merges, so any other goes over whole with what's in it.
  - A preview that met one failed, so the operation walks for itself (`await_claimed_preview`).
- **Never judged, so always a stop**: the rest of the scan, the destination folder and the first look at a picked
  source's name there, a barrier, and the removal of an original.
- **An item nobody can tell about is on a list of its own** (`NotTransferred::not_sure`, kept by `not_sure.rs`), apart
  from what failed and in neither count: the step that names the file went out, and a lost server never said whether it
  did it. ❗ The job always stops on it, whatever the item's own error says, so a move keeps the original. Several files
  that were asking for their name at that moment are each on it.
  - The step marks the place: a landing's rename (`Landing`'s `Drop`), a write at its final name or in the one request
    that lands it (`StagedWrite::in_the_air`), and a rename inside one volume that nothing settled (`CutOff::in_doubt`).
    The item's route reads the mark as it ends (`UntilSure`), dropped futures included. A file that rode out the outage
    has landed and takes its mark back.
  - ❗ A server lost while a scratch file was still filling leaves no doubt: that file isn't there, and it's the job's
    own failure as ever.
  - ❗ A landing that a disk of this computer refused, where even the temp couldn't be taken away (the right to write
    went away mid-extract), stops the job and keeps everything just as one in doubt does, but it's on no list: that file
    didn't arrive, so it counts as not reached (`NotSure::was_refused`, `unanswered_rename.rs::a_disk_refused`). A
    server's refusal is no such proof, since it can refuse a rename it performed.
  - `NotSureItem::on_this_computer` tells the dialog that no connection had a part in it. The history doesn't keep it.
    ❗ It's asked by the item's place as well as by its volume (`unanswered_rename.rs::is_on_a_disk_here`): the whole
    disk's volume also serves a share or a FUSE disk mounted below it with no volume of its own, and a refusal there is
    a server's, so its item is listed.
  - A move that renames takes the original itself, so there it's at one end or the other, and the item names both.
  - The local engines have it on a share the OS mounted, where the rename that gives the item its name ends in what
    `unanswered_rename.rs::may_have_happened` can't call a refusal (`asked_to_land`, `is_landing_in_doubt`). ❗ Once in
    doubt it stays so, whatever a later look at the disk says. A rename of an old entry to or from its aside goes
    through plain `asked`: it's no item's landing. A link onto a free name goes through a scratch name there too
    (`copy/single_item.rs`), so a rename names it.
  - A phone that took every byte and never confirmed them (`WriteNotConfirmed`) counts too: the person is told to look.
- **A refused name goes on the list without a question** (§ "A name the destination refuses" is for an engine that
  stops): asking about each would hold up the rest.
- **What a copy's own filter leaves out never failed** ("Only some files", `src/transfer/DETAILS.md` § "A copy of only
  some files"): it's never read, never on the list, and in no count but `left_out_by_filter`, ❌ also not in the `files`
  of a folder that stays out whole. So whatever counts such a folder walks it with `state.leaves_out()`
  (`merge_leaves.rs::leave_failed_child`), ❌ never with a bare `scan_for_copy`. Nor does the filter count anything in a
  folder that won't open: nobody saw what's in it.
- **The list is `NotTransferred`** on `write-complete`, `write-error`, and `write-cancelled`: the first 500 items, each
  with its typed reason and whether what it was to replace still stands, the count of every file, and how many stayed
  for each reason (`reasons`, ❗ the ones past the 500 too, so a dialog can show them first). A folder that fails after
  a file in it did takes that file along, listed or only counted, so nothing counts twice. A `write-complete` can have a
  list, so ❌ don't read that event alone as "all of it arrived". `files` is 0 when it has only items it isn't sure of.
- ❗ **The history keeps the list and says `partly_done`** for one that went through
  (`crates/cmdr-operation-log/DETAILS.md` § "What a job left behind"): `journal.rs::with_what_stayed`, which every
  finalize of a copy, a move, and a move out of a zip goes through. Its header says how many of how many
  (`endings.rs::header`: "696 of 700", where a finished one's says only what it did), and counts each item left behind
  as skipped, an empty folder (or one nobody could count) as one. The reasons it keeps are kinds, ❌ never the OS's
  words (`types/not_transferred.rs::kind_of`), and `carry_on.rs::after` going on past another error owes it one.
- **What became of every file is `TransferTally`** (`Endings::tally`), on `ProgressAtStop` of one that stopped and on
  every kept row. ❗ Its numbers add up to its `total`, since the error dialog shows them one under the other. How many
  failed comes from the list: a move that stages records its endings only as it gives its files their places.
- **`TransferTally::nothing_moved` lets a move that stopped early say so**: nothing got to its new place, and no
  original left its old one. ❗ It's `false` at the least doubt: a landing nobody can tell about, a failure that may
  leave a change untold (`may_leave_a_change_untold`: a lost connection, a drive that left), an original under another
  name, and any second run, whose first may have moved some. Folders with no file in them are in no count, so whatever
  takes an original away says it itself (`Endings::an_original_went`): every rename of a move, and both source sweeps.
- **`write-progress` says how many files it left behind so far** (`files_left_behind`), which `files_done` includes.
- **An archive read as one stream** that breaks has everything after that point on the list, and the operation ends as
  that failure (`note_broken_archive`), list included.
- **A move out of a zip leaves a picked folder whole in the zip** when something in it failed, since the zip edit takes
  picked items. What did land is then in both places.

Held by the safety oracle too (clauses 13 and 14, `src/transfer/volume/DETAILS.md` § "The step oracle"), over generated
programs with failures scripted into both engines (`src/fuzzing/DETAILS.md`). Pinned by `carry_on_tests.rs` (the
decision), `carry_on_volume_tests.rs`, `carry_on_local_tests.rs`, `carry_on_drive_tests.rs` (what a drive can't read),
`carry_on_unreadable_tests.rs` (folders that won't open), `carry_on_unsure_tests.rs` (items nobody can tell about),
`carry_on_only_some_files_tests.rs` (a filtered copy), `carry_on_retry_tests.rs`, `carry_on_several_folders_tests.rs`,
and `carry_on_retry_attack_tests.rs` (Retry of what stayed), `carry_on_history_tests.rs` (what the history keeps), and
`carry_on_archive_tests.rs`.

## Archive edits

Editing a `.zip` (mkdir/mkfile/rename/delete inside, or copy/move INTO one) is a temp+rename rewrite (O(archive), or
O(added) for an add) that runs as a managed op, driven by the `archive_edit/` module: `src/archive_edit/CLAUDE.md` and
its `DETAILS.md`.

## Saving an edited file back

`save_back.rs`, for "edit files on servers in your own apps" (#2577). The host watches a local working copy and hands
over an immutable snapshot of each save; the engine uploads it.

- **`Operations::save_back`** replaces the file, only while it's still the one the caller describes (`OriginalLook`).
  **`Operations::save_beside`** adds a new file next to it, `name (my edit).ext` and on, and replaces nothing.
  **`Operations::undo_edit`** puts the kept original back.
- **One landing for all three, and for a remote zip edit** (`archive_edit::place_local_file`). ❌ No second swap: every
  rule about asides, records, refusals, and drops is that landing's (`src/transfer/DETAILS.md` § "File writes are
  staged").
- **The look is asked three times**: before a byte is uploaded, in the landing right before it touches the name, and
  again after every wait for the server, each time with `Volume::fresh_metadata`, ❌ never `get_metadata`, which MTP
  answers from a listing up to five seconds old. It's `src/transfer/original_look.rs`'s, serializable because the host
  keeps it across restarts. The landed file's own look is read off the TEMP, before the rename that carries it over:
  read afterwards, somebody else's quick save would pass for ours. What it can't tell: `src/archive_edit/DETAILS.md` §
  "Another app saves the zip during an edit".
- **What a look goes by**: size, date, node, and the version the server names (`FileEntry::version`: a WebDAV or S3
  ETag, an NFS date to the nanosecond), which tells two saves of one size within one second apart. SFTP names none. A
  record from before looks carried a version compares without one, ❗ so `version` stays optional in its stored form.
- **A version made from the path** (some WebDAV servers' ETags) changes at the landing rename, and so does the date
  where a server counts a rename as a change. Then only our bytes at the name prove the file is ours
  (`place_file.rs::look_where_it_landed`), at the cost of one download; without that proof the temp's look stays, and
  the worst is a conflict too many.
- **A save that slips in behind the last look is kept.** One round trip lies between that look and the rename behind it,
  and a program can hold the file open past both. Where the original goes through an aside (SFTP, WebDAV, a phone), such
  a save went aside with it, so the aside is looked at once more before it's deleted: one that isn't the file the look
  describes gets a ` (recovered)` name beside the new one, and the person hears (`KeptLeftover::NewerVersionKept`). The
  rule is the landing's: `src/transfer/DETAILS.md` § "File writes are staged".
- **What's left open**: a server that replaces in one step (SMB, NFS) has no aside to look at, so there a save in that
  one round trip is replaced. No server offers a replace-if-unchanged for a rename, so ❌ don't look for one. And with
  an aside, a program that goes on writing through its open handle after the aside is deleted.
- **An object store stages nothing** (`src/archive_edit/place_whole.rs`, for a volume that `publishes_writes_whole`): a
  landing rename there is a copy and a delete, and loses what the store keeps beside the bytes. `Volume::publish_whole`
  judges the look as close to the write as its server allows. An upload whose answer never came may have landed, so when
  the name then holds something else, its bytes decide; a cancel after one, or a bare "no" to a later try, is
  `ServerAway`, ❌ never `Canceled` or a refusal. Every zip edit lands there the same way, so a zip keeps what the store
  keeps beside it.
- **Who may open it** is the store's to keep: it refuses a save that would change it (`SaveRefusal::AccessWouldChange`),
  and `SaveLanded::unsure` says where nobody can tell. An undo hears the same. S3's rules: `crates/cmdr-s3/DETAILS.md` §
  "Who may read a saved object".
- **On a share, the staged file gets the old one's access list before its first byte** (`Volume::has_access_lists`, then
  `write_giving_access` in place of `write_from_stream`), and the same answers come back. `Upload::access_of` names the
  file it comes from: the one replaced, or the one a copy lands beside. ❗ A copy beside a file that would be opened up
  lands all the same, `unsure`: it's what the refusal offers, and the session carries that over to the copy it goes on
  with (`UploadAnswer::LandedBeside`). Right before the swap the share is asked again (`renew_access`), since somebody
  may have changed the old file's list during the upload. The share's rules: `crates/cmdr-smb/DETAILS.md` § "Who may
  open a saved file".
- **Every landing that learns `unsure` tells somebody, once.** A save's answer goes to the file's row
  (`Session::attributes_unsure`). What has no such place says it itself (`archive_edit::say_if_unsure`), as a
  `leftovers-kept` notice of the kind `KeptLeftover::AttributesUnsure`: every other change to a remote zip
  (`RemoteCommit::zip_landed` is `None`, so nobody else hears), however the operation then ends, and an edit's undo. The
  app sends the same notice for the last save of an edit that's being stopped, whose row goes with it
  (`News::LastSaveUnsure`). A zip whose attributes this account can't read is unsure too, on a server without access
  lists: the new one wears what any new file does there. ⚠️ Not said: a save whose answer got lost and that a later look
  finds on the server, and the last save of "Upload and quit".
- **A link is followed first** (`Volume::resolved_path`), and the file it leads to is replaced. Where the volume can't
  say where a link leads, the save is refused (`LinkOutOfReach`), ❌ never landed over the link.
- **The mode is the server file's, exactly** (`src/archive_edit/place_file.rs::dress`), set on the temp before the
  landing. A copy's fold under the person's umask (`routed_mode`) would take group write off a `0664` file at every
  save. While the bytes go up, the temp wears less (`Wears::while_uploading`): its owner's read and write, and what
  everybody may do. ❗ So a mode of no bits at all never reads as "none given", which servers answer with their default,
  and this account's own group sees nothing the file's group alone may. Setuid and its like don't come along, as on
  every copy, and `mode_changed` says so. A server that refuses the change still takes the file, ❗ unless it would then
  show a private file to more people: that's refused.
- **A copy beside a file that can't say what it wears any more** (gone, unreadable) goes by the look its caller last had
  (`OriginalLook::wearing`, which carries the mode and is no part of telling versions apart), less what only its group
  had. ❗ With no mode known, it's its owner's alone, ❌ never the server's default, which others read.
- **On a share, the Hidden and System attributes, the creation date, and the xattrs** (Finder tags, comments) are the
  server file's too. The first two go on in `dress`; the rest rides the upload as a copy's would
  (`src/archive_edit/placing.rs::KEPT_CLASSES`, off one read stream opened on the original), and only where
  `metadata_caps` says the server keeps what it reports, so SFTP and phones pay nothing for it. The Archive bit is left
  to the server: a save is what it marks.
- **A file marked Read-only on a share is refused** (`NoPermission`) before a byte goes up. ❗ The engine has to ask:
  Samba lets a rename replace such a file, and the new one wouldn't be Read-only (verified on Samba 4.23.8, the guest
  fixture, `smb_save_back_test.rs`, 2026-12-27).
- **The owner can change**: a replaced file belongs to whoever is signed in. The temp is given back as far as the server
  lets this account (`Volume::write_owner`: usually the group alone, on NFS and SFTP, if they're in it), and
  `owner_changed` compares the ids (`AttributeState::owner`) for the rest. ❗ Where the group still differs, the group
  bits everybody doesn't have go too (`open_to_no_new_group`): `0640 ann:hr` saved by Bob would else be open to all of
  Bob's group. `mode_changed` says so. The same goes for a copy beside the file, and for every remote zip edit. A hard
  link to the file keeps the old version, as after any rename-based save.
- **A drop is waited for** within the usual budget, and said as `SaveProgress::WaitingForServer`
  (`OutageSlot::on_change`: no transfer probe speaks for a save). Then `ServerAway`, and trying later is the host's.
  That's the answer too when the drop fell in the middle of a landing and left the original aside: ❌ never a refusal,
  which would wait for the person. The sweep after the volume's return puts the file back, and a save that comes before
  it finds the name empty and its record in the ledger, so it answers `ServerAway` once more (`Placing::gone`).
- **Cancel** leaves the server's file untouched and no temp behind, up to the landing. In the landing it's too late, and
  the save lands. One case can't be told: a cancel while the server is away in the middle of the landing. That answers
  `ServerAway`, ❌ never `Canceled`: the rename may have gone through with its answer lost
  (`WriteOperationState::landing_in_doubt`), or the volume's next sweep may still finish the landing.
- **A pane that stands on another name of the folder** (a phone's `/sdcard`, a folder link) is told of the new size and
  date by the save itself, since the landing only told the folder the file really is in.
- **Every write asks whether the volume is still the place the file was read from** (`save_back/place.rs`, and
  `rollback/edited_file.rs` for an undo, by `KeptOriginals::place_of`), once the operation holds it there. Another place
  is `ServerAway`. `SaveLanded::place` says what to know it by from then on, since the landing itself changes that.
- **No events, no toast, no failed row**: `SaveOutcome` is the whole answer. The queue shows the operation like any
  other.
- **The new file beside it isn't journaled**: undoing it would delete what may be the only copy of the edit.

Pinned by `src/save_back_tests.rs` and `src/save_back/` beside it (every outcome, a cancel and a drop at each step),
`src/rollback/edited_file_tests.rs`, and live by `tests/backend_suites/`: every server's `*_save_back_test.rs`, and the
scenarios every place shares, `network_save_back_test_support.rs`, which the app's phone cells run too
(`apps/desktop/src-tauri/src/operations_host/backend_suites/`). `network_save_back_server_test_support.rs` adds the undo
and the cut connection.

### A file inside a zip

A path inside a zip, on a local disk or a server, takes the zip edit engine: `src/save_back/in_zip.rs` finds the zip,
`src/archive_edit/save_entry.rs` is the edit. The undo comes the same way (`Placing::over`). ❌ No second zip writer.

- **Two questions, asked of two things.** "Did somebody change this file?" is asked of the ENTRY, in the zip as it is
  when the save runs. "Did the zip change under the rewrite?" is the edit engine's, between its read and its swap.
- **An entry is the same while its content is**: the size and the CRC-32 the zip records (`OriginalLook::at`). **Why not
  its date or its place**: another tool that writes the zip anew may round the date or shift it by a time zone, and a
  save of ANY file moves the entry. So our own save of one file, a Cmdr paste or delete, and a colleague's change to
  another file never read as a change to this one. Two versions of one size and one checksum would pass for the same:
  one in four billion for a change nobody crafts.
- **Decision: a zip that changed, with this entry as it was, takes the save.** It's safe because the newer zip is what
  the save rewrites, so the other change comes along whole. A zip that changes DURING the rewrite is refused by the
  engine, and the save starts over from the newer one, three times at most (`TRIES`); then it's refused with
  `ArchiveChangedMeanwhile`, and trying again later is the person's.
- **The landed look is read from the built zip before the swap** (`MutationHooks::check_built`), as for a file on a
  server. A built zip that doesn't show the save never lands.
- **What the entry wears stays**: its place in the zip, its mode, its `__MACOSX` sidecar, and "stored" where it was
  (`Changeset::edited`, `modes`). The snapshot's xattrs stay out: they're the editor's and the download mark.
- **The zip on a server or a phone keeps what a file of its own keeps** (mode, Hidden and System, creation date, Finder
  tags), and `owner_changed` is about the zip. Every remote zip edit does this (`archive_edit/remote.rs`, `carried_by`).
  One marked Read-only takes no save.
- **The zip's own guard asks `Volume::fresh_metadata`**, and so does the zip's directory when it's read again: a phone's
  `get_metadata` can be five seconds old and would hide somebody's save. A zip its device gives no date isn't opened.
- **No zip at its name may be one set aside** by a save that was cut off (`Placing::gone_at`): that counts as away, so
  the next try finds it.
- **A link to a server's zip is followed first**, as a link to a file is: the swap goes by name.
- **Refusals of its own**: `ZipGone` (moved, renamed, deleted), `ZipCantChange` (a duplicate name, an encryption the raw
  copy can't carry, an archive that's no zip any more, or the file itself is encrypted now, which a save would leave
  open to read), and `NoLocalRoom` (a server's zip is worked on here, which takes twice its size).
- **`AccessWouldChange` and `unsure` are about the zip** on an object store, `unsure` on a share too. A save beside the
  file would meet the same refusal, so the app doesn't offer one. Any other zip edit there ends as
  `ArchiveAccessWouldChange`.
- **An encrypted entry can't be saved back**: nothing here writes an entry encrypted into an existing zip. The host
  doesn't open one (`OriginalLook::has_checksum`). Other encrypted entries of the zip are carried over as they are.
- **It costs the whole zip**: a rewrite on a local disk, a download and an upload on a server. The host's rule of two
  interruptions is what moves a slow one to manual.
- **`save_beside`** adds `name (my edit).ext` in the entry's folder inside the zip.

Pinned by `src/save_back/in_zip_tests.rs` (each on a local disk and a server: somebody else's save at every step, two
files at once, a cancel, a drop at each step of the landing) and `src/rollback/edited_file_tests.rs::in_a_zip`. Live, on
every server and phone: `saves_into_a_zip_land`, and with an undo `a_save_into_a_zip_lands_and_undoes`.

### A save's lane

A save must not wait behind a two-hour copy to the same server, and yet quitting, an eject, Cancel, and the queue have
to know it. So it's a `spawn_managed` operation whose one lane is the FILE's (`save_back.rs::turn_at_edited_file`:
volume and path), ❌ never `Volume::lane_key()`.

- **Why not `run_instant`**, which skips the lanes too: it runs inline in the caller's future, has no admission (so an
  eject can't hold it back), and is documented as having nothing to cancel. A save uploads for minutes.
- **Why not an empty lane list**, which admission would let through: two saves of one file, or a save and the edit's
  undo, would then run at once. Each would still leave the other's file alone, but one of them would end as a conflict
  nobody caused.
- **Why it's safe beside a transfer**: lanes keep big transfers from thrashing one device; they were never what keeps
  two writers of one file apart. That's the look, and every write here stages. An SFTP session runs many requests side
  by side.

**For a file inside a zip the lane is the ZIP's** (`archive_edit::zip_lane`), and every edit of that zip takes it beside
its drive's: a paste, a delete, a rename, a move out. So two files of one zip, or a save and a paste, take turns.
Without it a save would run beside a paste, and whichever lands second finds another zip than it read. A paste that
waits for a busy drive holds nothing, so the save still doesn't wait behind the copy that keeps the drive busy.

❗ **The lane goes by the path, and a link gives one zip two.** So the edit takes a turn at the zip as it runs, by where
the zip really is (`src/archive_edit/zip_turns.rs`, in `run_managed_edit`, the door every edit goes through). Where a
path leads is a question for the drive, which a start mustn't wait for, so the lane can't ask it. A server isn't asked:
there no edit clears another one's temp, and each lands only over the zip it read.

The undo of an edit takes the same lane (`src/rollback/edited_file.rs::turn_of`), where any other undo takes its
volumes'.

❗ **"Start now" skips lanes**, so the same turn is a footprint too, and nobody starts a second save, or the undo,
beside a running one, whatever a person says (§ "Starting one now").

## Busy-volumes set

Drives "disable Eject while an op reads from / writes to this device" so a disconnect can't truncate an in-flight file.
Lives in `status_cache.rs` (`StatusCache`, one per engine), alongside the cache it derives from: the recompute reads
that cache, and register / unregister are the only two places membership can change, so the two stay one struct.

The same two register/unregister functions also report `EngineEvents::transfer_started` / `transfer_finished`, which the
app feeds into `crate::priority::transfers` (the per-volume "a transfer is running" gauge indexing yields to — transfers
trump indexing). ONE lifecycle choke point on purpose: a new op kind that guards eject automatically also outranks
indexing, and the panic-safe unregister paths below cover both signals. Don't add a second feed site (see
`apps/desktop/src-tauri/src/priority/CLAUDE.md`).

- The manager registers an op's volume IDs busy (`StatusCache::register(op_id, type, volume_ids)`) **only when it admits
  the op (Running)** — a Queued op isn't touching the device, so it marks nothing busy. Source **and** destination go in
  (a download from a phone is as corruptible as an upload to it). The manager's `on_settled` / `ManagedTaskGuard` Drop
  unregisters on every exit (including panic), so a finished or panicking op can't leave a volume stuck busy.
- The busy set is the union of every Running op's `volume_ids` **∪ external registrations**, minus `root` (never
  ejectable). `status_cache.rs::recompute_and_report_busy_volumes` reports `volumes-busy-changed` only when membership
  changes — progress ticks don't churn it (the cache's last-reported set; pinned through a `cfg(test)` emit counter by
  `status_cache_tests::volumes_busy_changed_fires_once_per_distinct_change`, on an engine of its own). Every
  transfer-gauge start has exactly one finish on success, cancel, error, a panicking handler, and the panic net
  (`status_cache_tests::every_transfer_start_has_exactly_one_finish_however_the_op_ends`). Membership-by-union means two
  concurrent transfers to one device keep it busy until both finish, with no manual refcount.
- **Where `volume_ids` come from**: the `OperationDescriptor` each spawn site hands the manager. The cross-volume entry
  points (`copy_between_volumes`, `move_between_volumes`, `move_within_same_volume`) and the volume-aware delete carry
  the IDs; the both-local branch of `copy_between_volumes` (a local→USB / DMG copy) passes both IDs through
  `copy_files_start` / `local_move_start` so the ejectable destination is still marked, a move inside one volume naming
  it once. The plain `trash` command passes an empty list — the unified transfer dialog only routes through it for
  same-`root` ops, where no ejectable volume is involved.
- **Consumers**: `busy_volume_ids()` backs the `get_busy_volume_ids` bootstrap command, the `eject_volume` server-side
  guard (refuses a busy volume — the real safety net, since the picker's disable is only UX), and the native
  breadcrumb-menu builder (renders the Eject item disabled with a ` (busy)` suffix). A poisoned status cache recovers
  (`*_ignore_poison`), because skipping the update on poison would drop a busy entry and let Eject run mid-transfer. The
  frontend `volume-busy-store.svelte.ts` subscribes to `volumes-busy-changed` and exposes `isVolumeBusy(id)` to disable
  the picker's eject controls. The engine reports each change through `EngineEvents::volumes_busy_changed`; the app
  emits it.
- **A wider question, `operations_need_volume(id)`** (`manager.rs`): every op the manager HOLDS (Queued too) plus the
  busy set. A queued op hasn't touched the device, so Eject ignores it, but it names the volume and will set out for it,
  so retiring a volume id for good (a saved server moving to a new address, `server_move.rs`) waits for it too.
- **External (non-write-op) seam**: the drag-out file-promise fulfillment service (`native_drag::fulfillment`) marks the
  source volume busy while it streams a promise to a Finder destination, but it isn't a real write op (no registered
  state, no progress events, no settle). The `pub(crate)` `register_external_volume_op(op_id, volume_ids)` /
  `release_external_volume_op(op_id)` pair (in `status_cache.rs`, `Operations` methods) is the seam: it touches only the
  status-cache half the busy set is derived from, registering under `WriteOperationType::Copy` (the type only affects
  `get_operation_status` diagnostics; the busy set is type-agnostic). The fulfillment side wraps it in an RAII guard so
  release fires on every exit path.

## Settle contract

`write-settled` fires exactly once per operation, after the spawned background task has fully torn down — including
in-flight USB / network teardown that may briefly outlive the `write-cancelled` emit. The FE uses it to gate the
"Cancelling…" dialog close so the user can't dispatch a new op against a still-tearing-down volume (the wedge mode that
cancel propagation already shortens but doesn't eliminate).

**Ordering**: `write-settled` always fires AFTER the terminal outcome event (`write-complete` / `write-cancelled` /
`write-error`) for the same `operation_id`. The BE guarantees this by placing the settle emit in a `WriteSettledGuard`
RAII struct whose `Drop` runs at the very end of the spawn-task scope, AFTER all the conditional terminal-event emits.

**Guard pattern**: every op's deferred start (the future the manager spawns from each of the five entry points)
constructs a `WriteSettledGuard` at the top, from the same injected `Arc<dyn OperationEventSink>` the rest of the op
emits through. The guard's `Drop` impl calls `sink.emit_settled(...)`. This makes the emit panic-safe: even if the op
body panics and the task exits via `JoinError`, the guard still drops during stack unwinding, so the FE never hangs
waiting for a settle that never comes. `emit_settled` is a required `OperationEventSink` method (no default no-op), so a
new sink can't silently swallow settle. See `settle_event_tests.rs::settled_fires_on_panic_unwind` for the safety-net
pin.

**Cache-cleanup panic safety**: removal from the state registry + the status cache must survive a panic, or the op
lingers forever in the status cache. The manager owns this: `on_settled` removes both maps on the happy path, and the
`ManagedTaskGuard` Drop (held by every spawned task, declared so it drops AFTER the `WriteSettledGuard`'s scope cleanup
runs but frees caches before the settle emit) does it on unwind. The guard NEVER spawns in Drop — see
[Operation manager](#operation-manager) § "Dequeue on settle". Pinned by
`manager::tests::panicking_op_releases_its_lane_without_spawning_next`.

**Payload**: `{ operationId: String, operationType, volumeId: Option<String> }`. The `volume_id` is best-effort: filled
with the source volume's display name for volume-aware ops (copy/move between volumes, volume delete), `None` for pure
local-FS operations. The FE currently filters only by `operationId`; `volume_id` is for diagnostics and forward
compatibility.

**The full order, through a real managed op**: a handler that emits its own terminal event (`write-complete`, a
handler's `write-cancelled`) does so INSIDE the blocking handler, so the journal row still reads `running` at that emit;
then `journal::finalize_op`; then the safety net's `write-error` for a handler that returned an error without emitting
one (so that emit sees the row finalized `failed`); then `on_settled` (record removed, lanes freed, next op admitted,
which therefore reads the previous op's row finalized and eligibility computed); then `write-settled`.

**Tests**: `settle_event_tests.rs` pins the guard's invariants (single fire, panic safety, ordering relative to the
terminal event) and the full order above, probing journal row, record, and lane at each emit, plus an op queued behind a
copy reading that copy's row at the admission instant. `delete/volume_cancel_tests::volume_*_emits_write_settled_event`
pin the integration shape against the volume-delete handler.

## Key decisions (shared)

**Decision**: Copy and cross-FS move pre-flight a destination per-file-size limit (FAT32's 4 GiB cap) right after the
scan, before the first byte. `validation::validate_file_sizes_for_filesystem` classifies the destination via
`cmdr_local::filesystem_kind` (macOS `statfs.f_fstypename` / Linux `/proc/mounts` → `FilesystemKind` → `MaxFileSize`)
and, only when the cap is `Limited`, fails the whole operation with `WriteOperationError::FilesTooLargeForFilesystem`
(up to 10 offenders, largest first, plus the true count). **Why**: A FAT32 USB stick silently failed a 5 GB copy ~4 GB
in. The gate is all-or-nothing and runs alongside the free-space check (`copy/mod.rs`, `transfer/move_op/cross_fs.rs`).
It blocks **only** when certain: `Unlimited` (APFS/exFAT/NTFS/ext4/MTP) and `Unknown` (OS-mounted SMB, unrecognized)
never block, so a false positive — worse than the mid-copy failure because it stops a copy that would have succeeded —
can't happen. **exFAT must stay `Unlimited`** (it's the common big-USB format with no 4 GiB cap); only FAT32
(`msdos`/`vfat`) is `Limited`. Same-FS moves rename in place and never reach the gate. The kind → cap map in
`filesystem_kind::FilesystemKind::max_file_size` is the single source of truth (the write guard, the error prose, and
any future volume-picker display all read it). SMB FileSystemName detection (a `smb2`-crate `FileFsAttributeInformation`
query) and the volume-picker filesystem display are scoped follow-ups.

**Decision**: Every scan reports **two** byte totals — `total_bytes` (write footprint, un-dedup'd) and `dedup_bytes`
(`du`-equivalent, each inode once). Delete consumes `dedup_bytes`; copy/move consume `total_bytes`; the Copy dialog
shows both. **Why**: A hardlink contributes differently to the two operations. **Delete** frees an inode only when its
last link is removed, so the bytes-freed number is the dedup'd one — counting every link would claim to free 80 GB when
only 60 GB (cargo `target/`) actually frees. **Copy/move** materialize every hardlink as an independent file at the
destination (hardlinks don't survive a cross-volume copy, and even a same-FS `cp` doesn't relink), so the bytes-written
number — and the disk-space reservation — is the full write footprint. The earlier single-`total_bytes`-is-dedup'd
design got delete right but silently regressed copy: the space check under-reserved (risking ENOSPC mid-copy) and the
bar hit 100% early. Now `walk_dir_recursive` / `walk_cached_entries` / `scan_volume_recursive` /
`LocalPosixVolume::scan_for_copy` / `scan_subtree_with_oracle` all track both, using a `seen_inodes: HashSet<u64>`
(mirrors `indexing/scanner/mod.rs`, `nlink == 1` fast path, operation-scoped across source roots; **Unix-only**, where
non-Unix has no `nlink()` so `dedup_bytes == total_bytes`). Volume backends populate `FileEntry::inode` only for
`LocalPosixVolume` files with `nlink > 1` (MTP/SMB/InMemory leave it `None`, so dedup is a no-op and the two totals are
equal). The **scan-phase** progress bar reports the dedup'd running total (it's compared against the indexer's
inode-dedup'd `dir_stats` estimate, so reporting the write footprint would overshoot 100% on hardlink trees). The
**delete** active phase sums per-entry `progress_bytes`/`VolumeDeleteEntry::progress_bytes` (= dedup'd) against the
`dedup_bytes` denominator. The **copy** active phase credits full per-file `size` against the `total_bytes` denominator
(no chunk scaling). The Copy dialog surfaces the gap with a one-line note ("X will be written; source is Y; the extra is
hardlinked files…") via `dedup_bytes_total` on the scan-preview events — copy-only, since a same-FS move writes nothing.
Pinned by `delete/hardlink_progress_tests.rs`, `delete/volume_hardlink_progress_tests.rs`,
`transfer/hardlink_progress_tests.rs::copy_counts_write_footprint_for_hardlinks`, `scan.rs::tests::walker_dedupes_*`,
`local_posix_test::test_scan_for_copy_dedupes_hardlinks_for_source_size_only`, and
`transfer-dialog-utils.test.ts::shouldShowHardlinkNote`.

**Decision**: `WriteProgressEvent::with_scan_meta` is the only path that sets the scan-only fields (`current_dir`,
`dirs_done`, `expected_files_total`, `expected_bytes_total`). **Why**: 20+ emit sites construct `WriteProgressEvent`
literals for active-phase events. Adding four optional fields to the struct would force every site to spell out their
defaults, pure mechanical noise. The `new(...)` constructor takes the eight core counter fields and defaults the scan
meta (`None` / `0`); the scan emit sites in `scan.rs`, `scan_preview.rs`, and
`delete/volume_scan.rs::scan_volume_recursive` opt in via `.with_scan_meta(current_dir, dirs_done, expected)`. Future
scan-related fields go through the same builder. If a real refactor of the 20 literals to `new(...)` ever happens, the
builder pattern still composes cleanly on top.

**Decision**: All write operations go through `OperationEventSink` instead of `tauri::AppHandle`, and the sink is
constructed **only at the IPC edge** (`commands/file_system/write_ops.rs` + `commands/file_system/volume_copy.rs`), then
injected all the way down. **Why**: Decouples the copy/move/delete/trash orchestration from the Tauri framework. The
app's `TauriEventSink` (`apps/desktop/src-tauri/src/host_wiring/operations/sinks.rs`) wraps AppHandle for production;
`CollectorEventSink` stores events for test assertions. The whole managed layer — `start_write_operation`, the four
starters, the volume entry points (`copy_between_volumes` / `move_between_volumes` / `move_within_same_volume`), every
`*_with_progress` function, and `WriteSettledGuard` — takes `&dyn OperationEventSink` / `Arc<dyn OperationEventSink>`,
never an `AppHandle`. Each command builds `Arc::new(TauriEventSink::new(app))` once and passes it in; the engine names
no Tauri sink at all. This lets the full pipeline (multi-file copy, cancellation, conflict resolution, progress, the
managed spawn path, and settle) run end-to-end under a `CollectorEventSink` with no Tauri runtime — see
`tests.rs::injected_sink_receives_complete_and_settled_for_local_copy` and the trash unit tests
(`delete/trash.rs::tests::trash_*_via_sink`). `state.emit_progress_via_sink` is the only progress-emit method. The
write-error safety-net arms in each deferred also route through `sink.emit_error(...)` rather than a string-named
`app.emit("write-error", ...)`.

**Decision**: Scan preview reuses watched listings (the "fresh-listing oracle"). **Why**: Pre-flight scans for copy/move
on MTP (and to a lesser degree SMB and big local trees) used to duplicate work the backend already had in the listing
cache. Selecting 135 photos in a watched `/DCIM/Camera` (~15k entries) and pressing F5 would re-list the parent dir over
USB just to look up size by name — ~17 s of "Verifying before copy…" while the listing was already fresh on the pane
behind the dialog. `run_volume_scan_preview` now groups input sources by parent dir (the app path's parent and name, so
on Windows a POSIX volume's `/dcim/sub\a.jpg` is read from `/dcim`'s listing, never `/dcim/sub`'s) and consults
`try_get_authoritative_listing(volume_id, parent)` first. On hit, sizes and `is_directory` flags come from the cached
`FileEntry` for top-level files; top-level directories are walked by `scan_subtree_with_oracle`, which re-applies the
oracle at every level (so a subfolder open in another pane also short-circuits). On miss, the call falls through to
`volume.scan_for_copy_batch_with_boundary(paths_in_group, ...)` — same code path as before — so MTP's parent-grouping
and SMB's pipelined-stat optimizations still run for cold-cache parents. The local-FS walker (`walk_dir_recursive` in
`scan.rs`) also takes an oracle check at the top of each recursive call, with `volume_id = "root"` plumbed through from
`scan_sources_internal` and `run_scan_preview`. The freshness contract is bright-line at the watcher boundary: no "5
seconds is fresh enough" TTL, just "the volume's `listing_watch_coverage(path)` returned `EveryWriter`." See
`crates/cmdr-listing/src/caching.rs::try_get_authoritative_listing` for the per-backend debounce windows that contract
tolerates.

**Decision**: Copy and move are durable before they report complete: a pass every 2 s while the operation writes that
syncs each file written since the last one (a plain `fsync` on macOS; a replacing landing, a network mount, and Linux
sync each file at once instead) and then runs a device barrier (`F_FULLFSYNC`), and an end-of-op pass that syncs the
data the strategy didn't, fsyncs every directory that gained an entry, and runs the closing pass. A cross-FS move
deletes its sources only when that pass answers `Ok`. Delete and trash don't sync at all. **Why**: "Complete" must mean
"durable on disk," not "buffered in the OS page cache" or the drive's cache. Without it, a user who copies to a USB
stick / SD card and ejects (or the machine sleeps) right after "Copy finished" loses the file — and on a move it's gone
from both source and dest. The flush is targeted, not a whole-machine `libc::sync()`: that global sync also stalled
unrelated apps (AGENTS.md principle #5). And the barrier is per DEVICE, not per file: one covers every file handed over
before it, and one per file made a many-small-file copy ~30x slower than Finder (#1145). The mechanism: (1)
`transfer/chunked_copy.rs` notes each file in `WriteOperationState::barriers` (`cmdr_fs::durable::DeviceBarriers`),
whose interval pass syncs it and bounds what a power cut mid-copy can lose to the last couple of seconds of files. (2)
Before emitting `write-complete`, `durability::flush_created_destinations` emits a `Flushing`-phase progress event,
syncs every created file whose sync nothing carries (it reuses `CopyTransaction.created_files` and `created_dirs`, no
parallel dest-tracking), `fsync`s every directory that gained an entry, then runs the closing barrier. It answers a
`Result`: the cross-FS move gates its source delete on it, and the copy completes with `durability_unconfirmed` set so
the person hears it. Same-FS move (pure rename) writes no data at all, so it takes the sibling pass
`flush_touched_directories`: one `fsync` per DIRECTORY the renames touched, then the one barrier, and nothing on the
moved files. The rules (the barrier, which errnos count as "not supported", the staged-to-landed path mapping, what a
failure keeps) and the measurements live in `src/transfer/DETAILS.md` § "Durability (flush before reporting complete)".
Pinned by `transfer/copy/copy_tests.rs::local_copy_emits_flushing_phase_before_complete` and
`transfer/move_op/move_progress_tests.rs::cross_fs_local_move_emits_flushing_phase_before_complete`; FE label by
`TransferProgressDialog.flushing.test.ts`. **Cross-volume copy/move landing on a local disk** (MTP → Local, SMB → Local,
USB import) doesn't go through this local-FS engine: it flows through `LocalPosixVolume::write_from_stream`, which syncs
each file to its drive, and the volume copy and move run the destination's `Volume::flush_writes` (the closing barrier)
before `write-complete` and before each source sweep. That path doesn't emit the `Flushing` UI phase; a follow-up could,
for UI consistency.

**Decision**: `TauriEventSink::emit_error` logs the whole typed error at **WARN**, and that is the only place a failed
write operation's technical reason is written down. **Why**: The variant travels to the frontend, which raises the
user-facing error and shows the detail string under the dialog's collapsed "Technical details". Nothing wrote it to the
log, so an error-report bundle recorded the frontend's `Trash error: io_error` and nothing else — ERR-BPAPM (2026-09-08)
lost the OS's own words for a `trashItemAtURL` refusal, unrecoverably. The all-items-failed branch of
`trash_files_with_progress` was the specific hole (its partial-failure sibling below it does log per-item details), but
the gap was every operation's, so the line sits at the one shared emit site rather than in each engine. **WARN,
deliberately, not `log_error!`**: the frontend already raises the same failure at error level, and `log_error!` trips
the auto-dispatcher, whose Flow B window opens at two errors within 60 s — a second error-level line would let one
user-visible failure auto-send a report on its own. The file target is always Debug, so a warn still reaches every
bundle. It logs `{:?}` of the variant rather than a hand-written sentence, because the variant already carries the path
and the message in named fields and Debug can't drift from them. The frontend side of the same lesson is
`cmdr/no-unrendered-log-fields` (`src/lib/logging/DETAILS.md`).

**Decision**: `types.rs` is the floor of `cmdr-operations` and imports no sibling. `state.rs` keeps its
`operation_intent` + `scan_cache` + `status_cache` re-export facade, and `lib.rs` keeps its private root `use`s of the
transfer and delete entry points. **Why**: See § "Why `types` imports nothing" for the floor. The two surviving facades
sit ABOVE the floor and point down, so neither can close a circle: `state` and `lib.rs` already depend on everything
they re-export. Both front a broad name surface (`operation_intent` at ~35 sites across ~20 files, every cancellation
check; the `scan_cache` types across `scan.rs`, `scan_preview.rs`, `validation.rs`, and two test files), which is a
legitimate shape for a facade that costs nothing structurally.

## The free-space pre-flight

A copy checks the destination's room after its scan and before anything is written:
`free_space.rs::check_local_copy_space` for a local copy, `transfer/volume/copy.rs` Phase 2 for the volume engine
(`src/transfer/volume/DETAILS.md` § "The destination free-space pre-flight"). A local-FS move has no space check.

- **What the destination has**: `statvfs` first, the purgeable-aware NSURL figure only on a shortfall, the larger of the
  two winning (§ "Shared gotchas" has why). No figure at all lets the copy go ahead.
- **What the copy can need**: the full write footprint (`total_bytes`), unless that doesn't fit AND the destination is a
  local disk (`cmdr_local::filesystem_kind::path_is_on_network_mount` says no). Then `local_copy_need` stats each source
  file at its destination name, and a file landing on an existing file counts per policy: `Skip` nothing, the three
  overwrite policies `max(0, size - existing)` plus headroom for the largest `min(size, existing)` (the new bytes stage
  beside the old ones before the rename), and `Rename` / `Stop` the whole file (both copies can stay). That bound stays
  above the real peak whatever the order (proof on `SpaceNeed`). A source already AT the destination is a duplicate,
  counted in full. ❌ Never run that probe against a network destination: it's a round trip per file, so a share keeps
  the full count and relies on the next point.
- **The rest of a stopped copy needs room for the rest.** On a shortfall, a file the stopped one brought over counts for
  nothing, whatever the policy, as long as the run will leave it alone too: both engines ask the run's own question
  (`brought_before.rs::is_there_already`, `conflict_conditional.rs::unchanged_since`), so one that changed counts again.
  So does one kept as `a (1)` once `a` is free: the run meets no clash there and copies it. Those files are looked at on
  a network destination too: only they, and the run stats them anyway.
- **A shortfall is the person's call.** The figure is an upper bound (it can't see clashes on a network share or inside
  the volume engine), so `InsufficientSpace` is a question: the error dialog offers "Copy anyway", which starts the same
  copy again with `SpaceShortfall::Proceed` (`apps/desktop/src/lib/file-operations/transfer/DETAILS.md` § "Copy
  anyway"). A destination that really fills up mid-copy stops the copy as `DestinationFull` (`ENOSPC` / `EDQUOT` via
  `error_classification.rs`, `StorageFull` via `transfer/volume/transfer_error.rs`), and a failed copy keeps what
  landed. #351 is the case: re-syncing 1.5 GB onto a 2 GB SMB share that already held most of it was refused outright.

Pinned by `free_space_tests.rs` (the figure order, the per-policy need, the rest, the real-folder probe, the verdict),
`brought_before_tests.rs::the_rest_asks_for_no_more_room_than_the_rest_takes`, and
`transfer/volume/copy_space_tests.rs::copy_anyway_goes_past_a_destination_that_says_it_is_too_small`.

## Shared gotchas

**Gotcha**: On macOS, never refuse a copy on `statvfs` alone, and never ask NSURL first. **Why**: `statvfs` reports only
physically free blocks. On APFS, purgeable space (iCloud caches, APFS snapshots) can account for tens of GB that macOS
reclaims on demand, so `statvfs` alone rejects copies that would succeed.
`NSURLVolumeAvailableCapacityForImportantUsageKey` counts it, but it walks the volume in the kernel and serializes
across callers (0.6 s for one copy, over 5 s for 40 at once, 2026-10-02, #350). So `free_space.rs::available_space_from`
asks `statvfs` first and NSURL only when `statvfs` says the copy won't fit. Pinned by `free_space_tests.rs`.

**Gotcha**: Volume-side `on_progress` callbacks report counts LOCAL to the current scan operation, not cumulative.
**Why**: `Volume::scan_for_copy_batch_with_boundary` and `scan_subtree_with_oracle` both invoke `on_progress(count)`
with a count local to the current `list_directory` call / subtree (starts at 1 each time). Forwarding that unchanged
through `run_volume_scan_preview`'s closure made the FE's running tally drop visibly between parent groups, between
sibling top-level dirs in a cache-hit branch, and between the levels `scan_subtree_with_oracle` walks.
`run_oracle_aware_batch_scan` now wraps `on_progress` with a `baseline = aggregate.file_count` shift before each scan
call (cold-cache batch + cache-hit subtree), and `scan_subtree_with_oracle` does the same per level (each frame's
`baseline` is every ancestor's tally at descent, summed). The visible FE count stays cumulative across the entire scan.
Direct `on_progress(aggregate.file_count)` emit sites in `run_oracle_aware_batch_scan` (cache-hit per-file paths,
fallthrough `scan_for_copy` after a name miss) stay unwrapped — they're already cumulative. Future scan call sites that
delegate to a volume backend or to `scan_subtree_with_oracle` need the same baseline wrap.

**Gotcha**: Copy's bar/space-check use the write footprint (`total_bytes`), not the dedup'd source size — by design.
**Why**: A copy of a hardlink-heavy tree writes every link in full, so the bar fills against the write footprint and the
disk-space check reserves it (the headline can legitimately read "80 GB" for a 60 GB-`du` `target/`). This is correct,
not a bug — `scan_subtree_with_oracle` and `copy_volumes_with_progress` both carry the un-dedup'd `total_bytes` for
copy, while the dedup'd `dedup_bytes` rides alongside purely to drive the dialog's clarifying note. Don't "fix" copy to
show the dedup'd number: that would under-reserve disk space and stall the bar on dupes. The cross-volume copy path
(`copy_volumes_with_progress` → `volume::strategy::copy_directory_streaming`) credits raw streamed bytes per file, which
already equals the write footprint, so no dedup wiring is needed there. The one residual approximation: `dedup_bytes`
over the cross-source-hardlink case (a file hardlinked into two separately-selected sources) counts twice, slightly
understating the dedup savings shown in the note — safe direction, documented on `CopyScanResult::dedup_bytes`.

**Gotcha**: Volume disconnect mid-walk races with the oracle. **Why**: The oracle returns `Some(entries)` when
`listing_watch_coverage` reports `EveryWriter` at the moment of the check. Between that read and the recursive walk
consuming the entries (and then issuing real `list_directory` calls for any sub-subfolders that aren't cached), the
watcher can die (cable yanked, network drop). The synthesized totals for the cached level are correct — they reflect
what the listing held — but recursion into now-disconnected sub-subfolders fails per-call, and the per-file copy/delete
later then hits `DeviceDisconnected`-shaped errors instead of a single "device gone" message at the scan level. Same
race that `scan_for_copy_batch` already had; the oracle doesn't widen it. Documented here so future investigation knows
where to look.

## Dependencies

Each with its reason in `Cargo.toml`. The workspace crates:

- `cmdr-fs`: the `Volume` trait every operation goes through, `FileEntry`, the host seams (`VolumeHost`, `ListingHost`),
  staging names, `ignore_poison`, and `deadline`.
- `cmdr-local`: the `LocalPosixVolume` the engine mints for local operations and pull scratch, its reader, and
  `rename_local_exclusive`, the one no-replace rename.
- `cmdr-operation-log`: the journal every mutation records into, `OperationId`, and the rollback planner an undo runs
  through (the engine is its `RollbackRunner`).
- `cmdr-archive`: the zip mutator, the archive volume a fresh zip is parsed through before it publishes, and the
  formats.
- `cmdr-collation`: `NameCollator`, the panes' order the transfer tree sorts with, named here so the engine never
  depends on the listing engine. `cmdr-listing` is a `testing`-only dependency, for `host::testing::PaneListings`.

No `tauri`, `tauri-specta`, `cmdr-index`, or app crate, which `index-crate-isolation` enforces. `specta` is pinned to
the app's exact version, because the wire types' `Type` impls must be the ones `tauri-specta` collects. `tokio` comes
without `rt-multi-thread`: the engine builds no runtime of its own and spawns on its host's.

**Decision: `cmdr-listing` stays off the normal dependency path.** With it there, every listing edit would recompile the
engine, and the build's long pole would become `cmdr-fs → cmdr-listing → cmdr-operations → cmdr`; the one type the
engine needed from it, the collator, sits in `cmdr-collation` instead. `cmdr-index` stays out the same way: the engine
asks the index through `OperationIndex`.

## The browser build

The demo's WASM engine links this crate (`crates/cmdr-demo`), so it builds for `wasm32-unknown-unknown`: `cmdr-local`
and tokio's `fs` are host-only dependencies (`Cargo.toml`), the shared code reaches the host's disk only through
`local_disk/` (the browser answers there are a host with none), and clocks go through `rt.rs`. The local-disk engine's
trees (the list in `operations-local-disk-boundary.go`) are NOT compiled there: each `mod` line carries
`#[cfg(not(target_family = "wasm"))]`, so a browser path into them can't be written. What they shared lives outside
them: the same-`root` delete and trash starts (`write_start.rs`, which hand the local disk's case to `local_start.rs`
behind one `cfg`), the trash routing's wire answer (`src/delete/trash_routing.rs`), the oracle subtree scan
(`scan_oracle.rs`), an Overwrite's displaced entry and the no-replace rename (`displaced_entry.rs`), a conflict
resolution's result (`conflict.rs`), and the mount table (`local_disk::mount_points`, so `mount_boundary.rs` is shared).
Helpers in shared modules that only the local engine calls go unused there, which `lib.rs` allows on that target. The
leftover sweep's `block_on` shapes have browser twins (`in_flight_sweep.rs`): no persisted records there, and the
arrival sweep awaits on the page's loop. The wasm lane (`desktop-rust-demo-wasm`) compiles it as part of the demo's
module, which links it. The boundary is enforced: `operations-local-disk-boundary`
(`scripts/check/checks/operations-local-disk-boundary.go`) fails any `libc`, `cmdr_local`, `objc2`, `xattr`, `trash`,
`dirs`, or `std::os::unix` in production code outside `local_disk/` and the local-engine trees it lists (test files and
`#[cfg(test)]` modules are exempt), and any listed tree whose `mod` line lacks the browser gate. A new host-disk
question goes into `local_disk/`, each with its browser answer. One whose answer differs per OS goes behind
`local_disk/platform/` (`docs/guides/platform-seams.md`): an arm per OS plus `wasm.rs`, POSIX code macOS and Linux share
in `unix.rs`, and a `const _` pin per function in its `mod.rs` (modes, `copy_link`, the write probe, free space, lock
flags, the folder volume; BSD flags and xattrs are macOS-only extras). Desktop-or-browser splits (the rename, the mount
table, the home folder) stay in `local_disk/mod.rs`.

**The write probe answers `WriteProbe::Unknown` where it can't ask**, and every caller reads that as a pre-flight that
passed: a pre-flight only words a refusal early, and the write itself still refuses. Windows' probe
(`src/local_disk/platform/windows.rs`, its cells in `windows_tests.rs`) opens the path for `FILE_WRITE_DATA` (on a
folder the same bit is `FILE_ADD_FILE`) and closes it, which writes nothing, and also asks the DACL through the volume's
own helper (`cmdr_local::write_access_of`; `crates/cmdr-local/DETAILS.md` § "The Windows sibling", Write access):

- **Decision: a granted open is `Allowed` only once the DACL agrees.** Why: a folder opens only with backup semantics,
  and a token with its backup and restore privileges enabled (a service, GitHub's hosted runner) gets past any DACL that
  way, while the copy's own creates are refused (#1377). A DACL nobody can read, or a refusing one on a share (it names
  the server's accounts), is `Unknown`.
- **Decision: a refused open is `Refused` only once it's proven to be about the write**: the same open without the write
  right succeeds, or the DACL refuses too. Why: `CreateFileW` adds `SYNCHRONIZE` to every open, which a create inside
  the folder never needs, so a folder that takes new files and nothing else refuses the open.
- **Decision: the open stays, ❌ not `AccessCheck` alone.** Why: it sees what the DACL doesn't, a file's read-only
  attribute, an integrity level, and a share's own rules, where the server is the one answering.
- **Limit: it asks about new FILES.** A folder that takes new folders but no files (`C:\` for a session that isn't
  elevated) is `Refused`, as the volume's `write_access_at` answers it too.
- **An open refused over something else is `Unknown`** (`says_nothing`): a sharing violation, or a filesystem or
  redirector that doesn't do such an open. So is a folder that can't be opened when its DACL can't be read either
  (another person's private folder): the copy goes ahead, and the write itself refuses. Why: a wrong "yes" costs a later
  refusal that may not name the folder, a wrong "no" blocks a copy Windows would take.

**Off Unix, POSIX-only test files are `#![cfg(unix)]`** (they drive `LocalPosixVolume`, modes, or errnos), and `lib.rs`
allows `dead_code` and `unused_imports` in a Windows test build for the fixtures only they use. Un-gating a file is a
Windows cell gained: do it as `LocalWindowsVolume` grows (windows-port plan, tasks 35 and 36). `cmdr_fs::dir_read::walk`
builds on every target: the archive edits compile in the browser too, and refuse there before any walk.

## Testing bar

This crate's state machine (`state.rs`) is the spine of the cancel UX. Past investigations found one real production bug
here (commit `1de4255d`, lost-rollback on `Ok(())` arm) plus 30+ mutation-testing gaps that have since been pinned. New
transitions or new cancel paths must:

1. **Drive the state machine through the public interface in tests.** A direct `state.intent().set_for_test(...)`
   bypasses the validation guard and effectively dead-tests it. Pattern to copy:
   `state_tests.rs::cancel_write_operation_flips_backend_cancel_to_stopped`.
2. **Cover both the happy path and the cancel-during-X race** for any new write-side operation. The Cancel-copy bug was
   specifically the `Ok(())` arm of the loop not re-checking intent.
3. **Add at least one E2E test** for user-visible flows (transfer dialogs, conflict policies); use `dispatchMenuCommand`
   for keyboard-shortcut triggers, see `docs/testing.md` § "❌ Synthesized F-key dispatches".
4. **Run `cargo mutants -p cmdr-operations --file crates/cmdr-operations/src/<file>.rs`** after substantial changes; the
   engine has ~85-90% mutation score per file and shouldn't regress. See `docs/testing.md` § "Process".
5. **Keep the generated sequences green.** `src/fuzzing/` drives the volume engine through the managed starts with
   generated programs (two `InMemoryVolume`s playing real backends, zip steps, one interrupt per step at an exact call),
   judged by the step oracle in `transfer/volume/safety_oracle/`. Its seeds replay on every land (`replay_shard_*`); a
   change that reorders an I/O walk or mints a new random name needs the seeded determinism cell. Each seed also runs
   with the app dying at every call, and the next launch's sweep judged (`crash_shard_*`,
   `src/fuzzing/crash/DETAILS.md`). It doesn't reach real backend bytes. Replaying, shrinking, and adding a seed:
   `src/fuzzing/DETAILS.md` § "A finding, start to end". The local engines' copies, moves, and undos have programs of
   their own, on the real disk in a fenced scratch folder, with the same judge: `src/fuzzing/local/DETAILS.md`.

### Test isolation: an engine of the test's own

`cargo test` runs the crate's tests as threads in ONE process, so anything they share is shared by every write-op test
at once. **A test builds its own engine**: `testing::TestOperations::new()` (`testing/engine.rs`), an `Operations` over
one fake per seam it reads back. Two engines share nothing, so its registry, status cache, busy set, manager counters,
and line are that test's alone, under plain `cargo test` as under nextest:

- **Getting one.** `TestOperations::new()` journals nothing;
  `TestOperations::journaling_into(&TestOperationLog::new(label))` journals into a scratch database the test reads rows
  back from (`log.db()`); `TestOperations::with(|builder| …)` replaces any other seam (a volume host, pacing).
  `TestOperations::seeing(&panes)` is one whose host sees `host::testing::PaneListings`, panes over a listing engine of
  the test's own, for a cell that seeds the fresh-listing oracle (on `new()`'s detached host every oracle question
  misses). It derefs to the engine, so a test calls `engine.manager()`, `engine.cancel_write_operation(…)`, or
  `engine.status()` directly.
- **Reading back.** `engine.events()` (`RecordingEngineEvents`: the busy set, the transfer pair, `operations-changed`,
  error reports), `engine.volumes()` (`FakeVolumes`, which the test fills before an op names a volume id;
  `engine.register_local_root()` puts the local `root` volume there), and `engine.own_writes()` (`RecordingOwnWrites`).
- **States.** `engine.new_state()` builds a state on THIS engine (`engine.new_operation_state(interval)` for another
  interval; `testing::new_operation_state(engine, interval)` from outside the engine); `engine.register(id)` /
  `engine.register_state(id, state)` put one in the registry as a running op's is, returning a `RegisteredOperation`
  (`id()`, `state()`). No guard: the entry dies with the engine. Ids, lanes, and volume names only need to be distinct
  within the test.
- **The stores an op reads, on the same engine.** Seed a scan preview with `engine.stores().previews()`, photograph a
  live transfer's in-flight table with `engine.render_live_transfer_dump(id, reason)`, reverse what the engine journaled
  with `log.writer()`, and drive a reversal with `rollback::Reversal::on(&engine, tag)`. A fixture that cancels from
  inside a seam (a sink, a volume) holds an `Operations::clone(&engine)`. A state on one engine and a preview, probe, or
  registration on another is a test of nothing: the op reads its own engine's stores.
- **No engine test names the app.** A backend a test builds (a `LocalPosixVolume`, an archive volume) takes
  `host::testing::pane_order_host()`: no panes, but the panes' name order, which the local reader sorts a listing by and
  the walkers take as is (`operations_host::name_order`'s tests pin it against the app's). An oracle cell opens its
  panes with `PaneListings::new()`, inserts a pane's listing with `TestListing::insert(panes.panes(), …)`, and shows the
  panes its volume with `panes.show_volume(…)`, since the listing engine asks the volume about watch coverage.
  `FakeVolumes` announces each registration to the engine's arrival listeners, as the app's registry does, so the
  in-flight sweep's deferred records wake on `engine.volumes().register(…)`.
- **Gotcha: what the engine spawns runs on ITS runtime, not the test's.** `new()`'s detached host resolves to
  `cmdr-fs`'s shared fallback runtime, so anything spawned through `host.runtime()` (the concurrent copy driver's
  per-source tasks, the stall watchdog, an admitted op) runs on another runtime's threads. A thread-local test override
  (`AutoYieldTuningGuard`, `durability`'s `DirSyncLog`, the mount-table hook, `cmdr_fs`'s `helper_calls_on_this_thread`)
  doesn't reach it, a paused clock doesn't drive it, and on a pool two tasks start in either order. **Why**: the copy
  tasks used to be futures the driver polled on the test's own task, and moving them to spawned tasks (ERR-8MEX6)
  changed what the test thread can see. A cell that needs any of those three gives the engine its own runtime:
  `TestOperations::with(|b| b.volume_host(VolumeHost::builder().runtime(Handle::current()).build()))` (`VolumeHost` is
  `cmdr_fs::volume::host::VolumeHost`), on a `current_thread` test when it needs spawn order to be start order
  (`copy_tree_order_tests.rs::the_concurrent_driver_starts_its_sources_in_tree_order`). Overrides the DRIVER reads
  (`CancelDrainGuard`, `StallAbortGuard`) are fine either way: the driver runs on the test's task.
- **A walk that never touches an engine** (a `WalkContext`, `run_oracle_aware_batch_scan`) takes
  `&host::testing::PANE_ORDER_LISTINGS`, or a `PaneListings` when it reads the oracle.
- **What `FakeVolumes` can't route stays app-side**: the cells that need the app's registry (an archive or the git
  portal inside a parent, an id nothing knows) live in
  `apps/desktop/src-tauri/src/operations_host/registry_routing_tests.rs` and
  `apps/desktop/src-tauri/src/operations_host/copy_snapshot_out_tests.rs`, and the report redactor's cell in
  `apps/desktop/src-tauri/src/operations_host/log_redaction_tests.rs`.
- **Walks and counters are honest.** `engine.cancel_all_write_operations()`, `emit_count()`, `admission_pass_count()`,
  and `busy_emit_count()` see only this test's operations, so an equality assertion on one holds under plain
  `cargo test` (`retained_failure_stays_hidden_until_the_record_settles` once passed only because nextest forks per
  test). A synthetic op's deferred start settles on the engine it's handed (`manager::tests::gated_deferred`).

**App-side cells share the app's one engine** (`operations_host::app_engine()`, the engine `operations()` hands out in a
test binary): an IPC-level entry point, the MCP `queue` tool, and the backend suites reach it the way the app does, so
each such cell keeps its operation ids, lanes, and volume names unique
(`QueuedOperationFixture::park_on(app_engine(), tag)` mints them). A cell that only needs a registered state or a probe
table builds an engine of its own instead, and a cell that reads its journal back builds a log of its own and an engine
journaling into it (`operations_host::test_engine_journaling_into`). ❌ Never drive a walk-everything mutator
(`cancel_all_write_operations`) on the app's engine: it stops whatever the cells beside it have in flight, and the
failure lands in the victim, reading exactly like environment flake (mis-blamed on load starvation once and on a
dependency upgrade once). The fix is always a scope the test owns, never a mutex around the suites, an `#[ignore]`, or a
looser assertion.

**New subsystem state hangs off a struct, not a `static`.** A handle threaded through its callers gives every test its
own with no guard; the guards elsewhere (`cmdr_listing::testing::TestListingGuard` over the listing cache,
`indexing::tests::stress_test_helpers::TestInstanceGuard` over `INDEX_REGISTRY`) are the retrofit cost of a
process-global.

See also: `docs/testing.md` for the project-wide testing playbook.

## The backend suites

`tests/backend_suites/` runs the engine against live servers: every SMB, NFS, SFTP, WebDAV, and S3 transfer cell that
needs no app, over the backend crates as dev-dependencies. An engine edit reaches a running cell in about 8 s, where the
same cells took 54 s through the app crate (4-core Linux box, seven SFTP cells, three runs each, 2026-12-23). It drives
the engine through the public list plus `testing`, ❌ never an engine module by path. Run one with
`cargo nextest run -p cmdr-operations --test backend_suites --run-ignored all <name>`.

- **Decision: a test target of its own (`tests/`), not unit tests in `src/`.** Why: these are 17,000 lines that need
  five backend crates and Docker, and the crate's unit tests are what an engine edit runs all day. `--lib` builds
  without them, and the two targets compile side by side. The price is that the suites reach the engine's internals
  through `testing` rather than `pub(crate)`, so `testing` lists what they drive.
- **The host is `suite_host.rs`**: one engine per process over `FakeVolumes`, a `VolumeHost` whose panes are a real
  listing engine's (`PaneListings`), every server at the app's width, and a registered volume's reconnect announced as
  an arrival. Its registry retires a volume it lets go, as the app's does. ❗ A cell on a live server hardly notices
  when one of these goes: with the other servers at width 1, no arrival, or no retirement every cell stayed green, and
  SMB at width 1 took three down (Linux stand-in fixtures, 2026-12-23). So `suite_host_test.rs` pins them with no
  Docker, and the app holds its settings table to the same widths (`smb_test_support::APP_SMB_WIDTH` and `cmdr-fs`'
  built-in answer, in the app's own `backend_suites/suite_host.rs`).
- **❗ A cell whose claim rests on the registry's ROUTING belongs in the app.** `FakeVolumes` routes nothing, so a path
  inside a `.zip` on a server resolves to the server's own volume here and to an `ArchiveVolume` there: a cell that
  passes only because nothing routed proves nothing. The app keeps those, and the cells that need another part of it
  (`apps/desktop/src-tauri/src/operations_host/DETAILS.md` § "Backend suites" lists each with its why).
- **The app compiles thirteen of these files too**, by `#[path]`, for its phone cells: the scenarios and the fixture
  wiring. So a `*_test_support.rs` names its host as `super::suite_host`, which each side answers, ❌ never as something
  only this crate has. Why by path: the only other way to share test code between two crates is a library feature, and
  that would put the scenarios into every `testing` build of this crate. A new scenario that names a new `suite_host`
  item adds it on both sides.

### The transfer table

`tests/backend_suites/transfer_table/` copies, moves, and compresses between every two drive types (8 × 8, each type
with itself included) with the real drive code, and deletes and trashes on each: the Docker servers, the virtual phone
over MTP (`cmdr_mtp::testing`), and the fake ADB server's phone (`cmdr_adb::testing`). Every cell is one test, and its
path names it: `transfer_table::nightly::moves::from::smb::to::mtp`.

- **Decision: it lives in this crate, phones included.** Why: only here do all eight types meet without the app. Both
  phone crates hand out their fake phone through `testing`, so a dev-dependency is all it took, and an engine edit runs
  the table without building the app. The app's own phone cells stay in the app, since they assert on its providers.
- **A drive type is one entry in `drives.rs`** (`open` gets a drive, `cannot` says what it can't do and why) plus its
  name in `transfer_table!`'s list in `mod.rs`, which makes the enum AND the cells, so it joins every pair at once. A
  type under `here` needs nothing but this computer; one under `docker` gets `#[ignore]`d cells. A new `BackendKind`
  doesn't compile until `row_of` gives it an entry or the reason it isn't a drive.
- **What can't run is a green cell that checks its reason**: trash on a server or a phone asks the drive `has_trash`, so
  the reason can't go stale. The list: `… --no-capture -E 'test(what_no_cell_can_run_has_a_reason)'`.
- **One small tree everywhere** (`tree.rs`): a nested folder, an empty one, an empty file, one of 3 MB (9 MB within the
  local disk, which Linux copies 4 MB at a time), and a name with an accent and spaces. Afterwards the cell's whole
  folder on each drive is compared line by line, so a wrong byte, a lost or left original, and a leftover of ours all
  show as a line. On a phone, which the cell has to itself, what sits beside that folder is compared too, and the
  scratch folder a copy within the phone passes through has to be empty. A server's root is everyone's, so nobody looks
  there. The engine's own scratch in the temp folder isn't looked at either.
- **Within a type means within one drive**, one volume for both ends: that's where a copy can wait for itself (#2661).
- **`CELL_LIMIT` (20 s) covers the whole cell** and its message names the pair, the operation, and the step it hung in.
  nextest's own 30 s for these cells only has to come later (`.config/nextest.toml`).
- **Something happens on the way, or after** (`stopped.rs`), for all 192 pairs and operations in each of four modules:
  - `paused`: the operation stands still, goes on, and ends as a plain one does.
  - `canceled`: what arrived stays, whole, and nothing else is there. A copy's source is whole, and after a move every
    item is whole on at least one side. A small file has landed before the stop comes, or a stop that takes back what
    had landed would pass. The engine's own word has to hold too: an item it called done is there, an original it called
    gone is gone, and at least as many originals are gone as files it says it moved (a folder the drive renames whole
    counts as one).
  - `rolled_back`: the destination is as it was, and the source whole. Where the engine offers no rollback (every move
    but the local disk's own, `rollback_of` has the reasons), the cell checks that it says so, and that one asked for
    all the same ends as a cancel.
  - `undone`: it runs to its end, and the operation log takes it back. The log offers that for all 192, compress
    included, so none is left out.
- **Held at a known place, ❌ never after a sleep** (`door.rs`). The drive the engine reads from stands behind a `Door`,
  which holds the first of: halfway through the big file's bytes; the big file's copy on the server itself, at its first
  stop between two pieces or right after the call; a picked item's rename, for a move within one drive. Files on this
  computer are read past any drive, so there the door sits in the progress the engine reports. A cell whose operation
  ends without coming to the door fails with "it was already done".
- **A pause counts once the engine really waits** (`testing::times_parked`): the paused flag only says somebody asked.
  From then until the resume, no new read of the big file may begin. A compress reads ahead, so it's let off that second
  half. Where one call does the whole copy or rename, the pause is kept at the next item.
- **Two sizes.** `every_landing` is a plain copy and move, each type within itself and to and from the local disk: 44
  cells, 14 of them in `desktop-rust-tests` and the 30 with a server in `desktop-rust-integration-tests`. That second
  lane also takes 48 stopped and undone ones: a copy and a move between the local disk and each phone and SMB
  (`transferTableStopsAtom` in the check runner), about 17 s on four cores. The whole table (979 tests, about 5 minutes)
  is `pnpm check transfer-table`, which CI's full runs do: the nightly and the release gate. ❌ Never on a Mac with an
  SMB share of its own mounted.
- **Planted breaks it caught** (Linux, 2026-12-31):
  - #2661's fix out: exactly the copy within the MTP phone, by its time limit.
  - A file's original deleted before its copy: exactly the 57 plain moves that copy did (every move between two types,
    and S3's within itself).
  - An original deleted while its last bytes are on their way: the plain moves stay green, since such a move ends the
    same as a right one. All 56 `canceled` and all 56 `rolled_back` moves between two types went red.
  - A stopped file left at its final name: every `canceled` and `rolled_back` copy and move whose bytes come through
    Cmdr.
  - A pause the byte stream ignores: every `paused` copy and move whose bytes come through Cmdr.
  - A rollback that takes nothing back: the 63 `rolled_back` copies the volume engine does.
  - A cancel that takes back what had landed, and says so: the 63 `canceled` copies the volume engine does.
  - An undo that leaves one file and says it's gone: every `undone` copy. A zip without the empty file: every plain
    compress. (Both tried without the phone over ADB.)

- **❌ No new test that only asks whether a plain copy or move arrives**: a landing's cells ask it for every type,
  within itself and to and from the local disk. A test beside the table asks for more: a date, a link, a name, a clash,
  a cancel or a pause on a server that a landing's table doesn't stop, a server with a quirk
  (`sftp-fixture-noposixrename`, Garage), or a bucket another tool filled
  (`s3_integration_a_directory_tree_lands_intact_off_a_bucket_*`: its folders have no objects of their own, and the
  table's do).

The servers' cells need the fixture stacks up, and on Linux the virtual phone needs `/sys/bus/usb` to exist (a container
without it finds no device). One pair:
`cargo nextest run -p cmdr-operations --test backend_suites --run-ignored all -E 'test(from::smb::to::mtp)'`.

### The network transfer suites

`webdav_transfer_integration_test.rs` and `sftp_transfer_integration_test.rs` copy real bytes between local disk and a
live fixture server through `cmdr_operations::testing::copy_between_volumes`, which is the seam neither backend crate
can reach: both directions of an actual copy were once broken while `cmdr-sftp`'s own Docker suite was fully green (a
`supports_export` predicate the crate never states, and a free-space pre-flight reading `NotSupported` as "no room").

- **The scenarios are backend-blind and live in `network_*_test_support.rs`.** Everything they touch is `dyn Volume`,
  taken as `(remote: Arc<dyn Volume>, dir: PathBuf)` (a live volume plus a scratch dir it owns and removes), so a claim
  proved against one backend is proved in the same words against the others and the suites can't drift. Each backend
  file connects its own fixture (`sftp_test_support::fixture`, `smb_test_support::fixture`,
  `webdav_test_support::fixture`, `nfs_test_support::fixture`) and delegates. A cell hands a start or a volume call its
  `PathBuf` through `cmdr_operations::testing::app_path_of`: a native or app-text path reads typed, a volume-relative
  one (a share's `cmdr-test-…/a.txt`) reads at the row door, byte for byte. The shared helpers here call `app_path_of`
  directly, as their callers hand them both shapes. Six files, by what they prove:
  - `network_transfer_test_support.rs`: the byte path (below).
  - `network_semantics_test_support.rs`: merges under Skip / Overwrite / Rename / OverwriteSmaller, a move-merge that
    spares what it skipped, a same-server move-merge, a missing nested destination, a 6 MiB odd-length round trip, and
    40 files at full concurrency. Every merge asserts through `testing::assert_operation_was_safe`. Whole-folder moves
    both ways and a same-server move and copy are here for S3 on Garage and real accounts, for the SFTP server that
    can't copy for itself, and for SMB's same-share move; everywhere else the transfer table asks (§ "The transfer
    table"). Also the shared seeding and driving helpers (`seed`, `transfer`).
  - `network_safety_test_support.rs`: a failed merge copy or move onto the user's folder, a delete bound to a
    local-shaped preview, a recursive delete that takes exactly the selection, an unanswerable source-type probe, a
    download cancelled mid-file, and a name another writer takes mid-upload (never replaced, never deleted by the failed
    copy's cleanup), at a streamed size and at SMB's small one (`src/transfer/volume/DETAILS.md` § "Small uploads").
    Faults go on the LOCAL side (`FaultyVolume`); the server is what users run. `Registered` puts a volume in the
    suites' registry for the ops that look it up, and cleans BEFORE unregistering, because unregistering retires the
    volume and a retired network volume drops its session.
  - `network_look_alike_test_support.rs`: an NFD name onto its NFC twin (Skip, Overwrite, folder merge, same-server
    move, bulk rename), new names landing composed, an existing decomposed entry read, downloaded, overwritten, and
    deleted under its own bytes, and an inline rename that never lands on a taken name or its other spelling.
  - `network_archive_test_support.rs`: a zip on the server browsed and extracted through the copy engine, a remote edit
    and its cancel before the swap, files copied into a remote zip, and a compress. The app's
    `archive_routing_integration_test.rs` seeds and drives through its helpers, and runs the copy into a zip over the
    real registry too.
  - `network_move_drift_test_support.rs`: a folder moved off the server while a file in it is saved over or a new one
    appears (#139). A local destination that edits the server as the first file lands opens the window; the edit stays
    with its new bytes, the rest goes, and `AppearedDuringMove` counts it. The saved-over file changes SIZE, since a
    server's whole-second mtime can't tell a same-size save apart.
  - `network_named_leaves_test_support.rs`: filing with a name per item (`TransferLeaves::per_source`) through the
    routed start, then undone through the operation log: a copy and a move from local disk onto the server, and a move
    within it, each beside a bystander under a source's ORIGINAL name. SMB drives it (`smb_transfer_semantics_test.rs`,
    Docker) and so does virtual MTP (the app's `mtp_named_leaves_test.rs`, unit lane). It anchors the SMB fixture's
    share-relative scratch folder under the volume root, the way the dialog addresses one: a same-share move started
    from relative paths doesn't undo (verified on the SMB fixture, 2026-10-27; the app never sends one).
- **Which backend drives what.** SFTP, SMB, and WebDAV drive all six; the app's ADB cells drive
  `network_transfer_test_support.rs`, the date scenarios, and one compress. S3 drives the transfer, semantics, safety,
  and move-drift scenarios (`s3_transfer_*`), minus the name-taken-mid-upload cell, whose guard is a staged landing S3
  never makes. Its scenarios take a `cmdr_s3::volume::testing::S3Target`, so `s3_live_engine_test.rs` runs the same
  bodies against real accounts by hand (`live-engine.sh`; each scenario's waits stretch to ten minutes under
  `CMDR_S3_LIVE=1`, `network_transfer_test_support::budget`). NFS drives the transfer, semantics, safety, and move-drift
  scenarios against the knfsd fixture's `/insecure` (`nfs_transfer_*`), plus cells of its own: a paused upload resuming,
  a file's mode kept, and the loss note naming xattrs (no `._` sidecar). It skips the link cells (the backend makes no
  links) and the dialog-address ones. SFTP also points the same-server move-merge and copy, the inline rename, and the
  remote zip edit at `sftp-fixture-noposixrename`, where the server can't copy for itself and a rename has no atomic
  replace. WebDAV points the zip browse at `webdav-fixture-norange`, whose whole-file answer to every ranged GET is what
  a zip reader's many small windows have to be cut out of locally. SFTP alone holds a link, so its cell for a moved
  folder holding a link to a folder outside the selection (#140) is its own, made through the test-only
  `SftpVolume::create_symlink_to_app_path`. It pins that the target keeps its files; the move itself fails on the link
  today (SFTP lists a link with lstat attributes, so the walk streams a folder link as a file). The dialog-addressed
  destination cells are SFTP's and SMB's own: the WebDAV fixture's remote root is `/`, where a volume-relative and a
  server-absolute path are spelled alike, so a doubled root can't be told from a right one there (`cmdr-webdav`'s
  `paths_test.rs` pins the refusal instead).
- **A server that says no mid-operation: `webdav_refusal_test.rs`.** 507 on an upload (answered after the body, and
  before it with the body unread, the way a quota'd Nextcloud answers), 403 on the upload and on the DELETE a
  safe-replace needs, and refusals of the server's own `COPY` and `MOVE`. Each arrives typed (`DestinationFull`,
  `PermissionDenied`), loses nothing, and ❗ leaves the volume connected, since a refusal is an answer. The refusal
  comes from `webdav_refusing_proxy_test_support.rs`, an HTTP proxy in front of the real Apache that answers one request
  itself; ❌ never reconfigure the shared container for a cell. A refused `COPY` falls back to streaming by design
  (`crates/cmdr-operations/src/transfer/volume/server_side_copy.rs::try_server_side_copy`).
- **❗ The cells themselves must stay in the backend files, on the `webdav_integration_` / `sftp_integration_` /
  `smb_integration_` / `nfs_integration_` name prefix.** The integration lane selects these Docker cells by NAME
  (`scripts/check/checks/fixture-lane-coverage.go`, enforced by `desktop-fixture-lane-coverage`), so a scenario promoted
  to a `#[tokio::test]` in the shared file would compile, look like coverage, and never run anywhere.
- **What the shared scenarios pin**: a nested directory tree lands intact in both directions (structure and bytes, as
  one `tree_fingerprint` comparison; S3 and the app's phone cells, the transfer table elsewhere); a copy cancelled
  mid-upload leaves neither the user's filename nor a `.cmdr-tmp-*` sibling; an Overwrite answer travels out as a
  `write-conflict` and back through `resolve_write_conflict` and lands the source bytes; a PRE-EXISTING destination
  folder still probes each name under the concurrent driver (what a wrongly-`Created` `DirectoryCreation` would turn
  into a silent overwrite of every clashing file); and awkward names (`&`, `+`, `%`, `#`, non-ASCII) plus a zero-byte
  file survive a full round trip.
- **Nothing here waits on a stopwatch to decide a verdict.** The fixture stack is machine-wide and shared with every
  sibling worktree, so a wait that expires says "the containers were busy" at least as loudly as it says "the code is
  wrong". Two consequences to keep: a wait for a clash also ends when the operation SETTLES, so a destination probe that
  never happened fails as a sentence rather than as a timeout; and the cancel cell's premise is a chunk COUNT, not a
  duration.
- **The cancel cell holds the source at a chunk boundary rather than racing a timer.** Its `GatedUploadSource`
  (`network_gated_source_test_support.rs`, split out so neither file crosses the `file-length` warn threshold) hands out
  one chunk per semaphore permit, so the destination provably holds an open, incomplete staging sibling when the cancel
  lands; it then insists a `write-cancelled` was emitted and no `write-complete` was, so neither a copy that finished
  nor a run the host starved can satisfy the later claims for the wrong reason. It waits for TWO chunks, not one: the
  stream is polled again only once the destination has taken the previous chunk, so the second hand-out is what proves
  the first reached the server. That also keeps the cell inside the workspace-wide 8 s nextest cap, which a payload big
  enough to outrun a stopwatch would not. The download twin gates a LIVE server's own read stream (`gated_reads`, a
  `forward_volume_methods!` double), with a payload over two of SMB's 8 MiB read chunks.
- **❗ The SFTP cells share one stock server, one SSH session per cell** (nextest runs each test in its own process).
  That server gets two CPUs where the others get half of one; at half, two concurrent lanes pushed every SFTP cell past
  the 8 s cap. `apps/desktop/test/sftp-servers/README.md`.

### The SMB suites

Every SMB cell whose other half is the write engine rather than the protocol lives here:
`smb_transfer_semantics_test.rs`, `smb_transfer_safety_test.rs`, `smb_full_concurrency_test.rs`, `smb_stress_test.rs`,
`smb_soak_test.rs`, `smb_archive_integration_test.rs` (remote-backed zips: browse, extract-out, and the
pull-apply-upload-swap edit), and `smb_stream_write_integration_test.rs` (a `LocalPosixVolume` source streaming onto the
share), and `smb_cross_share_test.rs` (a move between two shares of one server staying on the server; a `#[path]` child
of the semantics suite, sharing its platform gate). They connect through `cmdr_smb::volume::testing`, wrapped by
`smb_test_support.rs` so the volume they get reports to the suites' host. The app compiles that file too, over its own
host, for the cells that assert on its modules (`listing_host/tests/smb_pane_close_watch_integration_test.rs`,
`apps/desktop/src-tauri/src/drive_cells/smb_media_fetch_integration_test.rs`, and
`network_cells/smb_upgrade_respell_test.rs`).

- **The semantics, safety, look-alike, and archive cells delegate** to the shared `network_*_test_support.rs` scenarios
  through `smb_test_support::fixture`; only the dialog-addressed move in `smb_transfer_semantics_test.rs` is SMB's own
  body.
- **Docker SMB integration tests**: `#[ignore]` tests that require Docker SMB containers (start with
  `apps/desktop/test/smb-servers/start.sh`). Run with `cargo nextest run smb_integration --run-ignored all`. Connect via
  `smb2::testing::guest_port()` (10480, guest/no-auth), `auth_port()` (10481, `testuser`/`testpass`), `readonly_port()`
  (10488), `slow_port()` (10493, 200ms latency). See `apps/desktop/test/smb-servers/README.md` for the full container
  list and env var overrides.
- **❗ A cell must carry the `smb_integration_` name prefix**, the same rule the WebDAV and SFTP suites above follow:
  the integration lane selects these Docker cells by NAME (`scripts/check/checks/fixture-lane-coverage.go`, enforced by
  `desktop-fixture-lane-coverage`), so anything else compiles, reviews clean, and runs nowhere.
- **Full-concurrency copy** (`smb_full_concurrency_test.rs`): the automated net under the 2026-07-31 transfer wedge
  (`docs/notes/incidents/2026-07-31-transfer-wedge/README.md`). 400 local sources onto the share through
  `copy_volumes_with_progress` at the driver's own concurrency, with sizes on BOTH SMB write paths: the large ones are
  sized off the session's negotiated `max_write` at runtime, not hardcoded, so they always land on the staged streaming
  writer. Beyond byte-exactness it asserts three things a content check alone would miss: the concurrency window really
  filled (peak `TransferActivity::in_flight` off the progress events, against a floor rather than the driver's own
  formula, so a change to it can't fail this suite for the wrong reason), a `.cmdr-tmp-*` really appeared during the
  copy (else the "no leftovers" check passes vacuously), and none survived it.

  Both tests there bound their own wait and, on expiry, panic with `transfer_probe`'s LIVE in-flight table via
  `render_live_transfer_dump` — a `testing`-gated `Operations` method over the probe registry. They time out on the
  copy's `JoinHandle`, never on the copy future: timing out the future DROPS it, which drops the probe guard and empties
  the registry before there is anything to dump. `smb_integration_a_wedged_copy_is_caught_and_names_its_phase` is the
  test of that mechanism — it parks a copy on the pause gate and asserts the bound fires with a dump naming the
  operation, the driver phase, the window fill, and `parked(pause)`. Without it the deadline and the dump are untested
  scaffolding, and a suite meant to catch a hang becomes one. The wedge is staged through the pause gate rather than a
  silenced server because what is under test is the harness at expiry, and a pause reaches that state deterministically
  without holding the shared Docker stack hostage. `.config/nextest.toml` grants the big test a 75 s cap so its own 45 s
  deadline stays authoritative; a cap kill would leave no diagnostic.

- **A dropped network, end to end** (`smb_outage_test.rs`): a folder copy through `outage_proxy_test_support.rs`'s
  `OutageProxy` (a TCP proxy of the test's own between the share and the fixture) pauses part-way, the proxy cuts every
  connection and refuses new ones, the copy resumes into the outage and must WAIT (named, not failed), then the proxy
  restores and every file must land byte-exact with no `.cmdr-tmp-*` left. A sibling cell cuts mid-file, cancels while
  the share is out, and pins that `write-cancelled` arrives at once naming the temp `removedWhenBack`, and that the
  background cleanup removes it once the share reconnects. ❌ Never stage an outage by stopping a fixture container: the
  stacks are leased machine-wide, so that fails every other worktree's running suite. Their waits are paced by the
  copy's progress (`wait_until_async_while_moving`, `QUIET` of no progress, one `CELL_BUDGET` under a 120 s cap), ❌
  never a stopwatch: a healthy run on a starved shared Samba outlasted the general 30 s cap. A wait that sees the copy
  stop moving appends `outage_cell_test_support.rs`'s stall report (the outage wait, the pause, the copy's connection
  state and generation, and the proxy's or the flaky share's state) to its panic, because CI shows a stalled cell as
  that one line: the Overwrite cut and the flaky soak each stalled there under load with nothing to tell a starved share
  from a reconnect that never came (#638).
- **A silent share, end to end** (`smb_silent_server_test.rs`): the share stops answering for 45 s behind a
  `cmdr_fs::testing::tcp_proxy::TcpProxy`, past smb2's 30 s deadline, then goes on over the same connections. A copy cut
  among its small files and a move cut inside a big one must wait, and land every byte once. smb2 calls that session
  dead after half a minute, so these ride the reconnect wait; a third cell drops the connection eight times inside one
  file, back at once each time, which only a budget counted in new bytes survives. Real time, because a real client's
  deadline is what's under test; the long silences run in virtual time (`transfer/volume/silent_server_tests.rs`).
- **The stress test's hung-run diagnostic gates on the log TARGET** (`MutexCaptureLogger::enabled` in
  `smb_stress_test.rs`): `cmdr_smb::*` for the `client-mutex:` records and `smb2::*` for `recv:`. Without that gate the
  whole process-wide trace stream flows through `log()` and gets `format!`-ed per record, which pushed
  `smb_integration_concurrent_streaming_writes_no_deadlock` past its own deadline. ❗ The target is the EMITTING crate's
  module path, so moving where the SMB client lives silently empties the capture rather than failing anything.
- **SMB soak test** (`smb_soak_copy_loop` in `smb_soak_test.rs`): repeats the SMB→Local copy pipeline for hundreds to
  thousands of iterations and watches RSS, open FDs, SMB credits, and per-iteration wall-clock drift. Catches
  accumulating bugs the single-shot integration tests can't see (credit leak, FD leak, memory growth, slowdown). The
  memory check samples CURRENT RSS (`sysinfo`) every iteration and fails when the last-10% median exceeds 1.3× the
  median of iterations 10–20% (the first 10% is warm-up); `rss_trend` is pure and unit-tested. Peak RSS (`getrusage`) is
  logged only: it never falls, so a slow leak stays invisible until it beats the setup's biggest spike. Short mode:
  `CMDR_SOAK_ITERATIONS=100 ./scripts/soak-smb.sh` (≈90 s against Docker). Long mode: the script with no env runs
  `CMDR_SOAK_DURATION_SECS=1800` (30 min). CI has a `workflow_dispatch`-only job in `slow-checks.yml`. It is
  deliberately outside the gating lane, so it carries no `smb_integration_` prefix. ❗ Always go through the script:
  it's the one SMB test that runs outside the check runner, so the script exports the stack's `SMB_CONSUMER_*_PORT`
  itself (`stack-lease ports smb`). A raw `cargo test` dials smb2's 10481, where nothing listens, which is how the CI
  soak sat red with `ConnectionRefused` from 2026-09-23 to 2026-11-03.

## Thread interleavings (Shuttle)

Two places here are raced by several threads at once and guard data or liveness: the in-flight ledger (copies recording,
a quit flushing, a launch sweeping, arrivals claiming) and the pause gate (a parked worker, a person pausing and
stopping, quit's teardown). Their races run under [Shuttle](https://github.com/awslabs/shuttle) in
`in_flight_shuttle_tests.rs` and `operation_intent_shuttle_tests.rs`, through the `desktop-rust-shuttle` lane
(`scripts/check/checks/DETAILS.md` § "Interleaving tests (Shuttle)").

- **The seam is `sync_primitives.rs`**, a `cfg`'d re-export: the crate's `shuttle` feature swaps those modules' `Mutex`,
  `Condvar`, `Once`, `mpsc`, atomics, and threads for Shuttle's, and a shipped build names std's types and nothing else.
  Shuttle's PCT scheduler then picks who runs next at every lock, send, and atomic, and prints the schedule of any
  failure (`shuttle_support.rs` says how to replay it). ❗ Anything those threads share goes through it, or Shuttle
  can't switch threads there.
- ❌ **Never turn the feature on outside that lane**: Shuttle's primitives panic outside a Shuttle run, so every other
  cell touching a ledger or a gate would fail.
- **Each cell has a recorded mutant** (the `*.mutants.json` beside it). Three of them survive every example cell here
  and fall to Shuttle within a few schedules (verified 2026-11-03, `shuttle` 0.9.9, each applied by hand against
  `cargo nextest run -p cmdr-operations`): an arrival's claim split across two locks, a launch sweep settling what the
  ledger holds rather than what it replayed, and a gate wake that notifies its condvar without the lock (a lost wakeup
  that leaves a cancelled, paused copy parked for good).
- **What Shuttle can't see**: a switch happens only at its own primitives, so tokio's `Notify` is one opaque step. The
  async gate's lost-wakeup window (creating the `Notified` after the flag check) never opens under it; that ordering
  stays pinned by its comment and tokio's documented pattern. And it treats every atomic ordering as `SeqCst`, so a
  `Relaxed` that needed `Acquire` passes.

## Bulk rename's hop log

`BulkRenameRecorder` (`rename/bulk.rs`) journals every filesystem hop the moment it lands, and the rows that never moved
once the run settles.

**Why per-hop rather than one pass at the end.** Journaling used to run after the whole batch, so a crash or force-quit
mid-batch left the renames done on disk, `operation_items` empty, `finalize_op` never run, and nothing for undo to
reverse (`restore_move` needs `ItemOutcome::Done` rows). The operation log's startup reconciliation only covers
`RollingBack` ops, so a crashed original stays `Running` with zero item rows forever. Recording as it lands is what
makes a partially-applied batch reversible.

**Why a rotation's temp hop gets its own row.** A cycle rotates through one same-directory temporary, and a case-only
rename does the same two-hop. Recording `source → temp` as its own rollback unit makes the batch reversible in the
ordinary reverse-order replay. Consequence to expect: a two-file swap journals three rows, and a case-only rename two.
An in-process restore records its reversal hops too, so the log stays a faithful list and the reversals cancel out under
replay.

❗ The rows don't bring an item back after a crash: the log keeps up to 511 of them in memory until the batch ends
(`RECORD_BATCH`), so a crash inside a small batch loses them all.

## An item parked under a private name

Mid-rotation, one item's real name exists only at a `.cmdr-bulk-rename-*` path: hidden, under a name nobody knows. A
crash there, or a drive that goes, would leave it so. So the ledger holds a record of it while it's there
(`src/in_flight_parked.rs`, `ItemKind::Parked`), with BOTH its names: the one it was parked from and the one it was on
its way to.

- **Written down before it moves** (`ParkedItems::park_local` / `park_on`), or it doesn't move: a ledger that keeps a
  log and lost the line answers `NotOnDisk`, and the row ends `Failed`. The batch's local and remote engines and the
  undo (`RollbackRunner::about_to_hide`, answered by `ReversalRunner`) all go through it.
- **Whoever parked it says how it ended**: `landed` (it's off the name, or never went) or `leave` (it may still be
  there). A first hop that was refused leaves it unless the item still answers at its old name, since the reply can be
  lost after the rename was made. An undo tells by the refusal (`src/rollback/hidden_item.rs`): one that says for
  certain that nothing moved (in use, a taken name, no permission) leaves nothing to the sweep. ❗ A record with nothing
  behind it does harm there: the sweep runs beside the next undo, which hides the same item under the same name, and it
  would give that one a name in the middle of its undo.
- **`release` hands the left ones to the sweep once the operation's journal is finalized**, and the sweep tries at once
  where the drive serves: whatever refused the put-back may be over. ❌ Not earlier: the sweep writes into the finished
  operation's rows.
- **Only rotations pay.** A batch in which no name depends on another writes no record. One that does costs a confirmed
  line per rotation (`docs/notes/parked-rename-records-2026-12-23.md`).

**What the sweep does with one** (`src/in_flight_sweep_parked.rs`): its old name if that's free, else its new one if
that is (a crash right before the last step of a swap), else a ` (recovered)` name beside the old one. Every rename
refuses a taken name, nothing is ever deleted, and an answer the drive can't give defers. A record whose FOLDER isn't
there defers too, on the startup disk (a drive under its own path, `/Volumes/USB`, leaves no folder behind), on a
mounted drive (another one can be in under an id made from its mount point), and on a server (`Surface::has_no_folder`,
which an aside's record asks too). In the middle of a three-way cycle both names are taken (the old one by the item that
moved in, the new one by the one that hasn't left), so that item ends up ` (recovered)`: the sweep moves only what was
hidden, ❌ never the other items to finish the cycle.

**The history follows** (`OperationLog::note_back_from_private_name`): `crates/cmdr-operation-log/DETAILS.md` § "An item
that was stuck under a private name".

**The person hears it once** (`EngineEvents::renamed_item_back`): the name before and the name now, on every disk, with
no drive's name. At launch no window listens yet, so the app queues it
(`apps/desktop/src-tauri/src/operations_host/renamed_items_back.rs`).

**❌ Never an `ItemKind::Temp`**, tempting as the shape looks: the next launch's sweep calls `remove_file` on a `Temp`,
which is right for a half-written `.cmdr-tmp-*` partial and destroys data here. ❌ And never found by its name alone:
only a record says whose it is, and the kind check is a strict parse of the name (`is_bulk_rename_temp_name`).

Pinned by `src/rename/batch_order_tests/cut_off_tests.rs` (the app dies before and after every step of a swap, a
three-way cycle, and a case change, and of their undo; the drive there at launch or back later; a drive that goes and
comes back in one run; a long batch whose first rows reached the log), `src/rename/bulk/case_only_tests.rs` (the
two-step case change, on Linux too), `src/in_flight_sweep_parked_tests.rs` (one cell per state of the folder),
`src/rename/batch_order_tests/killed_tests.rs` (a real process, killed between two real renames),
`src/rename/real_image.rs` (an APFS image pulled in the middle of a swap and mounted elsewhere, in the `disk-images`
lane), and the app's `network_cells/smb_switched_off_edits_test.rs`.

**Skips are log entries, not rollback units.** Non-landing rows are journaled with `ItemOutcome::Skipped` / `Failed` so
the operation log stops claiming a smaller batch than the one that ran (they were dropped entirely before). They never
reach undo: `read_rollback_units_page` streams only rows that `RollbackUnit::awaits_reversal` (`Done`, or `Skipped` with
a rollback's own `rollback_skip_reason`), and `restore_move` refuses the rest defensively. Pinned by
`a_skipped_row_is_logged_but_never_offered_to_undo_as_a_rollback_unit`.

## What the sweep does with each kind

The persisted ledger records five shapes of thing, and exactly one of them is disposable. The rules run from three
places — the engine's ledger claim at launch, the volume registry's arrival announcement (a registration, or a
registered volume reconnecting in place), and a pane listing the folder a waiting aside or landing sits in
(`OperationVolumes::on_folder_listed`, those two kinds only, once per record per session; why a listing may write at
all: `src/in_flight_listeners.rs`) — on the claiming engine's host, and ❗ they must stay ONE set: a leftover on a USB
stick meets whichever happens first, so rules that drifted apart would make its fate depend on whether the drive was
plugged in at launch.

- **A temp** (`.cmdr-tmp-*`) holds bytes on their way in. Nothing else has them, so a leftover is garbage and goes. A
  local one that refuses its `unlink` is cleared (`uchg`, ACL) and retried once (`Surface::remove_temp`): an APFS clone
  copies the source's Locked flag and ACL onto the temp in the same call, so a crash before the landing clears them
  leaves one. ❌ Only a temp: an aside is the user's own file, and its flags stay theirs. **"Not found" isn't "gone"
  yet** on a volume (`src/moved_temp.rs`): a folder on its way may have been renamed while the file was coming in, or
  moved to ` (unfinished)` by a synchronize run. So a delete that finds nothing looks for that very name (its UUID is
  ours alone, so whatever wears it is what we wrote) in the folders beside the first missing one, 64 at most, and after
  the operation also under ` (unfinished)`. ❌ Never for anything that only looks like a temp.
- **A landing** (`ItemKind::Landing`, also `.cmdr-tmp-*`) is a cross-volume staged write's complete temp whose way to
  its name may have been cleared (`transfer/staged_write.rs::land`), so it can be the destination's only copy. ❌ Never
  removed. The temp is read FIRST: gone means the landing rename went through (a crash before its record retired), so
  the record retires rather than deferring forever. A temp of exactly `expected_size` takes its name when that's free
  (finishing the landing), or a ` (recovered)` name beside whatever holds it. Any other size isn't provably the file, so
  it never takes the name: it gets a ` (recovered)` name too, and raises `leftovers-kept`
  (`KeptLeftover::UnfinishedLanding`) naming where. Left on its scratch name, it would be retried forever while recorded
  and reaped by name and age once not. The kind change writes the landing BEFORE it retires the temp record
  (`in_flight_temps::hold_for_landing`), so a crash between leaves both, and the sweep settles that path by the landing
  (`without_superseded`); the other order would leave a moment where only the record the sweep deletes is on disk. ❗ It
  asks the whole ledger, ❌ never only the records one sweep claimed: a folder listing claims a landing and leaves its
  temp's record behind, and an arrival that claimed that one alone would delete the only copy. ❗ The hold answers
  whether the landing's line really reached the log (`OnDisk`: the writer reports each confirmed line back,
  `in_flight_log_writer.rs::append_then`), and a ledger that keeps a log but lost the line (its writer gone, the write
  refused, no path space to state it in) answers `NotOnDisk`, so the landing refuses to clear the way
  (`transfer/DETAILS.md` § "File writes are staged"). A ledger no claim set out to keep on disk (a test's engine)
  answers `NotKept`, and the landing goes ahead in memory.
- **A file held for a folder** (`ItemKind::HeldForFolder`, also `.cmdr-temp-*`) is an aside whose replacement is a
  folder a synchronize run copies in several calls. While that's its kind, the folder isn't complete: the run records it
  as a `VolumeAside` once it is, before it removes anything, and a crash between the two lines leaves both, of which the
  `VolumeAside` decides (`without_superseded`). So the sweep moves a FOLDER it finds at the name to ` (unfinished)`,
  puts the file back, and raises `leftovers-kept` (`KeptLeftover::ReplacementUndone`). ❗ Unless the folder's files come
  to the complete folder's `expected_size` by now (what a file manager or a cut-off transfer leaves there doesn't
  count): somebody finished it since, so it keeps its name. That, and anything else at the name, is the aside's rule
  below. **Known limit**: a folder somebody made anew at the name, with less in it, reads as the unfinished one. Nothing
  in it is lost, and the notice names it.
- **An aside** (`.cmdr-temp-*`) holds bytes that were ALREADY the user's, renamed out of the way so a replacement could
  take their name. It goes back to its own name when that name is free; it is removed ONLY when the replacement is
  provably complete, which for `FileAside` means a regular file of exactly the recorded size; in every other case its
  bytes keep a ` (recovered)` name beside where they belong (the same convention
  `DisplacedEntry::keep_as_recovered_sibling` and the volume engine's rescue use), and the sweep says so
  (`KeptLeftover::OriginalKept`, silent on a Mac-internal path). ❗ The name is in the record before the bytes get it
  (`Keeping::at`, `kept_name`; `at_local` for the local engine), and the record goes only once the person was told:
  right after the notice in a sweep, and after its terminal event for an operation that couldn't put one back
  (`retire_once_told`, run by `OperationManager::on_settled`). That holds for every way an operation gives an original
  such a name: the volume engine's rescue, `DisplacedEntry::keep_as_recovered_sibling`, and a synchronize run's old
  entry (`DisplacedDestination::keep_beside`). Where that one moves file by file and something turned up in it meanwhile
  (`Carried::InPart`), the record waits for the next sweep, which brings the rest out. So a launch that finds the aside
  gone and that name there says it (`in_flight_sweep_kept.rs`); one that finds the aside still there settles it by these
  rules, whatever holds the name. ❗ A replacement that's complete isn't enough for a `FileAside` that names the `only`
  file it may be: a size or date that differs is somebody's save, which went aside with the file, and it's kept and said
  the same way (`KeptLeftover::NewerVersionKept`). A cross-volume swap's aside
  (`transfer/staged_write_landing_aside.rs`) is a `FileAside` too, and ❗ a volume's records settle in `ItemKind`'s
  variant order, so a landing that same swap left (its new bytes rescued onto a `Landing`) finishes first and the aside
  then sees the replacement whole. The aside is read FIRST, as a landing's temp is: one that isn't there retires
  (`AlreadyGone`). ❗ Several asides can wait for ONE name (a replaced file whose removal the drive refused, then
  another replace there), so each record holds its `turn`, one past the others' on record: the last one taken held the
  name last, so it settles first and an earlier one waits for it (`Ledger::waits_for_a_later_aside`). A record can name
  an aside that never happened (a rename aside the transport cut off is recorded because it MAY have,
  `transfer/volume/displaced_destination.rs`), and without the read its restore would refuse and defer at every arrival.
  Where a refused move aside left a spare copy (a store whose renames copy and then delete), its record becomes a
  `FileAside` of the original's own size, so it goes while a file of that size has the name (`settle_refused_aside`). ❗
  On a drive, "isn't there" counts only where its folder is there: a drive with no ID of its own goes by its mount
  point, so another one can answer for it, and the record waits instead. So does a record whose path isn't under the
  drive's root any more (`/Volumes/Backup 1`), in `locate`.
- **A parked item** (`.cmdr-bulk-rename-*`) is a whole file or folder a batch rename holds under a private name. ❌
  Never removed, and nothing replaces it: it gets a name back (§ "An item parked under a private name").
- **An aside or a parked item recorded as a hidden link** waits while its share is on the OS's mount (`locate`, § "Links
  a share hides").
- **A staging directory** (`.cmdr-staging-<op>`) is a cross-filesystem move's half-built tree. ❌ Only ever
  `remove_dir`, never recursively: a destination that leaves the mount table can't be cleaned up, and if it left before
  Phase 3 that folder holds the whole staged tree on a drive that comes back later, with the originals possibly already
  gone. A non-empty one stays, warns, and raises `leftovers-kept`.

❌ **Nothing removes something it hasn't looked at.** Every removal is gated on a presence read, and a read that FAILS
is never treated as "nothing there" (`Standing::Unknown` defers). Same rule one level up: `discard_temp` retires a
record on a `NotFound` only while the destination is still listed, because on a pulled drive "not found" is the mount
being gone and the partial is still on the drive.

❌ **Neither entry point runs on a runtime worker.** The rules are `async` so the `Surface::Volume` arm can await a
backend, but every `Surface::Local` arm is plain blocking `std::fs` aimed at a removable drive — the one place a `stat`
or an `unlink` sits for 30-120 s on a wedged mount. The launch sweep gets its own thread, the arrival sweep a
`spawn_blocking`, and both `block_on` the host's runtime from there (`Handle::block_on` is legal off a runtime worker).
❌ Never `runtime().spawn` for either.

**A file→folder overwrite sets a whole DIRECTORY aside.** Even with the replacement provably complete it gets a real
name rather than a recursive delete; the person decides what to do with the folder.

**Four homes' worth of one distinction.** `ItemHome::Local` is a path that's always there (the boot volume), swept with
`std::fs` before the volume registry even exists. `Mount` is a local mount that can go away: the path is stored RELATIVE
to the mount root, so a remount at `/Volumes/Backups 1` still finds it, and the sweep uses `std::fs` once the registry
has the volume. `VolumeSpace` is a volume's OWN namespace, swept through `Volume`. ❗ The `Mount` / `VolumeSpace` split
is stated by the producer and ❌ never re-derived: a direct SMB session roots at `/` in its own namespace, so guessing
from the path would point `std::fs::remove_file` at the user's Mac. A `VolumeSpace` line reads back a `/…` path in the
POSIX flavor on every host (`stored_volume_path`): the host's flavor refused a server's `/srv/x` on Windows, so every
SMB or SFTP record was dropped at the next launch and its temp never swept.

**❗ A line holding a volume path is tagged live** (Decision/Why, `in_flight_records.rs::LineSpelling`): this build
writes `A2{…}` / `+2{…}` (`LIVE_TAG` after the op byte), its app paths in their own spelling with escapes live. An
untagged line is an earlier build's, from before escapes went live, where an escape-range code point was LITERAL text:
read live, a record of `caf\u{10FEE9}.txt` would name `caf\xE9.txt` and the launch sweep would delete or rename that
other file. So an untagged path holding one stays its text (`RecordPath::PreFlip`) until its volume is here and its
namer reads it literally (`RecordPath::in_volume`); meanwhile `names` / `sits_in` answer yes for either alphabet's
reading, so a by-name reap spares it, and a re-record writes it back untagged. No migration. An untagged `+` volume line
holding one is dropped (a staged partial: the next transfer's reap removes it). A local or mount record holds native
paths only, so its line is untagged and byte-identical to every earlier build's. Why a tag and not a mark file: the
operation log stamps one mark in its `meta`, but this ledger starts over at every launch, so its lines are the only
place to carry it. Pinned by `in_flight_records_format_tests.rs` (both readings) and
`in_flight_sweep_tests::a_pre_flip_ledger_line_sweeps_the_literally_named_file_and_a_live_one_the_escaped_one`.

**The ledger sits BELOW `overwrite`.** `overwrite` tracks every temp and aside through `in_flight_temps`, so the ledger
and its sweep ❌ never `use` `overwrite`: the sweep's local no-clobber rename calls `cmdr_local::rename_local_exclusive`
directly, the one primitive `overwrite::rename_no_replace` delegates to. Reaching up for the alias welds the two modules
into a cycle `module-cycles` reports.

**Why the kinded records got their own op bytes** (`A`/`a`) rather than widening the `+` line: a build without them
skips an op byte it doesn't know and starts the log over at launch, so a rollback FORGETS these records. A widened `+`
would have been read by that build as a temp, and a temp is the one kind it removes on sight — which is exactly the
aside it must never touch. `in_flight_sweep.rs::name_matches_kind` holds each kind to its own name shape, so a `Temp`
record never matches a `.cmdr-temp-` aside, for the same reason.

**❗ A field added to a kinded record is one an earlier build doesn't read** (`turn`, `kept_name`). To that build two
records that differ in nothing else are one, so the line that retires the one retires both. So `Ledger::retire_record`
names every record that reads alike (`TrackedItem::reads_like`) and is still there again, in the same write as the
retiring line. ❌ Never drop that: after a rollback the original would sit under its scratch name with nothing on
record. A new optional field goes last in `TrackedItem`, beside those two, and into `reads_like`. Pinned by
`in_flight_keeping_tests.rs`; both directions tried with real files against v0.66.0's reader (2026-12-28).

**Of two that read alike, the last name tried counts** (`in_flight_sweep.rs::name_order`): a full disk can take a new
name's line and refuse the old one's retiring line, and the item may have that name already.

**The notice.** A kept staging folder raises `leftovers-kept` (drive name + `KeptLeftover::StagingFolder`) as an
engine-wide fact (`EngineEvents::leftovers_kept`); the sweep belongs to no operation and has no event sink. A
Mac-internal one gets the `warn` alone — the copy names a drive, and the boot disk never goes away, so it meets the rule
again next launch. `in_flight_sweep_tests.rs` pins both halves, each cell's sweep on a host of its own (`FakeVolumes`
holding the drive, `RecordingEngineEvents` hearing the notice).

## Telling the person what a crash cut off

`interrupted_jobs.rs`. One message at the next start says which job a crash or a force quit cut off (#2670). The jobs
come from the operation log's own cleanup at open (`crates/cmdr-operation-log/DETAILS.md` § "Telling the person what a
crash cut off"), ❌ never from this sweep's records: a leftover names no operation, and most cut-off jobs leave none.

- **What it's named by**: the manager notes the queue row's `OperationSummaryText` on the operation's `OpScope` as it
  registers, and `OpScope::open_journal` writes it beside the row. ❗ Its JSON is durable (`JobSaid`); one that doesn't
  read, or was never noted, falls back to the row's kind and item count.
- **The operation log's history lists such a job by the same note** (`OperationRow::cut_off`), so a renamed field here
  breaks that too.
- **An extract notes that it is one** (`note_of_extract`, from `copy_start.rs`): its row says "copy" and one file, yet
  its files land one by one, which the message has to know.
- **A synchronize run is one job**: its parts' scopes (`OpScope::sibling`) carry the run's note, and
  `take_interrupted_jobs` answers one job per run.
- **Stopped on purpose says nothing**: `cancel_write_operation` and the quit's `cancel_all` mark the job by id.
- **A job that never began is told too** (`InterruptedJob.started`), after the ones that had: it changed nothing, but
  the person thinks it's on its way. It has no row, so one that waits, for its turn or for its scan, is noted beside
  them as it joins the queue (`OpScope::note_waiting`), one small write that nobody waits for. Its row takes the note
  over, and leaving the queue without one forgets it (`OpScope::left_the_queue`). ❗ `spawn_managed` looks again after
  noting: another operation's end can have let this one through to its own end meanwhile, and a note nobody forgets
  would be told at the next start.
- **It never waits for the sweep, and the message says nothing of half copies**: the sweep may still be running, or hold
  its records for a drive that isn't there.

Pinned by `interrupted_jobs_tests.rs`.

## Who claims the ledger

The ledger is what lets a crashed copy's temps be found and removed, and a second ledger on one data dir would replay
the first one's LIVE records and delete its temps mid-copy. So exactly one claim, on exactly one engine, ever touches a
ledger file:

- **Every engine has a `Ledger`** (its `EngineStores`), which its ops record into through their scope. An engine that
  never claims (a test's, a detached one, a duplicate that lost the install) records into memory only and never reads,
  starts over, or sweeps a file.
- **`Operations::claim_ledger(data_dir)`** (`in_flight_claim.rs`) is the one path to a file: it replays `data_dir`'s
  log, starts it over with the records it still holds, and starts the sweep. It consumes the engine's one claim; a
  second is `Err(AlreadyClaimed)` and leaves the file alone. ❌ Never call it from `build()`.
- **A record stays in the log until it's settled.** ❗ The claim swaps a whole new log in (`log_writer::open_holding`, a
  temp and a rename), ❌ never empties the old one while something in it is open, so a launch that ends anywhere in its
  sweep leaves the rest to the next one. Each settled record retires with its own line, and once the sweep is through
  the log is written anew with what still waits (`Ledger::start_log_over`). A log with nothing open is emptied by its
  own truncating open (`log_writer::open_emptied`), ❌ never by `set_len(0)` on the append handle, which Windows refuses
  on an append-only one.
- **A log on a full disk still opens** (`log_writer::open_as_it_is`): where the new one can't be written, the old one
  takes the appends, and nothing is written at the open. The first append goes on a line of its own, whatever half line
  the log stops in (tried on a full HFS+ image, 2026-12-28).
- **A line that's cut short costs only itself.** The replay splits the bytes and reads each line's text on its own
  (`in_flight_claim.rs::replay`), ❌ never the whole file as text: a full disk can cut a name inside a letter. ❗ A log
  that's there and won't read at all is no empty one: this session appends to it and never rewrites it
  (`Store::holds_unread_records`), and the next launch tries again.
- **The app claims through `operations_host::claim_ledger`**, which goes through `operations()`, so only the `OnceLock`
  winner can be claimed. It runs where the launch sweep always ran: after the instance lock (`instance_lock.rs` keeps a
  second process off the data dir whenever its lock can be taken), before `register_volumes`, unconditionally.
- **No data dir, no file**: the claim runs unpersisted and raises `OperationErrorReport::LedgerUnpersisted`. That is the
  only unpersisted production path.

Pinned by `in_flight_temps_claim_tests.rs` (a second claim, an unclaimed engine beside another run's ledger, a launch
that ends early, a log that can't start over, no data dir), `fuzzing/crash/` (every state of a launch, one more launch
on each), and `operations_host::tests::the_app_claims_the_installed_engines_ledger_once`.

## Testing the in-flight temp ledger

**Every test that records or sweeps owns its ledger.** `in_flight_temps::Ledger` is a handle; each engine has one (which
a `WriteOperationState` records into, through its scope, unless it carries another), and a test builds its own and hands
it to the states it drives with `WriteOperationState::with_in_flight_ledger`. The state holds only that `Option<Ledger>`
and `Ledger::of` resolves it, so `state` never calls into `in_flight_temps`: that call closed a `state` →
`in_flight_temps` → `sweep` → `transfer_sides` → `state` module cycle. `Ledger::recording_in(data_dir)` records into a
fresh log there; `die()` is the crash (it waits for the writer thread, then stops writing, so a state still holding a
clone can't add to the log the next run replays); a cell that reads the log while its ledger lives calls `flush_log()`
first, since lines reach the file from the writer thread; `hold_writer()` parks that thread, which is how the ordering
cell proves a temp only queues while an aside waits to be on disk (seams: `in_flight_temps_test_support.rs`);
`Ledger::for_test().launch_in(data_dir, &engine)` is the next launch, replaying that log, its sweep on the host of the
engine it's handed (each launch on an engine of its own, whose `FakeVolumes` holds the cell's volume); `live_paths()` is
what that ledger alone believes is on disk. So a cell's log, tally, and live set hold its own records and nothing else,
and it can assert on all of them whole.

**Its races run under Shuttle** (`in_flight_shuttle_tests.rs`): § "Thread interleavings (Shuttle)".

- ❌ **Don't reintroduce a singleton that tests install a log into.** That's how a sweep cell replayed the records of
  every transfer test running beside it and deleted their live temps mid-copy under plain `cargo test` (#162; the check
  runner's one-process-per-test runner hid it). A test whose states use their engine's ledger records only in memory,
  since nothing claims a test engine's ledger.
- **A volume-borne cell's arrival is `engine.volumes().register(…)` on its own engine.** Each engine's `FakeVolumes` is
  its own registry, so one cell's registration never reaches another's ledger.

**The sweep signals completion, so no test needs a deadline.** A claim (and `launch_in`) returns a `SweepHandle`; the
launch path drops it (waiting there would block on a dead mount for minutes), and a test calls `.wait()` to join the
sweep thread, which also answers a `SweepTally`: assert on that rather than on a log line. Joining keeps the sweep from
outliving the `TestDir` it is walking. The volume-arrival half runs on a task instead, so a cell waits for it with
`wait_until_async`.

The cells live in `in_flight_temps_tests.rs` (what replays, what defers, what a producer records) and
`in_flight_sweep_tests.rs` (one cell per rule, driving `settle_kind` against a `TestDir`), each included as its module's
own `tests` so they reach the private record types. The real-detach half is `transfer/real_image.rs`: a drive pulled and
plugged back in, on a live HFS+ image.

**A `Mount`-homed cell needs the mount table answered.** `transfer_sides::test_hook` is THREAD-LOCAL, and the launch
sweep runs on its own thread, so a cell that wants a fixture directory to read as a mounted drive calls `settle` (or
`settle_kind`) on its own thread rather than going through a launch. `engine.volumes().register(…)` stands in for the
arrival: `FakeVolumes` announces each registration, which is what wakes the ledger's listener.
