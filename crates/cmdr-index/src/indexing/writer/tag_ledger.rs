//! What the tag pass still owes, kept by the one thread that writes rows.
//!
//! Every row written without its Finder tags is noted here, so whichever walk wrote it, the pass
//! (`lifecycle/tag_pass.rs`) hears of it. Persisted through [`TagProgress`], so a restart carries
//! on; the pass is woken from the writer's caught-up point while anything is owed.
//!
//! ⚠️ Batches from parallel scan workers land out of id order, so a row can arrive BELOW the point
//! the pass has reached. Noting it moves that point back, and a batch read past it no longer
//! counts ([`TagLedger::take_batch`]).

use std::cell::Cell;

use rusqlite::Connection;

use crate::indexing::IndexFailureSignal;
use crate::indexing::store::{FoundTags, IndexStore, IndexStoreError, TagProgress};

/// One stretch of rows the pass has read, in id order.
#[derive(Debug)]
pub struct TagBatch {
    /// The progress the stretch was read under.
    pub(crate) read_under: TagProgress,
    /// The first id after the stretch.
    pub(crate) next: i64,
    /// The rows whose tags on disk aren't the ones stored.
    pub(crate) found: Vec<FoundTags>,
}

/// Writer-thread only, so `Cell` needs no lock.
pub(super) struct TagLedger {
    progress: Cell<TagProgress>,
}

impl TagLedger {
    pub(super) fn load(conn: &Connection) -> Self {
        // An unreadable meta table fails the writer on its next write; until then, "nothing read".
        let progress = IndexStore::tag_progress(conn).unwrap_or_else(|_| TagProgress::nothing_read(0));
        Self {
            progress: Cell::new(progress),
        }
    }

    /// Whether any row may still be waiting for its tags.
    pub(super) fn owes(&self) -> bool {
        self.progress.get().unread_from.is_some()
    }

    /// A row went in without its tags. Writes nothing when an earlier row is already owed, which is
    /// every row of a scan but the first.
    pub(super) fn note_unread(&self, conn: &Connection, id: i64, signal: &IndexFailureSignal) {
        let progress = self.progress.get();
        if progress.unread_from.is_some_and(|from| from <= id) {
            return;
        }
        self.set(
            conn,
            TagProgress {
                unread_from: Some(id),
                ..progress
            },
            signal,
        );
    }

    /// Nothing read so far counts: the ids start over, or tags may have changed unseen.
    pub(super) fn start_over(&self, conn: &Connection, signal: &IndexFailureSignal) {
        let generation = self.progress.get().generation + 1;
        self.set(conn, TagProgress::nothing_read(generation), signal);
    }

    /// Store one batch of the pass and move past it. A batch read under a progress that no longer
    /// holds is dropped whole: the pass reads that stretch again.
    pub(super) fn take_batch(&self, conn: &Connection, batch: &TagBatch, signal: &IndexFailureSignal) {
        if batch.read_under != self.progress.get() {
            return;
        }
        let stored = (|| -> Result<TagProgress, IndexStoreError> {
            for found in &batch.found {
                IndexStore::write_found_tags(conn, found)?;
            }
            Ok(TagProgress {
                unread_from: IndexStore::has_row_from(conn, batch.next)?.then_some(batch.next),
                ..batch.read_under
            })
        })();
        match stored {
            Ok(progress) => self.set(conn, progress, signal),
            Err(e) => {
                signal.note(&e, "store a batch of Finder tags");
            }
        }
    }

    fn set(&self, conn: &Connection, progress: TagProgress, signal: &IndexFailureSignal) {
        match IndexStore::set_tag_progress(conn, progress) {
            Ok(()) => self.progress.set(progress),
            Err(e) => {
                // In memory only the pessimistic half may move on without the disk.
                if progress.unread_from.is_some() {
                    self.progress.set(progress);
                }
                signal.note(&e, "store the tag pass's progress");
            }
        }
    }
}
