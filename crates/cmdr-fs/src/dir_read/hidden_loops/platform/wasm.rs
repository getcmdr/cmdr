//! The browser build lists no OS folder.

use std::path::Path;

pub(crate) fn may_hide_links(_folder: &Path) -> bool {
    false
}
