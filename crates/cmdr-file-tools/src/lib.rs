// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! What a person does with a file in a pane beyond copying and moving it: opening it (in its default app, by
//! Cmdr's own rules, in the editor, in a chosen app), tagging it, and asking its cloud service about it.
//!
//! What it needs of the running app comes through [`from_app`], once at launch.
//!
//! See `CLAUDE.md` for must-knows and `DETAILS.md` for the map.

pub mod attributes_overview;
pub mod cloud_actions;
// Ungated: `open_path` answers with its error type on every platform.
pub mod default_app;
#[cfg(target_os = "macos")]
pub mod file_provider_actions;
// A bounded pool of 8 MB-stack OS threads for synchronous macOS framework calls, and on
// every OS for blocking reads that can hang on a dead mount ("Tell me about this").
pub mod framework_pool;
// What the file tools need of the running app, connected once at launch.
pub mod from_app;
// Ungated: `get_info` answers with its error type on every platform.
pub mod get_info;
pub mod google_drive;
#[cfg(feature = "playwright-e2e")]
pub mod open_mock;
// Cmdr's own "open with this app" rules. Ungated: the wire types cross IPC on every platform;
// only macOS offers rules today.
pub mod open_rules;
// Enter on a selection: each app started once with its files.
pub mod open_selection;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod open_with;
// Asking macOS which visible dotted folders are packages.
pub mod packages;
// "Send to": the apps "Open with" remembers for folders and mixed selections. Ungated, like the
// open rules: the wire types cross IPC on every platform; only macOS's menu fills it.
pub mod send_to;
#[cfg(target_os = "macos")]
pub mod share;
// How the open rules' and "Send to"'s lists read and write their files.
pub mod state_files;
// The cloud badges: macOS and Windows ask; Linux has none yet, so there the module is its wire
// type alone, which `get_sync_status` answers with on every OS.
#[cfg_attr(target_os = "linux", path = "sync_status/wire.rs")]
pub mod sync_status;
// The tag editor's reads, staged writes, and suggestions (the ⌃T popover).
pub mod tag_editor;
pub mod tags;
#[cfg(target_os = "macos")]
pub mod tags_io;
#[cfg(not(target_os = "macos"))]
#[path = "tags_io_off_macos.rs"]
pub mod tags_io;
#[cfg(target_os = "macos")]
mod tags_journal;
// "Open terminal here": macOS and Windows carry a terminal table; Linux has none yet, so there
// the module is its wire types alone, which every OS exports to `bindings.ts`.
#[cfg_attr(target_os = "linux", path = "terminal/wire.rs")]
pub mod terminal;
#[cfg(test)]
mod test_support;
// Ungated: `open_in_editor` answers with its wire types on every platform.
pub mod text_editor;
// Ungated: `view_in_app` answers "no View rule" where the platform offers no rules.
pub mod view_in_app;
