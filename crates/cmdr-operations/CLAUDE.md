# Write operations (`cmdr-operations`)

Copy, move, delete, trash, rename, create, and zip edits as managed ops behind one `Operations` handle. Tauri-free;
hosted in `apps/desktop/src-tauri/src/operations_host/`.

## Module map

`lib.rs` (handle, public list), `handle.rs` (builder), `src/host/` (seams), `manager.rs` (lanes, admission), `state.rs`,
`scope.rs` (`OpScope`), `ledger.rs` + `reversal.rs`, `types.rs`, `testing/`. Rest: DETAILS § "Files (top level)".

## Must-knows

In full: DETAILS § "Must-knows, in full".

- **The host is a value**: seams and the `VolumeHost` come through `Operations::builder`, an op reaches its engine
  through its `OpScope`, and nothing here names the app. ❌ No `static` engine state; a test owns its engine
  (`testing::TestOperations`). Seams, their call rule, the runtime: `src/host/CLAUDE.md`.
- **Test scaffolding reached from outside the crate is `any(test, feature = "testing")`**, ❌ never `cfg(test)` alone.
- **Only the installed engine's `claim_ledger` touches a ledger file**, once; ❌ never from `build()`.
- **`spawn_managed` for copy/move/delete/trash, `run_instant` for rename/mkdir/mkfile.** An instant op emits no
  `WriteCompleteEvent` (analytics WRAPS its driver) and refuses with a typed `MutationError`, ❌ never a sentence.
- **A spawned op reserves every lane it touches or waits Queued**; the next admits on `on_settled`, ❌ never `Drop`.
- **The intent's writers are `IntentCell`'s.** Cancel keeps copied files; Rollback VERIFIES before each destructive act
  (❌ never a batch); cancel beats Pause. A wind-down reversal sees only a `WindDown`.
- **A loop parks where it checks cancel** (`stop_or_park_*`, a scan's `ScanPause`), ❌ never hand-rolled. Parking on a
  PERSON owes the `human_wait.rs` clock AND `announce_human_wait`, and answers itself when `state.answers` is set
  (DETAILS § "An agent's write").
- **`write-conflict` takes an `ArmedConflict`**; ❌ the dispatch mutex never spans a write; ❌ never fuse
  `AlreadyResolved`, `StaleAnswer`, or `NoPendingConflict`. Only `conflict_compare::compare_offer` decides an unasked
  read.
- **Crossing types takes a person's consent, per SHAPE** (`conflict::resolution_for_clash`); ❌ never reduce a
  conditional before it.
- **A clash with an entry THIS op placed is skipped, never replaced** (`placed_entries.rs`; Rename keeps both). Every
  landing route notes `state.placed` once it lands, ❌ or an Overwrite there loses a moved item (#1691).
- **A public mutating start takes `AppPathBuf`s; a local one crosses them once, through `wire_paths::start_native`**
  (its canonical twin, or a typed refusal; read back through `engine_app`): `x/link/` resolves THROUGH the link, so
  without the twin a delete empties the target. A start's source list, the preview's, and the conflict check's first
  collapse repeats (`wire_paths::distinct_sources`). A native body's path TEXT leaves through `wire_paths::engine_text`,
  ❌ never `display()` (Windows `\`).
- **Files open through `cmdr_fs::disk`, ❌ never `std::fs`**: Windows opens `notes.` as `notes`.
- **An answered move or a batch rename skips a folder meeting a folder; a person's merges.** With
  `requires_rollbackable`, every `note_not_rollbackable` site refuses BEFORE the act (DETAILS § "An agent's write").
- **What removes a folder asks `share_links.rs`**: a mounted share hides links.
- **Emit through `OperationEventSink`**; `write-settled` fires once, AFTER the terminal event.
- **EVERY local write lands via `overwrite::stage_and_land_file`**, its destination announced (`host::Announced`). ❌
  Only a `temp` leftover goes on sight.
- **Every mutation journals through its `OpScope`**, a VOLUME op with its REAL volume id. ❌ No rotation temp in
  `in_flight_temps`. A landed row's node (`journal_landed.rs`) is read AFTER the item's last date write.
- **A drive that LEFT is the mount table's answer**, ❌ never an errno.
- **Copy reserves `total_bytes`**, ❌ never `dedup_bytes`; NSURL only on a `statvfs` shortfall.
- **❌ The `types` floor `use`s no sibling.** `LifecycleStatus` is the ONE lifecycle answer.
- **A local start reads each source ONCE** (`preflight.rs`: cancellable, reporting `Preparing`); ❌ no second per-source
  pass before the work.
- **Every preview runs under a `ScanWatchdog`**; whoever settles it CLAIMS the outcome.
- **A FAILED op is retained out-of-band**; `retain_failure` emits only after the record is GONE.

Depth: `DETAILS.md`, before any non-trivial work.
