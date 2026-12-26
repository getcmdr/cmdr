# Operations host: details

The app's one write engine: how it gets here, how callers refuse before it does, what travels to the frontend, and the
cells that need the app around it. Who answers the engine's seams (each seam's contract:
`crates/cmdr-operations/src/host/DETAILS.md`), and what each answer sets off:
`apps/desktop/src-tauri/src/host_wiring/DETAILS.md` § "The write engine".

## Startup

`host_wiring::operations::install(app, operation_log, protected)` runs in `setup()` right after `operation_log_host::install()`, which follows
`host_wiring::volumes::install`, and runs unconditionally. It builds the app's one `Operations` with `Operations::builder` over
`volume_host::host()` (the engine's runtime), a `TauriEngineEvents` holding the app handle, the operation log
`operation_log_host::install` returned (passed by value, so the engine's log IS `operation_log()`), the app's answer
to every optional seam (`app_answers`, shared with the test binary's `test_engine`), the leave-out hook `protected` (what an agent's copy or compress leaves out of a folder: `cmdr_tools::hosted::content_gate::protected_entries()`, handed in by `lib.rs`), and a sink factory that builds a
`TauriEventSink`, and hands it to `install` here, which keeps it behind `operations()`. That's before anything can start an operation, before the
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
  factory, the IPC commands ask it too (`event_sink()`, so `commands` never names the wiring), and a test binary (no factory) gets `None` and refuses plainly.

## The frontend's side of an operation

`event_sink()` hands an IPC command the sink its operation reports to, one per operation. `TauriScanPreviewSink`
(`scan_preview_sink.rs`) is built at the edge, one per preview: its events carry no app side effects, so it needs no
wiring. `folder_listeners.rs` and `renamed_items_back.rs` are the two queues between the wiring and a command:
`announce_folder_listed` and `take_renamed_items_back`.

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
- A settle callback the engine hands back (`MutationSettled`) goes out through `settled.rs::broadcast_settled`,
  which takes the wrapper constructor (`wire::MutationSettled`) as its `wire` argument.
- A pin: `wire::tests::a_wrapped_payload_reaches_the_wire_unchanged` mounts a mock app and checks the raw JSON under
  `write-settled` equals the payload's own.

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
