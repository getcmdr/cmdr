# cmdr-ui-state

What the UI knows, mirrored for the backend. The frontend (through the commands in
`apps/desktop/src-tauri/src/ui_state.rs`) and the listing and write hosts push in; tools and `cmdr://` resources read.

- `pane_state.rs`: each pane's tabs, listing window, cursor, and selection. `cmdr_listing::PaneSelection`: that
  selection as rows or "a range except these" (⌘A at 200k rows is a few numbers); readers ask `len` / `contains` /
  `iter_within`, ❌ never expand it.
- `dialog_state.rs`: which soft dialogs are open, plus the known-dialog list.
- `archive_password.rs`: what the encrypted-archive prompt is asking, so `unlock` can answer it.
- `listing_errors.rs`: a ring of recent listing failures.
- `terminal_ops.rs`: a ring of write operations that settled, for `await operation_complete` and `operation_status`,
  plus the change signal (settle, park, change of state, or a followed operation's progress) a waiting
  `operation_status` sleeps on.

## Must-knows

- **These hold state, not policy.** No tool logic and no transport here: anything deciding what a caller may do belongs
  in `crates/cmdr-tools/src/`.
- **The pushed types are IPC types**: a field or its doc comment changes `bindings.ts` (`pnpm bindings:regen`).
- **The two rings are process-wide**, so their tests take a lock; `testing` publishes the test-only writes.
- **A pane's listing is a window.** `PaneState` holds a slice starting at `loaded_start`, so convert a global index with
  `checked_sub(loaded_start)` before indexing, or a scrolled pane reads the wrong row.

History, and why each store exists: `DETAILS.md`.
