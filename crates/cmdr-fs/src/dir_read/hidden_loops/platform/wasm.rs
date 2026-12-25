//! The browser build lists no OS folder.

use std::io;
use std::path::Path;

pub(crate) fn may_hide_links(_folder: &Path) -> bool {
    false
}

pub(crate) fn asks_for_a_link(_path: &Path) -> io::Result<bool> {
    Ok(false)
}

pub(crate) fn may_give_links_away(_folder: &Path) -> bool {
    false
}
