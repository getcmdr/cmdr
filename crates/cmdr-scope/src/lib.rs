// The lint set this crate is held to lives in the workspace root's `[workspace.lints]`, opted into
// by `Cargo.toml`. `unused_crate_dependencies` is judged per compilation unit, so it belongs on the
// lib alone; `missing_docs` and `unreachable_pub` are this crate's own contract, as its surface is
// capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! Scopes: one way to say "these folders and files, but not those".
//!
//! [`parse()`] reads the text (one rule a line, `!` excludes, the last match wins) into [`Rule`]s,
//! [`Scope::compile`] readies them for one volume, and [`Scope::evaluate`] says whether a path is
//! in, and which line decided it. [`folder_line`] writes the line for a folder, and [`Scope::inside`]
//! says whether an excluded one can be skipped whole. Pure: no I/O, no platform, no home folder of its own; the caller
//! passes them in a [`ScopeContext`]. The grammar and the why: `DETAILS.md`.

mod fold;
mod glob;
mod parse;
mod rule;
mod scope;
mod write;

pub use fold::{NameComparison, NameFold};
pub use glob::glob_to_regex;
pub use parse::{InvalidLine, LineProblem, parse};
pub use rule::{Action, Pattern, Rule, Target};
pub use scope::{CompileError, Inside, NamedSet, Scope, ScopeContext, Verdict, VolumeLabel};
pub use write::{UnwritableFolder, folder_line};
