# Screen reader and contrast theme checklist (Windows, task 64)

David's hands-on pass on a real Windows desktop, after the code side of task 64 (2026-12-08). The findings feed task
55's checklist in `docs/specs/windows-port-plan.md`. Tick each line, or note what you heard or saw under it.

## What the code side already did

- **Contrast themes**: Chromium (so WebView2) paints every non-system background as `Canvas` and drops every
  `box-shadow`, which hid the cursor row, the marked-file bar, the active tab's band, the pane divider, the footer edge,
  status dots, a segmented control's chosen cell, and the current Settings section. Each now draws in the theme's own
  colors. How: `apps/desktop/src/DETAILS.md` § Contrast themes. Checked in Chromium's emulation only
  (`apps/website/e2e/demo.spec.ts`, "contrast theme"); never on a real contrast theme yet.
- **Screen readers**: the progress dialog's title is now a polite live region (each new phase and the done line are said
  once), and it says each quarter of the work once ("25% done"). Narrator and VoiceOver never said a progress bar's
  change unless it had focus. `apps/desktop/src/lib/file-operations/transfer/DETAILS.md` § What a screen reader hears.
  This helps VoiceOver and Orca too.
- **Audited and left as is**, since WebView2's UI Automation bridge maps each pattern: the file lists (`listbox` +
  `aria-multiselectable` + `aria-activedescendant` → UIA List / ListItem with SelectionItem, PositionInSet / SizeOfSet),
  dialogs (`ModalDialog`: `aria-modal`, labelled, described, focus trapped, Escape), Settings (`tree` of sections,
  labelled rows), the viewer (`role="document"`, labelled, a polite selection region), and toasts (polite, assertive for
  warnings). Whether each READER says them well is this pass.

## Setup

1. Windows 11, the signed nightly or a local `pnpm build`. Narrator (Ctrl+Win+Enter), NVDA (latest stable), and JAWS
   (the 40-minute demo mode is enough).
2. NVDA: Speech viewer on (Tools > Speech viewer), so you can copy what it said into the notes here.
3. Contrast themes: Settings > Accessibility > Contrast themes. Check at least Night sky (dark) and Desert (light);
   Aquatic and Dusk if time allows. Switch them with Cmdr running: the app should follow live (task 40).

## Screen readers (each of Narrator, NVDA, JAWS)

### Panes

1. [ ] Start Cmdr: the focused pane says its name and folder ("Left pane, Documents"), then the cursor row.
2. [ ] Arrow down: each row says its name, kind ("folder"), size, and date, then "3 of 12". No row says it twice.
3. [ ] Insert (mark): the row says "selected"; Insert again, "not selected". NVDA in particular: does every unmarked row
       say "not selected" while you arrow? If it's noisy, note it (that's NVDA's default for a multi-select list).
4. [ ] Tab to the other pane: the pane's name and folder, then its cursor row.
5. [ ] Enter a folder and Backspace out: the new folder is said, and the cursor row after it.
6. [ ] NVDA and JAWS: the list stays in focus (forms) mode, so letter keys jump to files instead of the reader's quick
       keys (h, b, …). If either drops into browse mode, write down when.
7. [ ] The tab bar: Ctrl+Tab says the new tab's folder.
8. [ ] The menu bar (task 63's): Alt or F10 says "File, menu"; arrows walk it as a menu; Escape returns to the pane.

### Dialogs

1. [ ] F5: the dialog's title is said ("Copy 3 files"), then the focused field. Tab cycles inside the dialog only.
2. [ ] Copy / Move / Compress: each says its name and "selected" or "pressed".
3. [ ] Escape closes it, and focus is back on the same row.
4. [ ] F8: the warning line is said with the title (no Recycle Bin, permanent delete).
5. [ ] F7 with a name that exists: the "already a folder by this name" line is said as you type.

### Operations in progress

1. [ ] Copy a big folder (a few GB) and keep the progress dialog up: you hear the phase change ("Scanning to copy…" to
       "Copying…"), then "25% done", "50% done", "75% done", then the done title or the dialog closing. Nothing else,
       and never per tick.
2. [ ] Pause: "Paused" is said. Resume: "Copying…".
3. [ ] Escape (cancel): the cancelling title is said.
4. [ ] F2 (Queue): the toast that it went to the background is said.
5. [ ] NVDA's progress-bar beeps: if they're too much with the milestones, note it (NVDA lets the user turn them off).

### Settings and the viewer

1. [ ] Ctrl+,: the search field is said, then each section in the tree as you arrow, with its level.
2. [ ] A switch says on/off; a dropdown says its value and opens with Alt+Down; a toggle group's chosen cell says so.
3. [ ] F3 on a text file: the viewer says "{file name}" as a document; arrows read lines; selecting text says what was
       selected.

## Contrast themes (each theme above)

1. [ ] The focused pane's cursor row: a 2px outline in the theme's selection color. The other pane's: a dashed outline
       in the text color.
2. [ ] Marked rows: a bar down the left edge in the text color, plus the slightly bolder name. Mark the cursor row too:
       is the bar still visible under the outline?
3. [ ] The active tab: a top band in the selection color (focused pane) or the text color (other pane).
4. [ ] The pane divider, the footer edge, and the disk usage bar on it (the used part in the selection color).
5. [ ] The volume chip's ▾ chevron, and the drive status button at the location bar's right end.
6. [ ] Focus rings on buttons, fields, checkboxes, switches, and radios.
7. [ ] F5: the chosen Copy / Move / Compress cell fills with the selection color, its text readable.
8. [ ] Settings: the current section fills with the selection color; switches, radios, sliders, and selects show their
       state.
9. [ ] Menus and the context menu: the hovered row fills with the selection color (task 63's styles).
10. [ ] Toasts: their frame and icon are visible; the level reads from the icon shape, not only its color.
11. [ ] Icons: the folder and file icons stay visible on the theme's background (Windows' own icons).
12. [ ] Anything that disappeared or carries meaning by color alone: note where.

## Known open items

- The browser demo's window buttons (minimize, maximize, close) vanish under a contrast theme: they're the demo's own
  stand-in title bar (`apps/desktop/src/lib/demo/title-bar.ts`), so the desktop app isn't affected.
- Status dots (connection, USB speed) take the text color, so their state now reads from their tooltip and the
  accessible name, not the color.
