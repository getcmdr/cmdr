//! The capture layer: the `OperationJournal` trait and its production
//! (`WriterJournal`), disabled (`NoopJournal`), and test (`CapturingJournal`)
//! implementations, plus the pure eligibility and completeness logic.
//!
//! Capture rides the managed operation pipeline through a per-item observer in the op's scope, NOT by
//! decorating `OperationEventSink`. It feeds the [`writer`](crate::writer) and, crucially, computes the
//! two data-safety decisions the writer deliberately does NOT (`writer.rs` stores terminal state, never
//! judges it):
//!
//! - **Eligibility** ([`compute_eligibility`]): the per-kind rollback rule, from the op `kind`, whether any
//!   item overwrote, and, for `archive_edit`, the driver-supplied subkind + net-new flag.
//! - **Completeness** ([`apply_completeness`]): the per-`row_role` issued-vs-written check. A dropped/errored
//!   `rollback_unit` row degrades the op to `not_rollbackable(journal_incomplete)`; a dropped `search_only`
//!   row degrades `search_coverage` to `top_level_only(search_row_incomplete)`. This compares the
//!   `record_item` calls the op actually ISSUED (items reached) against the rows durably written, NOT the
//!   planned `item_count`, so a canceled/failed op stays rollbackable for what it reached.

use cmdr_fs::volume::VolumeId;
#[cfg(any(test, feature = "testing"))]
use std::collections::HashSet;
use std::sync::Arc;
#[cfg(any(test, feature = "testing"))]
use std::sync::Mutex;

use cmdr_fs::ignore_poison::IgnorePoison;

use open_ops::{IssuedCounts, OpAccum, OpenOps};

use super::store::{FileLook, Way};
use super::types::{
    ArchiveSubkind, ExecutionStatus, NotRollbackableReason, OpKind, OperationId, RollbackState, RowRole,
    SearchCoverage, SearchCoverageReason,
};
use super::writer::{
    FinalizeOperation, FinalizeOutcome, JournalItem, OpenOperation, OperationLogWriter, SourceItem, SourceItems,
};

/// A chunk of metadata writes, recorded before it happens.
mod intended;
/// The open operations' accumulated state, and the timer that flushes it.
mod open_ops;
/// What an operation's own rollback leaves in the history.
mod own_rollback;
pub use own_rollback::OwnRollback;

pub use intended::IntendedRows;

/// The per-item observer that journals a managed operation. Sibling to
/// `OperationEventSink` (UI events), which stays unextended: each operation
/// reaches this through the `OpJournal` it opened from an
/// [`OperationLog`](super::OperationLog) (`DETAILS.md` § "The seam: an
/// operation's journal, fixed at open"). `OperationLog::open` installs a
/// [`WriterJournal`]; a test installs a `CapturingJournal`; with no journal (the
/// DB failed to open), every call no-ops.
///
/// The journal NEVER fails the operation: every method swallows its own errors
/// (logged), because the file operation's data safety outranks the journal's
/// completeness.
pub trait OperationJournal: Send + Sync {
    /// Open the operation row (typically `Running`). Called once at op start.
    fn open(&self, open: OpenOperation);

    /// Record a batch of item rows for an open operation. Accumulates the
    /// issued-count and overwrote signals the finalize decisions need.
    fn record_items(&self, op_id: &OperationId, items: Vec<JournalItem>);

    /// Commit `items` as pending rows before their items are written, all of them or none, and wait
    /// until they are: the first one's `seq`, the others following it in order. `None` when they
    /// aren't there, and the caller records each write after it, as any other row. Waits for the
    /// database, ❌ with no lock held, so an async caller goes through a blocking thread. The answer
    /// here is a journal that can't record ahead.
    ///
    /// Every row answered for gets a [`Self::settle_items`], or stays pending.
    fn intend_items(&self, _op_id: &OperationId, _items: Vec<JournalItem>) -> Option<i64> {
        None
    }

    /// What became of rows [`Self::intend_items`] committed: `written` landed, each row carrying
    /// its `seq` and the values the write left, and the ones at `never_written` never happened.
    fn settle_items(&self, _op_id: &OperationId, _written: Vec<JournalItem>, _never_written: Vec<i64>) {}

    /// Record a batch of the originals a compress packed, out of `total` in all
    /// (`writer/originals.rs`), each batch's `seq`s going on from the last one's. Only an
    /// item's source side, entry type, size, and date are kept. They're not items: no
    /// search, history tree, or eligibility reads them, only the undo.
    fn record_originals(&self, op_id: &OperationId, total: u64, originals: Vec<JournalItem>);

    /// Downgrade this op's search coverage (worst-wins, idempotent). The trash /
    /// same-FS-move drivers call this when the `search_only` leaf subtree is
    /// capped / index-absent / stale / not-live. Default `Full`
    /// needs no call.
    fn note_search_coverage(&self, op_id: &OperationId, coverage: SearchCoverage, reason: Option<SearchCoverageReason>);

    /// Record that this op can't be reversed, for a reason only the DRIVER can
    /// see — the per-kind rule in [`compute_eligibility`] can't derive it from
    /// the item rows. A directory merge is the case that matters: its one row
    /// names a destination that also holds files the op never touched, and no
    /// `overwrote` bit says so. First note wins (every note reaches the same
    /// verdict), and a note always beats the computed eligibility.
    fn note_not_rollbackable(&self, op_id: &OperationId, reason: NotRollbackableReason);

    /// Take back every row recorded for `sources` (each an item's folder and leaf name, spelled as
    /// a row's source is, all on `volume_id`) and everything under them, the buffered ones and
    /// the durable ones, with their share of the issued counts and of the tree summary. A staged
    /// write records where a file will live, and a Skip met when it lands says it never will.
    /// Answers how many rows it took back for each, in the order given, or `None` when the writer
    /// couldn't say they're gone, so the caller must treat the op as it would have without a
    /// retraction (not rollbackable). A caller that knows phase 2 staged something for a source
    /// treats a zero as unconfirmed too: a key that matched nothing leaves the rows in place. One
    /// pass over the op's rows however many sources: ❌ never call it once per source.
    ///
    /// Safe from any thread: it holds the op's send-order lock, which `record_items` holds across
    /// taking a batch and sending it, so no batch can land after the retraction that should have
    /// covered it.
    fn retract_sources(
        &self,
        op_id: &OperationId,
        volume_id: &VolumeId,
        sources: Vec<(String, String)>,
    ) -> Option<Vec<u64>>;

    /// Hear what a rollback that was part of this op's cancel did, so the history knows it as it
    /// knows a Roll back of its own: without this, the op would still be offered for an undo of
    /// items that are home, or that a later operation moved since. Kept until [`Self::finalize`],
    /// since the rows of the folders the op made are only recorded after its rollback.
    fn record_own_rollback(&self, op_id: &OperationId, own: OwnRollback);

    /// Hear that a move left the original at `source` (volume, folder, and name, as its row spells it)
    /// standing though its copy landed, and how the move read it (`rollback/came_home.rs`).
    fn record_original_left(&self, _op_id: &OperationId, _source: (&VolumeId, String, String), _read_as: FileLook) {}

    /// Hear that `kept` more of the originals of the move `op_id` stay for want of a date, or fewer: a
    /// later delete took some. The history counts those as copied.
    fn count_originals_kept(&self, _op_id: &OperationId, _kept: i64) {}

    /// Hear where the folders a transfer runs between really are, before it writes anything
    /// (`store/ways.rs`): an undo trusts a link on the way to either end only while it leads there.
    fn record_ways(&self, _op_id: &OperationId, _ways: Vec<Way>) {}

    /// From here on this op's rows say where files WILL be: a staged write records them while the
    /// files still sit in its staging folder. So they stay in memory until [`Self::release_rows`]
    /// or the op's end, up to a bound (`open_ops.rs`, `HELD_BATCH`), and a crash before then leaves
    /// no row for a file that never arrived.
    fn hold_rows(&self, op_id: &OperationId);

    /// What the held rows say is true now: hand them over, and stop holding.
    fn release_rows(&self, op_id: &OperationId);

    /// Finalize the operation: compute eligibility from the accumulated
    /// overwrote flags plus `inputs`, apply the per-`row_role` completeness
    /// downgrade, store the terminal state, and return the durable per-role
    /// counts. Acts as a barrier for this op's prior records.
    fn finalize(&self, op_id: &OperationId, inputs: FinalizeInputs) -> FinalizeOutcome;
}

/// The terminal inputs the CALLER supplies at finalize — the parts the journal
/// can't observe from item rows. Eligibility, coverage, and completeness are
/// computed by the journal from these plus its accumulated per-op state.
#[derive(Debug, Clone)]
pub struct FinalizeInputs {
    /// The op's lifecycle result (`done` / `failed` / `canceled`). A failed or
    /// canceled op still journals and stays rollbackable for what it reached
    /// so this does NOT force `not_rollbackable`.
    pub execution_status: ExecutionStatus,
    /// What the operation did, which picks the per-kind eligibility rule.
    pub kind: OpKind,
    /// The `archive_edit` subkind, supplied by the capturing driver (the journal
    /// can't derive it); `None` for non-archive ops.
    pub archive_subkind: Option<ArchiveSubkind>,
    /// For `archive_edit`/`compress`: was the archive net-new (vs overwriting a
    /// prior archive)? Ignored for other kinds.
    pub net_new: bool,
    /// When the operation ended (opaque epoch integer; the caller owns the clock).
    pub ended_at: i64,
    /// The scanned planned total, refining the provisional count stored at `open`
    /// (the header-aggregate rider). `None` leaves the open-time value in place — the caller can't
    /// observe a real total.
    pub item_count: Option<u64>,
    /// Items the operation finished.
    pub items_done: u64,
    /// Items it left out, or `None` when the caller didn't count them.
    pub items_skipped: Option<u64>,
    /// How many items it brought somewhere, changed, or took away: `items_done` without the ones a
    /// finished operation found in place already. Held against the rows, which should name every one of them.
    /// ❗ Zero only when surely nothing changed: whatever may have counts as one.
    pub landed: u64,
    /// Bytes it moved or wrote.
    pub bytes_total: u64,
    /// A dev-only summary for the Debug panel and the dump bin; never shown to users.
    pub dev_summary: Option<String>,
}

/// Compute the stored rollback eligibility from what actually happened. Pure
/// so the per-kind table is tested in isolation. `any_overwrote` is true iff some
/// recorded item overwrote an existing destination; `archive_subkind` + `net_new`
/// are the driver-supplied archive facts (`None`/false otherwise).
///
/// Note: `execution_status` is deliberately NOT an input — a failed or canceled
/// op stays rollbackable for the items it reached. Only the per-kind rule
/// and the overwrite/net-new facts decide eligibility.
pub(crate) fn compute_eligibility(
    kind: OpKind,
    any_overwrote: bool,
    archive_subkind: Option<ArchiveSubkind>,
    net_new: bool,
) -> (RollbackState, Option<NotRollbackableReason>) {
    match kind {
        // Deleting the copies / moving back is safe only if nothing was
        // overwritten (the originals would be gone).
        OpKind::Copy | OpKind::Move => {
            if any_overwrote {
                (RollbackState::NotRollbackable, Some(NotRollbackableReason::Overwrote))
            } else {
                (RollbackState::Rollbackable, None)
            }
        }
        // A permanent delete can't be restored.
        OpKind::Delete => (
            RollbackState::NotRollbackable,
            Some(NotRollbackableReason::PermanentDelete),
        ),
        // Restore-from-trash / rename-back / remove-if-net-new: the precondition
        // is rechecked at rollback time, so these open rollbackable.
        // A tag write's undo rechecks that each file still carries what the write left, and
        // an attributes change's that each item still reads the values the change left.
        OpKind::Trash
        | OpKind::Rename
        | OpKind::CreateFolder
        | OpKind::CreateFile
        | OpKind::Tag
        | OpKind::Attributes => (RollbackState::Rollbackable, None),
        // Only an UNDO of an edit is finalized through here (a session's own entry says what was
        // kept, `writer/edits.rs`), and it keeps no copy of the version it replaced.
        OpKind::Edit => (RollbackState::NotRollbackable, Some(NotRollbackableReason::Overwrote)),
        OpKind::ArchiveEdit => match archive_subkind {
            // Compress: deleting the archive is safe only if it was net-new (an
            // overwrite discarded the prior bytes). The rollback rechecks the
            // archive is unchanged before deleting (the rollback engine's drift check).
            Some(ArchiveSubkind::Compress) => {
                if net_new {
                    (RollbackState::Rollbackable, None)
                } else {
                    (
                        RollbackState::NotRollbackable,
                        Some(NotRollbackableReason::ArchiveOverwrite),
                    )
                }
            }
            // Zip-inner edit + extract: no v1 rollback (result need not be
            // byte-identical; designed to become rollbackable later).
            Some(ArchiveSubkind::Edit) | Some(ArchiveSubkind::Extract) | None => (
                RollbackState::NotRollbackable,
                Some(NotRollbackableReason::ZipEditUnsupported),
            ),
        },
    }
}

/// An operation is offered for an undo only while a row of it awaits one, whatever its kind and
/// ending. Without one, `landed` tells an operation that did nothing from one whose record misses
/// something (a batch rename cancelled between a landed copy and its original): only the first may
/// say there's nothing to undo. Any other state already says why there's no undo, or that one ran.
fn only_with_something_to_undo(
    decided: (RollbackState, Option<NotRollbackableReason>),
    awaits_undo: bool,
    landed: u64,
) -> (RollbackState, Option<NotRollbackableReason>) {
    if decided.0 != RollbackState::Rollbackable || awaits_undo {
        return decided;
    }
    let reason = if landed == 0 {
        NotRollbackableReason::NothingToUndo
    } else {
        NotRollbackableReason::JournalIncomplete
    };
    (RollbackState::NotRollbackable, Some(reason))
}

/// Apply the per-`row_role` completeness downgrade. A `rollback_unit`
/// shortfall (a dropped/errored reversal row) forces
/// `not_rollbackable(journal_incomplete)` — a missing row is invisible to
/// rollback, so a lossy journal must never claim rollbackability. A `search_only`
/// shortfall (a dropped search leaf) downgrades coverage to
/// `top_level_only(search_row_incomplete)`, never touching rollbackability. The
/// two populations are scoped independently so a dropped search leaf can't kill a
/// perfectly-journaled trash op's rollback, and a dropped reversal row can't be
/// masked as a mere coverage gap.
pub(crate) fn apply_completeness(
    state: RollbackState,
    reason: Option<NotRollbackableReason>,
    coverage: SearchCoverage,
    coverage_reason: Option<SearchCoverageReason>,
    issued: IssuedCounts,
    written: FinalizeOutcome,
) -> (
    RollbackState,
    Option<NotRollbackableReason>,
    SearchCoverage,
    Option<SearchCoverageReason>,
) {
    let (mut rb, mut rr) = (state, reason);
    if written.rollback_unit_rows < issued.rollback_unit {
        rb = RollbackState::NotRollbackable;
        rr = Some(NotRollbackableReason::JournalIncomplete);
    }
    let (mut cov, mut cvr) = (coverage, coverage_reason);
    if written.search_only_rows < issued.search_only && cov == SearchCoverage::Full {
        cov = SearchCoverage::TopLevelOnly;
        cvr = Some(SearchCoverageReason::SearchRowIncomplete);
    }
    (rb, rr, cov, cvr)
}

// ── Production journal: feeds the writer ─────────────────────────────────────

/// The production journal: forwards to the single [`OperationLogWriter`] thread
/// and owns the eligibility + completeness decisions at finalize. A row waits here for
/// a full batch, the operation's end, or the flush timer, whichever comes first
/// (`capture/open_ops.rs`).
pub struct WriterJournal {
    /// Shared with the flush timer's thread.
    open: Arc<OpenOps>,
    /// Test-only: when set, the next `rollback_unit` item is counted as issued
    /// but NOT forwarded to the writer, simulating a dropped/errored row so the
    /// completeness path can be exercised end-to-end.
    #[cfg(test)]
    drop_next_rollback_row: std::sync::atomic::AtomicBool,
}

/// The flush timer goes with its journal, and takes nothing to the writer on its way out.
impl Drop for WriterJournal {
    fn drop(&mut self) {
        self.open.stop_timer();
    }
}

impl WriterJournal {
    /// A journal over `writer`, with no operation open yet, and its flush timer running.
    pub fn new(writer: OperationLogWriter) -> Self {
        let journal = Self::over(OpenOps::new(writer));
        open_ops::start_timer(&journal.open);
        journal
    }

    fn over(open: OpenOps) -> Self {
        Self {
            open: Arc::new(open),
            #[cfg(test)]
            drop_next_rollback_row: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// A journal whose clock moves only through [`Self::step_clock`], and whose timer looks
    /// only when [`Self::fire_timer`] says so.
    #[cfg(test)]
    pub(crate) fn stepped(writer: OperationLogWriter) -> Self {
        Self::over(OpenOps::stepped(writer))
    }

    /// [`Self::stepped`] with the timer's real thread, which a step of the clock wakes.
    #[cfg(test)]
    pub(crate) fn stepped_with_timer(writer: OperationLogWriter) -> Self {
        let journal = Self::stepped(writer);
        open_ops::start_timer(&journal.open);
        journal
    }

    /// Move a [`Self::stepped`] journal's clock on by `by`.
    #[cfg(test)]
    pub(crate) fn step_clock(&self, by: std::time::Duration) {
        self.open.step_clock(by);
    }

    /// How often the timer's thread has gone to sleep.
    #[cfg(test)]
    pub(crate) fn timer_sleeps(&self) -> u64 {
        self.open.timer_sleeps()
    }

    /// Do what the timer does each time it wakes, on this thread.
    #[cfg(test)]
    pub(crate) fn fire_timer(&self) {
        self.open.offer_due(&mut self.open.ops());
    }

    /// Hand every waiting row to the writer the way the timer does, by letting its time pass:
    /// so a test can have some rows durable and others still waiting.
    #[cfg(test)]
    pub(crate) fn flush_by_timer(&self) {
        self.step_clock(open_ops::FLUSH_INTERVAL);
        self.fire_timer();
    }

    /// Test seam: the writer this journal records through, so a full-loop test can
    /// journal a real operation and then drive `rollback::execute_rollback` over the
    /// very rows the capture layer wrote (rather than rows a test hand-seeded).
    #[cfg(any(test, feature = "testing"))]
    pub fn writer(&self) -> &OperationLogWriter {
        &self.open.writer
    }

    /// Test seam: drop the next `rollback_unit` row on the floor (still counted
    /// as issued), to exercise the `journal_incomplete` downgrade.
    #[cfg(test)]
    pub fn arm_drop_next_rollback_row(&self) {
        self.drop_next_rollback_row
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl OperationJournal for WriterJournal {
    fn open(&self, open: OpenOperation) {
        self.open.ops().insert(open.op_id.clone(), OpAccum::default());
        if let Err(e) = self.open.writer.open_operation(open) {
            log::warn!(target: "operation_log", "journal open failed: {e}");
        }
    }

    fn record_items(&self, op_id: &OperationId, items: Vec<JournalItem>) {
        if items.is_empty() {
            return;
        }
        let Some(order) = self.open.send_order(op_id) else {
            // Its row counts are settled, so a row now would contradict them.
            log::warn!(target: "operation_log", "record_items({op_id}): {} rows after the operation ended", items.len());
            return;
        };
        let _sending = order.lock_ignore_poison();
        // Accumulate the issued counts + overwrote signal for the finalize
        // decisions, keep the rows waiting, and take a full batch out under the lock
        // (a batched writer message instead of one per leaf).
        let batch = {
            let mut ops = self.open.ops();
            let Some(accum) = ops.get_mut(op_id) else { return };
            let none_waited = accum.waiting.is_empty();
            for mut item in items {
                // Assign the op-monotonic seq here so record points never track
                // it; recording order IS the seq order.
                item.seq = accum.next_seq;
                accum.next_seq += 1;
                accum.issued.add(item.row_role, 1);
                accum.any_overwrote |= item.overwrote;
                #[cfg(test)]
                if item.row_role == RowRole::RollbackUnit
                    && self
                        .drop_next_rollback_row
                        .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    // Counted as issued above, but not kept: a simulated drop.
                    continue;
                }
                accum.waiting.push(item, || self.open.now());
            }
            let batch = accum.waiting.take_full_batch();
            if none_waited && !accum.waiting.is_empty() {
                self.open.wake_timer();
            }
            batch
        };
        // Forward OUTSIDE the ops lock: `record_items` can block briefly under
        // writer backpressure, and holding the per-op map lock across that would
        // serialize unrelated ops.
        self.open.send(op_id, batch.unwrap_or_default());
    }

    fn intend_items(&self, op_id: &OperationId, mut items: Vec<JournalItem>) -> Option<i64> {
        let mut intended = IssuedCounts::default();
        // The `seq`s are taken under the lock, and the wait is outside it.
        let first_seq = {
            let mut ops = self.open.ops();
            let accum = ops.get_mut(op_id).filter(|accum| !accum.records_after)?;
            let first_seq = accum.next_seq;
            for item in &mut items {
                item.seq = accum.next_seq;
                accum.next_seq += 1;
                intended.add(item.row_role, 1);
            }
            first_seq
        };
        let committed = self.open.writer.intend_items(op_id, items);
        let mut ops = self.open.ops();
        let accum = ops.get_mut(op_id)?;
        match committed {
            Ok(()) => {
                accum.issued.add(RowRole::RollbackUnit, intended.rollback_unit);
                accum.issued.add(RowRole::SearchOnly, intended.search_only);
                Some(first_seq)
            }
            Err(e) => {
                log::warn!(target: "operation_log", "couldn't record ahead of a write, so from here on each row follows its own ({op_id}): {e}");
                accum.records_after = true;
                None
            }
        }
    }

    fn settle_items(&self, op_id: &OperationId, written: Vec<JournalItem>, never_written: Vec<i64>) {
        if let Some(accum) = self.open.ops().get_mut(op_id) {
            // Only a reversal unit is ever intended.
            accum.issued.sub(RowRole::RollbackUnit, never_written.len() as u64);
        }
        if let Err(e) = self.open.writer.settle_items(op_id, written, never_written) {
            log::warn!(target: "operation_log", "journal settle_items failed: {e}");
        }
    }

    fn record_originals(&self, op_id: &OperationId, total: u64, originals: Vec<JournalItem>) {
        if let Err(e) = self.open.writer.record_originals(op_id, total, originals) {
            log::warn!(target: "operation_log", "journal record_originals failed: {e}");
        }
    }

    fn note_search_coverage(
        &self,
        op_id: &OperationId,
        coverage: SearchCoverage,
        reason: Option<SearchCoverageReason>,
    ) {
        // Worst-wins: only a downgrade FROM `Full` sticks (there is no coverage
        // state below `TopLevelOnly`, so the first downgrade's reason is kept).
        if coverage == SearchCoverage::Full {
            return;
        }
        let mut ops = self.open.ops();
        let Some(accum) = ops.get_mut(op_id) else { return };
        if accum.coverage == SearchCoverage::Full {
            accum.coverage = coverage;
            accum.coverage_reason = reason;
        }
    }

    fn note_not_rollbackable(&self, op_id: &OperationId, reason: NotRollbackableReason) {
        if let Some(accum) = self.open.ops().get_mut(op_id) {
            accum.noted_not_rollbackable.get_or_insert(reason);
        }
    }

    fn retract_sources(
        &self,
        op_id: &OperationId,
        volume_id: &VolumeId,
        sources: Vec<(String, String)>,
    ) -> Option<Vec<u64>> {
        let sources = SourceItem::on_volume(volume_id, sources);
        let order = self.open.send_order(op_id);
        let _sending = order.as_ref().map(|order| order.lock_ignore_poison());
        // The rows still waiting never reached the writer: drop them here, and their share
        // of what was issued.
        let mut taken_per_source = vec![0; sources.len()];
        {
            let keyed = SourceItems::new(&sources);
            if let Some(accum) = self.open.ops().get_mut(op_id) {
                for (at, item) in accum.waiting.take_back(&keyed) {
                    accum.issued.sub(item.row_role, 1);
                    taken_per_source[at] += 1;
                }
            }
        }
        // The rest are durable by now, or queued ahead of this message.
        match self.open.writer.retract_sources(op_id, sources) {
            Ok(taken) => {
                if let Some(accum) = self.open.ops().get_mut(op_id) {
                    accum.issued.sub(RowRole::RollbackUnit, taken.rollback_unit);
                    accum.issued.sub(RowRole::SearchOnly, taken.search_only);
                }
                for (total, durable) in taken_per_source.iter_mut().zip(taken.per_source) {
                    *total += durable;
                }
                Some(taken_per_source)
            }
            Err(e) => {
                log::warn!(target: "operation_log", "journal retract_sources failed: {e}");
                None
            }
        }
    }

    fn record_own_rollback(&self, op_id: &OperationId, own: OwnRollback) {
        if let Some(accum) = self.open.ops().get_mut(op_id) {
            accum.own_rollback = Some(own);
        }
    }

    fn record_original_left(&self, op_id: &OperationId, source: (&VolumeId, String, String), read_as: FileLook) {
        self.open.note_original_left(op_id, source, read_as);
    }

    fn count_originals_kept(&self, op_id: &OperationId, kept: i64) {
        if let Err(e) = self.open.writer.count_originals_kept(op_id, kept) {
            log::warn!(target: "operation_log", "count_originals_kept({op_id}) failed: {e}");
        }
    }

    fn record_ways(&self, op_id: &OperationId, ways: Vec<Way>) {
        self.open.writer.record_ways(op_id, ways);
    }

    fn hold_rows(&self, op_id: &OperationId) {
        if let Some(accum) = self.open.ops().get_mut(op_id) {
            accum.waiting.hold();
        }
    }

    fn release_rows(&self, op_id: &OperationId) {
        let Some(order) = self.open.send_order(op_id) else {
            return;
        };
        let _sending = order.lock_ignore_poison();
        let rows = self.open.ops().get_mut(op_id).map(|accum| accum.waiting.release());
        // Outside the ops lock, as a full batch goes.
        self.open.send(op_id, rows.unwrap_or_default());
    }

    fn finalize(&self, op_id: &OperationId, inputs: FinalizeInputs) -> FinalizeOutcome {
        // From here the timer can't find the op: what it took is queued already.
        let mut accum = self.open.ops().remove(op_id).unwrap_or_default();

        // The waiting tail goes BEFORE finalize: the writer works in order, so it has every row to count.
        self.open.send(op_id, accum.waiting.take());

        // A driver's note wins over the per-kind rule: it saw something the item rows can't express
        // (a directory merge, a conflict resolved after the rows were written).
        let (state, reason) = match accum.noted_not_rollbackable {
            Some(noted) => (RollbackState::NotRollbackable, Some(noted)),
            None => compute_eligibility(inputs.kind, accum.any_overwrote, inputs.archive_subkind, inputs.net_new),
        };
        accum.write_originals_left(&self.open.writer, op_id, state);
        // Every row is on its way to the writer by now, the ones of the folders it made too.
        let (state, reason) = match accum.own_rollback.take() {
            Some(own) => own_rollback::settle(&self.open.writer, op_id, own, (state, reason)),
            None => (state, reason),
        };

        let finalize = FinalizeOperation {
            op_id: op_id.clone(),
            execution_status: inputs.execution_status,
            rollback_state: state,
            not_rollbackable_reason: reason,
            archive_subkind: inputs.archive_subkind,
            search_coverage: accum.coverage,
            search_coverage_reason: accum.coverage_reason,
            ended_at: inputs.ended_at,
            item_count: inputs.item_count,
            items_done: inputs.items_done,
            items_skipped: inputs.items_skipped,
            bytes_total: inputs.bytes_total,
            dev_summary: inputs.dev_summary,
        };

        let outcome = match self.open.writer.finalize_operation(finalize.clone()) {
            Ok(o) => o,
            Err(e) => {
                log::warn!(target: "operation_log", "journal finalize failed: {e}");
                return FinalizeOutcome {
                    rollback_unit_rows: 0,
                    search_only_rows: 0,
                    awaits_undo: true,
                };
            }
        };

        // Completeness: downgrade if the durable rows fall short of issued.
        // Rare (a real drop/DB error, or an operation that landed nothing), so the correcting
        // re-finalize is rare.
        let (rb, rr, cov, cvr) = apply_completeness(
            state,
            reason,
            accum.coverage,
            accum.coverage_reason,
            accum.issued,
            outcome,
        );
        let (rb, rr) = only_with_something_to_undo((rb, rr), outcome.awaits_undo, inputs.landed);
        if (rb, rr, cov, cvr) != (state, reason, accum.coverage, accum.coverage_reason) {
            let corrected = FinalizeOperation {
                rollback_state: rb,
                not_rollbackable_reason: rr,
                search_coverage: cov,
                search_coverage_reason: cvr,
                ..finalize
            };
            if let Err(e) = self.open.writer.finalize_operation(corrected) {
                log::warn!(target: "operation_log", "journal completeness re-finalize failed: {e}");
            }
        }
        outcome
    }
}

// ── Test journal: captures calls for assertions ──────────────────────────────

/// A test journal that records every call for assertions, with no DB. Lets a
/// pipeline test install a journal without a sink or a store.
#[cfg(any(test, feature = "testing"))]
#[derive(Default)]
pub struct CapturingJournal {
    /// Every operation opened, in order.
    pub opens: Mutex<Vec<OpenOperation>>,
    /// Every item recorded, across operations, in order.
    pub items: Mutex<Vec<JournalItem>>,
    /// Every original recorded, across operations, in order.
    pub originals: Mutex<Vec<JournalItem>>,
    /// Every finalize, keyed by `op_id`.
    pub finalizes: Mutex<Vec<(OperationId, FinalizeInputs)>>,
    /// Every search-coverage note, keyed by `op_id`.
    pub coverage_notes: Mutex<Vec<(OperationId, SearchCoverage, Option<SearchCoverageReason>)>>,
    /// Every not-rollbackable note, keyed by `op_id`.
    pub not_rollbackable_notes: Mutex<Vec<(OperationId, NotRollbackableReason)>>,
    /// Every rollback that was part of a cancel, keyed by `op_id`.
    pub own_rollbacks: Mutex<Vec<(OperationId, OwnRollback)>>,
    /// Every retraction asked for, as `(op_id, volume id, "dir/name")`.
    pub retractions: Mutex<Vec<(OperationId, VolumeId, String)>>,
    /// The operations whose rows are held right now ([`OperationJournal::hold_rows`]).
    pub held: Mutex<HashSet<OperationId>>,
}

#[cfg(any(test, feature = "testing"))]
impl CapturingJournal {
    /// A journal that has captured nothing yet.
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(any(test, feature = "testing"))]
impl OperationJournal for CapturingJournal {
    fn open(&self, open: OpenOperation) {
        self.opens.lock_ignore_poison().push(open);
    }
    fn record_items(&self, _op_id: &OperationId, items: Vec<JournalItem>) {
        self.items.lock_ignore_poison().extend(items);
    }
    fn record_originals(&self, _op_id: &OperationId, _total: u64, originals: Vec<JournalItem>) {
        self.originals.lock_ignore_poison().extend(originals);
    }
    fn note_search_coverage(
        &self,
        op_id: &OperationId,
        coverage: SearchCoverage,
        reason: Option<SearchCoverageReason>,
    ) {
        self.coverage_notes
            .lock_ignore_poison()
            .push((op_id.clone(), coverage, reason));
    }
    fn note_not_rollbackable(&self, op_id: &OperationId, reason: NotRollbackableReason) {
        self.not_rollbackable_notes
            .lock_ignore_poison()
            .push((op_id.clone(), reason));
    }
    fn retract_sources(
        &self,
        op_id: &OperationId,
        volume_id: &VolumeId,
        sources: Vec<(String, String)>,
    ) -> Option<Vec<u64>> {
        let sources = SourceItem::on_volume(volume_id, sources);
        let keyed = SourceItems::new(&sources);
        let mut taken = vec![0; sources.len()];
        self.items
            .lock_ignore_poison()
            .retain(|item| match keyed.covering(item) {
                Some(at) => {
                    taken[at] += 1;
                    false
                }
                None => true,
            });
        let named = sources.iter().map(|source| {
            let path = format!("{}/{}", source.dir, source.name);
            (op_id.clone(), source.volume_id.clone(), path)
        });
        self.retractions.lock_ignore_poison().extend(named);
        Some(taken)
    }
    fn record_own_rollback(&self, op_id: &OperationId, own: OwnRollback) {
        self.own_rollbacks.lock_ignore_poison().push((op_id.clone(), own));
    }
    fn hold_rows(&self, op_id: &OperationId) {
        self.held.lock_ignore_poison().insert(op_id.clone());
    }
    fn release_rows(&self, op_id: &OperationId) {
        self.held.lock_ignore_poison().remove(op_id);
    }
    fn finalize(&self, op_id: &OperationId, inputs: FinalizeInputs) -> FinalizeOutcome {
        let counts = {
            let items = self.items.lock_ignore_poison();
            let mut c = IssuedCounts::default();
            for it in items.iter().filter(|i| i.seq >= 0) {
                c.add(it.row_role, 1);
            }
            c
        };
        self.finalizes.lock_ignore_poison().push((op_id.clone(), inputs));
        FinalizeOutcome {
            rollback_unit_rows: counts.rollback_unit,
            search_only_rows: counts.search_only,
            awaits_undo: counts.rollback_unit > 0,
        }
    }
}

#[cfg(test)]
mod flush_tests;
#[cfg(test)]
mod intended_tests;
#[cfg(test)]
mod own_rollback_tests;
#[cfg(test)]
mod retract_tests;
#[cfg(test)]
mod tests;
