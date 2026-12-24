//! Windows: Finder tags don't exist, so always empty.

use std::io;
use std::path::Path;

use crate::finder_tags::TagRef;

/// Nothing to read. Keeps `FileEntry.tags` cross-platform and the call sites `#[cfg]`-free.
pub(crate) fn try_read_tags(_path: &Path) -> io::Result<Vec<TagRef>> {
    Ok(Vec::new())
}
