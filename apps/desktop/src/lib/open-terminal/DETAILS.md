# Open terminal here: details

Depth behind `CLAUDE.md`. The launch table, the per-app recipes, why there's no window-vs-tab control, and what was
deferred are `crates/cmdr-file-tools/DETAILS.md` § "Open terminal here (`terminal/`)".

The whole feature sits behind the `openTerminalHere` capability (macOS and Windows), asked per surface: the palette
entry and the shortcut come from `hasCapability` in `commands/sources/file-list.ts`, the F9 slot from
`FunctionKeyBar.svelte`, the menu item from the Rust side, and the Settings Terminal card from
`settings/sections/NavigationAndFileOpsSection.svelte`, with `needsCapability` on the setting so search agrees. Each OS
brings its own table (bundle ids on macOS, four known executables on Windows), and Linux has no default terminal either,
so a Linux build would bring a third.

**Nothing here names an OS's terminal.** The backend's `defaultId` says which app the default launches (Terminal on
macOS, the first installed of Windows Terminal, PowerShell 7, Windows PowerShell, and Command Prompt on Windows). The
stored registry default `com.apple.Terminal` (`TERMINAL_APP_BUNDLE_ID`) means "the default" on both: Windows' backend
reads it that way, so resetting the setting to it after an app went missing is right everywhere.

## What "here" means

`resolveTerminalFolder` takes the pane's own path, its volume KIND, and the cursor row, and answers one folder or
`null`. In order:

1. A kind with no OS-visible paths (`mtp`, `adb`, `network`, `search-results`) ⇒ `null`. Nothing else is consulted.
2. A pane inside a routed container ⇒ the folder on disk that holds it: an archive's containing folder
   (`folderContainingArchive`), a restic repo's folder for its `Browse snapshots` view, and the working tree for a
   virtual `.git` portal path (only while `showVirtualGitPortal` is on; off, `.git/branches/` is a real folder). Nothing
   inside is on disk, and a shell handed such a path lands nowhere. When containers nest, the outermost wins (the
   shortest holding folder).
3. A folder under the cursor ⇒ that folder, unless it's itself a routed row (the `Browse snapshots` row, a portal
   category). It's what the user is pointing at, so it wins over the pane's own.
4. Everything else ⇒ the pane's own folder: a file under the cursor, the `..` row, and an empty listing with no cursor
   at all.

Two edges worth naming:

- **`..` resolves to the pane's own folder, not the parent.** Standing on `..` means "I'm looking at this folder", which
  is the reading `getPathToCopyUnderCursor` already takes. The parent would be a surprise.
- **An archive FILE under the cursor falls to rule 4.** A shell can't `cd` into a zip. The check is
  `pathCrossesArchiveBoundary(cursor.path)`, an extension-only test, so a real directory literally named `foo.zip` also
  lands on the pane's folder, consistent with how the pane treats Enter on that path, and the only wrong answer
  available is a folder one level up.

## Why enablement is a push, not a read

The native menu bar is built once in Rust and lives in the AppKit process-wide menu, so nothing there can ask the
frontend what the focused pane is sitting on. The shared per-pane gate
(`#lib/file-explorer/pane/volume/focused-pane-availability.svelte.ts`) holds this command's rule (`canOpenTerminalIn`
over the focused pane's VOLUME kind) beside the other place-gated commands, and pushes the whole unavailable set through
`set_commands_unavailable_here`, deduped on the last set sent, so switching tabs inside one volume costs nothing.

Rust stores the set in `MenuState.commands_unavailable_here` rather than only applying it, because every menu recompute
derives each item from all its stored inputs at once (`src-tauri/src/menu/DETAILS.md` § Dialog refusals). That is also
what restores it after a menu-bar rebuild: a language change throws every item away, and the frontend's
`menu-bar-rebuilt` handler calls `activate_window_menu('main')`, which recomputes them.

The pane context menu needs no channel: it's built per right-click, so `show_file_context_menu` carries the answer in
`PaneContextMenuFacts.canOpenTerminalHere`. The search-results snapshot pane and the Search dialog pass `false`, a
result set is not a folder, so "here" has nothing to mean there. Enabling it for a search result would be defensible
(each row has a real containing folder), but that's a different command shape than the pane-scoped one the spec took.

## The first-use picker

`decideFirstUsePick` (pure) is the whole decision:

| Situation                                           | Launches          | Persists | Hint | Flag spent |
| --------------------------------------------------- | ----------------- | -------- | ---- | ---------- |
| Hint already spent                                  | the stored choice | no       | no   | —          |
| App list came back empty (query timed out)          | the stored choice | no       | no   | no         |
| The default (`defaultId`) is the only one installed | the default       | no       | no   | **no**     |
| Exactly one terminal running, user hasn't chosen    | that one          | **yes**  | yes  | yes        |
| Two or more running, or none, or user already chose | the stored choice | no       | yes  | yes        |

The unspent flag in row three is the one that looks like a bug and isn't: the hint exists to advertise a setting that
only matters once a second terminal exists, so it waits for one.

Adoption is skipped when `storedChoice` isn't the registry default: the user has already answered this question in
Settings, and a running app is a weaker signal than a choice. On Windows it never happens: the backend reports every
`isRunning` as `false` (`crates/cmdr-file-tools/src/terminal/platform/windows.rs` says why), so the hint shows and the
default launches.

## The toasts

Both are persistent, and everything this action says goes out under the one toast id `open-terminal-here`, dismissed
first and re-added, so a second word retires the first rather than stacking. ❗ An id rather than a one-slot
`toastGroup`: a group already full of PERSISTENT toasts drops the INCOMING toast instead of evicting anything
(`ui/toast/toast-store.svelte.ts` `makeRoomForNewToast`, and `status-corner/CLAUDE.md` carries the same warning), so the
app-is-gone toast said nothing at all while the first-use hint was still up. The dismiss matters too: `addToast`'s own
same-id path swaps the content, `dismissal`, and `props` but keeps the first toast's width (`widthPx`). Both toasts
deep-link to the terminal-app row through `openSettingsToTerminalApp()` under the `'open-terminal-toast'` settings
surface.

`launchRefused` and `timedOut` become plain error toasts. `not_a_local_path` and Windows' `no_plain_path` (a folder
whose plain spelling would name a different folder, or runs past 259 characters) coming back from Rust reuse the same
`noPath` wording as the frontend gate's refusal: from the user's side it's the same sentence, and the only difference is
that Rust noticed the mount was gone and the gate hadn't.

## Testing

- `terminal-target.test.ts` and `first-use-pick.test.ts` are pure: no DOM, no IPC.
- `open-terminal-here.test.ts` mocks the IPC, the settings store, and the toast surface, and pins the side effects (what
  gets written, what gets said) rather than the launch itself.
- `test/e2e-playwright/open-terminal-here.spec.ts` pins the folder resolution end to end. The `playwright-e2e` build
  records the folder into `crate::open_mock` instead of launching, so a suite run leaves no terminal windows behind. It
  spends the hint flag in `beforeEach`: whether the hint would fire depends on which terminals happen to be installed on
  the machine running the suite. The whole `describe` carries a `test.skip(process.platform !== 'darwin', …)`, at the
  describe level so the `beforeEach` never runs either: the two commands aren't registered off macOS, and without the
  skip every dispatch on the Linux Docker lane sat until it timed out.
