//! Windows: Finder tags don't exist, so always empty.

use std::path::Path;

use crate::finder_tags::TagRef;

/// Nothing to read. Keeps `FileEntry.tags` cross-platform and the call sites `#[cfg]`-free.
pub(crate) fn read_tags(_path: &Path) -> Vec<TagRef> {
    Vec::new()
}
