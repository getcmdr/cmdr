//! Whether a tree holds a hidden link back up ([`hidden_loops`](super::hidden_loops)): what
//! [`remove_dir_all`](super::remove_dir_all) asks before it removes anything. Apart from
//! `hidden_loops`, which the walk used here asks itself.

use std::io;
use std::path::Path;

use super::hidden_loops::{leads_back_to, may_hide_links};
use super::{lstat_listed, walk};

/// Whether `path` is a hidden link back up, or holds one anywhere below. Walks the tree, and
/// only on a mount whose listings may hide links.
///
/// # Errors
///
/// What the walk met: a folder that can't be read, or can't be told from a loop
/// ([`too_deep_error`](super::hidden_loops::too_deep_error)). What vanished meanwhile is fine.
pub(super) fn holds_a_hidden_link_back_up(path: &Path) -> io::Result<bool> {
    if !may_hide_links(path) || !lstat_listed(path)?.metadata().is_dir() {
        return Ok(false);
    }
    if leads_back_to(path).is_some() {
        return Ok(true);
    }
    let mut below = walk(path);
    while let Some(entry) = below.next() {
        if let Err(e) = entry
            && e.io_error().kind() != io::ErrorKind::NotFound
        {
            return Err(e.into_io_error());
        }
        if below.loops_left_out() > 0 {
            return Ok(true);
        }
    }
    Ok(below.loops_left_out() > 0)
}
