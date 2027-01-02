//! The names of this app's own stack frames, when `std::backtrace` can't give them.
//!
//! `std` reads names from the executable FILE. A shipped Mac app is stripped, and an update can
//! replace the file under a running process, so the crash reporter and `log_error!` ask here first.
//! How each case is named, and why: `DETAILS.md`.

pub(crate) mod platform;

pub(crate) use platform::{
    addresses_std_cannot_name, bare_frames, frames_std_cannot_name, keep_symbols_in, name_stacks, open_symbol_names,
};
