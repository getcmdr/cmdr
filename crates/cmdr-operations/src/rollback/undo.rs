//! Undoing a job: several operations reversed as one action, newest first. Split from `rollback.rs`,
//! whose managed dispatch (`dispatch_inverse_reported`) it drives.

use std::sync::Arc;

use cmdr_operation_log::rollback::{RollbackRefusal, undo_order};
use cmdr_operation_log::store::{OperationRow, open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, LoggedNotSureItem, OperationId, RollbackState};

use super::OperationEventSink;
use super::SkipBreakdown;

// ── Undoing a job: several operations, newest first ───────────────────────────

/// What one operation contributed to a multi-operation undo. `refusal` is set when
/// the operation never ran its inverse at all (already undone, a volume gone), in
/// which case both counts are zero — a refusal is never reported as a silent zero.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields stay as they ship"
)]
pub struct OperationUndoOutcome {
    pub operation_id: String,
    /// Items restored (or already back where they belong — an idempotent re-issue).
    pub restored: u64,
    /// Items left alone: they changed since, or their old name is taken. Never a
    /// forced overwrite.
    pub skipped: u64,
    /// WHICH reason left which file alone, one group per typed reason, each with its
    /// complete count and one example filename. Lets the UI say what happened to a
    /// specific file instead of naming a reason class for the whole batch. Empty on a
    /// refusal (nothing was examined) and on a clean undo.
    pub skips: Vec<SkipBreakdown>,
    /// The undo ended before it got to every item (someone stopped it), so the counts leave
    /// some out. Another one takes up what's left.
    pub stopped_early: bool,
    /// The state the operation resolves to, absent on a refusal.
    pub final_state: Option<RollbackState>,
    /// What the operation itself was never sure of, so its undo left it alone: each may still be at its
    /// `place`. In neither count.
    pub not_sure: Vec<LoggedNotSureItem>,
    pub refusal: Option<RollbackRefusal>,
}

/// The whole job's undo result: a per-operation breakdown plus the totals the UI
/// leads with.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct UndoReport {
    /// **In the order the operations were reversed: newest first** (see
    /// [`undo_order`]).
    pub operations: Vec<OperationUndoOutcome>,
    pub restored: u64,
    pub skipped: u64,
}

impl UndoReport {
    /// Every one of `operation_ids` refused for `refusal`, nothing reversed: what
    /// a host with no engine to undo on answers.
    pub fn all_refused(operation_ids: &[OperationId], refusal: RollbackRefusal) -> Self {
        Self {
            operations: operation_ids.iter().map(|id| refused(id, refusal.clone())).collect(),
            restored: 0,
            skipped: 0,
        }
    }
}

impl crate::Operations {
    /// Undo a job's operations — a multi-batch rename run, most importantly — as one
    /// action.
    ///
    /// **Reverses NEWEST FIRST, one at a time**, per [`undo_order`]: a later batch can
    /// have renamed a file into a name an earlier batch freed, and oldest-first would
    /// then hit an occupied restore target and skip that file silently. Each inverse is
    /// awaited before the next is dispatched, so the order is this function's
    /// guarantee rather than the operation queue's admission order.
    ///
    /// **Canceling one reversal stops the job there**: the person sees one undo and stops that. What
    /// came back stays, and each operation it never got to is reported as stopped early, in the state
    /// it's in. A reversal that ended early by itself (`stopped_early` without a cancel) stops nothing.
    ///
    /// `operation_ids` arrives in the order the caller APPLIED the operations (that's
    /// what breaks a same-second tie). An id with no journal row is reported as an
    /// `UnknownOperation` refusal rather than dropped, so the caller's count of
    /// operations always matches what came back (invariant 9).
    pub async fn undo_operations(
        &self,
        operation_ids: &[OperationId],
        initiator: Initiator,
        events: Arc<dyn OperationEventSink>,
    ) -> UndoReport {
        self.undo_operations_announced(operation_ids, initiator, events, &mut |_| {})
            .await
    }

    /// [`Self::undo_operations`], telling `on_start` each reversal's own operation id as it
    /// starts: a reversal can wait in the queue for longer than a caller waits, and until it
    /// runs nothing else names it.
    pub async fn undo_operations_announced(
        &self,
        operation_ids: &[OperationId],
        initiator: Initiator,
        events: Arc<dyn OperationEventSink>,
        on_start: &mut (dyn FnMut(&OperationId) + Send),
    ) -> UndoReport {
        let mut report = UndoReport {
            operations: Vec::with_capacity(operation_ids.len()),
            restored: 0,
            skipped: 0,
        };
        let (rows, mut unknown) = self.read_undoable_rows(operation_ids);

        let mut canceled = false;
        for op in undo_order(rows) {
            if canceled {
                report.operations.push(never_reached(&op));
                continue;
            }
            let op_id = OperationId::from_wire(op.op_id.as_str());
            let outcome = match self.dispatch_inverse_reported(&op_id, initiator, Arc::clone(&events)) {
                // A dropped sender means the inverse task died without reporting (a
                // panic). The reversal's own journaling is authoritative either way, so
                // report nothing reversed rather than inventing a tally.
                Ok((inverse_op_id, report_rx)) => {
                    on_start(&inverse_op_id);
                    match report_rx.await {
                        Ok(run) => {
                            canceled = run.canceled;
                            OperationUndoOutcome {
                                operation_id: op.op_id.clone(),
                                restored: run.reversed,
                                skipped: run.skipped,
                                skips: run.skips,
                                stopped_early: run.stopped_early,
                                final_state: Some(run.final_state),
                                not_sure: run.not_sure,
                                refusal: None,
                            }
                        }
                        Err(_) => refused(&op_id, RollbackRefusal::UnknownOperation),
                    }
                }
                Err(refusal) => refused(&op_id, refusal),
            };
            report.restored += outcome.restored;
            report.skipped += outcome.skipped;
            report.operations.push(outcome);
        }
        // Unknown ids carry no start time to order by, so they land last; they reversed
        // nothing, so their position changes no outcome.
        report.operations.append(&mut unknown);
        report
    }
}

/// What a job that was canceled says of an operation it never got to.
fn never_reached(op: &OperationRow) -> OperationUndoOutcome {
    OperationUndoOutcome {
        operation_id: op.op_id.clone(),
        restored: 0,
        skipped: 0,
        skips: Vec::new(),
        stopped_early: true,
        final_state: Some(op.rollback_state),
        not_sure: Vec::new(),
        refusal: None,
    }
}

fn refused(op_id: &OperationId, refusal: RollbackRefusal) -> OperationUndoOutcome {
    OperationUndoOutcome {
        operation_id: op_id.to_string(),
        restored: 0,
        skipped: 0,
        // A refused operation examined no items, so it has no per-file reasons — the
        // typed `refusal` is the whole story.
        skips: Vec::new(),
        stopped_early: false,
        final_state: None,
        not_sure: Vec::new(),
        refusal: Some(refusal),
    }
}

impl crate::Operations {
    /// Read each requested operation's journal row, keeping the caller's order.
    /// Anything unreadable becomes an `UnknownOperation` outcome instead of vanishing.
    fn read_undoable_rows(&self, operation_ids: &[OperationId]) -> (Vec<OperationRow>, Vec<OperationUndoOutcome>) {
        let Some(writer) = self.operation_log().writer() else {
            let missing = operation_ids
                .iter()
                .map(|id| refused(id, RollbackRefusal::UnknownOperation))
                .collect();
            return (Vec::new(), missing);
        };
        let Ok(conn) = open_read_connection(writer.db_path()) else {
            let missing = operation_ids
                .iter()
                .map(|id| refused(id, RollbackRefusal::UnknownOperation))
                .collect();
            return (Vec::new(), missing);
        };
        let mut rows = Vec::with_capacity(operation_ids.len());
        let mut unknown = Vec::new();
        for op_id in operation_ids {
            match read_operation(&conn, op_id) {
                Ok(Some(row)) => rows.push(row),
                _ => unknown.push(refused(op_id, RollbackRefusal::UnknownOperation)),
            }
        }
        (rows, unknown)
    }
}
