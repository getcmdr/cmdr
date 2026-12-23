# Shell open

Windows' ways into a running Cmdr from the shell: "Open in Cmdr" on a folder, a drive, or a folder's background in
Explorer, the taskbar button's jump list (recent paths plus two tasks), and a second launch. Each starts `Cmdr.exe` with
an argument line; the new process hands it to the running Cmdr over a named pipe and exits. macOS and Linux arms do
nothing.

## Module map

- `mod.rs` + `platform/mod.rs`: the seam (six calls). `platform/windows/mod.rs`: the glue startup, the reveal drain,
  the menu rebuild, and exit call.
- Pure, tested on every host: `request.rs` (`--open <path>`, `--task <name>` → `ShellRequest`), `wire.rs` (the framed
  JSON message, the per-data-dir pipe name), `jump_list.rs` (the list as data).
- Win32: `pipe.rs` (sender, server), `taskbar.rs` (`ICustomDestinationList`).

## Must-knows

- **The pure files load under `test` on every host** (`platform/mod.rs`), so macOS and Linux CI pin them. ❌ Don't put
  OS calls in them.
- **The hand-off runs BEFORE the instance lock and the logger** (`lib.rs`): a process that hands off touches neither, so
  `pipe::send` logs nothing. It runs again on a refused lock, for a Cmdr still opening its pipe.
- **Exit stops the pipe answering** (`stop_answering` at `RunEvent::Exit`): Tauri's restart starts the next Cmdr first,
  and it must not hand off to the one leaving. ❌ Don't ack before checking.
- **Paths go to `reveal::delivery` native, as Explorer spelled them**, with `RevealOrigin::OpenInCmdr`, like macOS's
  service: the focused pane, each folder in a new tab. The door crosses them to app paths. A cold launch PARKS
  (`park_requests`, no raise: startup shows the window); a task parks here until the drain calls `drain_pending_task`.
- **A pipe message is untrusted** (any process of this user can connect): capped, versioned, and it can only do what a
  launch can. The sender opens with `SECURITY_IDENTIFICATION`.
- **❗ `"%V"` on a drive arrives as `C:"`** (the C runtime reads `\"` as a quote); `request.rs` repairs it, and
  `jump_list::quote_arg` doubles trailing backslashes.
- **❗ `AppendCategory` refuses the whole category if it holds an item the person removed**: `without_removed` first.
- **Task labels reuse the menu's `menu.*` keys**; task ids are menu command ids (both pinned by tests).

- **The Store build's Explorer item is a DLL**, `crates/cmdr-explorer-command/`. It writes `--open` lines `request.rs`
  reads; `request_tests.rs` holds the flag and the cap together.

Decisions, the installer verbs, MSIX, and the Windows checklist: `DETAILS.md`.
