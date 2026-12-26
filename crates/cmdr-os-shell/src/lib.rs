// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! How Cmdr asks the system it runs on about other apps: which one opens a type of file, how to start it, and
//! where the person's standard folders are. Everything that hands a file to another app stands on it.
//!
//! See `CLAUDE.md` for must-knows and `DETAILS.md` for the map.

pub mod platform;
pub mod subprocess;
