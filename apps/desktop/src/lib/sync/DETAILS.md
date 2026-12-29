# Synchronize folders dialog: details

Phase 1 of #871. The comparison, plan, guards, and view are `crates/cmdr-sync/DETAILS.md`; the session and its IPC are
`apps/desktop/src-tauri/src/sync/DETAILS.md`; the run itself is the write engine's.

## Opening

1. ⌥⇧F5 (Alt+Shift+F5 off macOS), File > Synchronize folders…, or the palette dispatch `file.synchronizeFolders`. The
   handler (`routes/(main)/command-handlers/file-handlers.ts`) asks `resolveSyncRequest` for both panes'
   `{ volumeId, path }` and refuses with a toast when a pane shows no folder (the Servers list, a share list, search
   results). An archive, the `.git` portal, or a restic snapshot is a folder: the walk reads it and the review's guard
   refuses writing there.
2. The `propose_sync` agent tool emits `mcp-sync` (`crates/cmdr-tools/src/actions/sync.rs`); `mcp-listeners.ts`
   validate-parses it (`sync-ask.ts` plus `parseStartedBy`) and dispatches the same command with the prefill and its
   round trip, answered by `answeringDialogOpen`. The tool then waits for `SoftDialogAppeared('synchronize-folders')`.
3. (The copy dialog's "Synchronize instead…" starts here, with its own request:
   `../file-operations/transfer/transfer-sync-offer.ts`.) `openSyncDialog` puts the request in `syncDialogState`; the
   page mounts `SyncDialog` inside its `DialogBoundary`.

## Last settings

The dialog opens with the knobs it last had: the mode, Compare by, Subfolders, Hidden files, the Filter, Ignore 1-hour
shifts, the right clock offset, and the show filters. The folders aren't remembered: they come from the panes (or a
preset). The file is `sync-last.json`, the Multi-rename sheet's last-settings shape (`src-tauri/src/sync/DETAILS.md` §
"Last settings").

- **Read once, before the first walk** (`adoptRemembered` in `open()`; the reads, writes, and merge are
  `sync-options.ts`), so the first comparison already runs on them. A file that can't be read opens with the defaults.
- **Saved on close, and only once the person changed a knob** (`settingsChanged`: the mode, an option, the Filter's
  text, a show filter, or a loaded preset). The Filter's text is saved as typed, so patterns still inside the debounce
  stay. Row picks aren't knobs.
- **What opens**: the defaults, then the pane's Hidden files, then the remembered settings, then the request's own mode,
  options, and show filters. Decision/Why Hidden files is remembered apart from the pane: the box starts from the pane's
  "show hidden files" only while nothing is remembered; once it is, the remembered value wins, as for every other knob.
- **Decision/Why a person gets the last mode back, not Compare only**: David's call. Opening in Compare only every time
  would make every sync of the same two folders start by re-picking the mode. The safety lives where it matters: nothing
  writes before the review step's Start. Before anything is remembered, a person's ⌥⇧F5 opens in Compare only.
- **Decision/Why a tool's `propose_sync` merges over the remembered settings**: a tool names what it means (the mode,
  usually some options); everything it leaves out is the person's own habit, so it comes up as the person left it. A
  filter the tool names replaces the remembered one whole. Its proposal is saved only after the person changes
  something, so an agent never rewrites what the person's next ⌥⇧F5 opens with.
- **A loaded preset's settings count as the latest**: loading marks the knobs changed, so closing remembers them.
- No preset id is remembered (Multi-rename keeps one): a sync preset names folders, so a reopened dialog on other
  folders would read as "(edited)" at once.

## The session (`sync-state.svelte.ts`)

- `open()` sends `sync_open` with the request's `proposal` id and waits (`sync_wait_ready`); walk progress events fill
  the status line. A side the backend can't read ends in `failed`, shown in the list's place (Refresh, Swap, and a
  preset with other folders all open a fresh session, so their failures land here too).
- **Lasting problems are the `notice`, one-off answers are a refusal on the row.** Decision/Why: text in the Show row's
  status slot stays until something clears it, so only a state that stays wrong belongs there. The writers:
  - The `notice` (status slot, warning-toned, and the Review step's line): a re-compare that came back with an error
    (`landed`: an option change, the content pass), a show filter the backend refused (`applyFilters`: the chips and the
    list disagree), a page of rows that wouldn't load (the grid's `onError`), a call that threw (`caught`: open,
    options, content pass, Start), and Start's refusal on the review (a guard, `reviewChanged`).
  - A refusal (`SyncDialog`'s `refuse`): a row key the backend refused (`ActionRefusal`, worded by `refusalText`), a
    stale answer partway through a multi-row pick (`sync.problem.staleRows`, after the rows are reread), and a folder
    that wouldn't open or shut (`setExpanded`'s answer). `act` and `setExpanded` return the words; ❌ neither writes the
    notice. The dialog says it aloud (`LiveAnnouncer`) and shows it as a transient warning tooltip on the cursor row
    (`showTooltipNow` with `tone: 'warning'` and `transient`, `#lib/ui/DETAILS.md` § Tooltip): gone on the next key,
    click, wheel scroll, cursor move, or after 8 s. Anchored on the cursor row even when a selection was the target (it
    led the action); the list itself while that row isn't drawn.
- Options apply at once: `sync_set_options` (a running job is cancelled first, an older answer dropped). The Filter
  field waits `FILTER_DEBOUNCE_MS`. Its text is the house syntax the Search dialog's scope field speaks
  (`#lib/utils/name-filter.ts`, shared with the copy dialog): `*.jpg, *.png, !*.tmp`, commas or semicolons between
  patterns, `!` to leave names out, quotes around a pattern holding a separator. Decision/Why not Total Commander's
  `include | exclude`: one syntax across Cmdr's pattern fields; `;` still separates, so a pasted TC include list reads.
  Compare by content runs the content pass by itself once the walk lands.
- **The review waits for the options on screen** (`optionsPending`): going there sends a Filter text that hasn't rested
  yet, and makes a re-compare that was stopped or failed again; when that doesn't land either, it stays on the list with
  the notice. Without it the review, and Start, were of the plan from before: deletes of files the new filter leaves
  out.
- Refresh, swapping sides, and loading a preset with other folders open a fresh session (the old one is cancelled and
  closed). Show filters go through `sync_set_filters`; a fresh session sends them if they aren't the default
  "everything".
- A row key resolves each target row's action (`actionFor`: delete picks the side that has the entry, the right where
  both do; reverse flips a copy, and turns a delete into a copy of what it would have deleted; cycle takes the lead
  row's next `choices` entry for every target, and its plan's own action as a reset), sends it with the comparison
  generation its row's page carried (`grid.generationOf`), collects the first refusal, then reloads the rows in view and
  the review. A `staleRows` answer, or a row from another comparison than the first, stops the loop: the dialog rereads
  the counts, rows, and review and says the rest weren't changed (`sync.problem.staleRows`).
- **A pick never changes the mode** (the backend's rule: `crates/cmdr-sync/DETAILS.md` § "Picking across modes"), and a
  mode change through the control keeps the person's changes. When their changes break the mode's promise, the review's
  guards carry a `modeDeviation` warning (`tool.modeDeviation`), worded once by `deviationText` (`sync.deviation.*`,
  with counts): the active mode's segment in the Mode control wears a `triangle-alert` sign on a warning pill
  (`ToggleGroup`'s `warning`, whose text is the sign's accessible name) and its tooltip leads with the sentence; the
  review lists it first among the warnings; and a pick that newly breaks the promise reads it aloud with the action.
- A folder holding what the list doesn't show (`SyncEntry.holdsUnlisted`) says so in its row's words and the action's
  tooltip (`sync.row.holdsUnlisted`): a sync keeps it.
- View (F3 / ⇧F3) builds the path from the rows above (the ancestors of a visible row are visible), per side, since a
  folded pair can differ in case.
- Compare by content (=, or the row menu) opens the compare window (`#lib/file-compare`'s `openCompareWindow`) on the
  cursor row's two files: `compareInputsOf` builds each side's path the way View does, with that side's own volume. A
  row without a file on each side says so (`sync.compareByContent.needsTwoFiles`). Decision/Why = and not the panes'
  ⇧F3: here ⇧F3 views the right file, and = reads as "compare the two".

## The grid (`SyncGrid.svelte`, `sync-grid.svelte.ts`)

Columns: Name, Size, Modified | action | Modified, Size, Name, headers read as "Left name" etc. Folder rows are grey
bars (`--color-bg-tertiary`); the disclosure sits in the left name. The action glyph: → copy to the right
(`--color-sync-to-right`, green), ← to the left (`--color-sync-to-left`, blue), × delete leaning to its side (danger,
and that side's name struck through), = equal, · nothing or skip, ? undecided (warning). A dot in the arrow cell marks a
row the person changed. The newer or only side's name reads at full strength, the other secondary; a type conflict or
unknown pair is warning-toned. A screen reader hears each row's names, then the verdict, the action, and the marks
(`rowWords`), so color is never the only cue.

- `aria-setsize` / `aria-posinset` are counted from the rows held, since `SyncRow` carries no sibling counts.
- **The arrow is a button where the row has something to pick** (`choices.length > 1`): a click moves the row to its
  next choice, as C does. Out of the tab order (the treegrid holds focus; `ColumnList` hands focus back from a cell
  control), named "Change the action, now: …". Decision/Why a click on a SELECTED row's arrow acts on the whole
  selection and keeps it, with the clicked row leading: that's the right-click menu's rule, and the row keys'. On an
  unselected row the row takes the cursor first; ⇧ and ⌘ clicks only select, as anywhere on the row.
- **The arrow's tooltip** is a line each: the action, why it's undecided (`undecidedReason`, worded by `undecidedText`),
  why a folder stays, and what a click does with C beside it. The reason is in the row's screen-reader words too.
- Right-click opens the row keys as a house `Menu` (`row-menu.ts`; the decision is in its header). Compare by content is
  there only on a row with a file on each side (`isFilePair`: not a folder, a link, or a one-sided row), equal or not.
- A click's modifiers are read in the capture phase before `ColumnList` reports the cursor move: ⇧ extends from the
  anchor, ⌘ (Ctrl) toggles one row.
- **Paging (`pull`) goes round again only for a newer view.** A page answered for an older `generation` is dropped and
  the loop asks for the new view's rows; a page that lands after `dispose` ends it. Gotcha/Why: `dispose` also counts as
  stale and empties `held`, and `fetchPage` answers a disposed grid at once without an IPC, so treating it like a newer
  view spun the microtask queue forever. Closing the dialog while a page was in flight froze the whole webview (#1779, a
  Cancel right after a re-compare). `sync-grid.svelte.test.ts` pins it.

## Keys

All fixed (`#lib/commands/sources/synchronize-folders.ts`). macOS / Windows and Linux:

| Command                            | macOS     | Windows, Linux   | Heard           |
| ---------------------------------- | --------- | ---------------- | --------------- |
| Copy from left to right            | ⌘→        | Ctrl+→           | list            |
| Copy from right to left            | ⌘←        | Ctrl+←           | list            |
| Delete the file                    | F8, ⌘⌫    | F8, Delete       | list            |
| Skip or plan again                 | Space     | Space            | list            |
| Go back to the planned action      | ⌫         | Backspace        | list            |
| Reverse the direction              | R         | R                | list            |
| Change the action (the next one)   | C         | C                | list            |
| View the left / right file         | F3 / ⇧F3  | F3 / Shift+F3    | list            |
| Compare by content                 | =         | =                | list            |
| Select up / down, select all       | ⇧↑ ⇧↓, ⌘A | Shift+↑↓, Ctrl+A | list            |
| Show → = ≠ ←, both sides, one side | ⌘1–⌘6     | Ctrl+1–6         | anywhere        |
| Refresh the comparison             | ⌘R        | Ctrl+R           | anywhere        |
| Swap the two sides                 | ⌘U        | Ctrl+U           | anywhere        |
| Compare by: the next choice        | ⌘B        | Ctrl+B           | anywhere        |
| Subfolders on or off               | ⌘⇧F       | Ctrl+Shift+F     | anywhere        |
| Hidden files on or off             | ⌘⇧.       | Ctrl+Shift+.     | anywhere        |
| Presets menu / save a preset       | F2 / ⌘S   | F2 / Ctrl+S      | anywhere        |
| Review the changes                 | ⌘↩        | Ctrl+Enter       | anywhere        |
| Start                              | ↩         | Enter            | the review step |

← → open, shut, and step through folders (`#lib/ui/tree-cursor.ts`); ↑ ↓ PageUp PageDown Home End are the list's. Escape
on the review step goes back to the list; on the list it closes. Decision/Why the scope skips `Main window`: the dialog
is modal and owns the keyboard, so ⌘R ("refresh") and ⌘U ("swap sides") echo what those keys do in the panes, and ⌘1–⌘6
mirror the Search dialog's ⌘1–⌘3. Decision/Why ⌥⇧F5 opens the dialog: it sits beside F5 (copy), which is most of what a
sync does, and it leaves ⌘S free for "save preset" inside the dialog, as the Multi-rename sheet's. ⌥ because Shift+F5
alone is Duplicate off macOS (TC's copy-in-place), and one key on every OS reads better than two; off macOS the bar only
shows it and keydown dispatch runs it, like the other F-keys there.

## The options and show rows (`SyncDialog.svelte`)

- **The rows read top to bottom**: the two folders; WHAT is compared (Subfolders, Hidden files, Filter); HOW (the mode,
  Compare by, and for date+size only the right clock offset and Ignore 1-hour shifts, which mean nothing for size or
  content); the view (the Show filters, the status slot, Refresh); then the list. Nothing hides behind a disclosure.
- **No line waits above the list**: a lasting problem shows in the Show row's status slot (warning-toned, ahead of the
  walk's progress), a pick's refusal on its row (§ The session), and the Review step shows a notice only while there is
  one.
- **Refresh never moves**: the status slot takes the row's leftover width (`flex: 1 1 0`), so whatever it says (the
  walk's progress, the content pass, "Both folders match", a problem) it never wraps the row; its text cuts with an
  ellipsis and an `overflowOnly` tooltip carrying the whole line (`SyncStatusSlot.svelte`).
- **The body clips at its edge** (`ModalDialog`'s body is the scroller), so `.sheet` keeps a focus ring's room at its
  top (`--spacing-focus-ring-width` + `--spacing-focus-ring-offset`), or the first row's rings get cut.
- **The two paths** are read-only, so they're no fields: each is a `Left:` / `Right:` label and the path on one line,
  drawn by the location bar's own `BreadcrumbPath.svelte` (`wholeDisplayPath`: from the root, home as `~`; the same
  middle `…` fit). Both sides share one row, left then right, as the panes sit, with the swap button
  (`arrow-left-right`) between them; the Review step shows a plain → there instead.
- **Every control shows its key, the house way**: a `Button`'s or `Chip`'s `keyHint` (Refresh ⌘R, Swap ⌘U, the show
  filters ⌘1–⌘6), a quiet `ShortcutChip` beside a `Checkbox` (the Multi-rename sheet's pattern), and the tooltip's
  `shortcut` line. Compare by shows its ⌘B only in its tooltip: a chip beside a dropdown reads as part of it. A keyed
  control takes its name from its content (the swap and glyph names ride their icon's `aria-label`): axe counts the
  visible key, so an `aria-label` beside it fails WCAG 2.5.3.
- **Compare by has no label**: its choices say it ("Compare date+size", "Compare size", "Compare content"; the label
  stays the screen-reader name). ⌘B steps through them in that order (`nextCompareBy`).
- **Subfolders and Hidden files stay `Checkbox`es**: single on/off options outside a chip strip
  (`docs/guides/building-ui.md`).
- **The show filters** wear Lucide glyphs in Total Commander's colors: → `--color-sync-to-right`, ←
  `--color-sync-to-left`, ≠ `--color-error-text`, = the plain text color, all AA in both themes on every chip state
  (`app.css`). Each chip reads its name or arrow, its key, then its count in parens (`sync.show.count`), smaller and
  fainter as secondary info, through `Chip`'s `trailing` slot: "On one side ⌘6 (19)". The grid's and the review's → ←
  wear the same two colors. "On both sides" / "On one side" are TC's duplicates and singles: present in both folders, or
  in only one.

Decision/Why the option keys: ⌘B ("compare By") and ⌘⇧F (sub-Folders) are free in the dialog's whole chain: no `App`
key, and no menu bar key (a bar accelerator could fire before the webview). ⌘⇧. mirrors the panes' Show hidden files;
the dialog's chain skips `Main window`, so it's free there, and the bar's View > Show hidden files (the same combo) is
refused over a dialog anyway, like ⌘1–⌘6's View rows. Off macOS: Ctrl+B, Ctrl+Shift+F, Ctrl+Shift+., none taken.

## The review step (`SyncReview.svelte`)

`sync_summary`'s groups, empty ones left out: older files replacing newer ones first, then overwrites, copies to the
right and left, then per side the soft deletes (the Trash, or set aside in `.cmdr-sync/` when `sync.noTrashTarget` says
so) and the permanent ones with their note. Going to the review hands the keyboard to the dialog's scrim: the list held
it and unmounts, which would drop focus to `<body>`, out of reach of the dialog's Enter (Start) and Escape (Back). Guard
refusals stand on top (`role="alert"`) and keep Start disabled; warnings the groups don't already say (S3 dates,
unreadable folders) follow. Start calls `sync_start` with `fileOperations.progressUpdateInterval`; a guard refusal there
updates the list in place, and a `reviewChanged` answer (a side's trash, writability, route, or a setting changed since)
swaps in the new review and stays on the review step with `sync.problem.reviewChanged`, never starting.

**Deletes past the limit**: where `tooManyRemovals` is all the guards refuse (`removalsToAcceptOf`), the red box carries
a switch, "Delete 12 items anyway", one for both sides with their counts added up. On, it makes Start work and sends the
review's `planRevision` with it, which the backend holds the start to (`src-tauri/src/sync/DETAILS.md` § "Deletes past
the limit"). `shown-review.svelte.ts` holds the word beside the review it's for. Where every compared item on the side
goes, `guardText` says that (`sync.guard.removesEverything`) and leaves out the percentage: a folder of ten or fewer
items is asked about for that reason alone (`crates/cmdr-sync/DETAILS.md` § "Guards").

- It's off on open and after every change: `takeBack()` runs before the change goes out (a pick, the mode, the options,
  a show filter, a preset, Refresh, swapping sides, the way back to the list, and the Filter's keystroke, ❌ not its
  debounce), and every review that arrives resets it. The dialog's own keys work on the review step too, which is why
  each change does it, not the step alone.
- A show filter pressed on the review step reads the review again, since it moved the plan's revision, which a start
  holds every run to.
- A press while the dialog works takes no word, and the switch shows the word held (a function binding), never the
  press.

A start refused because a side's folders may be links (`folders_may_be_links`, `crates/cmdr-operations/DETAILS.md` §
"Links a share hides") keeps `hiddenLinks` and shows the reason with its buttons: "Go on anyway" starts with the
person's word, and "Connect directly" / "Turn on direct connection" connects, then reads both folders again and comes
back to the review, since what was compared through the mount took links for folders.

A start refused as `destination_inside_source` means a link on the way to one folder: the dialog's own `rootsOverlap`
compares the paths alone, and the engine also asks where they lead. `problemText` words it as
`sync.problem.linkIntoTheOther`, since trying again never helps.

## Presets

The dialog mounts the shared Presets control (`#lib/presets/CLAUDE.md`) over `presets-host.ts`, backed by
`sync-presets.json`: a preset saves both folders, the mode, and the options. Loading one with other folders opens a
fresh session on them.

- Same word, keys (F2 / ⌘S), menu, and popover as Multi-rename's, by David's call: one concept across the app, one
  control. No extra rows (no Reset all fields: a sync's folders have no "default").
- `presetMatches` (`preset-match.ts`: field by field, a missing option read as its default) drives the button's
  "(edited)" (`loadedPresetEdited`) and greys a preset's Update when it already holds the dialog's settings, as
  Multi-rename's `specsEqual` does. Saving or updating makes that preset the loaded one; deleting it leaves nothing
  loaded.
- The Rust types are `SyncPreset` plus the shared `PresetMove` and `PresetSaveRefusal`, which Multi-rename's presets use
  too: both crates take the list rules from `cmdr-presets` (`crates/cmdr-presets/CLAUDE.md`).

## What the backend doesn't answer yet

- Sibling counts on `SyncRow` (`aria-setsize` / `aria-posinset` are estimated from the rows held).
- A row's path (`pathOf` walks the rows above, paging as needed).
- One action for many rows: a selection sends `sync_set_action` per row.
- A one-pair content comparison: `sync_compare_contents` settles every pending pair at once.

## Tests

`sync-state.svelte.test.ts` (the session against a mocked IPC, the last settings included),
`sync-accepted-removals.svelte.test.ts` (the switch for deletes past the limit: each change that turns it off),
`sync-grid.svelte.test.ts` (paging across a new view and a close), the pure modules' own tests,
`SyncDialog.a11y.test.ts` (the list and review steps under axe), and `routes/(main)/mcp-listeners.test.ts` (`mcp-sync`).
End to end, through the real app and real files: `test/e2e-playwright/sync-*.spec.ts` over `sync-helpers.ts` (a Mirror →
run and its undo from History, a run past the deletion limit, a pick past the mode, a refused key, the last settings and
presets, and, on the Linux Docker lane only, a target with no Trash on the SMB fixture).

## Who a run credits

The dialog never says. `propose_sync` records the proposal in the backend and puts its id on the `mcp-sync` payload;
`parseSyncAsk` reads it into the request's `proposal` (`null` for a person's own ⌥⇧F5), and every `sync_open` the dialog
makes, a preset's re-open included, passes it on. `sync_start` takes no initiator. The backend session decides at start:
the proposer's credit, or `agentEdited` for Ask Cmdr's proposal when the plan differs from what was proposed
(`apps/desktop/src-tauri/src/sync/DETAILS.md` § Who a run credits). There's no "edited" flag on the state, so a preset
that lands back on the proposal is no edit. `initiator` on the request stays the started-elsewhere guard's.
