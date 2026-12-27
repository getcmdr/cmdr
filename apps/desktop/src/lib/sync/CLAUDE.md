# Synchronize folders dialog

The ⌥⇧F5 dialog (Alt+Shift+F5 off macOS) over the backend session in `src-tauri/src/sync/` (its `CLAUDE.md` is the IPC
contract) and `crates/cmdr-sync` (verdicts, plans, guards, the view). Opened through `sync-trigger.svelte.ts`, mounted
in `routes/(main)/+page.svelte`.

- `SyncDialog.svelte` the dialog (options, show filters, status, the two steps, footer); `SyncGrid.svelte` the treegrid;
  `SyncReview.svelte` the review step; `SyncStatusSlot.svelte` the Show row's status; `presets-host.ts` its side of the
  shared Presets control (`#lib/presets/CLAUDE.md`).
- `sync-state.svelte.ts` the session; `shown-review.svelte.ts` the review on screen and the word for its deletes;
  `sync-grid.svelte.ts` the paged rows, cursor, and selection; `sync-options.ts` the defaults and the last settings.
- Pure: `sync-labels.ts` (every word and glyph), `row-actions.ts` (a row key to each row's action), `sync-keys.ts` (keys
  to intents), `name-filter.ts` (the Filter field's syntax), `sync-request.ts` (⌥⇧F5 to a request), `sync-ask.ts` (the
  `mcp-sync` payload), `preset-match.ts`, `row-menu.ts`.

## Must-knows

- **The backend decides, the dialog asks.** Verdicts, which rows show, folder open state, what each mode may do, and the
  guards are the session's. A row key sends `sync_set_action` per row and words the typed `ActionRefusal`; ❌ never
  pre-filter actions by mode in TS. What an arrow click cycles through is the row's `choices`, why it's `?` its
  `undecidedReason`. A pick never changes the mode; one past its promise shows as the review's `modeDeviation`, worn by
  the Mode control's segment (a warning sign and its tooltip) and listed on the review.
- **Every key is a fixed registry command** in `Main window/Synchronize folders`, whose scope chain skips `Main window`
  (like the Search dialog's): ⌘R, ⌘U, ⌘1–⌘6, ⌘⇧., ⌘→ / ⌘← shadow the panes' keys while the modal is up. `grid` keys
  (Space, ⌫, R, F3…) only from the list, so a text field keeps its own. ❌ No raw key tests.
- **F2 and ⌘A are also menu accelerators** (File > Rename, Select all): the dialog claims both menu roads, F2 through a
  key-road echo so one press acts once. Inside the dialog ⌘S is "save preset", no menu item's key.
- **A refused press shows on the row, a lasting problem in the status slot.** `act` / `setExpanded` return a refusal's
  words for the dialog's `refuse` (a transient warning tooltip on the cursor row, said aloud); ❌ never write them to
  `notice`, which stays until cleared. Inventory: `DETAILS.md` § The session.
- **"Delete 12 items anyway" is for the plan on screen**: whatever changes the plan, the folders, or a filter calls
  `shown.takeBack()` before it goes out, and a review only arrives through `shown.show()`. ❌ Never in a preset, the
  last settings, or a request. DETAILS § "The review step".
- **Selection is visible indexes**; any new view (filters, a folder opened, a re-compare) clears it.
- **The knobs are remembered** (mode, options, Filter, show filters; never the folders) in `sync-last.json`, saved on
  close only once the person changed one: a tool's `propose_sync` merges its mode and options over them and, untouched,
  saves nothing. Who a run credits is the backend session's call, never the dialog's (DETAILS § "Who a run credits").
- **Start hands over and closes**: the operation id goes to `foregroundOperation` after the dialog is gone.

Layout, key table, data flow, and decisions: `DETAILS.md`.
