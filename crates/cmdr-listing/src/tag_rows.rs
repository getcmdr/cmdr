//! Keeping a listing's Finder tags whole as its rows change: a full re-read and a re-stat
//! read no tags, so rows keep the ones the listing knew, and while a pane wants tags every
//! re-read, added, and modified row is read again in the background.
//!
//! The sweep (`fact_sweep.rs`) reads each row once. After it, only the visible range gets
//! read by the pane itself, so a row off screen, or one a tag filter hides, has nothing but
//! this. The listing stays `Settled` meanwhile: the rows show what they had, with no cover.
//! `DETAILS.md` § "Finder tags".

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::entry::{FileEntry, TagRef};
use cmdr_fs::ignore_poison::RwLockIgnorePoison;

use crate::Inner;
use crate::cached_listing::CachedListing;
use crate::fact_sweep::{ChunkEnd, TAG_CHUNK, TagsState, note_unread, read_tags_in_chunks};
use crate::listing_id::ListingId;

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
    /// Queues the rows of a re-read about to replace this listing's. All of them, under a running
    /// sweep too: a row it already read may be another file under the same name by now.
    pub(crate) fn queue_reread_tags(&mut self, reread: &[FileEntry]) {
        if self.tag_sweep.state == TagsState::NotWanted {
            return;
        }
        let (new, held): (Vec<String>, Vec<String>) = {
            let known: HashSet<Cow<'_, str>> = self.entries().iter().map(|row| row.path.wire()).collect();
            reread
                .iter()
                .map(|row| row.path.wire().into_owned())
                .partition(|path| !known.contains(path.as_str()))
        };
        let queue = &mut self.tag_sweep.rows;
        queue.changed.extend(new);
        queue.reread = held.into();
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
    /// with no lock held, after whatever queued. A running sweep comes first and calls this as it
    /// ends: its answer to a read that started earlier must not land on top of a queued row's.
    pub(crate) fn read_queued_tags(self: &Arc<Self>, listing_id: &ListingId) {
        // The shared lock first: with no pane wanting tags, a patch stops here.
        let is_due = self.cache.read_ignore_poison().get(listing_id).is_some_and(|listing| {
            let queue = &listing.tag_sweep.rows;
            listing.tag_sweep.state == TagsState::Settled && !queue.is_draining && !queue.is_empty()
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

    /// The next chunk to read, or `None` once the queue is empty or a new sweep started, which ends
    /// the task in the same lock: a row queued after it, or the sweep's end, starts another.
    fn next_queued_tags(&self, listing_id: &ListingId) -> Option<Vec<String>> {
        let mut cache = self.write_cache();
        let (listing, _publish) = cache.get_mut(listing_id)?;
        let is_due = listing.tag_sweep.state == TagsState::Settled;
        let chunk = is_due.then(|| listing.tag_sweep.rows.next_chunk(TAG_CHUNK)).flatten();
        listing.tag_sweep.rows.is_draining = chunk.is_some();
        chunk
    }
}
