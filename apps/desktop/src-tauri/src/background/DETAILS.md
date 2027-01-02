# Background mode: details

Issue: getcmdr/cmdr#1991, part of agent access (#1213, `docs/specs/agent-access-plan.md`). Design: the approved
recommendation comment on #1991 (David, 2026-12-19). Measured basis: `docs/notes/agent-access/no-window-cost.md`.

## The close, step by step

1. `CloseRequested` on `main` reaches `app_lifecycle::on_window_event`, which asks `on_main_close_requested` BEFORE the
   quit gate. Off: `false`, and the gate handles the close as it always did (quit). On, while the gate asks about a quit:
   the window stays and shows the question again. `go_windowless` checks that too, for a close already on its way (the
   first-close sheet's answer or its timer), since the countdown would stop the work with no window to say so.
2. On, first time: `background-close-asked` goes to the main window (`lib/background/`), and a 2 s timer closes the
   window anyway unless `background_close_sheet_shown` arrives. The answer (`background_close_sheet_answered`) either
   goes on with the close or quits through the gate.
3. On, later times (the flag is spent): straight to `go_windowless`.
4. `go_windowless` sets `WINDOWLESS` (in `main_window_visibility.rs`), closes every child window through
   `child_window_lifecycle::close` (settings, viewers, the queue: the same windows a quit used to take), and destroys
   `main` from `run_on_main_thread`, off the close event's own stack.
5. `Destroyed` on `main` reaches `on_main_destroyed`, which, only while `WINDOWLESS`, ends every pane listing
   (`Listings::end_all`, reads in flight cancelled first), forgets the frontend in `SoftDialogTracker` (open dialogs and
   the registered latch, so a question answers `noWindow` at once), clears the archive-password prompt, runs the
   `forget_window` that `app_lifecycle` passes in (drops open questions, re-parks reveals, stops live searches), stops
   "Tell me about this" cards, reports the window hidden (`main_window_visibility`), and takes Cmdr out of the Dock. The
   services stay. `../app_lifecycle_test.rs` holds the order and the thread.
6. Tauri then raises `ExitRequested { code: None }` (no windows left); `keeps_process` refuses it.

## Coming back

- `open_main_window` rebuilds from `tauri.conf.json` (`WebviewWindowBuilder::from_config`), reruns setup's per-window
  steps (`window_state::track` then `restore`, `main_window_show::arm_fallback`, the OS title, the macOS Services
  responder, Linux's native title bar), puts Cmdr back in the Dock, and shows and focuses the window at once.
- Entry points: the menu bar item's rows, a Dock tile click (`RunEvent::Reopen` with no visible window), the Dock menu's
  Open Cmdr, and an arriving reveal (`reveal::delivery::take_requests`, which parks the reveal until the rebuilt
  frontend drains it), and a settings link (`settings_link`, parked the same way).
- `when_frontend_ready` runs a row's action at once when a ready window exists, else parks it in `PENDING` and opens the
  window; `background_main_ready` (called from `window-services.ts` after the `execute-command` listener and the reveal
  drain) clears `WINDOWLESS` and runs what was parked. Actions: show, a registry command (`queue.show`, `search.open`,
  `app.settings`, down the Dock's road), or quit. A parked quit waits `WINDOW_TO_ASK_IN` (5 s) at most: then the gate asks
  without a window, or one that can't be built would swallow every quit. `background_main_ready` shows a question that's
  already pending, with the time left.

## Decisions

- **Decision: destroy, not hide.** Why: hiding keeps WebContent's 262–324 MB and its timers; destroying frees it within
  five seconds and the rebuild takes about 1.5 s (`no-window-cost.md`).
- **Decision: background mode answers the close before the quit gate.** Why: the gate is about quitting, and this close
  isn't one. Quitting stays one path (`app_lifecycle::quit_through_gate`, which `init` takes as an argument), shared by
  the close button with the mode off, the item's Quit, the first-close note's Quit, and `quit_app`.
- **Decision: the item's Quit opens the window first when the gate would hold.** Why: a held quit with no window has
  nowhere to show its question, and the gate's 15 s countdown would quit unasked. `quit::would_hold` asks the same
  `blocks_quit` the gate does.
- **Decision: tools gate on `WINDOWLESS`, not on "is there a main window".** Why: a rebuilt window exists ~1.5 s before
  it can hear anything, and test apps have no window at all; the flag is set only by a background close.
- **Decision: child windows close with the main one.** Why: closing the window is what a person did; a viewer or
  Settings left floating with no main window to return to reads as a bug. They're the same windows a quit used to take.
- **Decision: Cmdr leaves the Dock with no window** (`ActivationPolicy::Accessory`; David's option (a)). A pinned tile
  stays, and its click arrives as `Reopen`. An E2E run keeps `Prohibited`.
- **Decision: the item's icon is a template image** of the mark's silhouette (`brand/logos/cmdr-menu-bar.svg`,
  rendered by `scripts/regenerate-icons.sh` to `icons/tray/menu-bar.png`, 36 px tall = 18 pt on Retina). Windows and
  Linux show the app's colored icon, their trays' convention.
- **Decision: no new crate for the login item.** `SMAppService` is called by message with `ServiceManagement`
  linked by hand: adding `objc2-service-management` re-resolved the lockfile and moved a dozen unrelated crates'
  `windows-sys` and `syn` (tried 2026-12-19).

## The menu bar item

- Rows and their order are the approved design (`tray.rs` module docs). The transfer rows fold the same facts
  `shell_progress` gets (`host_wiring::operations` feeds both), and a worker thread redraws at most once a second, woken only
  when the rows change. A redraw that keeps the menu's shape retitles the live items, so an open menu updates in place.
- The agent rows and the attention dot are #1994's: they go between the transfers and Open Cmdr, and the dot is a
  second template image swapped in with `set_icon_with_as_template`.
- The Quit row shows a key only where `app.quit` has one, macOS's ⌘Q (`cmdr_menu::bar::TRAY_QUIT_ACCELERATOR`, held to
  the registry's default keys in `crates/cmdr-menu/src/bar_parity_test.rs`).
- Tauri delivers a tray menu's clicks to the app-wide menu handler too; `menu_handlers::handle_menu_event` drops every
  `cmdr-background.` id.

## Start at login

- macOS: `SMAppService.mainAppService` register and unregister; the row reads `status` on every mount. A login launch
  is told apart by the open-application Apple event's `keyAELaunchedAsLogInItem` (`launch.rs`).
- Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Cmdr`, `"<exe>" --background`.
- Linux: `$XDG_CONFIG_HOME/autostart/com.veszelovszki.cmdr.desktop`, `Exec="<exe or $APPIMAGE>" --background`.
- `--background` (`cmdr_cli::launch_mode::BACKGROUND_ARG`, shared with `cmdr`) on any OS asks for a windowless launch.
  Turning the mode off unregisters the login item. When it's honored: § "A launch with no window".

## A close that keeps Cmdr running

`go_windowless` puts the menu bar item up (`item_after_close`) in the same main-thread step that destroys the window,
the mode on or off: a Cmdr that stays alive with no window must never run invisibly, and the item is how the person
sees and quits it. Agents stored on with the mode off is the case this covers; the item goes again once the window is
back and the mode is off (`main_ready`).

## A launch with no window

`launch::starts_windowless` decides, from what the launch asked for, the mode, and whether the MCP server starts this
launch (`BackgroundSettings::agents_on`, the rule `settings::agent_access::agents_enabled` starts the socket by):

- `--background` with the mode on: windowless (the Windows and Linux login entries, and `cmdr mcp` with the mode on).
- `--background` with the mode off and agents on: windowless. This is `cmdr mcp` waking a Cmdr nobody ran (#1992).
- `--background` with the mode off and agents off: the window opens. Nothing could use a windowless Cmdr (the socket
  never comes up and `cmdr mcp` answers `notAcceptingAgents`), and agent access off means no background process
  (`docs/specs/agent-access-plan.md` § Running and installing).
- A macOS login launch: windowless only with the mode on, so a Cmdr added to Login Items by hand still opens its window.

A windowless launch takes Cmdr out of the Dock before the destroy (no tile flashes up), then destroys the window the
config built hidden, before the frontend could show it, so no window flashes either. The menu bar item shows whenever
there's no window (`shows_item`), the mode on or off.

- **Decision: an agent's wake with the mode off still comes up windowless, and keeps running until Quit.** Why: a
  window popping up because an agent connected is the flash `cmdr` exists to avoid, and agents start `cmdr mcp` per
  session, so quitting when the last one disconnects would cold-start Cmdr again and again (about 2 s each). Quitting
  on disconnect would also be a second exit path, which #1991 rules out: the menu bar item says Cmdr runs and offers
  Quit through the gate. Once the person opens the window, the mode's rules apply again: with it off the item goes,
  and closing the window quits as it always did.
- **Decision: the close path counts only a STORED `agents.enabled: true`** (`agents_stored_on`; the old
  `developer.mcpEnabled: true` carries over), never the debug default and never `CMDR_MCP_ENABLED`. Why: debug builds
  default the switch on and the E2E harness forces it by environment; counting either would change every `pnpm dev`
  window close and every E2E spec that closes the main window. The windowless-launch rule above reads the effective
  value instead: a wake needs the socket to come up, whatever put it there. Agents stored on keep Cmdr running with the
  mode off and spend the first-close notice like the mode does (`closes_to_background`).
- **Decision: "agents reach this launch", not "an agent is connected", gates the mode-off case.** Why: at setup no agent has
  connected yet; the MCP server starting this launch is what makes the wake useful.
- **A Cmdr that's already running never sees the argument.** `cmdr mcp` connects to its socket, or, with the socket
  down, finds its executable running and answers `notAcceptingAgents` without starting anything
  (`crates/cmdr-cli/DETAILS.md` § Reaching Cmdr). So no second instance and no focus change.
- **Gotcha: `open -g -a` aimed at a running windowless Cmdr opens its window** (unfocused: it arrives as `Reopen`, the
  Dock click's road), and the arguments are dropped. Only a race reaches it: two `cmdr mcp` cold-starting together can
  both pass the running check before either Cmdr exists. (Verified on a dev build in a hand-made bundle, macOS 27.2,
  2026-12-19.)

Verified end to end on that build (2026-12-19): with the mode off and the MCP server on, `cmdr mcp` cold-started Cmdr
windowless (Accessory, not frontmost, menu bar item up) and answered `tools/list` (75 tools) in about 0.5 s; a `Reopen`
rebuilt the window, the item went down, and closing the window quit. With the mode on, the item stayed and the close
went windowless. With both off, the window opened unfocused and `cmdr mcp` answered `notAcceptingAgents` after its
20 s wait. The menu bar item's own rows weren't clicked (a menu bar manager hid the item); its Open Cmdr row takes
the same `when_frontend_ready(Show)` as `Reopen`.

## No tray library on Linux

The system brings `libayatana-appindicator3.so.1` (or `libappindicator3.so.1`); our packages only recommend it.
`libappindicator-sys` loads it on first use and panics when it can't, on the main thread. So `platform::tray_available()` asks
first, once per run, and without one:

- No tray icon, and one warning in the log.
- Closing the window goes to the quit gate, with the mode or agents on or not.
- A `--background` launch (login, `cmdr mcp`) opens the window.
- `cmdr://state` says `backgroundMode: off`. Settings still shows the switch, which then changes nothing.

It loads the library with every symbol bound. Decision/Why: the AppImage brings its own GLib and GTK, and a newer
distro's tray library can want symbols they lack. Bound lazily, as the crate does, the first missing one ends the
process; bound now, the load fails and Cmdr goes without. The crate's fallback to an unversioned `.so`, meant for old
Tauri AppImages, never runs: the probe asks only for the `.so.1` names, which the crate tries first.

Verified with an arm64 AppImage under Xvfb on Ubuntu 26.04 (2027-01-02): with the library, the item went up from the
system's copy and a close kept the process; without it, and with only a junk unversioned `.so`, the window opened, one line
was logged, and a close quit. ❗ An AppImage never sees `--background`: its AppRun starts `Cmdr --link <arguments>`, the
desktop entry's `Exec`, and nothing after `--link` counts (#286). The bare binary showed the windowless launch both ways.

## Idle cost with no window

Measured on this build (debug dev build, system allocator, indexing off, macOS 27.2.1, M3 Max, other agents building in
parallel; `cpu_diagnostics` mark/sinceMark and `footprint`, 2026-12-19). Debug numbers, as in the spike: a release build
reads lower on the Rust side, and its WebContent is what the destroy frees.

- **CPU: 0.095% of one core** over 180 s after the first close, nearly all `tokio-rt-worker` (0.092%), the main thread
  0.001%. Over 120 s right after a 200,000-file copy finished windowless: 0.27% (live threads 0.08%, the rest threads
  that exited during the copy's cleanup).
- **Memory: Cmdr 136 MB, plus WebKit's Networking helper at 8.7 MB**; WebContent and the GPU helper exit with the
  window. After the 200,000-file copy: 226–232 MB, the copy's own slack.
- **No leak across cycles**: `cmdr://state` showed `listings: []` after each destroy and two listings (the two panes)
  after each rebuild, over two destroy-and-rebuild cycles. A rebuild took about 2 s from the click to
  `background_main_ready`.
- The menu bar item's own cost: no timer, no polling; its worker sleeps on a channel until the transfer rows change.

## What isn't verified

- The login-item launch detection and `SMAppService` itself need a signed bundle and a real login; a dev build reports
  `unavailable`. If the detection never matches, the window opens at login, which is the old behavior.
- Windows and Linux: the tray, the Run key, and the autostart entry compile (`clippy-windows`) but weren't run. Linux
  shows the menu on any click and reports no click events (libayatana-appindicator). On Linux the icon goes up and the
  close, the windowless launch, and the missing library behave (below), but no desktop's panel was looked at. The Store's packaged Windows build may need a manifest `StartupTask` instead of the Run key.
- The MCP `quit` tool asks a person, so with no window it refuses with `noWindow`; the menu bar item's Quit (or,
  on macOS, ⌘Q once the window is back) is the way out. An agent-side quit with no window is open.
- Full Disk Access with no window follows the process's code identity (`no-window-cost.md` § Full Disk Access); only a
  signed build can confirm it end to end.
