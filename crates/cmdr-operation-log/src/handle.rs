//! `OperationLog`: the operation log's state as a value the host builds and
//! holds, instead of process statics.
//!
//! It owns the journal slot (empty until [`OperationLog::open`] fills it), the
//! recording gate, and the writer once opened. A handle starts detached, so an
//! operation opened before the journal journals nothing, and the host opens it
//! once its data dir is known. Two handles share nothing: a test builds its own.
//! `DETAILS.md` § "The seam: an operation's journal, fixed at open".

use cmdr_fs::volume::VolumeId;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use cmdr_fs::ignore_poison::{IgnorePoison, RwLockIgnorePoison};
use cmdr_fs::log_private::LogPrivate;

use super::capture::{FinalizeInputs, IntendedRows, OperationJournal, OwnRollback, WriterJournal};
use super::interrupted::end_interrupted_on_open;
use super::recording::Recording;
use super::retention::{self, RetentionLimitsSource};
use super::rollback::reconcile_rolling_back_on_open;
use super::store::{FileLook, OperationLogStore, OperationLogStoreError, Way};
use super::tree::status::BackfillRegistry;
use super::types::{LoggedNotTransferred, NotRollbackableReason, OperationId, SearchCoverage, SearchCoverageReason};
use super::writer::{
    BackFromPrivateName, EditRecorded, EditSave, FinalizeOutcome, JournalItem, OpenOperation, OperationLogWriter,
};

/// The operation log: a cheap-to-clone handle, every clone sharing one state.
#[derive(Clone)]
pub struct OperationLog {
    inner: Arc<Inner>,
}

struct Inner {
    /// The journal, and the writer behind it, published together in ONE write.
    slot: RwLock<Option<Published>>,
    recording: Recording,
    /// Set by the first [`OperationLog::open`], whatever its outcome.
    open_claimed: AtomicBool,
    /// The tree-summary backfills running now, one per op.
    backfills: Arc<BackfillRegistry>,
    /// The items that left a private name before the log opened
    /// ([`OperationLog::note_back_from_private_name`]); `None` once [`OperationLog::open`] ran.
    back_before_open: Mutex<Option<Vec<BackFromPrivateName>>>,
}

#[derive(Clone)]
struct Published {
    journal: Arc<dyn OperationJournal>,
    /// `None` for a journal a test or bench installed by hand.
    writer: Option<OperationLogWriter>,
}

/// Why [`OperationLog::open`] left the handle without a journal.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// This handle already ran `open`; there's one writer per handle.
    #[error("the operation log is already open")]
    AlreadyOpen,
    /// The store couldn't open the DB (migrate, recreate, or a refused downgrade).
    #[error("the operation log store didn't open: {0}")]
    Store(OperationLogStoreError),
    /// The writer thread couldn't open its connection or start.
    #[error("the operation log writer didn't start: {0}")]
    Writer(OperationLogStoreError),
}

impl OperationLog {
    /// An empty handle: recording on, no journal. It journals nothing until
    /// [`Self::open`].
    pub fn detached() -> Self {
        Self {
            inner: Arc::new(Inner {
                slot: RwLock::new(None),
                recording: Recording::new(),
                open_claimed: AtomicBool::new(false),
                backfills: Arc::default(),
                back_before_open: Mutex::new(Some(Vec::new())),
            }),
        }
    }

    /// Open `db_path` and start journaling into it: the store migrates the schema
    /// forward (or hands an unparseable file to `set_aside` and recreates it, or
    /// refuses a downgrade), the
    /// writer thread starts, the operations a crash left mid-rollback resolve,
    /// the ones it left queued or running end, and only THEN do the writer and the journal become reachable, together.
    /// So a rollback can never be dispatched into a reconcile.
    ///
    /// Once per handle: a second call is [`OpenError::AlreadyOpen`] and touches
    /// nothing, and a failed open leaves the handle without a journal for good,
    /// which the app survives (it runs without history rather than refusing to
    /// start).
    pub fn open(&self, db_path: &Path, set_aside: &dyn Fn(&Path) -> Option<PathBuf>) -> Result<(), OpenError> {
        if self.inner.open_claimed.swap(true, Ordering::SeqCst) {
            return Err(OpenError::AlreadyOpen);
        }
        // Held until the writer is reachable (or won't be), so nothing noted meanwhile is lost
        // between the two.
        let mut waiting = self.inner.back_before_open.lock_ignore_poison();
        let back = waiting.take().unwrap_or_default();
        // The store owns the schema lifecycle; the writer then opens its own
        // write connection over the now-current schema.
        OperationLogStore::open(db_path, set_aside).map_err(OpenError::Store)?;
        let writer = OperationLogWriter::spawn(db_path).map_err(OpenError::Writer)?;
        // Resolve any operation a crash left mid-rollback: from its unfinalized
        // inverse op's recorded outcomes, or straight back to rollbackable when no
        // inverse ever opened. Before anything can journal, so a re-issued
        // rollback resumes cleanly.
        reconcile_rolling_back_on_open(&writer);
        // Every op a crash left queued or running gets its end. After the reconcile,
        // which reads a stale inverse's rows; before publishing, so nothing journaled
        // this launch can look stale.
        end_interrupted_on_open(&writer);
        // What the leftover sweep did before now, for the same reason: no undo may read the
        // rows first.
        for item in back {
            note_back(&writer, item);
        }
        // AFTER the reconcile, whose writes block on their reply: the first build
        // after an upgrade can take seconds on a big journal, and `open` runs on the
        // app's main thread. Queued here, it runs on the writer thread, and what's
        // journaled meanwhile waits behind it (`store/tree_indexes.rs`). The registry
        // hears how the build settled, and the host tells any tree waiting on it. A build
        // that couldn't finish runs again at the next open.
        if let Err(e) = writer.build_tree_indexes(Arc::clone(&self.inner.backfills)) {
            log::warn!(target: "operation_log", "couldn't queue the item tree's folder indexes: {e}");
        }
        *self.inner.slot.write_ignore_poison() = Some(Published {
            journal: Arc::new(WriterJournal::new(writer.clone())),
            writer: Some(writer),
        });
        drop(waiting);
        log::debug!(target: "operation_log", "operation log ready at {}", LogPrivate::file_path(db_path));
        Ok(())
    }

    /// Turn recording of new operations on or off. Operations already open keep
    /// the decision they were opened with.
    pub fn set_recording(&self, enabled: bool) {
        self.inner.recording.set_enabled(enabled);
    }

    /// A Retry of `op_id` started `retried_as`, which the history ties together
    /// ([`OperationDetail::retried_as`](super::query::OperationDetail::retried_as)). Nothing without a journal.
    pub fn note_retried(&self, op_id: &OperationId, retried_as: &OperationId) {
        if let Some(writer) = self.writer()
            && let Err(e) = writer.note_retried(op_id, retried_as)
        {
            log::warn!(target: "operation_log", "note_retried({op_id}) failed: {e}");
        }
    }

    /// An item a batch rename left under its private name has a name again, given to it by the
    /// write engine's leftover sweep: the rename's rows say so from here on, so its undo does the
    /// right thing. The sweep can run before [`Self::open`], which then writes it down before any
    /// undo can start. Blocks until it's written. ❗ Never on an async worker.
    pub fn note_back_from_private_name(&self, back: BackFromPrivateName) {
        let mut waiting = self.inner.back_before_open.lock_ignore_poison();
        if let Some(waiting) = waiting.as_mut() {
            waiting.push(back);
            return;
        }
        drop(waiting);
        if let Some(writer) = self.writer() {
            note_back(&writer, back);
        }
    }

    /// The writer, once [`Self::open`] succeeded: for rollback, which journals its
    /// inverse op through it directly, and for the read side's DB path.
    pub fn writer(&self) -> Option<OperationLogWriter> {
        self.inner.slot.read_ignore_poison().as_ref()?.writer.clone()
    }

    /// The tree-summary backfills running on this log, one per op: what the tree view
    /// asks to answer `Building`, what `TreeBackfill::start` claims an op in, and where
    /// a host cancels one.
    pub fn tree_backfills(&self) -> &Arc<BackfillRegistry> {
        &self.inner.backfills
    }

    /// Prune by age and size now and on a slow timer, on `runtime`, with the
    /// limits `limits` reads fresh each tick. Does nothing until [`Self::open`]
    /// succeeded.
    pub fn spawn_retention(&self, runtime: &cmdr_fs::rt::Runtime, limits: RetentionLimitsSource) {
        if let Some(writer) = self.writer() {
            retention::spawn(runtime, writer, limits);
        }
    }

    /// Open an operation's journal. Decides ONCE whether the operation is
    /// journaled: with recording off, or no journal yet, it journals nothing for
    /// its whole life, even if either changes before it finalizes.
    pub fn journal_open(&self, open: OpenOperation) -> OpJournal {
        let journal = if self.inner.recording.is_enabled() {
            self.current_journal()
        } else {
            None
        };
        let op_id = open.op_id.clone();
        if let Some(journal) = &journal {
            journal.open(open);
        }
        OpJournal { op_id, journal }
    }

    /// Whether an operation opened now would be journaled: recording is on and there's a journal.
    /// What a caller that may only run undoable work asks first, since nothing can be undone that
    /// was never recorded.
    pub fn would_journal(&self) -> bool {
        self.inner.recording.is_enabled() && self.current_journal().is_some()
    }

    /// Records one landed save of an editing session: the first makes the session's entry, already
    /// ended and (with its original kept) undoable, and each later one brings its size, date, and
    /// time up to date. Blocks until it's written. ❗ Never on an async worker.
    ///
    /// Switched off, recording makes no new entry, but one that's there stays true: its undo
    /// compares the file with what the last save left.
    pub fn record_edit_save(&self, save: EditSave) -> EditRecorded {
        let Some(writer) = self.writer() else {
            return EditRecorded::NotRecorded;
        };
        let op_id = save.op_id.clone();
        writer
            .record_edit_save(save, self.inner.recording.is_enabled())
            .unwrap_or_else(|e| {
                log::warn!(target: "operation_log", "recording a save of edit {op_id} failed: {e}");
                EditRecorded::NotRecorded
            })
    }

    /// The original kept for edit `op_id` is gone (its time was up, or the OS cleared its temp
    /// folder), so its entry says why it can't be rolled back from here on. Answers whether it does
    /// now because of this: an entry that was rolled back, or already couldn't be, stays as it is.
    /// One being rolled back right now does too, and the undo itself says it when it finds no
    /// original. Blocks until it's written. ❗ Never on an async worker.
    pub fn note_edit_original_gone(&self, op_id: &OperationId) -> bool {
        let Some(writer) = self.writer() else { return false };
        writer.note_edit_original_gone(op_id).unwrap_or_else(|e| {
            log::warn!(target: "operation_log", "noting that edit {op_id}'s original is gone failed: {e}");
            false
        })
    }

    fn current_journal(&self) -> Option<Arc<dyn OperationJournal>> {
        Some(Arc::clone(&self.inner.slot.read_ignore_poison().as_ref()?.journal))
    }

    /// Put `journal` in the slot (or empty it) with no writer, bypassing
    /// [`Self::open`]: a test's `CapturingJournal` or temp-DB `WriterJournal`, or
    /// the transfer bench's.
    #[cfg(any(test, feature = "testing"))]
    pub fn set_journal(&self, journal: Option<Arc<dyn OperationJournal>>) {
        *self.inner.slot.write_ignore_poison() = journal.map(|journal| Published { journal, writer: None });
    }
}

fn note_back(writer: &OperationLogWriter, back: BackFromPrivateName) {
    if let Err(e) = writer.note_back_from_private_name(back) {
        log::warn!(target: "operation_log", "a rename's rows don't say where its item is now: {e}");
    }
}

/// What a finalize wrote when nothing was journaled.
const NOTHING_WRITTEN: FinalizeOutcome = FinalizeOutcome {
    rollback_unit_rows: 0,
    search_only_rows: 0,
    awaits_undo: true,
};

/// One operation's journal, fixed when it opened: the operation is wholly
/// journaled or wholly not. Every method no-ops for an unjournaled operation.
///
/// The operation carries it from open to finalize (the write engine keeps it in
/// the operation's scope); a clone is the same operation's journal.
#[derive(Clone)]
pub struct OpJournal {
    op_id: OperationId,
    journal: Option<Arc<dyn OperationJournal>>,
}

impl OpJournal {
    /// The operation this journal records.
    pub fn op_id(&self) -> &OperationId {
        &self.op_id
    }

    /// Record item rows (buffered and batched by the journal).
    pub fn record_items(&self, items: Vec<JournalItem>) {
        if let Some(journal) = &self.journal {
            journal.record_items(&self.op_id, items);
        }
    }

    /// How many items a metadata write intends at a time: how many rows a crash can leave pending,
    /// and how often the operation waits for the database.
    pub const INTENDED_CHUNK: usize = 256;

    /// Record `rows` as about to be written, at most [`Self::INTENDED_CHUNK`] of them, in the order
    /// their items will be, and wait until the history has them. The caller then writes, reports
    /// each write, and settles. Where the history can't take them, the same calls record each write
    /// after it. ❗ Waits for the database, so an async caller goes through a blocking thread.
    pub fn intend(&self, rows: Vec<JournalItem>) -> IntendedRows {
        IntendedRows::commit(&self.op_id, self.journal.as_ref(), rows)
    }

    /// Record a batch of the originals a compress packed, out of `total` in all, for its
    /// undo to check ([`OperationJournal::record_originals`]).
    pub fn record_originals(&self, total: u64, originals: Vec<JournalItem>) {
        if let Some(journal) = &self.journal {
            journal.record_originals(&self.op_id, total, originals);
        }
    }

    /// Downgrade the operation's search coverage (worst wins).
    pub fn note_coverage(&self, coverage: SearchCoverage, reason: Option<SearchCoverageReason>) {
        if let Some(journal) = &self.journal {
            journal.note_search_coverage(&self.op_id, coverage, reason);
        }
    }

    /// Rule the operation out of rollback for a reason only the driver can see
    /// (a directory merge, a conflict resolved after the rows were written).
    /// Beats the per-kind eligibility at finalize.
    pub fn note_not_rollbackable(&self, reason: NotRollbackableReason) {
        if let Some(journal) = &self.journal {
            journal.note_not_rollbackable(&self.op_id, reason);
        }
    }

    /// Take back the rows recorded for `sources` and everything under them
    /// ([`OperationJournal::retract_sources`]): how many rows went for each, `None` when the log
    /// couldn't say. An unjournaled operation has nothing recorded, so it took zero.
    pub fn retract_sources(&self, volume_id: &VolumeId, sources: Vec<(String, String)>) -> Option<Vec<u64>> {
        match &self.journal {
            Some(journal) => journal.retract_sources(&self.op_id, volume_id, sources),
            None => Some(vec![0; sources.len()]),
        }
    }

    /// Hear what a rollback that was part of the operation's cancel did
    /// ([`OperationJournal::record_own_rollback`]).
    pub fn record_own_rollback(&self, own: OwnRollback) {
        if let Some(journal) = &self.journal {
            journal.record_own_rollback(&self.op_id, own);
        }
    }

    /// Hear that a move left an original standing though its copy landed
    /// ([`OperationJournal::record_original_left`]).
    pub fn record_original_left(&self, source: (&VolumeId, String, String), read_as: FileLook) {
        if let Some(journal) = &self.journal {
            journal.record_original_left(&self.op_id, source, read_as);
        }
    }

    /// Hear that `kept` originals stay for want of a date, though their copies landed
    /// ([`OperationJournal::count_originals_kept`]).
    pub fn note_originals_kept(&self, kept: usize) {
        if let Some(journal) = &self.journal {
            journal.count_originals_kept(&self.op_id, i64::try_from(kept).unwrap_or(i64::MAX));
        }
    }

    /// Hear that this delete took `gone` of the originals the finished move `moved_by` had kept.
    pub fn note_originals_gone(&self, moved_by: &OperationId, gone: usize) {
        if let Some(journal) = &self.journal {
            journal.count_originals_kept(moved_by, -i64::try_from(gone).unwrap_or(i64::MAX));
        }
    }

    /// Whether anything told here is kept: not with recording off, or no history to write to.
    #[must_use]
    pub fn is_recording(&self) -> bool {
        self.journal.is_some()
    }

    /// Hear what the transfer couldn't bring over ([`OperationJournal::record_not_transferred`]).
    pub fn record_not_transferred(&self, list: LoggedNotTransferred) {
        if let Some(journal) = &self.journal {
            journal.record_not_transferred(&self.op_id, list);
        }
    }

    /// Hear where the folders a transfer runs between really are ([`OperationJournal::record_ways`]).
    pub fn record_ways(&self, ways: Vec<Way>) {
        if let Some(journal) = self.journal.as_ref().filter(|_| !ways.is_empty()) {
            journal.record_ways(&self.op_id, ways);
        }
    }

    /// Keep the rows recorded from here on in memory: they say where files WILL be
    /// ([`OperationJournal::hold_rows`]).
    pub fn hold_rows(&self) {
        if let Some(journal) = &self.journal {
            journal.hold_rows(&self.op_id);
        }
    }

    /// The held rows are true now ([`OperationJournal::release_rows`]).
    pub fn release_rows(&self) {
        if let Some(journal) = &self.journal {
            journal.release_rows(&self.op_id);
        }
    }

    /// Finalize the operation, returning the durable per-`row_role` counts. Zero
    /// counts for an unjournaled operation.
    pub fn finalize(self, inputs: FinalizeInputs) -> FinalizeOutcome {
        match &self.journal {
            Some(journal) => journal.finalize(&self.op_id, inputs),
            None => NOTHING_WRITTEN,
        }
    }
}

#[cfg(test)]
mod tests;
