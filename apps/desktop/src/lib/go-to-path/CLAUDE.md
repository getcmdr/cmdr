# Go to path (frontend)

The ⌘G (or Finder's ⌘⇧G) modal that jumps the focused pane to a path, or to a folder by part of its name. A thin
presenter: the backend (`apps/desktop/src-tauri/src/go_to_path/CLAUDE.md`) owns path reasoning and the order of the
rows. The UI calls it "Go to folder…" (Finder's name); internals stay `goToPath`, and ❌ never rename `nav.goToPath`:
custom shortcuts key on it.

## Module map

- `GoToPathDialog.svelte`: box, list, line below it. `folder-lookup.svelte.ts`: a typed name's rows, highlight, and
  Enter. `list-rows.ts`: what each row shows. `place-text.ts`: `isPathText` (path or name) and how a place reads.
- `go-to-path.ts`: the `goToPath(explorer, input)` handler, `shouldPrefillClipboard`. `scheme-intercept.ts`: what a
  `<scheme>://` input means.
- `GoToPathAncestorToastContent.svelte`, `recent-paths-state.svelte.ts` (`$state` mirror of the backend recents store),
  `go-to-path-ids.ts`.
- Navigation primitives live one level up in `../file-explorer/navigation/navigate-and-select.ts`.

## Must-knows

- ❗ **Enter opens the highlighted row, always.** So nothing is highlighted while the rows belong to older text, a later
  answer only appends, and an early Enter waits (`ENTER_LIMIT_MS`). ❌ Never re-sort rows on screen, nor offer the file
  search as the highlight while more may come. The order is `cmdr_fs::go_to_name`'s, ❌ never a sort here.
- ❗ **"No match" speaks of the list alone.** ❌ Never "no such folder", nor "none you opened": visits aren't counted on
  servers and phones, and most drives weren't asked.
- **A row goes by its exact path** (`listed`), the box by its text (`path`). A path's row belongs to the text AND the
  pane's folder: either changing takes the highlight until it's read again.
- **The current folder is looked into once at a time** (`lookHere`): a hung drive holds each look for 2 s.
- ❗ **A row on a server or a phone starts with its name** (`place-names.ts`), ❌ never `mtp://…/65537`.
- **A new list gets new row ids**, or a screen reader stays silent. The × sits beside the listbox, since an option can't
  hold a button.
- **A `<scheme>://` input never reaches the backend resolver**, which would call a working address invalid. All three
  resolving sites (jump, preview, clipboard prefill) call ONE classifier. ❗ `readSchemeInput` is safe from the preview;
  `actOnSchemeInput` is the jump's alone. ❗ The dialog closes BEFORE the sheet opens (`openSheet`), or the sheet sits
  under it. DETAILS § The scheme intercept.
- **Switch on the typed `kind`** (`directory` / `file` / `nearestAncestor` / `invalid`), never on `reason` or toast
  copy: that wording is user-facing only.
- **`file` selects, never opens**: navigate to the parent, then move the cursor onto the file.
- **Recents hold the RESOLVED target, written only by manual jumps in this dialog** (not `nav_to_path` MCP calls, not
  app-wide navigation), and only once the pane ACCEPTED the navigation: a refused one records nothing. The backend owns
  dedup, order, and the cap of 10; the `$state` mirror re-reads the authoritative list after each write rather than
  guessing the new order.
- **A digit is text**: the backend puts the recent with that number first, so `2024` stays a name.
- **Keep the `if (show && showGoToPathDialog) return` guard in `routes/(main)/+page.svelte`.** The native
  `Go to folder…` menu item carries ⌘G as an accelerator AND `command-registry` binds ⌘G, so both fire on macOS.
- **The ancestor toast's back hint is a live `nav.back` chip** (`ShortcutChip commandId`), and the line goes away when
  the command is unbound. Feature code never reads the binding as text (`cmdr/no-raw-shortcut-text`).
- A `crossedLink` hit earns the `info` line naming where it leads.

Architecture, navigation semantics, decisions, and the manual smoke checklist: `DETAILS.md`. Read it before any
non-trivial work here: editing, planning, reorganizing, or advising.
