# Native-feel checklist for Windows (draft)

Task 66 of `docs/specs/windows-port-plan.md`: what a Windows user expects from a Windows app, so task 55's QA pass has
something to check against. David owns this list and walks it; an agent drafted it on 2026-12-08 from the plan's done
tasks, the default keymap (`apps/desktop/src/lib/commands/__snapshots__/default-keymap.windows.txt`), and Windows' own
apps. Reference apps: File Explorer, Settings, and Notepad on Windows 11 (Windows 10 where it differs). Reference
guidance: the sources in `platform-conventions.md`, plus Microsoft's keyboard-accessibility and Fluent typography pages
(not re-read for this draft, so the Microsoft-side claims below are from memory until someone confirms them).

Each line: the expectation, how to test it, and a status.

- **Built** means a done task covers it in code; most of it hasn't run on a signed-in Windows desktop yet, so walking
  the line is still the check.
- **Missing** means nothing in the tree does it yet (a task or an issue may own it).
- **Unknown** means the draft couldn't tell from code and docs.

How to walk it: a Windows 11 machine at 100 % and 150 % scale, light and dark, one session with a contrast theme on.
Compare each line side by side with the reference app named in it; take a screenshot pair for anything that looks off.

## Keyboard

- **A lone Alt tap focuses the menu bar, and a second tap or Esc gives focus back.** Test: tap Alt in the main window,
  then arrow across the titles; Esc twice returns focus to the pane it came from. Compare Notepad. Built (task 63);
  real-machine check open (task 55's menu entry).
- **F10 does the same as Alt.** Test: press F10 in the main window and in the viewer. Built (task 63).
- **Access keys: Alt+F opens File, underlines show only after keyboard use.** Test: press Alt, see underlined letters on
  the titles; Alt+F, then a row's letter runs it. Turn on Settings > Accessibility > Keyboard > "Underline access keys"
  and the underlines show at rest. Built (task 63, `accessKeys` = `underlinesAfterKeyboardUse`).
- **Access keys in dialogs**: Alt+letter presses a labeled button or option; Cancel has none (Esc is its key). Test:
  open the Copy dialog and Multi-rename, press Alt, check the letters and that Cancel has none. Built (task 61, for
  dialogs that carry them); Unknown for every other dialog.
- **Alt+Space opens the window's system menu** (Restore, Move, Size, Minimize, Maximize, Close). Test: press Alt+Space
  in each window. Built (native decorations); listed as a check in task 55.
- **Alt+F4 closes the window**, and on the main window goes through the quit prompt when work is running. Test: start a
  long copy, press Alt+F4. Built; check open in task 55.
- **Ctrl+Tab and Ctrl+Shift+Tab switch tabs**, as in Explorer's tabs. Test: open three tabs, cycle both ways. Built
  (keymap: `tab.next`, `tab.prev`). Inside a dialog with tabs (Settings), Ctrl+Tab should switch its pages: Unknown.
- **Ctrl+T and Ctrl+W open and close a tab.** Test: as in Explorer. Built (keymap).
- **F2 renames the item under the cursor**, selecting the name without the extension. Test: F2 on `report.pdf`, check
  only `report` is selected, Enter commits, Esc cancels. Built (keymap `file.rename`); the selection range: Unknown.
- **Shift+F10 and the Menu key open the context menu for the cursor item, at the item** (not at the mouse). Test: put
  the cursor on a row with the mouse elsewhere, press each key. Built (keymap `file.contextMenu`, in-page menus from
  task 63); where the menu appears: Unknown.
- **Delete moves to the Recycle Bin, Shift+Delete deletes permanently after a confirm.** Test: both on a scratch file,
  then check the Recycle Bin. Built (keymap, task 36).
- **Ctrl+C, Ctrl+X, Ctrl+V copy, cut, and paste files**, and paste in Explorer after a Ctrl+C in Cmdr (and back). Test:
  copy a file in Cmdr, paste in Explorer. Missing: the file clipboard on Windows is task 42 (only plain text is done).
- **Ctrl+Z undoes the last file operation**, as in Explorer. Test: delete a file, press Ctrl+Z in the pane. Missing:
  `edit.undoTrash` has no default key on Windows (a decision for David: Explorer binds Ctrl+Z, text fields need it too).
- **Ctrl+A selects all, Ctrl+click and Shift+click extend the selection.** Test: in a pane. Built for Ctrl+A (keymap);
  mouse selection modifiers: Unknown.
- **Alt+Left, Alt+Right, Alt+Up go back, forward, and up; Backspace goes up.** Test: navigate three folders deep. Built
  (keymap). Note: Explorer's Backspace goes BACK, Cmdr's goes up (Total Commander's habit); David's call whether that
  stays.
- **Ctrl+N opens a new window, Ctrl+Shift+N makes a new folder** (Explorer). Test: press both in a pane. Missing:
  neither is bound in a pane (F7 makes a folder, the two-pane convention). A decision for David.
- **Alt+Enter shows an item's properties** (Explorer). Test: Alt+Enter on a file. Missing: no pane binding (Get info has
  none on Windows). A decision for David.
- **F5 refreshes in Explorer, but copies in Cmdr.** Not a defect (two-pane convention), but expect users to hit it.
  Ctrl+R refreshes (keymap). Decide whether the Windows onboarding or the first F5 says so.
- **F11 toggles full screen, Esc leaves it.** Built (keymap); check open in task 55.
- **Ctrl+L, Alt+D, or F4 focus the address bar** (Explorer). Test: each in a pane. Missing as Explorer's keys: Go to
  path is Ctrl+G; F4 is Edit. A decision for David.
- **Ctrl+F focuses search.** Built (keymap `search.open`).
- **Ctrl+, opens settings.** Not a Windows convention (Windows apps use a menu item or a gear), harmless. Built.
- **Ctrl++ / Ctrl+- / Ctrl+0 zoom.** Built (keymap). Ctrl+mouse wheel changing the view size, as Explorer does: Unknown.
- **Tab and Shift+Tab move focus through every control in a visible order, with a focus rectangle each time.** Test: Tab
  through Settings and the Copy dialog. Built (focus visuals, task 60); order: Unknown per dialog.
- **WebView2's own browser keys do nothing** (F5 reload, Ctrl+P print, Ctrl+Shift+P, Ctrl+J). Test: each key in Settings
  and the viewer. Built (task 67); check open in task 55.
- **AltGr on German and Hungarian layouts types characters and never fires a Ctrl+Alt command.** Test: type `@` and `{`
  in a rename field on a Hungarian layout. Check open in task 55.

## Mouse

- **Double-click opens a file or folder**, at the OS's double-click speed. Test: change the speed in Mouse settings, try
  slow and fast. Built (`row-activation.ts` acts on the browser's `dblclick`, which follows the OS setting).
- **Right-click opens a context menu with Windows' look and Open with.** Test: right-click a file, compare Explorer's
  menu (Windows 11 style). Built (task 63's in-page menus); Open with arm: task 44.
- **Right-click on empty space in a pane opens the background menu** (New, Paste, Refresh in Explorer). Test:
  right-click below the last row. Unknown.
- **Middle-click on a tab closes it.** Test: as in Explorer or a browser. Built (`TabBar.svelte`).
- **Middle-click on a folder opens it in a new tab** (Explorer on Windows 11). Test: middle-click a folder row. Unknown.
- **Click-to-rename**: a slow second click on a selected name starts a rename, as in Explorer. Test: click, wait, click.
  Built (`rename/rename-activation.ts`); timing against Explorer's: Unknown.
- **Drag defaults match Explorer**: same drive moves, another drive copies, Ctrl forces copy, Shift forces move, Alt
  makes a shortcut. Test: drag between panes on `C:` and to `D:`, with and without each key; drag out to Explorer and in
  from Explorer. Built for drag out (Explorer's own data object, task 42b) and drop in (Copy at most, by design); inside
  Cmdr the modifiers follow Finder's (Alt copies), so Ctrl-to-copy and Alt-for-shortcut: Missing.
- **Right-drag asks Copy here, Move here, Create shortcut here** on drop. Test: right-button drag from Explorer into a
  pane and inside Cmdr. Missing (no right-button drag handling found).
- **Hover shows tooltips after the OS delay, not instantly.** Test: hover a toolbar button. Unknown.
- **Mouse back and forward buttons (XButton1, XButton2) go back and forward.** Test: a five-button mouse. Unknown.

## Window

- **Hovering Maximize shows snap layouts (Windows 11), and Win+arrows snap the window.** Test: hover the maximize
  button, pick a layout; Win+Left, Win+Up. Built in principle (native decorations, decided); Unknown until seen.
- **Double-clicking the title bar maximizes and restores.** Test: on the main window, Settings, and the viewer. Built in
  principle (native decorations); Unknown until seen.
- **Minimize, Maximize, Close at the top right, in Windows' style, with Windows' tooltips in the UI language.** Test: in
  each window, and in a translated UI. Built (native decorations).
- **The title bar goes dark in dark mode.** Test: switch Windows to dark, look at every window's title bar. Missing
  (task 65).
- **Mica or another system backdrop on Windows 11.** Test: compare Settings' backdrop. Missing (task 65); a
  nice-to-have.
- **The window restores where it was**, on the same monitor, and never opens off-screen after a monitor is unplugged.
  Test: move to a second monitor, quit, unplug, relaunch. Unknown.
- **Per-monitor DPI**: dragging a window from a 100 % to a 150 % monitor resizes text crisply. Test: two monitors with
  different scales. Unknown.
- **Secondary windows (Settings, viewer, Keyboard shortcuts) show on the taskbar or not, as Windows apps do** (a dialog
  doesn't; a document window like the viewer does). Test: open each, look at the taskbar. Unknown.

## Text and look

- **Segoe UI Variable at Windows' type ramp** (Caption 12, Body 14, Body large 18, Subtitle 20). Test: compare a
  dialog's body text with Settings'. Built (task 62), awaiting David's design review; that WebView2 resolves the font:
  Unknown.
- **Controls look like Fluent 2** (buttons, toggles, checkboxes, text fields, dropdowns, scrollbars), in light, dark,
  and the system accent color. Test: Debug > Components next to Windows Settings. Built (task 60), awaiting David's
  review.
- **The accent color follows Windows' and changes live.** Test: Settings > Personalization > Colors, change the accent
  with Cmdr open. Built (task 40); unverified live.
- **Focus rectangles**: a visible focus ring on every focusable control when using the keyboard, none after a mouse
  click. Test: Tab through a dialog, then click a button. Built (task 60).
- **Text scaling** (Accessibility > Text size) grows Cmdr's text. Test: 150 % text size. Built (task 40, WebView2 zooms
  the whole page; David's call whether that's right).
- **Contrast themes**: every control, the pane rows, the cursor, the selection, and the menus stay visible, using the
  theme's colors. Test: Settings > Accessibility > Contrast themes > Desert and Night sky. Built (tasks 40, 60, 63,
  `forced-colors`); David runs this part himself (task 64).
- **Animation effects off** stops Cmdr's animations. Test: Accessibility > Visual effects > Animation effects off. Built
  (task 62, via `prefers-reduced-motion`); unverified.
- **Transparency effects off** makes frosted surfaces opaque. Test: Personalization > Colors > Transparency effects off.
  Built (task 40).

## Words

- **Windows words throughout**: Recycle Bin, File Explorer, Settings, This PC, Exit, Properties. Test: walk the menus
  and the delete flow in English. Built (tasks 27, 28).
- **Menu titles in the user's language use Windows' words** (German Datei and Ansicht, never Ablage and Darstellung).
  Test: switch Cmdr to German and Dutch, read the bar. Built (#1638).
- **Paths read with backslashes and drive letters** (`C:\Users\…`) wherever a path is shown or copied. Test: the
  breadcrumb at `C:\`, Copy path, the Copy dialog. Built (task 34); the root breadcrumb is open in task 55.

## Screen readers

- **Narrator, NVDA, and JAWS name every control, row, and menu**, and announce the pane, the cursor row, and selection
  changes. Test: Narrator (Win+Ctrl+Enter), Tab and arrow through the main window, the Copy dialog, Settings, and the
  menus. Missing as a pass (task 64); the ARIA groundwork is built for VoiceOver.

## Dialogs

- **Buttons right-aligned, the affirmative first** (OK, then Cancel). Test: the Copy, Delete, and quit dialogs. Built
  (task 61, `dialogButtonOrder` = `affirmativeFirst`).
- **Enter presses the focused button, else the default; Esc cancels.** Test: Tab to Cancel, press Enter: it cancels.
  Built (task 61, `enterActivates` = `focusedButton`).
- **A dialog is modal to its window and centered on it**, and Alt+Tab shows the app once. Test: open the Copy dialog,
  Alt+Tab away and back. Unknown.
- **File pickers are Windows' own** (the Explorer-style Open and Save dialogs). Test: any "Choose folder" button in
  Settings. Missing (task 65); `rfd` may already draw the native one: Unknown.

## Notifications

- **Long operations finishing in the background raise a Windows toast with Cmdr's name and icon**, and clicking it
  brings Cmdr forward. Test: start a long copy, switch away, wait. Missing (task 65, needs the app identity from task
  52).
- **In-app toasts don't steal focus** and can be reached with the keyboard. Test: trigger a toast while typing in a
  rename. Unknown.

## Taskbar

- **Taskbar progress on long operations**: green while running, yellow when paused, red on failure, cleared at the end.
  Test: task 55's taskbar-progress list. Built (task 49).
- **Jump list of recent folders** on right-clicking the taskbar button. Test: right-click Cmdr's taskbar button. Missing
  (task 49's left part).
- **Pinning to the taskbar keeps Cmdr's icon and name**, and a second launch focuses the running window. Test: pin,
  quit, launch from the pin twice. Unknown.
- **"Open in Cmdr" in Explorer's context menu.** Test: right-click a folder in Explorer. Missing (task 49's left part).
