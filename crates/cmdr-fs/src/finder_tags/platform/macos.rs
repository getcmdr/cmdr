//! macOS: one `getxattr`.

use std::path::Path;

use crate::finder_tags::{FINDER_TAGS_XATTR, TagRef, decode};

/// Decoded for display, so a value that isn't a plist array of strings reads as no tags.
pub(crate) fn read_tags(path: &Path) -> Vec<TagRef> {
    match xattr::get(path, FINDER_TAGS_XATTR) {
        Ok(Some(bytes)) => decode(&bytes),
        // No xattr, or a read error: no tags. Purely additive — a file with
        // unreadable tags simply shows none.
        _ => Vec::new(),
    }
}
