# Change attributes dialog: details

## The read

- `get_attributes_summary` (`src-tauri/src/commands/file_system/attributes.rs`) takes the pane's rows as a
  `PaneSelection` plus the listing's sequence, resolves them to entries in Rust, and answers an `AttributesOverview`:
  the engine's `AttributesSummary` (`crates/cmdr-operations/src/attributes/DETAILS.md` § "The dialog's summary") plus
  the owner, group, and single name the listing already holds (`crates/cmdr-file-tools/src/attributes_overview.rs`).
- The listing's `changed` / `gone` is THROWN by the wrapper (`#lib/tauri-commands` `getAttributesSummary`), so the read
  waits out a busy folder like every pressed read. Every other refusal is a typed answer the dialog words
  (`attributes-copy.ts`).
- The dialog makes one request id per mount and calls `cancelAttributesSummary` on close while the read still runs; the
  backend stops its remaining per-item reads and answers `cancelled`, which nobody sees.
- `overviewReadForPress(pane, volumeId, includeHidden, opened)` is the production binding: the very rows the opener read
  the paths from, at the listing revision it read them, so a cursor or selection that moves in between changes nothing.
  Only a listing that changed since sends it back to the pane, through `readPressedRows` / `readCursorRow`. ❌ There
  nothing stands in for the pressed files: a cleared selection, or a cursor on another path, answers `nothing`. It runs
  with `announce: false` (the dialog words a refusal itself). The gallery passes its own `read` that answers a fixture
  overview, the same shape Rust sends, so its states are honest.

## The form (`attributes-form.ts`)

- Every control starts at the selection's `on | off | mixed` (`BitSummary` from Rust) and carries a touch. The cycle: a
  box that started mixed goes mixed → on → off → mixed; one that started on or off flips. Landing on the start makes it
  untouched, so "back where it was" sends nothing.
- **Octal field**: three or four octal digits (spaces around them ignored) set every bit they cover: three digits the
  nine `rwx` bits (specials as they are, so typing `755` doesn't silently clear a folder's setgid), four digits all
  twelve. Each bit lands touched, or untouched where it equals its start. Anything else (`7`, `8`, `75555`, a `?` left
  in) isn't a mode yet: the boxes keep their state, the field keeps the text, and Change still sends the boxes' delta. A
  box click or leaving the field shows the boxes' value again.
- **Mixed rendering**: the octal readout puts `?` in each digit with a mixed bit (`6??`); the special digit shows only
  when a special bit is on or mixed (`4755`). Not `–`: in the monospace field a run of them joined into one bar that hid
  the digit count. The symbolic line (`rwxr-xr-x`) puts `?` for a mixed bit too, since a hyphen already means "off"
  there. The execute slot carries setuid / setgid / sticky as `ls` does (`s`/`S`, `t`/`T`), `?` when either bit is
  mixed.
- **What's sent** (`changeOf`): only the classes the selection offers (`canChangeMode`, the two flags, the DOS four).
  DOS Read-only only when files are selected (`dosReadOnly` is `null` with folders alone): a folder's read-only bit is
  Explorer's customization marker, and the engine never writes it on a folder anyway. `inside` only when folders are
  selected; smart execute only where the mode can change.

## Layout

- Subtitle: the one item's name, or "3 files and 2 folders"; the owner and group line shows only where there's a mode.
  **Decision**: owner and group are shown, never changed. There's no backend-neutral way to list a person's own groups
  (SFTP has none), and editing them doubles the dialog's state (#2060). ACLs are noted, never edited (#2064).
- Cards (`SectionCard`): Permissions (grid on the left, octal field and symbolic line on the right, "Special bits"
  disclosure under them, open from the start when a special bit is on or mixed), Flags (macOS Locked and Hidden, only
  those the selection offers), Attributes (the DOS four, with Read-only's note). Then the folder options, the cautions
  (warning tone), and the quiet notes.
- Nothing to change (an unavailable filesystem, only links, a failed read) replaces the body with one sentence and the
  footer with Close.

## Cautions and notes

- **Lock-out** (`locksOwnerOut`): the change turns owner Read or Execute off and folders are selected (a selected folder
  always changes). The `chmod -R 644` trap; Undo fixes it, but nobody should need it.
- **Home folder**: "Also change what's inside" on a selection holding the home folder (or a folder above it). The engine
  doesn't refuse it (unlike a delete, it's undoable).
- Notes: links (never changed or followed), items left out (a filesystem with nothing to change), unreadable items, an
  access list somewhere (left as it is), a system lock somewhere (only an administrator clears it).

## Keyboard

- The grid is a composite: one Tab stop (the active box `tabindex=0`, the rest `-1`), arrows and Home / End move, Space
  cycles. Every box is named "Owner: Read" and the grid has row and column headers.
- The first box takes focus once the form shows. Return presses Change (`isDefault`, disabled until something's
  touched); Escape and ⌘. cancel.

## Entry points

- `file.changeAttributes`: macOS `⌃A` (TC-letter, like `⌃M`; it's Cocoa's line start in a text field, so it stays a
  file-list key), `Alt+Shift+A` elsewhere (`Ctrl+Alt` is AltGr, `Ctrl+Shift+A` is Deselect all;
  `docs/notes/windows-port/keymap-decisions.md`). File menu after Multi-rename, the palette, and a right-click row after
  Rename, shown where `rowCanChangeAttributes` says the volume can (`file-explorer/pane/DETAILS.md`). The "Tell me about
  this" card's Permissions line opens it too, on the cursor row alone (`cursorPath`, `#lib/about-this/DETAILS.md`).
- The opener (`apps/desktop/src/lib/file-explorer/pane/file-operations/change-attributes-opener.ts`) reads the press's
  PATHS once (`getDeleteSelection` with no preview: one path per row plus counts), which the confirm starts on, and
  hands the dialog `overviewReadForPress` over the same press for what it shows. A press about one item (`cursorPath`)
  reads the cursor row alone in both (`readCursorRow`, the read's `scope: 'cursor'`), whatever is selected, and opens
  nothing once the cursor left that item. Both reads are guarded by the listing's sequence, so they name the same items.
  A pane where nothing can change still opens the dialog, which says why; only the search-results snapshot (no listing
  to read) answers with an alert, or the tool's refusal (`source`).
- The `initiate_change_attributes` MCP tool (`crates/cmdr-tools/src/actions/attributes.rs`) emits
  `mcp-change-attributes` with the pane, a `prefill` (the wire `AttributeChangeRequest`, parsed back by
  `parseChangeRequest`, whole or not at all), and the caller's stamp; the same command opens the dialog armed
  (`startedBy`), and `withPrefill` sets the named controls as clicks would, so one already at that state everywhere
  stays untouched. The opener answers the round trip once the dialog is up. Nothing runs until a person presses Change.
- Where the focused pane can't change attributes (`capabilitiesForPane(…).canChangeAttributes`: a phone, a bucket, an
  archive's insides), the File menu item greys and the palette hides the row, both through the shared per-pane rule
  (`#lib/file-explorer/pane/volume/focused-pane-availability.svelte.ts`). That's chrome: the shortcut still reaches the
  opener, and the dialog still says why. A volume whose capabilities say yes but whose filesystem keeps nothing (an
  exFAT stick under the local root) is only known per path, so there the dialog answers.

## The run

- Confirm → `apps/desktop/src/lib/file-explorer/pane/dialogs/attributes-dialog.svelte.ts` → the progress dialog's birth
  start (refuses an occupied slot), with `operationType: 'attributes'` and `attributesChange` (the touched bits).
  `transfer-dispatch.ts` calls `changeAttributes`; Rust (`commands/file_system/attributes.rs`) turns the request into
  the engine's change (`crates/cmdr-operations/src/attributes_request.rs`) and starts
  `Operations::start_change_attributes`. An item where nothing can change beside others is a counted `unavailable` skip;
  only a selection where none can refuses.
- Progress counts ITEMS (`progressCountKind`), the scan tally says one number (`ScanPhaseBody` `countsItems`), and the
  bars carry no bytes. The engine's `notify_mutation` refreshes the listings, so the pane tail re-reads nothing and a
  cancel restores the selection like a copy's (`transfer-pane-effects.ts`).
- Done: `attributesOutcome` ("Changed the attributes of 3 items." plus one sentence per `AttributeSkips` reason) in the
  completion toast and the kept-open done state (`doneSkippedLines`). The toast carries Undo
  (`AttributesCompleteToastContent`, no question first, like a trash's: it changes nothing but attributes and is itself
  journaled); the done state's Undo is the shared `createDoneUndo`. A cancel keeps what changed; History undoes it.
- The op-type selects that needed an `attributes` arm: `transferProgress.titleActive` / `titleDone` /
  `canceledAlertTitle` / `canceledAlertMessage` / `scanTitleAttributes`, `transferDialog.titleVerbOnly` /
  `titleWithCounts`, `queue.row.label`, `queue.failureToast.title`; `UNDOABLE_TYPES` (`TransferProgressDialog.svelte`, a
  `Set`: silent), and the log labels. `SHOWABLE_TYPES` (`foreground-request.ts`) and `TRANSFER_TO_OP_KIND`
  (`op-kind.ts`) are `Record`s the compiler checks.

## The E2E specs

All in `apps/desktop/test/e2e-playwright/`, sharing `change-attributes-helpers.ts`:

- `change-attributes.spec.ts`: `g-w` on `file-a.txt` and `file-b.txt` (different modes, both keep their Others bit) plus
  the toast's Undo; the `initiate_change_attributes` tool's prefill; a keyboard-only run (shortcut, arrows, octal,
  Return); on Linux the same with real xdotool keys (Space toggles a box, Tab reaches the octal field), since no
  injected key has a browser default; and a links-only selection (the "nothing can change" sentence, Close only).
- `change-attributes-tree.spec.ts`: "Also change what's inside" with Files and smart execute on a nested tree (inner
  folders untouched, Execute only where some was) and its Undo; a link inside a tree skipped, its outside target
  untouched, and the done state's skip line.
- `change-attributes-sftp.spec.ts`: the `g-w` run and Undo on the SFTP fixture, modes read over `ssh`.
- ❌ Never `bulk/` (hard links into a cache every shard shares); the fixture manifest ignores modes, so each spec puts
  the originals back itself after `drainOperations()`. No E2E reaches a whole volume where nothing can change (an MTP
  device would, but only on the MTP lane).
