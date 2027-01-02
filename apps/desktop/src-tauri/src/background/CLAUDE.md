# Background mode

With `behavior.keepRunningInBackground` on (off by default), closing the main window keeps Cmdr running with no window:
transfers, the index, MCP, and agents carry on, and a menu bar item (a tray icon off macOS) brings the window back.
A stored `agents.enabled: true` does the same with the mode off (never the debug default or the environment).

## Module map

- `mod.rs`: the switch (`follow_settings`), the close (`on_main_close_requested`), what goes with a destroyed window
  (`on_main_destroyed`), the exit refusal (`keeps_process`), and `when_frontend_ready`. `window.rs`: the rebuild and the
  Dock. `commands.rs`: IPC. `launch.rs`: a launch with no window.
- `tray.rs` + `rows.rs`: the menu bar item and its transfer rows. `login_item/`: start at login, one arm per OS.

## Must-knows

- **The window is DESTROYED, never hidden**: hiding keeps WebKit's ~300 MB and its timers
  (`docs/notes/agent-access/no-window-cost.md`). A rebuild is shown in the same step, and re-arms the startup
  show-fallback (`main_window_show::arm_fallback`).
- ❌ **A background destroy never runs `stop_background_services`**: `on_main_destroyed` answers `true` and
  `app_lifecycle` skips it. Quit still stops everything through the quit gate, ❌ never a second exit path: the menu bar
  item's Quit is `app_lifecycle::quit_through_gate`, handed to `init`, and with work the gate would ask about, it opens
  the window first. ❗ While the gate asks, the window never goes: the question would go with it.
- **A destroyed frontend's state goes with it**: every pane listing (and its FSEvents watcher), the dialog tracker, open
  questions, reveal parking. A rebuilt window opens fresh listings, so skipping this leaks two per cycle.
- **`main_window_visibility::is_windowless()` stays true until the rebuilt window calls `background_main_ready`**. Tools
  that need the window refuse with the typed `noWindow` meanwhile (`wait_for_ack`, the round trips), and `cmdr://state`
  says `window: none`.
- **A windowless launch doesn't need the mode on**: `--background` (`cmdr mcp` waking Cmdr) comes up windowless when
  the mode is on OR agents can reach it, a macOS login launch only with the mode on (`launch.rs`). The item shows
  whenever there's no window; with the mode off it goes once the window is back, and Cmdr then quits on close as ever.
- ❗ **No tray library on Linux, no background mode**: `platform::tray_available()` gates every way to lose the window, or
  Cmdr would run with no way in or out. Ask it before touching Tauri's tray code, which panics without one.
- **The only exit refused is the codeless one** (the last window going away). The item's Quit and every
  `AppHandle::exit` carry a code; ⌘Q and the Dock's Quit are no `ExitRequested` (`../quit/CLAUDE.md`).
- **Rust reads both settings fresh** (`store_watch`'s `Background` move) and never writes them; the frontend spends the
  first-close flag (`lib/background/`).
- **Row labels are raw `menu.tray.*` keys** through `menu_t_with`: no plurals, so a row names its destination, not a
  count.

Idle cost with no window (debug build: ~0.1% of a core, Cmdr 136 MB plus a 9 MB WebKit helper), decisions, platform notes, and what's unverified: `DETAILS.md`.
