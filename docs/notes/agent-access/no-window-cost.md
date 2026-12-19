# Cmdr with no window: what it costs

Question 3 of the agent-access spike (getcmdr/cmdr#1990): close the main window, keep the process. What stays in memory
and on the CPU, does destroying the webview free its memory, what does a menu bar item cost, can the window come back,
and does Full Disk Access still apply?

## The answer

- **Destroy the webview, don't hide it.** Hiding keeps WebKit's WebContent process at its full size (262–324 MB in these
  runs) and its JavaScript keeps ticking. Destroying ends WebContent within five seconds, and the Rust process itself
  doesn't change size either way. With no window, Cmdr costs its own process (about 140 MB here) plus WebKit's
  Networking helper (about 9 MB), and sometimes a leftover GPU helper (about 21 MB).
- **CPU with no window is about 0.1% of one core**, nearly all of it `tokio-rt-worker` (the MCP server and timers). The
  main thread drops to about 0.002%. Drive indexing costs what it always costs: the window doesn't touch it.
- **The window comes back cleanly** when it's rebuilt from `tauri.conf.json` and shown in the same step. The frontend
  mounts in about 1.5 s and lists both panes from their saved state. Three destroy-and-recreate cycles in a row didn't
  pile up helper processes.
- **The menu bar item needs Tauri's `tray-icon` feature** (or hand-written `NSStatusItem` code). It adds one crate and
  no new dependencies on macOS. Its idle CPU was too small to tell apart from noise.
- **Full Disk Access doesn't depend on a window.** TCC grants it to the responsible process's code identity, and closing
  a window changes neither the process nor its signature. Only a signed release build can confirm this end to end (see §
  "Full Disk Access").

## What was tried

- **Where**: macOS 27.2.1 (26B131), Apple M3 Max, 64 GB, David's dev Mac (the heavy case: other agents built Rust in
  parallel throughout). Base commit `4d76603476`; the throwaway code is the `spike-throwaway:` commit right after it on
  this branch. Tauri 2.13.1, wry 0.58.2.
- **Build**: a debug dev build (`pnpm dev --worktree <slug>`), system allocator, frontend from Vite's dev server. That
  breaks the performance hub's "release builds only for memory" rule on purpose: the questions here are about WebKit's
  helper processes and deltas between window states, and a release build would have cost a near-cold universal build on
  a shared machine. Read the Rust-side absolute numbers as debug numbers; § "What a release build still has to confirm"
  lists what that leaves open.
- **The throwaway change**: with `CMDR_SPIKE_NO_WINDOW` set, closing the main window hides or destroys it and skips the
  quit gate and `stop_background_services`, and the last window going away no longer ends the process. A
  `cmdr://spike-window/<action>` path on the `read_resource` tool hides, shows, destroys, or recreates the window over
  MCP. `CMDR_SPIKE_TRAY=1` adds a menu bar item. All in `apps/desktop/src-tauri/src/spike_no_window.rs`.
- **Data**: an APFS clone of the plain dev instance's data and cache dirs (secrets and the crash report left out).
- **Instruments**: `memory_diagnostics` and `cpu_diagnostics` (`mark`, then `sinceMark`) over MCP for the Cmdr process.
  `footprint <pid>` and `ps -o time` for WebKit's helpers. To find which helpers are Cmdr's, I asked
  `responsibility_get_pid_responsible_for_pid` (a small C probe), plus the start time, since every dev process started
  from the same terminal shares one responsible process.
- **Runs**: run A with drive indexing on. Then four fresh launches with indexing off, interleaved without and with the
  menu bar item: C1, B1, C2, B2 (B = with the menu bar item). Each one: launch, two minutes to settle, then open (60 s),
  hidden (60 s), destroyed (120 s). C2 and B2 then recreated the window and took one more 60 s reading.

## Readings

Clean runs (indexing off), in the order C1 / B1 / C2 / B2. CPU is percent of one core over the window; helper CPU is in
centiseconds per 60 s (1 cs per 60 s is about 0.017% of a core).

- **Cmdr process CPU**: open 0.45 / 0.14 / 0.18 / 0.23. Hidden 0.05 / 0.09 / 0.10 / 0.17. Destroyed – / 0.08 / 0.08 /
  0.13 (C1's destroyed reading was lost to a script bug).
- **Main thread CPU**: open 0.04–0.09%. Hidden 0.00–0.01%. Destroyed 0.001–0.004%.
- **Cmdr footprint (MiB)**: open 132 / 139 / 138 / 140. Hidden 132 / 140 / 138 / 137. Destroyed 132 / 140 / 137 / 137.
  It doesn't move. `IOSurface` in the Cmdr process (0–53 MiB while open) is WebKit's layer backing, paid by WebContent,
  and isn't in this footprint anyway (`docs/tooling/memory-debugging.md`).
- **WebContent**: open 312 / 294 / 305 / 262 MB, at 7–22 cs. Hidden 313 / 324 / 322 / 283 MB, at 2–4 cs. Destroyed: the
  process exits.
- **GPU helper**: open 20–23 MB, at 2–16 cs. Hidden 22–24 MB, at 0–3 cs. Destroyed: gone in B1, C2, and B2; in C1 it
  stayed at 21 MB, idle.
- **Networking helper**: 8–10 MB in every state, and it stays after a destroy, idle (0–1 cs per 120 s).
- **Recreated** (C2 / B2): Cmdr 137 / 142 MiB, a new WebContent at 295 / 302 MB and a new GPU helper at 23 / 22 MB. Cmdr
  CPU was 1.5% in C2's first minute while the frontend settled.

Adding it up for these runs: open is about 465 MB across the four processes, hidden about the same, destroyed 146–167
MB. Destroying frees about 300 MB in this dev build.

Run A (indexing on, other agents' builds causing removal storms) is the heavy case:

- The index (`index-writer`, `rescan-subtree`, `tokio-rt-worker`) took 8–106% of a core in every window state. The
  window had no effect on it.
- After an hour, the GPU helper had grown to 256 MB while the window was open. Hiding brought it down to 25 MB, and
  WebContent went from 453 MB to 364 MB. So hiding returns the GPU side, but not WebContent.
- After the first recreate, the original GPU helper (23 MB) stayed alongside the new one. Three more destroy-and-create
  cycles kept it at two GPU helpers, one Networking helper, and one WebContent per live window: no further growth.

As a release reference, a read-only `footprint` of the running prod app (0.65.0, up since the day before): Cmdr 477 MB,
WebContent 277 MB, GPU helper 260 MB, Networking 8.5 MB. That's about 545 MB on the window's side that a destroy would
mostly give back.

## What stays with no window

- **In memory**: everything the Rust process holds (the index, the SQLite slab, the agent store, the pane state),
  WebKit's Networking helper, and sometimes one idle GPU helper. WKWebView's share inside the Cmdr process is small:
  destroying it didn't move Cmdr's footprint.
- **On the CPU**: `tokio-rt-worker` at about 0.07–0.11%, the rest at or near zero. With indexing on, the index's own
  cost (`docs/notes/performance/README.md` § "Current measured state").
- **Pane listings and their watchers outlive the window.** Nothing ends a destroyed frontend's listings
  (`list_directory_end` never comes), so their FSEvents watchers keep running. In run A, the right pane's watcher on the
  home folder kept re-reading it after the destroy, and a recreated frontend opens fresh listings. So each
  destroy-and-recreate cycle probably leaves two listings behind. #1991 should end the panes' listings on `Destroyed`
  (or keep them on purpose, because the pane tools act on them), and measure it.

## Does destroying free the webview?

Yes, for the expensive part. WebContent, where the frontend's JS heap, DOM, and layers live, exits within five seconds
of `destroy()`. The GPU helper usually goes too, and when it stays it sits at about 21 MB, idle. The Networking helper
stays (about 9 MB, idle) until the process exits. Every helper exited when the Cmdr process did.

Hiding frees much less: GPU memory and layer backing, but WebContent keeps its whole heap, and timers keep firing (2–4
cs per minute, throttled from the 7–22 cs it uses while visible).

## Recreating the window

`WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])`, followed by the per-window steps `setup` runs
(`window_state::track`, `window_state::restore`, `main_window_show::arm_fallback`), and `show()`, works. The frontend
mounted in about 1.5 s, listed both panes from the saved paths, and MCP navigation worked right away. What #1991 needs
to know:

- **Show it in the same step.** The config creates the window hidden, and the frontend shows it from `onMount`. In run
  A, a recreated window left hidden logged nothing from the frontend for 45 s, until it was shown. Also,
  `main_window_show`'s `SHOWN` flag is once per process, so its 10 s fallback never covers a second main window.
- **Person-confirmed tools refuse with no window.** `quit`, while the window was destroyed, answered with the typed
  refusal `noWindow` ("Cmdr has no window to ask in right now"). That's safe, but background mode needs a plan: open the
  window for the question, or queue it and badge the menu bar item.
- **Ready-time hooks don't rerun.** `drag_image_detection::install` and `dock::menu::install` run at `RunEvent::Ready`.
  Both are class-level or app-delegate hooks, so they should carry over, but I didn't exercise drag-out or the Dock menu
  on a recreated window.
- A Dock click arrives as `RunEvent::Reopen`, a natural trigger to recreate. I couldn't click it from a script: a dev
  binary isn't a bundle `open` can target.

## The menu bar item

- **Does it need `tray-icon`?** For Tauri's API, yes: `tauri::tray` only exists with the feature. The alternative is our
  own `NSStatusItem` through `objc2-app-kit`, which is already in the tree, but Windows and Linux would each need their
  own code. The feature is the cross-platform route.
- **Dependencies**: `cargo tree` with and without `tauri/tray-icon` differs by one crate, `tray-icon` 0.27.0 (about
  3,800 lines, 735 of them macOS). Everything it uses on macOS (`objc2*`, `png`, `muda`) is already in the tree. On
  Linux it brings in libayatana-appindicator (or `ksni`, with Tauri's `linux-ksni` feature), a runtime library that
  packaging has to account for.
- **Binary size**: in the debug binary, `tray_icon` plus `tauri::tray` symbols take about 270 KB of 139 MB of text. A
  release build will be smaller than that. I measured no release delta.
- **Idle CPU**: with the menu bar item, hidden 0.09 / 0.17 and destroyed 0.08 / 0.13. Without it, hidden 0.05 / 0.10 and
  destroyed 0.08. If it costs anything, it's a few hundredths of a percent, inside the spread. AppKit draws the status
  item; nothing in `tray-icon`'s macOS code polls or runs a timer.

## Full Disk Access

TCC decides on each protected access, by the code identity of the process's _responsible_ process. Windows play no part,
so hiding, destroying, or never creating one changes nothing. Activation policy (Dock icon or not) doesn't either.

What I could check:

- **Prod (read-only)**: `/Applications/Cmdr.app` is Developer ID signed with the hardened runtime, and its designated
  requirement is `identifier "com.veszelovszki.cmdr"` anchored on team `83H6YAQMNP`. The running prod Cmdr is its own
  responsible process, and so are its WebKit helpers. A Cmdr with no window is still that same process, with the same
  identity and the same grant.
- **Dev build**: the binary is ad-hoc, linker-signed, and not a bundle. Its responsible process is the terminal host
  (Rex Server), so TCC checks Rex's grant, not Cmdr's. Listing a protected folder (`~/Library/Safari`) over MCP gave the
  same answer with the window open and destroyed. That proves the access path doesn't depend on the window, but not that
  Cmdr's own grant does the work.

What only a release build can confirm: launch the signed app from Finder, grant FDA, destroy the window, and read a
protected path over MCP. The same holds for the background-mode launch paths: a login item started by launchd
(`SMAppService` with the main app) is its own responsible process, so it keeps the grant. A `cmdr` CLI started by an
agent host belongs to that host, so it must keep forwarding everything to the app and never touch files itself (the
plan's shape already).

## Recommendation: destroy

Destroy the webview when the window closes in background mode, and rebuild it (shown in the same step) when the person
opens it from the menu bar item or the Dock. It frees about 300 MB in a dev build, and about 540 MB on a long-running
prod session where the GPU helper has grown. It takes the frontend's timers off the CPU entirely, and the rebuild took
about 1.5 s. Hiding saves almost nothing in memory and keeps JavaScript running. Its only edge is an instant reopen,
which isn't worth 300 MB for an app meant to sit in the background for hours.

A launch with no window (the plan's "`cmdr` starts it with no window") is the destroyed state from the start: skip
creating the main window and build it on first open.

## What a release build still has to confirm

- **Absolute numbers**: Cmdr's footprint and CPU in each state, on a release build with `MallocLargeCache=0`, and
  WebContent's size when it's served from the bundle and not from Vite (the prod reference above suggests 280 MB rather
  than 300).
- **The tray's binary size**: the real release delta (`tray-icon` on and off, single-arch).
- **Full Disk Access**: the Finder-launched signed-build check above.
- **Leftovers**: whether the GPU helper that sometimes stays (and the extra one after the first recreate) behaves the
  same with a bundled frontend.
