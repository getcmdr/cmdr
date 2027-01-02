//! The browser build: `std`'s reader, which opens nothing there.

use std::path::Path;

use super::SizedListing;
pub(crate) use super::std_reader::{RawEntry, Stream, remove_dir_all};

/// See the re-export in `mod.rs`.
pub(crate) const RMDIR_TAKES_DOTTED_FILES: bool = false;

/// See the re-export in `mod.rs`.
pub(crate) fn list_with_sizes(_folder: &Path) -> SizedListing {
    SizedListing::NotOffered
}
