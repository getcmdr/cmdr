//! The OS shell's ways into a running Cmdr that start a process: on Windows, "Open in Cmdr" on a
//! folder, a drive, or a folder's background in Explorer, the taskbar button's jump list, a
//! `cmdr://` link, and a second launch; on Linux, a link and a second launch.
//!
//! Every one of them starts Cmdr with an argument line. The new process hands it to the running
//! Cmdr, over a per-data-dir named pipe or Unix socket, and exits; with no Cmdr running it becomes
//! the one and parks the request until the frontend is up. Paths land through the reveal door
//! (`crate::reveal::delivery`), like macOS's "Open in Cmdr", and links through
//! `crate::settings_link`. macOS answers each call with nothing: its own senders arrive as
//! `RunEvent::Opened` and its service. The must-knows: `CLAUDE.md` beside this file.

mod platform;
pub(crate) mod restart_args;

// A glob, so a call only some OSes make (`drain_pending_task`: the drain command doesn't exist
// on Linux) doesn't leave an unused import on the others. The six calls: `platform/mod.rs`.
pub(crate) use platform::*;
