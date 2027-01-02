# Go to path (frontend) details

`CLAUDE.md` holds the must-knows. This file holds the architecture, navigation semantics, decisions, and the manual
smoke checklist.

## Architecture

- `go-to-path.ts`: `goToPath(explorer, input)` handler: resolve → switch on the typed `kind` → navigate via the shared
  primitives → record the resolved target into recents. Plus the pure helpers (see below).
- `GoToPathDialog.svelte`: the modal: auto-focused box (clipboard-prefilled when the clipboard resolves to a real path,
  and not from files copied or cut in Cmdr: `readClipboardTextToGoTo`), the list, and the line below it. § What the list
  shows.
- `folder-lookup.svelte.ts`: what happens between a keystroke and the answers to it. § A typed name.
- `path-completion.svelte.ts`: what happens between a Tab in a typed path and its answer. § Tab completes a path.
- `place-text.ts`: `isPathText`, and a path as a row shows it (`~`, name and folder, the cut a narrow row shortens at).
- `place-names.ts`: the names of servers and phones, for the dialog's own rows and lines and, sent along with each
  letter, for the backend's. One that isn't in the volume list (an unplugged phone, an unpinned server) goes by what it
  is or by its host, ❌ never by its address.
- `list-rows.ts`: what each kind of row shows.
- `GoToPathAncestorToastContent.svelte`: INFO toast for the nearest-ancestor outcome. Props `requested` and `landed`.
  Code-formats the paths; renders the back hint as a live `nav.back` `ShortcutChip`.
- `recent-paths-state.svelte.ts`: `$state` mirror of the backend recents store. `loadRecentPaths` / `addRecentPath` /
  `removeRecentPath` write the backend via IPC, then re-read the authoritative list so the UI stays in sync.
- `go-to-path-ids.ts`: stable dedup id for the ancestor INFO toast.

The navigation primitives live one level up in `lib/file-explorer/navigation/navigate-and-select.ts` because they're
shared with "Go to latest download" (`lib/downloads/go-to-latest.ts`): `navigateToDirInPane` (navigate, no cursor move)
and `navigateToFileInPane` (navigate to parent, then `moveCursor` onto the file). Both handle `navigateToPath`'s
`string | Promise<void>` return: report-and-bail on the sync-error string, else await the listing.

## Navigation semantics

The backend resolves the typed string into exactly one `GoToPathResolution`; the handler acts per `kind` (always in the
focused pane):

- `directory` → `navigateToDirInPane`. Cursor lands on row 0 (`..`) via normal navigation.
- `file` → `navigateToFileInPane`: navigate to the parent, select the file. We do NOT open it.
- `nearestAncestor` → `navigateToDirInPane(ancestorDir)` + an INFO toast.
- `invalid` → no-op (empty/unresolvable input; the dialog gates this anyway by disabling its "Go" button on an empty
  box).

On any successful jump (directory/file/ancestor) the RESOLVED target is recorded into recents, never the raw input.
"Successful" means the pane accepted the navigation: both navigation primitives return `false` on a refusal, and a
refused jump records nothing (and the ancestor jump shows no "landed on" toast), so recents never offer a path that
didn't work.

While a path is typed, a debounced (`RESOLVE_DEBOUNCE_MS`, wrapped in `withTimeout`) resolve drives the row and the line
below the list: the `warning` for a `nearestAncestor`, and an `info` line naming the real destination when a `directory`
or `file` carries `crossedLink` (a `..` right after a symlink lands beside the link's target, where `ls` lands, so the
box's text alone would mislead; the backend decides, `src-tauri/src/go_to_path/DETAILS.md`). Nothing for a plain hit.
The same `resolve_go_to_path` command serves both the live preview and the actual jump (one source of truth, no drift).

## What the list shows

Designed on #2098, approved by David (2026-12-30). The box's text picks the mode, and the list keeps its height in each:

- **Empty**: the recents with their digits. Nothing is highlighted, so Enter does nothing until ↑ or ↓ picks one.
- **A path** (`isPathText`: a leading `/` or `~`, `./`, `../`, a lone `.` or `..`, a scheme, a Windows drive or
  `\\server`, on every OS): the one place it leads to. Enter goes by the text, through the same resolver as the row.
- **A name**, everything else (`.config`, `src/lib`, `2024`): the places it offers, and "Search files for…" pinned
  below. That row opens ⌘F over the whole drive, with the drive's root as its scope: an empty scope means the current
  folder there. It isn't offered where search says "Cmdr can't search … yet" (`canSearchVolume`, the same answer): with
  no match there, nothing is highlighted and Enter does nothing.

A name or a folder the row shortens shows whole in a tooltip. In a low window the list gives up rows (`fillBody`), so
the pinned row and the line below stay in sight.

A visited row has a quiet clock, which gives way to its × on the highlighted row. The × is a button beside the listbox,
laid over the row's end by its index: a listbox option may not hold a focusable control. Tab reaches the highlighted
row's × only.

## A typed name

`folder-lookup.svelte.ts` asks two things per text: what it names in the current folder (`resolveGoToPath`), and the
ranked rows (`findFoldersByName`), which takes the first answer along.

- **Every question names the pane's rows** (`getPaneRows`), so folders on screen match by part of their name on any
  drive.
- **The first row's place is held for the current folder's answer** for `NAMED_HERE_HOLD_MS`. Later than that, the rows
  show without it, and it's appended when it comes.
- **Visits that couldn't be read in time** (`visitsPending`) are asked for again with `wait`, and appended.
- **Highlight**: the first row; the file search only once nothing more can come (`done`), or Enter could open a search a
  moment before the folder shows up.
- **Before the first answer** the old rows stay on screen without a highlight (CSS holds its color 60 ms, so it doesn't
  blink per keystroke). Arrow presses are kept for the answer, and Enter waits `ENTER_LIMIT_MS` at most.
- **One look into the current folder at a time**, the newest text next: each look at a hung drive parks a backend thread
  for the resolver's 2 s.
- **A late clipboard prefill** leaves the box alone once somebody typed or picked a recent: Enter belongs to that row.
- **After a ×** the text is asked again instead of taking the row out: the folder can stay for another reason. The next
  row's × lands under the pointer then, so the second click of a double-click is ignored.

## Tab completes a path

What fits a typed path, and how it's read, is the backend's (`apps/desktop/src-tauri/src/go_to_path/DETAILS.md` § "Tab
completes a path"). `path-completion.svelte.ts` holds the rest:

- **Whose Tab it is.** The box carries `data-own-tab` while `takesTab` says that Tab can fill something in, and the
  dialog's focus trap leaves a plain Tab to it then (`../ui/DETAILS.md` § Focus trapping). Any text with a separator
  counts (`canCompletePath`), so `src/lib` too, which the list reads as a name.
- **It never holds anyone in the box.** Nothing fits: the focus goes where that Tab would have gone, once the answer is
  in. A second Tab during the wait leaves at once and stops the read. No answer within the deadline: a line says so, the
  focus stays, and the next Tab leaves. A list with nothing more to fill in: the next Tab leaves.
- **Several folders** take the list's place, none highlighted, so Enter still goes by the text. ↑ and ↓ pick one: Enter
  or a click goes there, Tab fills it in. Letters narrow them, and the usual list is back when none is left or the text
  is in another folder.
- **The warning that a path doesn't exist** is left out while folders are listed: a half-typed path isn't a mistake.
  Filling a folder in drops the old row and warning at once (`fillBox`), since both were about the half-typed path.
- **An answer belongs to its text**: typing on stops the read, and a late answer is dropped.

## Pure helpers (unit-tested)

- `shouldPrefillClipboard(resolution)`: `directory` / `file` → `true`, else `false`.

## Recents UI

- Each row shows the whole path, `~` for home, its head shortened before its last folder, and the full path in a tooltip
  when cut.
- **Keyboard access.** ↑ and ↓ pick a row, Enter opens it, and Tab reaches the picked row's ×. Removing a row refocuses
  the box.

- **Dedupe is a raw path-string compare**, so on case-insensitive APFS `/Users/x/Foo` and `/Users/x/foo` can show as two
  recents. Accepted.

## Key decisions

- **The dialog lives in `routes/(main)/+page.svelte`** (a `showGoToPathDialog` boolean + the
  `CommandDispatchDialogs.showGoToPathDialog` callback), beside Search and Selection, not in `DialogManager`.
  `DialogManager` hosts pane-scoped file-operation dialogs; Go-to-path is a window-level modal that reads the focused
  pane and acts on it, exactly like Search/Selection.
- **The backend owns resolution; the frontend switches on the typed `kind`** and never on a message string
  (smart-backend / thin-frontend). `GoToPathResolution`'s discriminator is the contract; the wording (`reason`, the
  toast copy) is for the user.
- **A digit goes into the box** and the recent with that number becomes the first row (David, 2026-12-22): one key more
  than a direct jump, and `2024` can be a folder's name.
- **The ancestor toast's back hint is a live `nav.back` chip** (`ShortcutChip commandId`, non-clickable), never
  hardcoded: a chip is a claim about what pressing it does NOW, so it follows a rebind even on a visible toast, and the
  line goes away when the command is unbound (`commandHasShortcut`). Same rule as every shortcut in prose:
  `../shortcuts/DETAILS.md` § Shortcuts as text.

## Menu double-dispatch (idempotency)

A command with a native menu accelerator AND a `command-registry` shortcut fires both paths on macOS. The
`showGoToPathDialog` callback in `+page.svelte` guards with `if (show && showGoToPathDialog) return`, so a double-fire
opens the dialog exactly once. The native `Go to folder…` menu item carries ⌘G as an accelerator, so this guard is what
keeps a single ⌘G press from opening the dialog twice. Over the open dialog the dispatcher refuses the command
(`dialog-command-gate.ts`), so the dialog answers ⌘G itself: focus goes back to the box, its text selected.

## Manual smoke checklist

Run through this after any change to the dialog, the handler, or the recents mirror. Each step is independent.

1. Start dev: `pnpm dev` at repo root.
2. Press `⌘G` → the dialog opens with the textbox focused. Press `Esc` → it closes and the pane refocuses.
3. Copy an existing directory path to the clipboard (for example `pbcopy <<< ~/Documents`), press `⌘G` → the box is
   prefilled with that path and selected. Copy a non-existent path, or ⌘C a file in Cmdr, press `⌘G` → the box opens
   empty, with the recents.
4. Type an existing directory, press `Enter` → the focused pane navigates into it; the dialog closes.
5. Type an existing file (for example `~/Downloads/foo.txt`), press `Enter` → the pane goes to the parent and the cursor
   lands on the file (not opened).
6. Type a non-existent path (for example `/tmp/nope/a.txt`) → the inline warning shows the closest existing ancestor.
   Press `Enter` → the pane jumps to that ancestor and an INFO toast appears with the `nav.back` shortcut.
7. Type `2`, press `Enter` → the second recent opens. Type part of a visited folder's name → it's listed with a clock,
   the first row is highlighted, and `Enter` opens it. Type nonsense → "Search files for…" is highlighted and opens ⌘F.
8. Click a recent row → jumps immediately. Click a row's × → removes the entry (or forgets the visits) without jumping.
9. Type `~/do`, press `Tab` → the folders that start with it are listed. `↓`, `Tab` → that one is filled in, with a `/`.
   Type `~/zzz`, `Tab` → the focus goes to the buttons. `⇧Tab` always leaves the box.
10. Rebind `nav.back` in Settings > Keyboard shortcuts, trigger the ancestor toast again → the toast shows the new
    combo, an already-visible one too. Remove every `nav.back` binding → the toast drops its "Press … to go back." line.

## The scheme intercept

`scheme-intercept.ts` classifies a `<scheme>://` input before `resolve_go_to_path` is asked, and all three resolving
sites read it: `goToPath`, the dialog's debounced preview, and its clipboard prefill.

**Why an intercept and not a smarter resolver.** The Rust resolver is local-only by design (a `std::fs::metadata` walk
over a tilde-expanded, base-dir-joined path). A scheme input joins onto the pane's directory there and answers
`invalid`, and teaching it schemes would mean a resolver consulting the saved-server stores it has no business reading.

**What each scheme means.**

- `adb://`, `mtp://`: a device path already resolves, so it navigates, and the line under the box has the phone's name
  (`place-names.ts`), as the "doesn't exist" toast does. The pane's own scheme guards then decide reachability.
- `search-results://`: refused, with a preview line saying so and an `invalid` outcome that keeps the dialog open. A
  snapshot id names an in-memory result set only the Search dialog can open (it claims the refcount), and the local
  resolver would answer `nearestAncestor` for it — walking the pane somewhere nobody asked for and calling it a jump.
  The navigation side refuses the same shape in `../file-explorer/pane/navigate/navigate-refusals.ts`.
- `sftp://`, `webdav://` matching a saved place's app root: navigates, showing the place's name. Matching is by whole
  components, per the grammar in `apps/desktop/src/lib/servers/DETAILS.md` § The path grammar.
- Any other input carrying a scheme `address-parser.ts` parses: opens the sign-in sheet in add mode, prefilled, with the
  protocol toggle on what the scheme spells out (`server-form.ts::formFromPrefill`). ❗ A server path nothing saved is
  an ADDRESS, not a dead end: someone pasted a link to a server they haven't added yet. The accepted scheme set is
  `address-parser.ts`'s alone; don't restate it here.
- Everything else, including a bare hostname: `null`. A bare hostname is a folder's name to the dialog, and a legal
  RELATIVE path to the resolver.

❗ **A saved list that won't answer opens the sheet rather than guessing**: one extra step for the user, ❌ never a
wrong destination.

**The return type.** `GoToPathResolution` is Rust-generated, so the frontend declares
`GoToPathOutcome = GoToPathResolution | { kind: 'handed_off'; openSheet }` and widens `goToPath` and the dialog's `onGo`
to it. The dialog closes on anything that isn't `invalid`, a hand-off included, and ❗ only THEN calls `openSheet`. The
jump used to open the sheet itself and wait for it, so the sheet sat under the still-open dialog, covered by it, and the
dialog's close (`explorerRef.refocus()`) took focus back from under the sheet. `shouldPrefillClipboard` stays on the
narrow type; a scheme input takes its own prefill path, because a copied server address is exactly what the box was
opened to paste.
