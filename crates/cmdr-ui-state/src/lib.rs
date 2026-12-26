// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! A mirror of what the UI knows, so the backend can answer questions about it: what each pane
//! shows, which soft dialogs are open, what the archive password prompt is asking, and which
//! listings and write operations ended recently.
//!
//! The frontend and the listing and write hosts push into these stores, through the app. Tools and
//! `cmdr://` resources read them. Depth: `DETAILS.md`.

pub mod archive_password;
pub mod dialog_state;
pub mod listing_errors;
pub mod pane_state;
pub mod terminal_ops;

#[cfg(test)]
mod pane_state_tests;

pub use archive_password::ArchivePasswordPromptStore;
pub use dialog_state::SoftDialogTracker;
pub use pane_state::PaneStateStore;
