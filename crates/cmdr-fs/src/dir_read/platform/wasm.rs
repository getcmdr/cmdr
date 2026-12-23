//! The browser build: `std`'s reader, which opens nothing there.

use std::borrow::Cow;
use std::path::Path;

use super::SizedListing;
pub(crate) use super::std_reader::{RawEntry, Stream, remove_dir_all};

/// Nothing opens here.
pub(crate) fn as_listed(path: &Path) -> Cow<'_, Path> {
    Cow::Borrowed(path)
}

/// See the re-export in `mod.rs`.
pub(crate) fn list_with_sizes(_folder: &Path) -> SizedListing {
    SizedListing::NotOffered
}
