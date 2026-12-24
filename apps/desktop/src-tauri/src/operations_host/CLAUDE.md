# Operations host

The app's one write engine: `operations()` hands it out, and `event_sink()` what one operation reports to.
`../host_wiring/operations/` builds it in `setup()` and answers every engine seam
(`crates/cmdr-operations/src/host/CLAUDE.md`).

## Must-knows

- **This module names no other part of the app** but the log and the listing engine's collator: what it needs is handed
  in at `install`. ❌ A `crate::` path to a subsystem here ties every caller to it (`module-pairs`).
- **`claim_ledger` claims the installed engine's ledger**, after the instance lock; ❌ never another engine's.
- **Before `install`, `operations()` is `Err(NotInstalled)`**: a caller refuses through a `refuse_*_not_installed`
  answer, ❌ never runs on a detached engine.
- **An engine payload goes out wrapped**: `wire::WriteProgress(event).emit(&app)`, one `wire_event!` line per payload,
  registered in `ipc.rs`. ❌ Never derive the wrapper's `specta::Type`: the hand-written one keeps `bindings.ts` free of
  an alias.
- **A test binary never installs**: its first read builds `test_engine()` (the app's answers, no app handle, no sink
  factory), which every app-side cell shares (`app_engine()`) with unique ids. An engine suite builds
  `testing::TestOperations` instead.
- **Cells here reach the engine through its public list plus `cmdr_operations::testing`**, ❌ never an engine module by
  path.

## Module map

- `mod.rs`: `install`, `claim_ledger`, `operations()`, `event_sink()`, the `refuse_*_not_installed` answers,
  `app_engine`. `wire.rs` (payloads as Tauri events), `scan_preview_sink.rs`, `name_order.rs`.
- `folder_listeners.rs`, `renamed_items_back.rs`: what a command and the wiring hand each other.
- `backend_suites/`: the transfer cells that need the app (phones, archive routing); ❗ every other server cell is the
  engine's (`crates/cmdr-operations/tests/backend_suites/`).

Startup order, a call before `install`, the wire, the test binary, and the backend suites: `DETAILS.md`. Read it before
any non-trivial work here: editing, planning, reorganizing, or advising.
