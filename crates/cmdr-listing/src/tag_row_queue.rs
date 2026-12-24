//! The rows of a listing whose Finder tags must be read again, for `tag_rows.rs`'s task. Plain data
//! and a leaf: the sweep's state holds one, and `tag_rows.rs` acts on it.

use std::collections::{BTreeSet, VecDeque};

/// The rows whose tags must be read again, and whether a task is on them.
// DEFAULT-OK: an empty queue claims nothing about the disk.
#[derive(Default)]
pub(crate) struct TagRowQueue {
    /// Rows that came or changed, read before the rest: nothing else knows their tags.
    pub(crate) changed: BTreeSet<String>,
    /// Every other row the newest re-read brought. A newer re-read replaces it.
    pub(crate) reread: VecDeque<String>,
    /// Whether a task is draining this. One at a time, so a burst reads in chunks.
    pub(crate) is_draining: bool,
}

impl TagRowQueue {
    /// Forgets every row: the tags stopped being wanted, or a sweep is about to read them all.
    pub(crate) fn clear(&mut self) {
        self.changed.clear();
        self.reread.clear();
    }

    /// Whether no row waits.
    pub(crate) fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.reread.is_empty()
    }

    /// The next rows to read, at most `limit`. `None` when there are none.
    pub(crate) fn next_chunk(&mut self, limit: usize) -> Option<Vec<String>> {
        let mut chunk = Vec::new();
        while chunk.len() < limit
            && let Some(path) = self.changed.pop_first()
        {
            chunk.push(path);
        }
        while chunk.len() < limit
            && let Some(path) = self.reread.pop_front()
        {
            chunk.push(path);
        }
        (!chunk.is_empty()).then_some(chunk)
    }
}
