//! The app's side of files: what a volume is called here, and the file tools' events and panels.
//!
//! What a person does with a file beyond copying it (opening, tagging, the cloud's actions) is
//! `crates/cmdr-file-tools`. Mounts, watches, and the `.git` and backup views are
//! `crates/cmdr-drives`, whose one instance is `drives_host.rs`.

#[cfg(all(test, target_os = "macos"))] // Finder tags are a macOS xattr
mod tags_io_integration_test;
/// The app's side of the file tools: their events, their files, and their one panel.
pub(crate) mod tool_wiring;
pub mod volume;

/// The file tools, each under its own name.
pub(crate) use cmdr_file_tools::*;
