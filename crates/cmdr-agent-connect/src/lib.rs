// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![cfg_attr(not(test), warn(unused_crate_dependencies))]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! Connects Cmdr to an agent app: adds, replaces, and removes ONE entry, `cmdr`, in the app's own
//! MCP config file, and leaves every other byte of that file as it was (#1996).
//!
//! - [`App::config_file`] says where an app's file is, from folders the caller hands in.
//! - [`connect`] and [`disconnect`] edit it. Both answer without writing when there's nothing to
//!   do, or when the entry there isn't Cmdr's own: replacing or removing that one takes the
//!   caller's yes, the [`SeenEntry`] the person was shown.
//! - Claude Code keeps live state in its file, so it's asked to edit it itself:
//!   [`ClaudeCodeCommand`] is what to run.
//!
//! ❗ These files belong to other apps, and people wrote in them. `DETAILS.md` has each app's
//! facts with their sources, and why every step of a write is there.

mod apps;
mod command;
mod edit;
mod platform;
mod problem;
mod write;

pub use apps::{App, Folders, Os};
pub use command::{ClaudeCodeCommand, CmdrCommand, CommandPathProblem};
pub use edit::SeenEntry;
pub use problem::Problem;
pub use write::{Backup, Connected, Disconnected, Written, connect, disconnect};
