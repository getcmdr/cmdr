//! Keeping a listing's Finder tags whole as its rows change: a full re-read and a re-stat
//! read no tags, so rows keep the ones the listing knew, and while a pane wants tags every
//! re-read, added, and modified row is read again in the background.
//!
//! The sweep (`fact_sweep.rs`) reads each row once. After it, only the visible range gets
//! read by the pane itself, so a row off screen, or one a tag filter hides, has nothing but
//! this. The listing stays `Settled` meanwhile: the rows show what they had, with no cover.
//! `DETAILS.md` § "Finder tags".

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use cmdr_fs::entry::{FileEntry, TagRef};
use cmdr_fs::ignore_poison::RwLockIgnorePoison;

use crate::Inner;
use crate::cached_listing::CachedListing;
use crate::fact_sweep::{ChunkEnd, TAG_CHUNK, TagsState, note_unread, read_tags_in_chunks};
use crate::listing_id::ListingId;

/// The rows whose tags must be read again, and whether a task is on them.
// DEFAULT-OK: an empty queue claims nothing about the disk.
#[derive(Default)]
pub(crate) struct TagRowQueue {
    /// Rows that came or changed, read before the rest: nothing else knows their tags.
    changed: BTreeSet<String>,
    /// Every other row the newest re-read brought. A newer re-read replaces it.
    reread: VecDeque<String>,
    /// Whether a task is draining this. One at a time, so a burst reads in chunks.
    is_draining: bool,
}

impl TagRowQueue {
    /// Forgets every row: the tags stopped being wanted, or a sweep is about to read them all.
    pub(crate) fn clear(&mut self) {
        self.changed.clear();
        self.reread.clear();
    }

    /// Whether nothing is queued and no task runs.
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        !self.is_draining && self.changed.is_empty() && self.reread.is_empty()
    }

    /// The next rows to read, at most one chunk. `None` when there are none.
    fn next_chunk(&mut self) -> Option<Vec<String>> {
        let mut chunk = Vec::new();
        while chunk.len() < TAG_CHUNK
            && let Some(path) = self.changed.pop_first()
        {
            chunk.push(path);
        }
        while chunk.len() < TAG_CHUNK
            && let Some(path) = self.reread.pop_front()
        {
            chunk.push(path);
        }
        (!chunk.is_empty()).then_some(chunk)
    }
}

/// Puts the tags `known` rows carry onto the rows of a re-read, which reads none. A row that
/// arrived with tags keeps them.
pub(crate) fn carry_tags(known: &[FileEntry], reread: &mut [FileEntry]) {
    let tagged: HashMap<Cow<'_, str>, &Vec<TagRef>> = known
        .iter()
        .filter(|row| !row.tags.is_empty())
        .map(|row| (row.path.wire(), &row.tags))
        .collect();
    if tagged.is_empty() {
        return;
    }
    for row in reread.iter_mut().filter(|row| row.tags.is_empty()) {
        if let Some(&tags) = tagged.get(&*row.path.wire()) {
            row.tags = tags.clone();
        }
    }
}

impl CachedListing {
    /// Queues the rows of a re-read about to replace this listing's. Under a running sweep,
    /// which reads the rows it started with, only the new ones.
    pub(crate) fn queue_reread_tags(&mut self, reread: &[FileEntry]) {
        let sweeping = match self.tag_sweep.state {
            TagsState::NotWanted => return,
            TagsState::Sweeping { .. } => true,
            TagsState::Settled => false,
        };
        let (new, held): (Vec<String>, Vec<String>) = {
            let known: HashSet<Cow<'_, str>> = self.entries().iter().map(|row| row.path.wire()).collect();
            reread
                .iter()
                .map(|row| row.path.wire().into_owned())
                .partition(|path| !known.contains(path.as_str()))
        };
        let queue = &mut self.tag_sweep.rows;
        queue.changed.extend(new);
        queue.reread = if sweeping { VecDeque::new() } else { held.into() };
    }

    /// Queues one row a patch added or changed.
    pub(crate) fn queue_row_tags(&mut self, path: &str) {
        if self.tag_sweep.state != TagsState::NotWanted {
            self.tag_sweep.rows.changed.insert(path.to_string());
        }
    }
}

impl Inner {
    /// Starts the task that reads `listing_id`'s queued rows, unless one is on them. ❗ Call it
    /// with no lock held, after whatever queued.
    pub(crate) fn read_queued_tags(self: &Arc<Self>, listing_id: &ListingId) {
        // The shared lock first: with no pane wanting tags, a patch stops here.
        let is_due = self.cache.read_ignore_poison().get(listing_id).is_some_and(|listing| {
            let queue = &listing.tag_sweep.rows;
            !queue.is_draining && !(queue.changed.is_empty() && queue.reread.is_empty())
        });
        if !is_due {
            return;
        }
        let volume_id = {
            let mut cache = self.write_cache();
            let Some((listing, _publish)) = cache.get_mut(listing_id) else {
                return;
            };
            if std::mem::replace(&mut listing.tag_sweep.rows.is_draining, true) {
                return;
            }
            listing.volume_id.clone()
        };
        let weak = self.downgrade();
        let reader = Arc::clone(&self.tag_reader);
        let listing_id = listing_id.clone();
        self.runtime.spawn(async move {
            while let Some(paths) = weak.upgrade().and_then(|inner| inner.next_queued_tags(&listing_id)) {
                let end = read_tags_in_chunks(
                    reader.as_ref(),
                    &volume_id,
                    &paths,
                    || !weak.upgrade().is_some_and(|inner| inner.contains(&listing_id)),
                    |updates| {
                        if let Some(inner) = weak.upgrade() {
                            inner.apply_tags_to_listing(&listing_id, updates);
                        }
                    },
                    |_, _| {},
                )
                .await;
                if let ChunkEnd::Finished { unread } = end {
                    note_unread(&listing_id, unread);
                }
            }
        });
    }

    /// The next chunk to read, or `None` once the queue is empty, which ends the task in the
    /// same lock: a row queued after it starts another.
    fn next_queued_tags(&self, listing_id: &ListingId) -> Option<Vec<String>> {
        let mut cache = self.write_cache();
        let (listing, _publish) = cache.get_mut(listing_id)?;
        let chunk = listing.tag_sweep.rows.next_chunk();
        listing.tag_sweep.rows.is_draining = chunk.is_some();
        chunk
    }
}
