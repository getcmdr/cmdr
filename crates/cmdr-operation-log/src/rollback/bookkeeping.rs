//! The reversal's books: how each item of the run ended, once ([`RunAcc::record`]). The report,
//! the inverse operation's header, the state the original ends in, and the two journal
//! side-effects (the inverse's item rows, the original's per-item outcomes) all come from here,
//! ❌ never from a count kept beside it.
//!
//! Split from the loop so `rollback.rs` reads as the decision it makes and the
//! order it makes them in. Nothing here decides anything.

use cmdr_fs::entry::TagsChange;
use cmdr_fs::metadata::AttributesChange;
use rusqlite::Connection;

use super::super::capture::compute_eligibility;
use super::super::store::not_transferred::read_not_transferred;
use super::super::store::{OperationRow, RollbackUnit};
use super::super::types::{
    EntryType, ExecutionStatus, ItemOutcome, LoggedNotSureItem, OpKind, OperationId, RollbackState, RowRole,
    SearchCoverage, SkipReason,
};
use super::super::writer::{FinalizeOperation, ItemOutcomeUpdate, JournalItem, OperationLogWriter};
use super::skips::SkipTally;
use super::target::{StoredPath, removal_target, stored_leaf, stored_split};
use super::{ItemResult, RollbackReport, RunTally, untouched_state};

/// End a run that never streamed a row: the inverse op is `failed`, and the original
/// goes back to how it was, since nothing was reversed.
pub(super) fn abandon_run(
    writer: &OperationLogWriter,
    original: &OperationRow,
    inverse_op_id: &OperationId,
    inv_kind: OpKind,
) -> RollbackReport {
    finalize_inverse(
        writer,
        inverse_op_id,
        inv_kind,
        ExecutionStatus::Failed,
        InverseTotals::default(),
    );
    let final_state = untouched_state(original.rollback_state);
    let _ = writer.set_rollback_state(&original.operation_id(), final_state);
    RunAcc::default().into_report(ExecutionStatus::Failed, final_state)
}

/// Accumulates a rollback run's tally + the two journal side-effects (the inverse
/// op's item rows, and the original op's per-item outcome updates), so the driver
/// loop appends without wrestling closure borrows.
#[derive(Default)]
pub(super) struct RunAcc {
    reversed: u64,
    skipped: u64,
    /// Items still awaiting reversal that the run's selection left out.
    pub(super) left_out: u64,
    /// What the original was never sure of ([`RollbackReport::not_sure`]).
    not_sure: Vec<LoggedNotSureItem>,
    files_walked: u64,
    files_reversed: u64,
    /// Files that are home while their moved copy stayed: skipped, yet brought back.
    files_home: u64,
    inverse_items: Vec<JournalItem>,
    original_outcomes: Vec<ItemOutcomeUpdate>,
    /// The original's rows whose write never happened, by `seq`, on their way out of the history.
    forgotten: Vec<i64>,
    /// How many of those the run met.
    never_happened: u64,
    /// Rows in doubt that were an item after all: the original's own count never had them.
    in_doubt: u64,
    next_inverse_seq: i64,
    /// The per-reason breakdown of what was left alone. Grows by at most one entry per
    /// [`SkipReason`], so it stays bounded across a
    /// 1M-item stream.
    skips: SkipTally,
}

impl RunAcc {
    /// Reads what `original` was never sure of, for the report. A read that fails costs the report that.
    pub(super) fn hear_what_was_unsure(&mut self, conn: &Connection, original: &OperationId) {
        match read_not_transferred(conn, original) {
            Ok(list) => self.not_sure = list.map(|list| list.not_sure).unwrap_or_default(),
            Err(e) => {
                log::warn!(target: "operation_log", "rollback: what the op wasn't sure of didn't read: {e}");
            }
        }
    }

    /// What decides the state the original ends in. A file that's home counts as come back though
    /// its moved copy stayed, or a stop right after it would leave the operation reading as
    /// untouched.
    pub(super) fn tally(&self) -> RunTally {
        RunTally {
            reversed: self.reversed + self.files_home,
            skipped: self.skipped,
            left_out: self.left_out,
            never_happened: self.never_happened,
        }
    }

    /// What the caller hears of a run whose inverse operation ended as `ended`.
    pub(super) fn into_report(self, ended: ExecutionStatus, final_state: RollbackState) -> RollbackReport {
        RollbackReport {
            reversed: self.reversed,
            skipped: self.skipped,
            left_out: self.left_out,
            skips: self.skips.into_breakdowns(),
            canceled: ended == ExecutionStatus::Canceled,
            stopped_early: ended != ExecutionStatus::Done,
            final_state,
            not_sure: self.not_sure,
        }
    }

    /// What this run did in the original operation's user-facing count units.
    pub(super) fn totals(&self, original: &OperationRow) -> InverseTotals {
        let walked = self.reversed + self.skipped;
        let item_count = (inverse_planned_item_count(original) + self.in_doubt).min(walked);
        let file_slots = self.files_walked.min(item_count);
        let dir_slots = item_count - file_slots;
        let dirs_reversed = self.reversed - self.files_reversed;
        InverseTotals {
            item_count,
            items_done: (self.files_reversed + self.files_home).min(file_slots) + dirs_reversed.min(dir_slots),
        }
    }

    /// Books one item: the tally, the report, and the journal.
    pub(super) fn record<P: StoredPath>(&mut self, unit: &RollbackUnit<P>, result: ItemResult) {
        if never_happened(unit, &result) {
            self.forgotten.push(unit.seq);
            self.never_happened += 1;
            return;
        }
        if unit.outcome == ItemOutcome::Pending {
            self.in_doubt += 1;
        }
        let (original_outcome, skip_reason) = self.journal(unit, &result);
        if original_outcome == ItemOutcome::RolledBack {
            self.reversed += 1;
        } else {
            self.skipped += 1;
        }
        if unit.entry_type == EntryType::File {
            self.files_walked += 1;
            if original_outcome == ItemOutcome::RolledBack {
                self.files_reversed += 1;
            } else if skip_reason.is_some_and(SkipReason::is_home) {
                self.files_home += 1;
            }
        }
        if let Some(reason) = skip_reason {
            // Group by reason at the location the undo found the item — the name the
            // file carries now, which is what the user sees in the pane.
            self.skips
                .record_named(reason, stored_leaf(removal_target(unit).1).unwrap_or_default());
        }
    }

    /// Books a row that's a second step of an item [`Self::record`] counts: only the journal
    /// hears of it, so a report counts items, ❌ never steps.
    pub(super) fn record_uncounted<P: StoredPath>(&mut self, unit: &RollbackUnit<P>, result: ItemResult) {
        self.journal(unit, &result);
    }

    /// Queues what the journal hears of `result`, the original row's outcome and the inverse
    /// op's row, and answers that outcome with its reason.
    fn journal<P: StoredPath>(
        &mut self,
        unit: &RollbackUnit<P>,
        result: &ItemResult,
    ) -> (ItemOutcome, Option<SkipReason>) {
        let (original_outcome, skip_reason) = result.on_the_original();
        self.original_outcomes.push(update_of(unit, result));
        // Journal what the inverse op did to this item: reversed ⇒ Done, skipped ⇒
        // Skipped, so reconcile can read "did anything durably reverse" off the
        // inverse op's rows.
        self.inverse_items
            .push(inverse_item_row(self.next_inverse_seq, unit, result));
        self.next_inverse_seq += 1;
        (original_outcome, skip_reason)
    }

    /// Persist and clear the batched side-effects: the inverse op's item rows and
    /// the original op's per-item outcome updates. Called per page so a huge
    /// rollback never buffers more than one page in memory, and a crash mid-stream
    /// leaves durable progress for the reconcile. The running tallies + `seq`
    /// counter persist across flushes.
    pub(super) fn flush(
        &mut self,
        writer: &OperationLogWriter,
        inverse_op_id: &OperationId,
        original_op_id: &OperationId,
    ) {
        if !self.inverse_items.is_empty()
            && let Err(e) = writer.record_items(inverse_op_id, std::mem::take(&mut self.inverse_items))
        {
            log::warn!(target: "operation_log", "rollback: record inverse items failed: {e}");
        }
        if !self.original_outcomes.is_empty()
            && let Err(e) = writer.set_item_outcomes(original_op_id, std::mem::take(&mut self.original_outcomes))
        {
            log::warn!(target: "operation_log", "rollback: set original item outcomes failed: {e}");
        }
        if !self.forgotten.is_empty()
            && let Err(e) = writer.settle_items(original_op_id, Vec::new(), std::mem::take(&mut self.forgotten))
        {
            log::warn!(target: "operation_log", "rollback: forgetting what never happened failed: {e}");
        }
    }
}

/// Whether the undo found a pending row's item just as it was before its write: the write never
/// happened, so there's nothing to undo and nothing to tell. The row goes, as if the operation had
/// said so itself, and no count or report hears of it.
fn never_happened<P>(unit: &RollbackUnit<P>, result: &ItemResult) -> bool {
    unit.outcome == ItemOutcome::Pending && matches!(result, ItemResult::Skipped(SkipReason::AlreadyGone))
}

/// The original's row as `result` leaves it.
fn update_of<P>(unit: &RollbackUnit<P>, result: &ItemResult) -> ItemOutcomeUpdate {
    let (outcome, skip_reason) = result.on_the_original();
    ItemOutcomeUpdate {
        seq: unit.seq,
        outcome,
        skip_reason,
        came_home: skip_reason.and(unit.came_home),
    }
}

/// Writes these results down on their rows of the original right now, ❌ not with the page: what
/// half-done moves back brought home. An app that quit before that would take its own file for
/// somebody else's and leave the moved copy for good. The books hear of the items later, as of any.
/// On return it's in the journal.
pub(super) fn write_down_now<'u>(
    writer: &OperationLogWriter,
    original_op_id: &OperationId,
    rows: impl IntoIterator<Item = (&'u RollbackUnit, ItemResult)>,
) {
    let updates = rows
        .into_iter()
        .map(|(unit, result)| update_of(unit, &result))
        .collect();
    if let Err(e) = writer.set_item_outcomes(original_op_id, updates) {
        log::warn!(target: "operation_log", "rollback: writing down what came home failed: {e}");
    }
}

/// The inverse operation plans to reverse what the original completed. Instant
/// and directory-only operations have no file-progress count, so they retain the
/// original planned count instead.
pub(super) fn inverse_planned_item_count(original: &OperationRow) -> u64 {
    if original.items_done > 0 {
        original.items_done
    } else {
        original.item_count
    }
}

/// What a reversal did, measured in the same user-facing units as the original
/// operation. Created directory rows that only clean up a copied tree do not add
/// items; a directory still fills a slot when it was itself the operation unit.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct InverseTotals {
    pub(super) item_count: u64,
    pub(super) items_done: u64,
}

/// Finalize the inverse op's journal row, computing its own eligibility (a
/// delete-the-copies undo is not rollbackable; a move/rename undo stores
/// rollbackable, which the gate overrides: a rollback is never rolled back).
pub(super) fn finalize_inverse(
    writer: &OperationLogWriter,
    inverse_op_id: &OperationId,
    inv_kind: OpKind,
    execution_status: ExecutionStatus,
    totals: InverseTotals,
) {
    // The inverse never overwrites (pinned Skip), so `any_overwrote = false`.
    let (state, reason) = compute_eligibility(inv_kind, false, None, false);
    if let Err(e) = writer.finalize_operation(FinalizeOperation {
        op_id: inverse_op_id.clone(),
        execution_status,
        rollback_state: state,
        not_rollbackable_reason: reason,
        archive_subkind: None,
        search_coverage: SearchCoverage::Full,
        search_coverage_reason: None,
        ended_at: super::super::now_secs(),
        item_count: Some(totals.item_count),
        items_done: totals.items_done,
        items_skipped: Some(totals.item_count.saturating_sub(totals.items_done)),
        items_brought_before: 0,
        bytes_total: 0,
        dev_summary: None,
        not_transferred: None,
    }) {
        log::warn!(target: "operation_log", "rollback: finalize inverse op failed: {e}");
    }
}

/// Build the inverse op's journal row for one reversed/skipped item. The row's
/// source is the location the inverse op acted on — the dest of the original item
/// (the removed copy, or the location a restore-move brought back FROM), falling
/// back to source when no dest was recorded (create_file/folder record source ==
/// dest). Its outcome reflects reversed vs skipped.
fn inverse_item_row<P: StoredPath>(seq: i64, unit: &RollbackUnit<P>, result: &ItemResult) -> JournalItem {
    let outcome = match result {
        ItemResult::Reversed => ItemOutcome::Done,
        ItemResult::Skipped(r) if r.counts_as_reversed() => ItemOutcome::Done,
        ItemResult::Skipped(_) => ItemOutcome::Skipped,
    };
    let (act_vol, act_path) = removal_target(unit);
    let (dir, name) = stored_split(act_path);
    JournalItem {
        seq,
        entry_type: unit.entry_type,
        row_role: RowRole::RollbackUnit,
        source_volume_id: act_vol.clone(),
        source_dir: dir,
        source_name: name,
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        size: unit.size,
        mtime: unit.mtime,
        source_mtime: None,
        outcome,
        overwrote: false,
        dest_identity: None,
        // A tag undo wrote `before` over `after`, so its own row records them swapped.
        tags: unit.tags.as_ref().map(|tags| TagsChange {
            before: tags.after.clone(),
            after: tags.before.clone(),
        }),
        // Likewise an attributes undo. No undo is ever rolled back in turn
        // (`check_rollbackable`), so these values are the record, never a check.
        attributes: unit.attributes.map(|change| AttributesChange {
            before: change.after,
            after: change.before,
        }),
    }
}
