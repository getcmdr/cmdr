//! "Open in Cmdr" in Explorer's right-click menu, for the Microsoft Store build: a COM
//! `IExplorerCommand` handler in a DLL of its own, which Windows loads into a surrogate process
//! (`dllhost.exe`) that Explorer talks to. A click starts the `Cmdr.exe` beside the DLL with
//! `--open "<path>"` per chosen folder; the app does the rest (`shell_open/` there).
//!
//! The pure half (`command_line`, `label`) is tested on every OS; `platform/windows/` is the COM
//! half. Rules and decisions: `CLAUDE.md` and `DETAILS.md`.

#![warn(unused_crate_dependencies)]

mod command_line;
mod label;
#[path = "labels.gen.rs"]
mod labels;
mod platform;

pub use command_line::{MAX_PATHS, OPEN_FLAG, command_line};
pub use label::label_for;
