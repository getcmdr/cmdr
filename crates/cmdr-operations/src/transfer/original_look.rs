//! How a file on a server or phone looked when an edit read it
//! ([`OriginalLook`]), so the swap that replaces it can tell whether it's still
//! that file (`staged_write_landing.rs`, asked for by a remote zip edit).

use cmdr_fs::entry::{FileEntry, ListedNode};

use super::interrupted_landing::NameHeld;

/// One stat of a file, compared with a later one of the same path on the same
/// volume, so both report the same fields. What it can miss is what the server
/// doesn't give (`../archive_edit/DETAILS.md` § "Another app saves the zip
/// during an edit").
#[derive(Clone, Copy, Debug)]
pub(crate) struct OriginalLook {
    held: NameHeld,
    /// The server gave a size or a date.
    can_tell: bool,
    node: Option<ListedNode>,
}

impl OriginalLook {
    pub(crate) fn of(entry: &FileEntry) -> Self {
        Self {
            held: NameHeld::of(entry),
            can_tell: entry.size.is_some() || entry.modified_at.is_some(),
            node: entry.node_id,
        }
    }

    /// Whether `now` is the same file, untouched, as far as the server says. A save changes a
    /// size or a date, so with neither there's nothing to go by, and the answer is no.
    pub(crate) fn is_still(&self, now: &FileEntry) -> bool {
        self.can_tell && self.held == NameHeld::of(now) && self.node == now.node_id
    }
}
