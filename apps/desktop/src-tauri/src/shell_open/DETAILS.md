# Shell open (Windows): details

Up: `CLAUDE.md`. Plan: `docs/specs/windows-port-plan.md` task 49.

## The flow

`Explorer verb / jump list / Start menu → Cmdr.exe [--open <path> | --task <name>] → setup → shell_open::hand_off →
pipe::send → (running Cmdr) pipe::serve → answer → ack → windows::dispatch → reveal::delivery::take_requests` (paths),
`ExecuteCommand` to the main window (tasks), or a raise (a plain launch).

Paths travel native (`C:\Users\x`, as Explorer gave them), so the door's `is_dir` and `plan_moves` read them as the OS
does; the door crosses each to app text (`C:/Users/x`) only when it moves the pane (`delivery::pane_text`).

With no Cmdr running, `send` finds no pipe, the process claims the instance lock, and `windows::start` opens the pipe,
then dispatches its own request as a cold launch: paths park in the reveal buffer (`park_requests`), a task parks in
`TASKS`, and both go out when the main window calls `drain_pending_reveals`
(`../commands/platform/pending_reveals.rs`, which runs the task first).

## Decision/Why: our own pipe, not `tauri-plugin-single-instance`

The instance lock (`crate::instance_lock`) already decides who the Cmdr is, per data dir, and refuses a second process
with an alert. A second launch has to hand its request over BEFORE that lock, and the plugin acts in its own `init`,
after Tauri builds the app and before our `setup`, with its own mutex name. Two "who's first" mechanisms could disagree
(a dev build, a worktree build, and the installed app each have their own data dir and must each answer only their own
launches). So the pipe's name is a hash of the data dir, the lock's own unit, and the hand-off sits right before the
lock. One more dependency avoided, too.

- A plain second launch (Start menu, a pinned button) now raises the running Cmdr instead of showing "Cmdr is already
  running". The alert stays for a launch nobody answered (a Cmdr from an older build, or one stuck).
- `AllowSetForegroundWindow(server pid)`: Windows lets only the process the person just used take the foreground, so the
  sender passes that right on before it writes.
- The server checks `answering()` before the ack, so a launch during exit gets no ack and starts as a Cmdr of its own,
  meeting the lock's 5 s retry while the old one leaves.

## Decision/Why: what "Open in Cmdr" does

The same as macOS's Finder service (`reveal/DETAILS.md` § "Open in Cmdr"): the focused pane, each folder in a new tab, a
file's folder in a new tab with the file selected. Explorer starts one process per selected folder, so a multi-folder
pick arrives as several requests, each its own tab, in arrival order (`DELIVERY_TURN`). A jump list's recent path takes
the same road, so a click there never overwrites the tab someone was in.

## The Explorer verb

`../../windows/installer-hooks.nsh`, wired by `tauri.windows.conf.json`'s `installerHooks`:

- Three per-user keys under `HKCU\Software\Classes`: `Directory\shell`, `Directory\Background\shell`, and `Drive\shell`,
  each `Cmdr.OpenInCmdr` with the label "Open in Cmdr", the exe's icon, and `"<exe>" --open "%V"`.
- Written on every install and update (`NSIS_HOOK_POSTINSTALL`), removed on uninstall (`NSIS_HOOK_PREUNINSTALL`), but
  not on an update's uninstall pass (`/UPDATE`), which reinstalls right after. Each write ends in `SHChangeNotify
  (SHCNE_ASSOCCHANGED)`.
- **Windows 11 shows them under "Show more options"** (the classic menu, or Shift+F10). The top-level menu takes only an
  `IExplorerCommand` COM handler registered by a packaged app (or a sparse package), which a registry verb can't be.
- The label is English in the registry. A localized one needs `MUIVerb` pointing at a string resource in the exe.

## The MSIX

A registry verb can't come from a package: it ships no registry keys (`../../../packaging/msix/CLAUDE.md`), and a packaged
app's own writes to `HKCU\Software\Classes` stay in its private hive, where Explorer never looks. So the Store build has a
COM handler in a DLL, declared in the manifest: `crates/cmdr-explorer-command/`. It sits in Windows 11's top-level menu,
reads in the person's Windows language, and starts one `Cmdr.exe` for the whole selection. The jump list works the same in
the package (it belongs to the package's AppUserModelID).

The NSIS install could have the same entry from the same DLL. It needs a sparse package that gives the install an identity,
and Windows only registers a signed one, so that waits for the signing certificate (#1800).

## The jump list

- **Recent paths** come from the Go to path dialog's recents (`go_to_path::history::RECENT_PATHS`), the backend's one
  list of places, newest first, at most 10. A path a shell link can't name (a server reached by the app's own backend,
  a phone, a name the plain Win32 form would misread) is left out. Refreshed at startup (after the list loads), on each
  add, remove, and clear, and on a language change (`menu::rebuild_menu_bar`).
- **Tasks**: "Go to latest download" (`downloads.goToLatest`) and "Settings" (`app.settings`), sent as `ExecuteCommand`
  to the main window after a raise. Cmdr has no "new window" to offer. Labels are the menu's own keys
  (`menu.go.goToLatestDownload`, `menu.app.settings`); the category title is `menu.jumpList.recentPaths`.
- No `SetAppID`: the list follows the process's AppUserModelID, which is what its taskbar button groups under (the NSIS
  shortcut's, or the package's).
- A removed item (the person's "Remove from this list") is honored by leaving it out (`without_removed`); Cmdr's own
  recents keep it. With "Show recently opened items" off, Windows refuses the category and the tasks still go up.
- Each refresh runs on a fresh thread in its own STA (`platform::apartment::in_apartment`), one at a time.
- **"Delete all Cmdr data" clears it** (`clear_jump_list`, from `data_wipe`'s `WipeHost`): `DeleteList` for the
  process's own AppUserModelID, waited on for up to 5 s since the app quits right after. It sets `cleared` under the
  refresh turn first, so a refresh queued behind it or started later draws nothing: the recents are still in memory
  until the quit.

## Windows checklist (unverified until run on a real desktop)

On an NSIS install (Windows 10 and 11):

1. Right-click a folder, a drive (`C:`), and an empty spot inside a folder: "Open in Cmdr" is there (Windows 11: under
   "Show more options"), with Cmdr's icon. Each opens that folder in a new tab in the focused pane of the running Cmdr,
   and the window comes to the front (not only a flashing taskbar button).
2. Same with Cmdr not running: Cmdr starts and lands on the folder once the window shows.
3. A folder whose name has spaces and non-ASCII letters, a drive root, a mapped drive, and a `\\server\share` folder.
4. Select three folders, "Open in Cmdr": three new tabs. At the tab limit, the rest are dropped with the toast.
5. Start Cmdr from the Start menu while it runs: the window comes forward, no "already running" alert.
6. Restart Cmdr (Settings or an update): the new one comes up, not a hand-off to the old one.
7. Uninstall: the three verbs are gone. Update over an install: they stay.
8. Use Go to path for a few folders, then right-click the taskbar button: "Recent paths" lists them (newest first,
   tooltips with the full path), plus "Go to latest download" and "Settings". Each opens or runs in the running Cmdr,
   and from a pinned button with Cmdr closed.
9. Remove one recent from the jump list: it stays gone after the next Go to path jump, and the rest still show.
10. Switch Cmdr's language: the jump list's heading and tasks follow.
11. The MSIX dev package: the jump list shows and works.
12. With recent paths in the jump list, run Settings › Updates & privacy › "Delete all Cmdr data", then quit: the
    taskbar button's jump list (pinned, with Cmdr closed) shows no recent paths and no tasks.

On the MSIX dev package (`../../../packaging/msix/DETAILS.md` § The two identities; restart Explorer once if the item is
missing right after registering):

13. Windows 11, right-click a folder: "Open in Cmdr" is in the first menu, with Cmdr's icon, in Windows' language. The menu
    opens as fast as before. The same on an empty spot in a folder, and on a drive (Windows 11 22H2 and later).
14. Each opens that folder in a new tab and brings Cmdr forward, with Cmdr running and not. Settings › Updates reads the same as in a Cmdr started from the Start menu (so the handler's Cmdr has the package's identity).
15. Steps 3 and 4 above, from the new item. The tabs come in the selection's order.
16. Select 200 folders and right-click: the menu opens as fast as for one.
17. A minute or so after the last click, Task Manager's Details has no `dllhost.exe` whose command line names the class id
    `2A727818-…`. The package then uninstalls and updates with no "in use" message, and the item is gone after.
18. Windows 10: the item is in the ordinary menu on a folder and a folder's background, not on a drive.
19. An empty spot in This PC and in Home (Quick access): if the item is there, a click brings Cmdr forward on whatever it
    showed.
