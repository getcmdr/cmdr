# Shell open

The OS shell's ways into a running Cmdr that start a process: on Windows "Open in Cmdr" in Explorer, the taskbar button's
jump list, a `cmdr://` link, and a second launch; on Linux a link and a second launch. The new process hands its argument
line to the running Cmdr (a named pipe, a Unix socket) and exits. The macOS arm does nothing.

## Module map

- `mod.rs` + `platform/mod.rs`: the seam (six calls). `restart_args.rs`: which arguments a restart keeps, on every OS.
- Shared by both arms, tested on every host: `request.rs` (`--open`, `--task`, `--link`, `--background` →
  `ShellRequest`), `wire.rs` (the framed JSON message), `handoff.rs` (both ends of the exchange, the stop at exit).
- `platform/windows/`: `mod.rs` (glue), `jump_list.rs` + `native.rs` (pure, every host tests them), `pipe.rs`,
  `taskbar.rs`. `platform/linux/`: `mod.rs` (glue), `socket.rs`, `activation.rs` (the token that lets a window come
  forward).

## Must-knows

- **❗ A web page writes the text after `--link`**, and Windows pastes it into the command line raw, quotes included. So
  the flag ends the reading: everything after it is the link. ❌ Never read an argument past it, here or anywhere
  (`cmdr_cli::launch_mode`), and ❌ never log it. `settings_link` alone judges it.
- **❌ No OS calls in the pure files**: macOS and Linux CI pin them.
- **The hand-off runs BEFORE the instance lock and the logger** (`lib.rs`), so sending logs nothing. It runs again on a
  refused lock, for a Cmdr still opening its end.
- **Exit stops the answering** (`stop_answering` at `RunEvent::Exit`): Tauri's restart starts the next Cmdr first, and
  it must not hand off to the one leaving. ❌ Don't ack before checking.
- **A message is untrusted** (any process of this user can connect): capped, versioned, and it can only do what a
  launch can.
- **A new flag needs an answer in `restart_args.rs`**: a restart must not repeat a one-time request.
- **❌ Don't raise the wire version for a new kind.** An older Cmdr refuses the kind unacked, and the sender falls back
  (`ShellRequest::for_an_older_cmdr`).
- **Windows paths go to `reveal::delivery` native**, with `RevealOrigin::OpenInCmdr`. A cold launch PARKS
  (`park_requests`, no raise: startup shows the window); a task parks here until `drain_pending_task`.
- **❗ `"%V"` on a drive arrives as `C:"`** (the C runtime reads `\"` as a quote); `request.rs` repairs it, and
  `jump_list::quote_arg` doubles trailing backslashes.
- **❗ `AppendCategory` refuses the whole category if it holds an item the person removed**: `without_removed` first.
- **The Store build's Explorer item is a DLL**, `crates/cmdr-explorer-command/`, writing `--open` lines
  (`request_tests.rs` holds the flag and the cap together).

Decisions, the installer keys, MSIX, the Linux packages, and the Windows checklist: `DETAILS.md`.
