//! What the `cmdr` command and the Cmdr app agree on: where the agent socket lives, how `cmdr`
//! asks for a Cmdr with no window, and how an answer brings a verb's exit code. The binary (`main.rs`) is the command itself; the app
//! links only this library half, so the two can't name the socket two ways.
//!
//! No `#![warn(unused_crate_dependencies)]` here, unlike our other crates: the library and the
//! binary share one dependency list, and the binary's per-OS ones would each need a `cfg`-gated
//! `use … as _` outside a platform seam. `cargo machete` still catches a dependency nothing uses.

pub mod address;
pub mod answer_code;
pub mod launch_mode;
