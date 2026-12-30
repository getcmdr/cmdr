//! The startup step that ends every operation a crash left `queued` or `running`
//! (`DETAILS.md` § "Operations a crash interrupted"). At open no engine runs yet, so
//! each one is stale: without this it would read "still running" forever, retention
//! by age would never prune it (no `ended_at`), its tree would never backfill, and it
//! would sit at the `not_rollbackable` it opened with.

use std::collections::HashSet;

use rusqlite::Connection;

use crate::store::job_notes::{self, JobNote, Noted, ops_left_running};
use crate::store::{
    OperationLogStoreError, OperationRow, any_row_overwrote, items_awaiting_reversal, open_read_connection,
    read_operation,
};
use crate::types::{NotRollbackableReason, OpKind, OperationId, RollbackState};
use crate::writer::OperationLogWriter;

/// An operation the last run never ended, and this open did; or a job it never began.
#[derive(Debug, Clone)]
pub struct InterruptedOperation {
    /// Its row as the crash left it. `None` for a job that still waited in the queue, which always has
    /// its [`Self::job`].
    pub operation: Option<OperationRow>,
    /// The kind of the operation it was undoing, for a rollback.
    pub reverses: Option<OpKind>,
    /// What it was doing, or for a rollback what the operation it was undoing had done. `None` for one
    /// from before the log kept it, or whose crash came before the note.
    pub job: Option<JobNote>,
}

/// End every operation still `queued` or `running`: `failed`, ended when it started
/// (the only time the journal knows; it never claims a duration it didn't see, and
/// never jumps to "now" to outlive its retention), with the rollback state
/// [`interrupted_eligibility`] decides. Called once by
/// [`OperationLog::open`](crate::OperationLog::open), AFTER the rolling-back reconcile
/// (which reads an interrupted inverse's rows) and before the journal is reachable, so
/// no operation this launch journals can be mistaken for a stale one.
///
/// Answers the ones it ended that nobody had stopped, then the jobs that still waited, in their order. ❗ Only what it ended: one the database refused
/// to end is found again at the next open, and would be told twice.
pub(crate) fn end_interrupted_on_open(writer: &OperationLogWriter) -> Vec<InterruptedOperation> {
    let conn = match open_read_connection(writer.db_path()) {
        Ok(c) => c,
        Err(e) => {
            log::warn!(target: "operation_log", "interrupted ops: read connection failed: {e}");
            return Vec::new();
        }
    };
    let stale = match ops_left_running(&conn) {
        Ok(ops) => ops,
        Err(e) => {
            log::warn!(target: "operation_log", "interrupted ops: query failed: {e}");
            return Vec::new();
        }
    };
    let waiting = job_notes::waiting(&conn).unwrap_or_else(|e| {
        log::warn!(target: "operation_log", "interrupted ops: reading what still waited failed: {e}");
        Vec::new()
    });
    let began: HashSet<String> = stale.iter().map(|op| op.op_id.clone()).collect();
    let mut cut_off = Vec::new();
    for op in stale {
        let op_id = op.operation_id();
        let mut eligibility = interrupted_eligibility(&op, || any_row_overwrote(&conn, &op_id));
        // An undo needs a row to take back. ❌ Never `nothing_to_undo`: the rows the crash lost may
        // have been of items that did land.
        if matches!(eligibility, Some((RollbackState::Rollbackable, _)))
            && matches!(items_awaiting_reversal(&conn, &op_id), Ok(false))
        {
            eligibility = Some((
                RollbackState::NotRollbackable,
                Some(NotRollbackableReason::JournalIncomplete),
            ));
        }
        match writer.end_interrupted(&op_id, eligibility) {
            Ok(true) => {
                log::info!(target: "operation_log", "interrupted ops: {} ended ⇒ {eligibility:?}", op.op_id);
                let waited = waiting.iter().find(|job| job.run.as_str() == op.op_id);
                cut_off.extend(unless_stopped(&conn, op, waited));
            }
            Ok(false) => {}
            Err(e) => log::warn!(target: "operation_log", "interrupted ops: ending {} failed: {e}", op.op_id),
        }
    }
    if !waiting.is_empty() {
        match writer.forget_waiting() {
            Ok(()) => cut_off.extend(
                waiting
                    .into_iter()
                    .filter(|job| !began.contains(job.run.as_str()))
                    .map(|job| InterruptedOperation {
                        operation: None,
                        reverses: None,
                        job: Some(job),
                    }),
            ),
            Err(e) => log::warn!(target: "operation_log", "interrupted ops: forgetting what waited failed: {e}"),
        }
    }
    cut_off
}

/// `operation` with what it was doing, or `None` when somebody had stopped it. `waited`: its note from
/// the queue, for a crash between its row and the note on it.
fn unless_stopped(
    conn: &Connection,
    operation: OperationRow,
    waited: Option<&JobNote>,
) -> Option<InterruptedOperation> {
    let read_note = |op_id: &OperationId| {
        job_notes::read(conn, op_id).unwrap_or_else(|e| {
            log::warn!(target: "operation_log", "interrupted ops: reading what {op_id} was doing failed: {e}");
            Noted::default()
        })
    };
    let noted = read_note(&operation.operation_id());
    if noted.stopped_on_purpose {
        return None;
    }
    let original = operation.rolls_back_op_id.clone().map(OperationId::from_wire);
    let reverses = original
        .as_ref()
        .and_then(|id| read_operation(conn, id).ok().flatten())
        .map(|original| original.kind);
    let job = match original {
        // The run of what it undoes has long ended; the rollback is a job of its own.
        Some(original) => read_note(&original).job.map(|job| JobNote {
            run: operation.operation_id(),
            ..job
        }),
        None => noted.job.or_else(|| waited.cloned()),
    };
    Some(InterruptedOperation {
        operation: Some(operation),
        reverses,
        job,
    })
}

/// The rollback state an interrupted op ends with, decided from its rows the way
/// finalize would have, failing safe where the deciding facts were never written.
/// `None` keeps what it stored: an inverse op (a rollback is never rolled back, and
/// its original's state is the reconcile's call).
///
/// - `delete` can't be restored: `permanent_delete`.
/// - `copy` with a row that overwrote: `overwrote`. Without one, rollbackable.
/// - `move` and `archive_edit`: `journal_incomplete`. A directory merge, a staged
///   conflict resolved at the destination, and a compress over an existing archive are
///   notes the driver hands finalize, which never came; guessing could carry untouched
///   files away.
/// - Every other kind is rollbackable: every inverse rechecks before it acts, and the
///   rows the crash lost simply aren't reversed.
///
/// `overwrote` is asked only for a copy. A read that fails answers `overwrote`.
fn interrupted_eligibility(
    op: &OperationRow,
    overwrote: impl FnOnce() -> Result<bool, OperationLogStoreError>,
) -> Option<(RollbackState, Option<NotRollbackableReason>)> {
    if op.rolls_back_op_id.is_some() {
        return None;
    }
    let refused = |reason| Some((RollbackState::NotRollbackable, Some(reason)));
    match op.kind {
        OpKind::Delete => refused(NotRollbackableReason::PermanentDelete),
        OpKind::Copy => match overwrote() {
            Ok(false) => Some((RollbackState::Rollbackable, None)),
            Ok(true) => refused(NotRollbackableReason::Overwrote),
            Err(e) => {
                log::warn!(target: "operation_log", "interrupted ops: reading {}'s overwrites failed: {e}", op.op_id);
                refused(NotRollbackableReason::Overwrote)
            }
        },
        // An edit's entry is written whole and ended (`writer/edits.rs`), so none is ever left
        // running; one that is anyway says nothing of its original.
        OpKind::Move | OpKind::ArchiveEdit | OpKind::Edit => refused(NotRollbackableReason::JournalIncomplete),
        // A tag write and an attributes change record each item before its write, so every item
        // they changed has a row, undoable on its own: a pending one where it's in doubt
        // (`DETAILS.md` § "A metadata write is recorded before it happens").
        OpKind::Trash
        | OpKind::Rename
        | OpKind::CreateFolder
        | OpKind::CreateFile
        | OpKind::Tag
        | OpKind::Attributes => Some((RollbackState::Rollbackable, None)),
    }
}

#[cfg(test)]
mod tests;
