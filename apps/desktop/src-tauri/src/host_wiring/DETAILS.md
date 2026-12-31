# Host wiring: details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. `CLAUDE.md` holds the
must-knows. Why a host is a handle plus its wiring, and how the volume and index hosts differ:
`apps/desktop/src-tauri/DETAILS.md` § "Where the app answers a subsystem's seams". Which adapter answers which storage
seam: `crates/cmdr-fs/src/volume/host/DETAILS.md` § "Where the app answers each seam".

## The listing engine (`listing/`)

The handle, the composer, and the shared test engine: `../listing_host/DETAILS.md`.

### The adapters

Each is a unit struct that resolves the subsystem it answers from per call (never at construction: `install` runs
before `host_wiring::index::install`, and capturing `index()` would win its slot with an unconfigured index).

- `volumes.rs`, `AppVolumes`: the `VolumeManager`'s `get` / `resolve_to_list` / `resolve_local_only` (the listing's resolve enters a snapshot zip's root, `crates/cmdr-volumes/src/registry/DETAILS.md` § "Resolving a path: the three routes"). `unregistered` first
  tries to adopt the mount under the path when it derives exactly that id (a cloud drive mounted into the home folder
  posts no `NSWorkspace` notification, and the startup sweep can lose the race to a restored tab), or a cloud drive's plain
  folder with that id (`crates/cmdr-volumes/src/discovery/cloud_drives.rs`), bounded at 2 s, then
  asks `unregistered_volumes::why_unregistered`.
- `events.rs`, `TauriListingEvents`: the only place the engine's facts become wire events, and every policy on them.
  `finished(Failed)` classifies the error into the typed `listing-error` (with the damaged-archive, password, and
  cloud-provider readings; only bytes or a format the archive itself decided read as a damaged archive, a failed read
  never does: `reads_as_unreadable_archive`, getcmdr/cmdr#1934), computes the PII-free analytics category, records into the MCP recent-errors ring
  (`crates/cmdr-ui-state/DETAILS.md`), records a TCC denial, and asks `note_root_failure` whether the mount went stale.
  `stalled` turns the engine's cloud-only file into the wire's `cloudDownload` (`stalled_event`: the file's name, its
  size, and the provider named off its folder under the home folder, `cmdr_fs::cloud_files::CloudDownload`, the same
  facts the viewer's `viewer-cloud-download` carries, so both say it alike; getcmdr/cmdr#1934).
  `finished(Complete)` adds the TCC restricted-empty-root hint and clears the path from the restricted set, as a cancel
  does. The hint keys on the engine's `empty_at_volume_root`, which is false when the root holds only hidden items: the
  read saw the folder, so the pane shows its hidden-items text instead (`cmdr-listing`'s `hidden_count_test.rs`), and
  false at a routed container's root (an empty `.zip`), which is never its drive's root (`at_volume_top`). Split in two so a test drives the whole policy without an `AppHandle`: payloads go through a `ListingWire`
  (the `AppHandle` in the app, `WireCollector` in tests), bookkeeping through `ListingEndEffects`, which also answers
  the facts `listing-complete` carries from memory: a share's top folder's `shareParent`, and the account a server's
  share list signed in as (`shareListAccount`, `crates/cmdr-network/src/share_list_volume.rs::listed_account`). The wire structs
  (`listing-progress`, `-complete`, `-error`, `-cancelled`, `-read-complete`, `-opening`, `-stalled`,
  `directory-diff`, `listing-respelled`) keep their names and `tauri_specta` derives, so `bindings.ts` doesn't move.
- `index.rs`, `AppListingIndex`: `index_host::index()`'s `enrich` and `verify_directory`.
- `leases.rs`, `AppLeases`: `priority::foreground::lease_foreground_on`, boxed as a `ForegroundHold`.
- `locale.rs`, `AppLocale`: `intl::active_locale`.
- `mounts.rs`, `AppMountTable`: the `getfsstat(MNT_NOWAIT)` snapshot on macOS (`volumes::mount_type_and_source_for`),
  `/proc/mounts` on Linux (`linux_mounts::mount_entry_for_path`).
  Its `online_only_size` is `cmdr_fs::cloud_files::online_only_size_at` (one `stat` of an archive's file).
- `backends.rs`, `AppListings`: the backends' `cmdr_fs` `ListingHost` (installed by `host_wiring::volumes::install`). The
  oracle, the open-listing question, and the archive refresh are the engine's answers; `directory_changed` goes through
  the composer, so the index and badges hear a backend's change before the panes do.
- `share_roots.rs`: on Windows a pane can show a share's folder at another root than the one a change is reported at, so
  the composer hands the panes that change once more per spelling shown (`crates/cmdr-volumes/src/registry/DETAILS.md` § "A mapped
  letter serves its share").

### The observers

Registered in this order by `install` (the list is `observers()` in `mod.rs`, pinned by
`adapters_test.rs::the_app_installs_its_observers_watch_then_git_portal_then_restic_then_index_sizes`), and called in it on every
open and close (after the cache removal on close):

1. **The FSEvents change watch** (`cmdr_drives::watcher::observer()`): arms through `start_watching_detached` only when
   `Volume::can_watch_listings`, and disarms in the close call, so an event landing between the removal and the disarm
   finds no listing to patch. Why the arm is detached: `crates/cmdr-drives/src/watcher/DETAILS.md` § "Arming a listing watch is detached".
2. **Git arming** (`cmdr_drives::git::arming::observer()`): keeps a repo's `.git/*` watcher armed while a pane shows one
   of its virtual listings, which FSEvents can't watch (`crates/cmdr-drives/src/git/DETAILS.md` § "Who arms the repo watcher").
3. **The restic snapshot watch** (`cmdr_drives::restic::snapshot_watch::observer()`): keeps a repo's real `snapshots/`
   watched while a pane shows its `Browse snapshots` root (`crates/cmdr-drives/src/restic/DETAILS.md` § "A new backup reaches an
   open pane").
4. **Index sizes** (`listing_index_sizes::observer()`): routes the index's folder-size updates to the listings they
   touch, keyed on `OpenedListing`'s volume id and stored spelling, checking `still_open()` before keeping a record.

## The write engine (`operations/`)

The handle, the startup order, the wire, and the test binary's engine: `../operations_host/DETAILS.md`. This doc is the
one place the side effects of the app's answers are written down.

### The per-op sink (`sinks.rs`)

`TauriEventSink` (`OperationEventSink`) turns each event into its Tauri event. The engine's factory builds one per
operation, and an IPC command that starts one takes it from `operations_host::event_sink()`. Engine and agent
wrappers sit in front of it (archive move-out's `SuppressTerminalsSink` withholds the inner extract's terminals; the
agent's `ProposalReportingSink` adds a write and forwards everything, the defaulted `emit_sources_gone` and `emit_locked_sources` included), so a
side effect added here reaches the person only through what each wrapper forwards.

**The per-item `source_item_done` events leave in batches** (`write-source-items-done`, § "Batched per-item events").

The four terminal emits carry app side effects in a pinned order (`terminal_effects.rs`, pinned by
`terminal_effects_tests.rs` with a recorder):

- `write-complete`: completion analytics (`analytics.rs`), then the MCP terminal ring (with what the
  event says beside its counts, which a `cmdr copy` can't end with 0 over), then the emit.
- `write-complete` of a job that left files behind (`not_transferred`) keeps its row too
  (`Operations::retain_unfinished`), right before the emit.
- `write-cancelled`: the ring, what a move brought where no rollback took anything back
  (`Operations::retain_unfinished` with neither an error nor a list, for the next paste of the same cut), then the emit.
- `write-error`: the ring, the failure `warn!` (target `write_operations`, the one place the technical reason is
  written down; `crates/cmdr-operations/DETAILS.md` has the WARN-not-error decision), the engine's
  `Operations::retain_unfinished`, then the emit.
- `write-settled`: the skip list into the terminal ring entry, the waiters woken, and what the job left out into the history
  (`note_settled`, `OperationLogWriter::note_left_out`), the free-space hint (`cmdr_local::live_space::expect_space_change`, macOS), then the emit.

- **Decision: the terminal side effects live in this sink, not behind an engine-level "operation ended" observer.** Why:
  the MCP ring, the completion analytics, the failure `warn!`, and the space hint are app concerns, and the sink is
  already the app's per-op voice. An engine observer would double-fire under archive move-out's `SuppressTerminalsSink`
  (which swallows the inner extract's terminals on purpose) and would make every collector-sink test retain failures.
  So the engine keeps only the fact it owns, `retain_unfinished`, and test sinks stay side-effect-free.

The ring and the retained failure land BEFORE the frontend hears: MCP's `await operation_complete` answers the instant
the event arrives, and a backgrounded op that fails while the queue window is closed can still say why. Completion
analytics are categorical only (op kind, a count bucket, a bool), and an instant op has no completion category: it never
emits `write-complete` and reports an `InstantMutationFact` instead.

### Batched per-item events

`SourceItemBatch` (`source_item_batch.rs`) gathers one operation's `source_item_done` events into a
`WriteSourceItemsDoneEvent` (one operation id, its items in finishing order; the engine's wire type,
`crates/cmdr-operations/src/types/source_items.rs`), and `TauriEventSink` sends what it hands back. The browser demo
sends a batch of one per item (`WriteSourceItemsDoneEvent::of_one`), which its few items need no window for.

- **Decision: the engine stays per item, the app's sink batches.** Why: a same-disk move of 200,000 files finishes them in
  ~25 s, and 200,000 events crossing to every webview cost more there than the move cost here (#1968). Batching in the
  sink leaves `OperationEventSink` per item, so a decorator (the agent bridge's), a collector sink, and ~60 tests see
  exactly what they did, and the one wire shape lives in the engine (`crates/cmdr-operations/src/types/source_items.rs`), so the demo sends it too.
- **The sink's half, each part load-bearing**: arm a flush `WINDOW` (16 ms, a frame) after a batch opens
  (`SourceItemAdded::arm_flush`), or an item finished right before the operation parks on a person (a pause, a
  conflict prompt) waits for the next event to show; send a full batch at once (`MAX_ITEMS`, 512, so a burst crosses
  in pieces a webview handles inside a frame); and take and send the open batch BEFORE every other event of the
  operation, so no consumer sees an item after its terminal event or progress running ahead of the items behind it.
- **An item of another operation closes the open batch** rather than joining it under the wrong id (a sink serves one
  operation, but nothing in the type enforces it).
- Pinned by `source_item_batch_tests.rs`; the consumers (gradual deselection, the search-snapshot purge) loop over
  `items` (`gradual-deselection.svelte.test.ts`, `snapshot-purge.test.ts`).

### What each fact becomes

- `operations_changed` → the `operations-changed` event (a failed emit `warn!`s under `op_manager`). The
  snapshot also reaches `shell_progress::note_operations` first, the OS progress bar's row set
  (`apps/desktop/src-tauri/src/shell_progress/CLAUDE.md`). So do `scan_wait_progress` and the sink's `emit_progress`
  (`note_progress`) and `emit_complete` (`note_completed`), each before its emit.
- `volumes_busy_changed` → `volumes-busy-changed`, wrapped in `VolumesBusyChanged`, an event struct this module owns
  outright since the engine only reports the ids (a failed emit is a `log_error!` under `eject`).
- `transfer_started` / `transfer_finished` → `priority::transfers::note_transfer_started` / `_finished`.
- `leftovers_kept` → `leftovers-kept` (a failed emit `warn!`s under `copy`).
- `renamed_item_back` → a queue the main window drains (`operations_host/renamed_items_back.rs`: `take_renamed_items_back`, nudged by
  `renamed-items-back-queued`). ❌ Not an event alone: the sweep finds most of these before a window exists.
- `conflict_compare_progress` / `conflict_compared` → `write-conflict-compare-progress` / `write-conflict-compared`.
- `item_left` → off the clipboard's waiting cut (`clipboard/DETAILS.md` § "Files Cmdr took another way"); the two
  settles after it then rewrite Windows' clipboard once.
- `instant_mutation_settled` → `rename_used` / `folder_created` / `file_created`, with the `initiator`, `target`, and
  `outcome` tokens `analytics/DETAILS.md` § "Starter event set" catalogs.
- `error_report` → `log_error!`, one arm per `OperationErrorReport` variant, each with the message and target the
  engine's code always raised it with. A report that had no explicit target carries the engine module's path as a
  literal (`cmdr_operations::overwrite`, …), the target the engine's own `log` lines under that module carry, so
  `RUST_LOG` recipes and the report dispatch's per-chain filters match both.
- `scan_wait_progress` → `write-progress` (a failed emit `warn!`s under `op_manager`).

### The volumes (`volumes.rs`)

`AppOperationVolumes` answers the engine's `OperationVolumes` (and so the rollback planner's `VolumeLookup`) from
`get_volume_manager()`, reached per call: the registry is where volumes come and go, so a host that captured it at
`install` would answer from a stale picture, and one built before `register_volumes` from nothing. `unregistered`
maps `unregistered_volumes::why_unregistered`'s answer onto the engine's `UnregisteredVolume`, one variant each.
`adopt_unregistered`, which every start asks first, registers a cloud drive set up while Cmdr runs
(`volumes::cloud_drives::adopt_in_time`), so its checks and its write see the volume from the beginning.
`routes_over_its_parent` is `path_routes_over_its_parent`, which reads the git portal's switch, so it stays app-side
even though it's pure string work. Pinned by `volumes::tests::the_adapter_answers_from_the_live_registry`.

`share_at` reads the registry and the paths alone, no disk; `connect_share` is `crates/cmdr-network/src/smb_link_doubt.rs`
(`crates/cmdr-network/DETAILS.md` § "A delete or a move asks for the direct connection").

`on_folder_listed` keeps its listeners in a static (`operations_host/folder_listeners.rs`) the listing command fires
through `announce_folder_listed` as a pane starts a listing (`commands/file_system/listing.rs`), before the listing itself
starts: the engine's ledger installs one only once it holds a record, and settles an original set aside or an edit's landing waiting in a folder when
that folder is opened (`crates/cmdr-operations/src/in_flight_listeners.rs`). Empty, it's one lock per listing.

### Own writes (`own_writes.rs`)

`AppOwnWrites` answers `OwnWrites::announce` with `downloads::note_pending_write_for_cmdr`, which no-ops while the
watcher sleeps and for a path outside the Downloads root (`downloads/DETAILS.md` § "Cmdr-own-write hook contract"). It's
called beside a syscall on every file landing, so it stays one prefix-checked insert. Under `cfg(test)` the hook feeds
`downloads/own_write_recorder.rs`, which is how `own_writes::tests::an_announce_reaches_the_downloads_hook` pins that an
announce reaches the hook. The engine's own announce order is pinned against its seam, in
`crates/cmdr-operations/src/own_write_announce_tests.rs`.

Each announce also goes to `watcher::release_watches_at_or_below`: a Windows listing watch on the announced folder or
below it closes its handle first, since NTFS refuses to rename a folder above an open one (#1340). An announce with no
such watch costs a read lock and a prefix compare per open listing; FSEvents and inotify watches never match.
`crates/cmdr-drives/src/watcher/DETAILS.md` § "Windows listing watches".

### The drive index (`index.rs`)

`AppOperationIndex` answers `OperationIndex` from `index_host::index()`, reached per call (the index is built in
`setup()`, and an adapter that captured it could win its slot with an unconfigured one). `expected_totals` maps the
index's count onto the engine's own `ExpectedTotals`; `recursive_size` reads `dir_stats` the way the listing does
(`prompt_size`): `Exact` only for a complete, fresh, not-pending total, `AtLeast` for a partial count, `None` for a stale
or in-flux one or nothing counted yet, because the conflict prompt shows it to a person deciding whether to replace that
folder (a 40 GB tree counted to 12 KB must never read as 12 KB, #528); `search_leaves`
is the honest-coverage read behind the operation log's search leaves (`crates/cmdr-operation-log/DETAILS.md` §
"Search-leaf enumeration"): the Live gate, path resolution, the epoch gate (`enumerate_from_id`), and the cap, each miss
a typed downgrade. Its cells (the coverage honesty, the cap's edges, an ignored latency bench) run against a hand-built
index DB; `an_unindexed_volume_answers_uncovered` pins the adapter itself.

### Originals of edited files

`remote_edits.rs`, which also makes the app's `RemoteEditing` and hands it the registry and this engine: it hands an edit's undo the original, and passes the news that
one went back on to the session that edits the file. The engine is built first, so it finds the sessions as managed
state when it has news.

### E2E pacing (`pacing.rs`)

`AppPacing` answers `Pacing` from `test_mode`: the IPC overrides a spec sets, then the `CMDR_E2E_*` variables, then
nothing. Each read is live, since a spec changes a throttle mid-run, and a zero throttle reads as no pause (the seam
never hands back a zero-length sleep). The scan-preview delay is gated on E2E mode inside `test_mode`, so a stray
variable can't slow a real build. Pinned by `pacing::tests::the_rollback_pace_follows_test_mode`.
