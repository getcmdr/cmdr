//! Where a ground read puts what it finds: numbered, batched, and in order.

use std::sync::Mutex;
use std::sync::mpsc::SyncSender;

use cmdr_fs::ignore_poison::IgnorePoison;
use tokio_util::sync::CancellationToken;

use super::{GroundBatch, GroundEntry, GroundRootSeen};
use crate::indexing::scanner::{CoveredEntry, EmitPacer};
use crate::indexing::store::UnreadableCause;

/// Entries that make a full batch.
const BATCH_ENTRIES: usize = 2_000;

/// One read's outlet, shared by the threads that list folders.
///
/// Everything goes through one lock, sending included: numbers ascend in the order they're handed out,
/// and a batch can't overtake the one before it, which is what lets a consumer append without sorting.
pub(in crate::indexing) struct GroundSink {
    pending: Mutex<Pending>,
    batches: SyncSender<GroundBatch>,
    /// Stops the read once nobody takes its batches: it leaves nothing behind, so there's nothing left
    /// to read for.
    cancel: CancellationToken,
}

#[derive(Default)]
struct Pending {
    batch: GroundBatch,
    /// When a batch that isn't full goes out anyway, so a sparse tree doesn't look like one with
    /// nothing in it.
    pacer: EmitPacer,
    last_id: i64,
    entries_found: u64,
}

impl GroundSink {
    pub(super) fn new(batches: SyncSender<GroundBatch>, cancel: CancellationToken) -> Self {
        Self {
            pending: Mutex::new(Pending::default()),
            batches,
            cancel,
        }
    }

    /// A root whose reading starts now. Answers its number.
    pub(super) fn root(&self, path: &str, entry: Option<CoveredEntry>) -> i64 {
        let mut pending = self.pending.lock_ignore_poison();
        pending.last_id += 1;
        let id = pending.last_id;
        pending.batch.roots.push(GroundRootSeen {
            path: path.to_string(),
            id,
            entry,
        });
        pending.pacer.waiting();
        id
    }

    /// The whole listing of folder `dir`: each entry, and whether it repeats a hardlink. Answers the
    /// number of the first; the rest follow in order.
    pub(in crate::indexing) fn listing(&self, dir: i64, entries: Vec<(CoveredEntry, bool)>) -> i64 {
        let mut pending = self.pending.lock_ignore_poison();
        let first = pending.last_id + 1;
        pending.last_id += entries.len() as i64;
        pending.entries_found += entries.len() as u64;
        pending.batch.entries.extend(
            (first..)
                .zip(entries)
                .map(|(id, (entry, repeats_a_hardlink))| GroundEntry {
                    id,
                    parent: dir,
                    repeats_a_hardlink,
                    entry,
                }),
        );
        pending.batch.listed.push(dir);
        pending.pacer.waiting();
        if pending.batch.entries.len() >= BATCH_ENTRIES || pending.pacer.is_due() {
            self.send(&mut pending);
        }
        first
    }

    /// Folders the read couldn't or wouldn't look into.
    pub(in crate::indexing) fn unread(&self, dirs: Vec<(i64, String, UnreadableCause)>) {
        if !dirs.is_empty() {
            self.pending.lock_ignore_poison().batch.unread.extend(dirs);
        }
    }

    /// Send what has waited long enough, though nothing new was found: a read parked on one slow folder
    /// finds nothing and would otherwise sit on what it has.
    pub(in crate::indexing) fn tick(&self) {
        let mut pending = self.pending.lock_ignore_poison();
        if pending.pacer.is_due() {
            self.send(&mut pending);
        }
    }

    /// Send what's left.
    pub(super) fn finish(&self) {
        self.send(&mut self.pending.lock_ignore_poison());
    }

    pub(super) fn entries_found(&self) -> u64 {
        self.pending.lock_ignore_poison().entries_found
    }

    fn send(&self, pending: &mut Pending) {
        pending.pacer.sent();
        if self.batches.send(std::mem::take(&mut pending.batch)).is_err() {
            self.cancel.cancel();
        }
    }
}
