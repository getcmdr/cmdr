# Shell open: details

Up: `CLAUDE.md`. Plan: `docs/specs/windows-port-plan.md` task 49.

## The flow

`Explorer verb / jump list / link / icon → Cmdr [--open <path> | --task <name> | --link <link> | --background] → setup →
shell_open::hand_off → handoff::hand_over → send → (running Cmdr) serve → handoff::take_launch → ack → dispatch`, which
goes to `reveal::delivery::take_requests` (paths), `ExecuteCommand` to the main window (tasks), `open_settings_link`
(links), or a raise (a plain launch).

- **A plain second launch raises the running Cmdr**, on both OSes, rebuilding a window that a background close sent away.
- **A second launch with `--background` changes nothing**: a Cmdr already runs, and nobody asked for a window. It exits
  quietly.
- **On Linux nothing sends a path or a task** (no file-manager verb, no launcher action). One made by hand raises the
  window.

Paths travel native (`C:\Users\x`, as Explorer gave them), so the door's `is_dir` and `plan_moves` read them as the OS
does; the door crosses each to app text (`C:/Users/x`) only when it moves the pane (`delivery::pane_text`).

With no Cmdr running, `send` finds no pipe, the process claims the instance lock, and `windows::start` opens the pipe,
then dispatches its own request as a cold launch: paths park in the reveal buffer (`park_requests`), a task parks in
`TASKS`, and both go out when the main window calls `drain_pending_reveals`
(`../commands/platform/pending_reveals.rs`, which runs the task first). A link parks behind its own door
(`settings_link/DETAILS.md` § "The flow"), on Linux too.

## A link on the command line

A page can put anything in a `cmdr://` link, and the OS hands it over as text:

- **Windows replaces `%1` in the registered command line as is.** A link holding `" --open "C:\x` ends the quoted argument
  and adds two of its own. So the line is always `--link "%1"`, flag first and link last, and `request_from_args` stops
  reading flags at `--link`: what follows, however many arguments the split made of it, is joined back into one text.
  `parse_settings_link` then sees all of it and refuses it, where its first piece alone would pass.
- **`--background` is read in `background/launch.rs`** from the same line, so `cmdr_cli::launch_mode` stops at the flag
  too. The F-key guard's flag only counts as the first argument, which is always ours.
- **On Linux a launcher passes `%u` as one argument**, with no shell between, and drops it when there's no link, so
  `--link` alone is a click on the icon.
- **An endless link is cut a little past the parser's limit** before it travels, so it fits a message and is still
  refused.
- **The flag is spelled in five places**, which tests hold together: `launch_mode::LINK_FLAG`, the NSIS hooks, the
  desktop entry (both `settings_link/claim_tests.rs`), the MSIX manifest, and its tool (`scripts/windows-package/`).

## What a restart keeps

Tauri restarts an app with the arguments it was started with, so a Cmdr that a link opened would open Settings again
after every Restart and update. `restart_args.rs` drops the launch's one-time request and keeps the rest.

- **Dropped**: `--link` and everything after it, `--open` and `--task` with their values, and `--background`.
- **Decision: `--background` goes too.** Why: Restart is a click in a window (the update toast, onboarding), so the
  person expects the window back. Kept, a Cmdr that started at login with no window would come back with none.
- **Decision: through Tauri's managed `Env`, ❌ not at each restart.** Why: every road reads its arguments there:
  `request_restart`, `process::restart` (also after the Linux updater), the macOS waiter, and the updater plugin, whose
  Windows arm appends them to the NSIS installer's command line after `/ARGS` (tauri 2.13.1, tauri-plugin-updater
  2.14.1, source read 2026-12-24). The plugin escapes them, but text a web page wrote has no business there at all.
- Tauri keeps an `Env` that's managed before it builds the app. That isn't documented, so a test builds a mock app and
  fails if it changes.
- Checked in the Linux E2E container: started by a link and restarted, Cmdr opened the link twice before, once now
  (2026-12-24).

## A running Cmdr older than the launch

The wire stays at version 1 as kinds are added. A Cmdr that doesn't know a kind can't decode the message, so it drops it
unacked and hangs up, which the sender reads as `Sent::Refused` (as opposed to nobody there). For a link it then asks for
the Settings task, which every Cmdr with a pipe knows, so the person lands in Settings: where a link that a build can't
place lands anyway. A Cmdr on its way out refuses both, and the launch becomes the next one. A new field is ignored by an
older Cmdr. On Linux the socket and links came together, so a Cmdr from before has no socket, and the launch meets the
instance lock as it did then (a line on stderr, a non-zero exit).

## Decision/Why: our own pipe, not `tauri-plugin-single-instance`

The instance lock (`crate::instance_lock`) already decides who the Cmdr is, per data dir, and refuses a second process
with an alert. A second launch has to hand its request over BEFORE that lock, and the plugin acts in its own `init`,
after Tauri builds the app and before our `setup`, with its own mutex name. Two "who's first" mechanisms could disagree
(a dev build, a worktree build, and the installed app each have their own data dir and must each answer only their own
launches). So the pipe's name is a hash of the data dir, the lock's own unit, and the hand-off sits right before the
lock. One more dependency avoided, too.

- A plain second launch (Start menu, a pinned button) raises the running Cmdr. The "Cmdr is already running" alert stays for a launch nobody answered (a Cmdr from an older build, or one stuck).
- `AllowSetForegroundWindow(server pid)`: Windows lets only the process the person just used take the foreground, so the
  sender passes that right on before it writes.
- The server checks `answering()` before the ack, so a launch during exit gets no ack and starts as a Cmdr of its own,
  meeting the lock's 5 s retry while the old one leaves.

## The Linux socket

`.instance.sock` in the data dir, beside `.instance.lock`, with the same message and ack as the pipe.

- **Decision: in the data dir, ❌ not `$XDG_RUNTIME_DIR`.** Why: the lock's unit is the data dir, so two processes that
  would fight over a lock always look for the same socket. The runtime dir is unset or different under `su`, a bare
  `ssh`, and some containers, and `/tmp`, its usual stand-in, is a place where another user can take the name first.
- **The length limit** (107 bytes of `sun_path`): both ends open the data dir and use
  `/proc/self/fd/<n>/.instance.sock`, which is short whatever the dir's depth. ❌ Never bind the plain path.
- **This user only**: mode 0600, plus a check of the peer's uid, which also covers the moment between `bind` and `chmod`.
- **A stale socket** (a crash, `kill -9`): connecting to it is refused, which reads as nobody there, so the launch takes
  the lock and replaces the file. Only the lock's holder ever replaces it. Something else by that name is left alone,
  with a log line, and later launches then meet the lock.
- **A home that can't hold a socket** (some network and FUSE filesystems): the same log line, the same fallback.
- A clean exit removes it while the lock is still held.

Run for real in the Linux E2E container (2026-12-24): a cold launch with a link, a plain second launch, one with a link,
a hostile argument line, `--background`, another user's connect (refused), a launch after `kill -9`, a second Cmdr on
another data dir, `gio open cmdr://…` through the installed desktop entry, and a quit.

## Raising the window on Linux

A desktop lets a window take the focus only on the strength of a token it gave to the process the person started:
`XDG_ACTIVATION_TOKEN` (Wayland's `xdg-activation-v1`) or `DESKTOP_STARTUP_ID` (X11). The second launch has the token and
the running Cmdr has the window, so the token travels in the message (`activationToken`), and `activation::pass_on` gives
it to GTK with `gtk_window_set_startup_id` before the raise. For a shown window GTK then sends `xdg_activation_v1_activate`
with the token under Wayland, and takes the click's time from it under X11 (GTK 3.24.41 source, `gtkwindow.c` and
`gdkwindow-wayland.c`, read 2026-12-23).

- **Seen on the wire**: with `XDG_ACTIVATION_TOKEN` set on the second launch, the running Cmdr sent
  `xdg_activation_v1.activate` with that token for its window (sway headless on Ubuntu 26.04, `WAYLAND_DEBUG=client`,
  2026-12-24). GNOME and KDE on a real desktop are still to try.
- **It's read from `/proc/self/environ`**: GTK unsets `DESKTOP_STARTUP_ID` when it opens the display, before `setup`.
- **What stays out of our hands**: with no token (a launch from a terminal, a launcher or browser that passes none) the
  compositor may only mark the window as wanting attention, and a tiling one may ignore activation altogether. The link
  still opens Settings; the window may stay behind.
- **A window a background close sent away is rebuilt without the token**: it doesn't exist yet when the token arrives.

## The Linux packages

`linux/cmdr.desktop.hbs` is the desktop entry of all three: `Exec=<binary> --link %u` and
`MimeType=x-scheme-handler/cmdr;`.

- **deb and rpm each name the template** in `tauri.linux.conf.json`. Without it a package gets Tauri's own, which has
  neither. A deb and an rpm bundled from this config both carried it, and `desktop-file-validate` accepts it
  (2026-12-24). **The AppImage has no setting**: Tauri builds it from the deb's data, the deb's template included
  (tauri-cli 2.13.1, `tauri-bundler`'s AppImage and Debian bundlers, source read 2026-12-23).
- **`StartupWMClass` is the binary's name alone**, what GTK reports as the window's class. It uses `{{exec}}`, which holds
  no arguments, so `Exec`'s flag can't leak into it.
- **The scheme works once the desktop's MIME cache knows the entry.** Installing a deb or an rpm refreshes it through
  the distro's own trigger on `/usr/share/applications`.
- **An AppImage claims nothing by itself**: it's a file, and its entry sits inside it. Links work after the person
  integrates it (AppImageLauncher, Gear Lever, or an entry of their own). ❌ Cmdr never writes a desktop file into
  someone's home to do it for them.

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

## The link scheme

The same hooks register `cmdr://` for this user: `HKCU\Software\Classes\cmdr`, with an empty `URL Protocol` value (its
presence is what makes the key a scheme) and `"<exe>" --link "%1"`. What a link does: `settings_link/CLAUDE.md`.

- Written on every install and update, so the newest install has the links. An update's uninstall pass (`/UPDATE`)
  leaves the key alone.
- **An uninstall removes it only while its command is still this install's**: another Cmdr may have taken the links
  since.
- Checked by compiling the hooks into a stand-in installer and running it: install, an update's uninstall pass, an
  uninstall, and an uninstall with another Cmdr's command in the key (makensis and Wine on Ubuntu 24.04, 2026-12-24).
- In the MSIX the manifest declares it (`apps/desktop/packaging/msix/DETAILS.md` § "The manifest, line by line").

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

Settings links, on an NSIS install, then on a Store install (a dev package doesn't claim them; there, run
`Cmdr.exe --link "cmdr://settings/indexing.askForEachDrive"` from the package's folder):

20. Win+R, `cmdr://settings/indexing/drive-indexing/indexing.askForEachDrive`: Settings opens at "Ask for each drive" and
    the row flashes. With Cmdr running (it comes to the front), with Cmdr closed, and with Cmdr in the background with no
    window.
21. The same link from a page in Edge, Chrome, and Firefox: the browser asks first and names Cmdr.
22. `cmdr://settings/a.b" --open "C:\Windows` from Win+R: no folder opens, and the log says a settings link was refused.
23. `cmdr://settings` and `cmdr://settings/no.such.setting`: Settings opens, with no row flashed.
24. Update over an install: links still work, before Cmdr is started again too. Uninstall: Win+R on a link finds no app.
25. A second launch with Cmdr in the background with no window, from the Start menu: the window comes back. The same for a
    jump list task.
