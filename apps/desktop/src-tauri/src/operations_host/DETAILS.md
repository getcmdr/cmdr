# Operations host: details

The app side of the write engine's seams. The engine declares what it needs in `crates/cmdr-operations/src/host/`
(each seam's contract: `crates/cmdr-operations/src/host/DETAILS.md`); this module answers, and this doc is the one
place the side effects of those answers are written down.

## Startup

`install(app, operation_log, protected)` runs in `setup()` right after `operation_log_host::install()`, which follows
`volume_host::install`, and runs unconditionally. It builds the app's one `Operations` with `Operations::builder` over
`volume_host::host()` (the engine's runtime), a `TauriEngineEvents` holding the app handle, the operation log
`operation_log_host::install` returned (passed by value, so the engine's log IS `operation_log()`), the app's answer
to every optional seam (`app_answers`, shared with the test binary's `test_engine`), the leave-out hook `protected` (what an agent's copy or compress leaves out of a folder: `tools::hosted::content_gate::protected_entries()`, handed in by `lib.rs` because this module can't import the tools without closing a cycle), and a sink factory that builds a
`TauriEventSink`, and keeps it behind `operations()`. That's before anything can start an operation, before the
ledger claim, and before `init_volume_manager`. Every app caller reaches the engine through `operations()` and calls a
method on it; the engine's root `pub use` list is all it may name.

`claim_ledger(data_dir)` runs later in `setup()`: after the instance lock (no other
process holds this data dir) and before `init_volume_manager`, unconditionally. It claims the installed engine's
in-flight ledger through `operations()`, so a duplicate that lost the install is never the one claimed; a second claim
is refused and logged. With no data dir the engine runs the ledger unpersisted and reports it
(`crates/cmdr-operations/DETAILS.md` § "Who claims the ledger").

- **Decision: a call before `install` is refused, never run detached.** `operations()` answers `Err(NotInstalled)`
  and raises a `log_error!`. A start maps it through `refuse_not_installed` to the frontend's generic `IoError` (its
  dialog renders that without naming a file), an instant op through `refuse_instant_not_installed` to
  `ArchiveEditNotReady` ("Cmdr is still starting up"), a scan preview through `refuse_scan_preview_not_installed` to an
  immediate error event; a query answers what an engine with nothing running would (an empty list, nothing busy, an
  unknown id). No new variant reaches `bindings.ts`. Unreachable in the app, which installs at the top of `setup()`;
  the engine knows nothing about installs.

- **Decision: the runtime comes from the volume host, with no second handle.** Why: the engine and the backends it
  drives then share one pool, and the two can't disagree about which runtime is the app's. The admission pass
  depends on it being the app's (`crates/cmdr-operations/DETAILS.md` § "The admission pass spawns admitted ops on the APP
  runtime").
- **Decision: the sink factory is the engine's only way to a Tauri sink.** Why: an instant op routed into a zip becomes
  a managed archive edit the ENGINE starts, with no caller-built sink to hand it; and the MCP rollback tool is generic
  over the Tauri runtime, so it can't build the concrete `TauriEventSink<Wry>` from the handle it holds. Both ask the
  factory, and a test binary (no factory) gets `None` and refuses plainly.

## The per-op sinks (`sinks.rs`)

`TauriEventSink` (`OperationEventSink`) and `TauriScanPreviewSink` (`ScanPreviewEventSink`) turn each event into its
Tauri event. Every IPC command that starts an operation or a preview builds one and injects it. Engine and agent
wrappers sit in front of it (archive move-out's `SuppressTerminalsSink` withholds the inner extract's terminals; the
agent's `ProposalReportingSink` adds a write and forwards everything, the defaulted `emit_sources_gone` and `emit_locked_sources` included), so a
side effect added here reaches the person only through what each wrapper forwards.

**The per-item `source_item_done` events leave in batches** (`write-source-items-done`, § "Batched per-item events").

The four terminal emits carry app side effects in a pinned order (`terminal_effects.rs`, pinned by
`terminal_effects_tests.rs` with a recorder):

- `write-complete`: completion analytics (`analytics.rs`), then the MCP terminal ring, then the emit.
- `write-cancelled`: the ring, then the emit.
- `write-error`: the ring, the failure `warn!` (target `write_operations`, the one place the technical reason is
  written down; `crates/cmdr-operations/DETAILS.md` has the WARN-not-error decision), the engine's
  `Operations::retain_failure`, then the emit.
- `write-settled`: the skip list into the terminal ring entry and the waiters woken (`note_settled`), the free-space hint (`cmdr_local::live_space::expect_space_change`, macOS), then the emit.

- **Decision: the terminal side effects live in this sink, not behind an engine-level "operation ended" observer.** Why:
  the MCP ring, the completion analytics, the failure `warn!`, and the space hint are app concerns, and the sink is
  already the app's per-op voice. An engine observer would double-fire under archive move-out's `SuppressTerminalsSink`
  (which swallows the inner extract's terminals on purpose) and would make every collector-sink test retain failures.
  So the engine keeps only the fact it owns, `retain_failure`, and test sinks stay side-effect-free.

The ring and the retained failure land BEFORE the frontend hears: MCP's `await operation_complete` answers the instant
the event arrives, and a backgrounded op that fails while the queue window is closed can still say why. Completion
analytics are categorical only (op kind, a count bucket, a bool), and an instant op has no completion category: it never
emits `write-complete` and reports an `InstantMutationFact` instead.

## Batched per-item events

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

## The wire (`wire.rs`)

The engine's payloads (`crates/cmdr-operations/src/types/events.rs`, plus `OperationsChanged` and `MutationSettled`) derive only
`serde` + `specta::Type`; the Tauri event, with its wire name, is the app's. `wire_event!` gives each a newtype that
derives `tauri_specta::Event` with `#[serde(transparent)]`, `ipc.rs`'s `collect_events!` registers the newtypes, and
every emit site writes `wire::WriteProgress(event).emit(&app)`. A payload emitted unwrapped doesn't compile. One
wrapper carries the operation log's payload rather than the engine's: `OperationLogTreeBackfill` (the item tree's
backfill steps, emitted by `commands/operation_log.rs`), here because it needs the same foreign-type wrapper.

- **Decision: wrappers, not app-side mirror structs.** Why: the orphan rule forbids implementing `tauri_specta::Event`
  on another crate's type, and once the engine is a crate its payloads are foreign. A newtype is one line per payload;
  mirrors would be 20 structs plus conversions, and the collector sink would assert on a second shape (verified across
  a real crate boundary by the event-wire spike, commit `b10cc9821`, 2026-10-16: `bindings.ts` regenerated identical).
- **Decision: the wrapper's `specta::Type` is hand-written**, returning the payload's own definition. Why: a derived
  one, even with `#[specta(transparent)]`, exports `type WriteProgress = WriteProgressEvent` and renames the events
  object's generic, so `bindings.ts` changes. The hand-written one keeps it byte-identical, and a command returning the
  payload (`latest_operation_progress`) still names the payload itself.
- **A bad wrapper fails loudly**: `register_event` panics on a type whose definition isn't a reference, at
  `ipc::builder()`, which the bindings regen calls, so `desktop-bindings-fresh` goes red. The wrappers derive only
  `Serialize` + `Clone`, since nothing in Rust listens to an engine payload; one that ever does adds `Deserialize` to
  the macro.
- **Wire names live only here**, one literal per wrapper. The payload's doc comments and `#[serde]` attributes still
  reach `bindings.ts` from the engine, so they stay part of the wire.
- A settle callback the engine hands back (`MutationSettled`) goes out through `commands/settled.rs::broadcast_settled`,
  which takes the wrapper constructor (`wire::MutationSettled`) as its `wire` argument.
- A pin: `wire::tests::a_wrapped_payload_reaches_the_wire_unchanged` mounts a mock app and checks the raw JSON under
  `write-settled` equals the payload's own.

## What each fact becomes

- `operations_changed` → the `operations-changed` event (a failed emit `warn!`s under `op_manager`). The
  snapshot also reaches `shell_progress::note_operations` first, the OS progress bar's row set
  (`apps/desktop/src-tauri/src/shell_progress/CLAUDE.md`). So do `scan_wait_progress` and the sink's `emit_progress`
  (`note_progress`) and `emit_complete` (`note_completed`), each before its emit.
- `volumes_busy_changed` → `volumes-busy-changed`, wrapped in `VolumesBusyChanged`, an event struct this module owns
  outright since the engine only reports the ids (a failed emit is a `log_error!` under `eject`).
- `transfer_started` / `transfer_finished` → `priority::transfers::note_transfer_started` / `_finished`.
- `leftovers_kept` → `leftovers-kept` (a failed emit `warn!`s under `copy`).
- `renamed_item_back` → a queue the main window drains (`renamed_items_back.rs`: `take_renamed_items_back`, nudged by
  `renamed-items-back-queued`). ❌ Not an event alone: the sweep finds most of these before a window exists.
- `conflict_compare_progress` / `conflict_compared` → `write-conflict-compare-progress` / `write-conflict-compared`.
- `instant_mutation_settled` → `rename_used` / `folder_created` / `file_created`, with the `initiator`, `target`, and
  `outcome` tokens `analytics/DETAILS.md` § "Starter event set" catalogs.
- `error_report` → `log_error!`, one arm per `OperationErrorReport` variant, each with the message and target the
  engine's code always raised it with. A report that had no explicit target carries the engine module's path as a
  literal (`cmdr_operations::overwrite`, …), the target the engine's own `log` lines under that module carry, so
  `RUST_LOG` recipes and the report dispatch's per-chain filters match both.
- `scan_wait_progress` → `write-progress` (a failed emit `warn!`s under `op_manager`).

## The volumes (`volumes.rs`)

`AppOperationVolumes` answers the engine's `OperationVolumes` (and so the rollback planner's `VolumeLookup`) from
`get_volume_manager()`, reached per call: the registry is where volumes come and go, so a host that captured it at
`install` would answer from a stale picture, and one built before `init_volume_manager` from nothing. `unregistered`
maps `unregistered_volumes::why_unregistered`'s answer onto the engine's `UnregisteredVolume`, one variant each.
`routes_over_its_parent` is `path_routes_over_its_parent`, which reads the git portal's switch, so it stays app-side
even though it's pure string work. Pinned by `volumes::tests::the_adapter_answers_from_the_live_registry`.

`share_at` reads the registry and the paths alone, no disk; `connect_share` is `../network/smb_link_doubt.rs`
(`../network/DETAILS.md` § "A delete or a move asks for the direct connection").

`on_folder_listed` keeps its listeners in a static (`FOLDER_LISTENERS`) the listing command fires through
`announce_folder_listed` as a pane starts a listing (`commands/file_system/listing.rs`), before the listing itself
starts: the engine's ledger installs one only once it holds a record, and settles an original set aside or an edit's landing waiting in a folder when
that folder is opened (`crates/cmdr-operations/src/in_flight_listeners.rs`). Empty, it's one lock per listing.

## Own writes (`own_writes.rs`)

`AppOwnWrites` answers `OwnWrites::announce` with `downloads::note_pending_write_for_cmdr`, which no-ops while the
watcher sleeps and for a path outside the Downloads root (`downloads/DETAILS.md` § "Cmdr-own-write hook contract"). It's
called beside a syscall on every file landing, so it stays one prefix-checked insert. Under `cfg(test)` the hook feeds
`downloads/own_write_recorder.rs`, which is how `own_writes::tests::an_announce_reaches_the_downloads_hook` pins that an
announce reaches the hook. The engine's own announce order is pinned against its seam, in
`crates/cmdr-operations/src/own_write_announce_tests.rs`.

Each announce also goes to `watcher::release_watches_at_or_below`: a Windows listing watch on the announced folder or
below it closes its handle first, since NTFS refuses to rename a folder above an open one (#1340). An announce with no
such watch costs a read lock and a prefix compare per open listing; FSEvents and inotify watches never match.
`file_system/DETAILS.md` § "Windows listing watches".

## The drive index (`index.rs`)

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

## E2E pacing (`pacing.rs`)

`AppPacing` answers `Pacing` from `test_mode`: the IPC overrides a spec sets, then the `CMDR_E2E_*` variables, then
nothing. Each read is live, since a spec changes a throttle mid-run, and a zero throttle reads as no pause (the seam
never hands back a zero-length sleep). The scan-preview delay is gated on E2E mode inside `test_mode`, so a stray
variable can't slow a real build. Pinned by `pacing::tests::the_rollback_pace_follows_test_mode`.

## Name order (`name_order.rs`)

`AppNameOrder` answers `NameOrder` with `listing_host::listings().collator()`, asked per call: the reading language can
change between two transfers, and the listing engine already keeps one collator per language, so a transfer's tree and
the panes rank names identically. Pinned by `name_order::tests::the_engine_sorts_with_the_panes_collator`. The
engine's own tests build their local volumes on `host::testing::pane_order_host()`, whose listings sort like
`AppListings` does in English; `the_engine_test_host_lists_in_the_order_the_apps_host_does` pins the two together.

## A test binary

Nothing installs in a test binary, and app-side cells reach the engine the way the app does. So the first read of the
engine's slot builds `test_engine()`, and `operations()` (and `app_engine()`, its test-only unwrap) hands out that same
engine to every app-side cell: `TauriEngineEvents` with no app handle (events go nowhere; the gauge, the analytics
client, and the error reporter work as in the app), the real `AppOperationVolumes` (cells register their volumes in the
real registry) over `volume_host::host()`, whose runtime is `cmdr-fs`'s shared fallback, the test binary's shared
operation log, the same optional seams as the app (own writes reach the downloads hook and its recorder), and no sink
factory. The cells sharing it keep their ids, lanes, and volume names unique. A cell that needs
the app's answers on an engine of its own builds `test_engine()` itself, or `test_engine_journaling_into(&log)` to read
its journal back.

The engine's tests never name the app, so the few cells that need the app's answers live here:
`registry_routing_tests.rs` (an archive or the git portal inside a parent drive, an id nothing knows, a pane open
inside a zip the edit rewrote), `copy_snapshot_out_tests.rs` (copying out of the git portal end to end),
`trash_routing_tests.rs` (trash refuses a zip, portal, or restic-view path once, in the engine, through the app's registry),
`scan_preview_routing_tests.rs` (the preview's volume pick over a real `.zip`, and the unplugged-volume refusal), and
`log_redaction_tests.rs` (an engine log label through the report redactor). Each reaches the engine through its public
list plus `cmdr_operations::testing`.

## Backend suites (`backend_suites/`)

The transfer cells that need the app around the engine. Every other SMB, NFS, SFTP, WebDAV, and S3 cell is the engine's,
in `crates/cmdr-operations/tests/backend_suites/` (`crates/cmdr-operations/DETAILS.md` § "The backend suites"), where an
engine edit runs it without building the app. A new server cell goes there unless it asserts on one of these:

- **A phone.** Virtual MTP (`mtp_*_test.rs`, `rename_merge_mtp_tests.rs`) and the ADB fake (`adb_*_test.rs`), dialed
  through the app's device providers, with the real registry, the downloads watcher, and the drive index. No Docker, so
  they run in the unit lane.
- **The registry's routing of a server's `.zip`** (`archive_routing_integration_test.rs`, SMB, SFTP, and WebDAV): a path
  inside the zip routes as inside an archive, and a compress onto a look-alike name, whose dialog probes are IPC
  commands (`destination_exists`, `path_exists`). The engine's registry double routes nothing, so it can't fail where
  the real one would. Files copied INTO the zip run here and in the engine's suites, one scenario: what it claims is the
  engine's, and here the real registry names the archive's format. ❗ That cell can't see a route that's lost, since the
  engine then goes by the file's name (with archive routing off it stayed green, 2026-12-23).
- **The SMB upgrade's hand-over** (`smb_replaced_volume_test.rs`): a running copy survives
  `network::smb_upgrade::register_replacing_predecessor`.
- **The S3 cost estimate** (`s3_cost_integration_test.rs`): the requests the engine sends against what `s3_costs` prices,
  on both fixtures, and against real accounts (`s3_live_engine_sends_what_the_estimate_counts`,
  `apps/desktop/test/s3-servers/live-engine.sh`).
- **The viewer's media path** (`viewer_media_integration_test.rs`): a picture, a HEIC, and a PDF on each live server.

They borrow the engine's scenarios and fixture wiring: `mod.rs` compiles those files here a second time by `#[path]`, and
`suite_host.rs` answers them with the app's engine, registry, and `VolumeHost` under the names they use. An unused scenario in a borrowed file is
no dead code (the engine's suites use it), hence the `allow` on each. Cells drive the engine through its public list plus
`cmdr_operations::testing`, ❌ never an engine module by path. ❗ A Docker cell keeps its backend's name prefix
(`smb_integration_`, …), which is how the integration lane finds it.

- **`adb_transfer_test.rs` runs the same scenarios against a phone on `cmdr-adb`'s in-process fake server**, so it
  needs no Docker, runs in the unit lane, and has no name prefix to keep. Its own cells start a copy from two registered
  ids (`start_copy_by_id`, through `start_volume_copy`), check that a copy onto the phone lands through the writer's own
  staging `mv`, and read the pane patch a mkdir, a move, and a delete each owe from a `RecordingListings` host.
  ❗ A transfer onto a phone runs at width 1 (the `"adb"` row in `MAX_CONCURRENT_OPERATIONS_SOURCES`), so the serial
  driver runs it: the pre-existing-folder scenario there holds the per-name probe (`landing::top_level_precheck`),
  never the concurrent driver's skip on a `Created` answer. The ADB cells need nextest's process per test: the device
  list they register phones in is process-wide (`adb/device_provider.rs`), so plain threaded `cargo test` fails them.
