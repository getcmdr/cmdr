// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! Names for the addresses of a stripped Mac app.
//!
//! The shipped `Cmdr` carries no symbol table. A compact symbol file beside it does the table's one
//! job: turning an address into the name a Rust backtrace prints. This crate writes that file
//! ([`encode`], and the `cmdr-write-symbols` command the release runs before stripping) and reads it
//! ([`names_at`]), and holds the Mach-O reading both sides need. Format and reasons: `DETAILS.md`.
//!
//! ❌ Nothing the app calls here may panic: it runs inside the panic hook.

mod macho;
mod table;

pub use macho::{
    Functions, HEADER_LEN, Header, SymbolTable, functions_of_file, has_function_names, header, image_uuid,
    slice_offset, symbol_table_in_memory, text_segment_size, uuid_on_disk,
};
pub use table::{HEAD_LEN, Name, encode, file_len, file_uuid, names_at};

#[cfg(test)]
use proptest as _;
