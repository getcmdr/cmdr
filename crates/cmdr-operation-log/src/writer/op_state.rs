//! The operation header's writes: how an op opened, how it ended (finalize, or the next
//! launch's end for one a crash interrupted), and its rollback state transitions.

use rusqlite::Connection;

use super::{FinalizeOperation, FinalizeOutcome, OpenOperation};
use crate::store::{OperationLogStoreError, items_awaiting_reversal, not_transferred, stamp_holds_a_partly_done};
use crate::tree::summary::read_op_tree_context;
use crate::types::{
    ExecutionStatus, ItemOutcome, NotRollbackableReason, OpKind, OperationId, RollbackState, RowRole, SearchCoverage,
    SearchCoverageReason, TreeSummaryState,
};

/// Insert the operation header. `rollback_state` opens as `not_rollbackable`
/// (finalize computes the real eligibility); a crash before finalize leaves it so
/// until the next open ends it (`interrupted.rs`). Its tree summary opens `built`: it has no rows
/// yet, and every batch keeps it exact from here (`tree_summary.rs`).
pub(super) fn apply_open(conn: &Connection, open: &OpenOperation) -> Result<(), OperationLogStoreError> {
    conn.execute(
        "INSERT INTO operations
            (op_id, kind, initiator, execution_status, rollback_state, rolls_back_op_id,
             source_volume_id, dest_volume_id, started_at, item_count, search_coverage, tree_summary, archive_subkind)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        rusqlite::params![
            open.op_id.as_str(),
            open.kind.as_token(),
            open.initiator.as_token(),
            open.execution_status.as_token(),
            RollbackState::NotRollbackable.as_token(),
            open.rolls_back_op_id.as_ref().map(OperationId::as_str),
            open.source_volume_id,
            open.dest_volume_id,
            open.started_at,
            open.item_count as i64,
            SearchCoverage::Full.as_token(),
            TreeSummaryState::Built.as_token(),
            open.archive_subkind.map(|subkind| subkind.as_token()),
        ],
    )?;
    Ok(())
}

/// Write the terminal state and return what the durable rows hold.
pub(super) fn apply_finalize(
    conn: &Connection,
    f: &FinalizeOperation,
) -> Result<FinalizeOutcome, OperationLogStoreError> {
    let tx = conn.unchecked_transaction()?;
    let outcome = finalize_in(&tx, f)?;
    tx.commit()?;
    Ok(outcome)
}

/// [`apply_finalize`] inside a transaction of the caller's: the status, its list, and the version that
/// says an older build can't read them are one step.
pub(super) fn finalize_in(tx: &Connection, f: &FinalizeOperation) -> Result<FinalizeOutcome, OperationLogStoreError> {
    if f.execution_status == ExecutionStatus::PartlyDone {
        stamp_holds_a_partly_done(tx)?;
    }
    if let Some(list) = &f.not_transferred {
        not_transferred::write(tx, &f.op_id, list)?;
    }
    tx.execute(
        "UPDATE operations SET
            execution_status = ?2,
            rollback_state = ?3,
            not_rollbackable_reason = ?4,
            archive_subkind = ?5,
            search_coverage = ?6,
            search_coverage_reason = ?7,
            ended_at = ?8,
            -- COALESCE keeps the open-time item_count when finalize supplies NULL
            -- (instant/archive/no-status paths), else refines it to the scanned total.
            item_count = COALESCE(?9, item_count),
            items_done = ?10,
            bytes_total = ?11,
            dev_summary = ?12,
            items_skipped = ?13,
            items_brought_before = ?14
         WHERE op_id = ?1",
        rusqlite::params![
            f.op_id.as_str(),
            f.execution_status.as_token(),
            f.rollback_state.as_token(),
            f.not_rollbackable_reason.and_then(NotRollbackableReason::stored),
            f.archive_subkind.map(|s| s.as_token()),
            f.search_coverage.as_token(),
            f.search_coverage_reason.map(|r| r.as_token()),
            f.ended_at,
            f.item_count.map(|c| c as i64),
            f.items_done as i64,
            f.bytes_total as i64,
            f.dev_summary,
            f.items_skipped.map(|c| c as i64),
            // NULL for none, as in every row from before the column.
            (f.items_brought_before > 0).then_some(f.items_brought_before as i64),
        ],
    )?;
    read_rows_written(tx, &f.op_id)
}

fn read_rows_written(conn: &Connection, op_id: &OperationId) -> Result<FinalizeOutcome, OperationLogStoreError> {
    let count_for = |role: RowRole| -> Result<u64, OperationLogStoreError> {
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM operation_items WHERE op_id = ?1 AND row_role = ?2",
            rusqlite::params![op_id, role.as_token()],
            |row| row.get(0),
        )?;
        Ok(n as u64)
    };
    Ok(FinalizeOutcome {
        rollback_unit_rows: count_for(RowRole::RollbackUnit)?,
        search_only_rows: count_for(RowRole::SearchOnly)?,
        awaits_undo: items_awaiting_reversal(conn, op_id)?,
    })
}

/// Transition an op's `rollback_state`, clearing its reason (rollback). A no-op if the
/// op_id is unknown (the row count is 0, not an error).
pub(super) fn apply_set_rollback_state(
    conn: &Connection,
    op_id: &OperationId,
    state: RollbackState,
) -> Result<(), OperationLogStoreError> {
    conn.execute(
        "UPDATE operations SET rollback_state = ?2, not_rollbackable_reason = NULL WHERE op_id = ?1",
        rusqlite::params![op_id, state.as_token()],
    )?;
    Ok(())
}

/// Flip an op to `rolling_back` only while it still holds `from`, the state the
/// gate read: the compare-and-set that lets exactly one of two simultaneous
/// dispatches through. Answers whether this call made the flip.
pub(super) fn apply_claim_rollback(
    conn: &Connection,
    op_id: &OperationId,
    from: RollbackState,
) -> Result<bool, OperationLogStoreError> {
    let changed = conn.execute(
        "UPDATE operations SET rollback_state = ?2, not_rollbackable_reason = NULL
         WHERE op_id = ?1 AND rollback_state = ?3",
        rusqlite::params![op_id, RollbackState::RollingBack.as_token(), from.as_token()],
    )?;
    Ok(changed == 1)
}

/// End an interrupted op in one statement: `failed`, `ended_at = started_at`, search
/// coverage `top_level_only(interrupted)` (rows it never wrote are missing), and the
/// rollback state `eligibility` names (`None` keeps what it stored). `items_done` is what its rows
/// say it surely did ([`items_surely_done`]). Only while it's still `queued` or `running`, so
/// a finalize that landed first wins. Answers whether this ended it.
pub(super) fn apply_end_interrupted(
    conn: &Connection,
    op_id: &OperationId,
    eligibility: Option<(RollbackState, Option<NotRollbackableReason>)>,
) -> Result<bool, OperationLogStoreError> {
    let (state, reason) = eligibility.unzip();
    let done = items_surely_done(conn, op_id)?;
    let ended = conn.execute(
        "UPDATE operations SET
            execution_status = ?2,
            ended_at = started_at,
            rollback_state = COALESCE(?3, rollback_state),
            not_rollbackable_reason = CASE WHEN ?3 IS NULL THEN not_rollbackable_reason ELSE ?4 END,
            search_coverage = ?7,
            search_coverage_reason = ?8,
            items_done = COALESCE(?9, items_done),
            -- What it opened with counts a folder as one, and its files are what's done.
            item_count = MAX(item_count, COALESCE(?9, 0))
         WHERE op_id = ?1 AND execution_status IN (?5, ?6)",
        rusqlite::params![
            op_id,
            ExecutionStatus::Failed.as_token(),
            state.map(|s| s.as_token()),
            reason.flatten().and_then(NotRollbackableReason::stored),
            ExecutionStatus::Queued.as_token(),
            ExecutionStatus::Running.as_token(),
            SearchCoverage::TopLevelOnly.as_token(),
            SearchCoverageReason::Interrupted.as_token(),
            done,
        ],
    )?;
    Ok(ended == 1)
}

/// How many items an operation that never finished surely did, in the units its finalize would have
/// counted, or `None` where the rows can't say: an undo (`store/brought_back.rs` reads its count as
/// "never written"), an archive edit (its archive changes whole or not at all), an edited file, and
/// one whose tree summary isn't built.
///
/// ❗ This runs on the app's way up, so a transfer's count comes off the summary's volume roots, a
/// handful of rows however many items it did: ❌ never a count over the items of a copy.
fn items_surely_done(conn: &Connection, op_id: &OperationId) -> Result<Option<i64>, OperationLogStoreError> {
    let Some(op) = read_op_tree_context(conn, op_id)? else {
        return Ok(None);
    };
    let is_undo: bool = conn.query_row(
        "SELECT rolls_back_op_id IS NOT NULL FROM operations WHERE op_id = ?1",
        rusqlite::params![op_id],
        |row| row.get(0),
    )?;
    if is_undo {
        return Ok(None);
    }
    let roots = match op.kind {
        // One in doubt (`pending`) isn't counted.
        OpKind::Tag | OpKind::Attributes => {
            let done = conn.query_row(
                "SELECT COUNT(*) FROM operation_items WHERE op_id = ?1 AND row_role = ?2 AND outcome = ?3",
                rusqlite::params![op_id, RowRole::RollbackUnit.as_token(), ItemOutcome::Done.as_token()],
                |row| row.get(0),
            )?;
            return Ok(Some(done));
        }
        OpKind::ArchiveEdit | OpKind::Edit => return Ok(None),
        _ if !op.built => return Ok(None),
        // No undo takes a delete's rows back, so they're no units: its files, then.
        OpKind::Delete => "files",
        // The folders a transfer made around its files aren't among these, as in its own count.
        OpKind::Copy | OpKind::Move | OpKind::Trash | OpKind::Rename | OpKind::CreateFolder | OpKind::CreateFile => {
            "units_selectable"
        }
    };
    let sql =
        format!("SELECT COALESCE(SUM({roots}), 0) FROM operation_tree_dirs WHERE op_id = ?1 AND parent_dir_id IS NULL");
    Ok(Some(conn.query_row(&sql, rusqlite::params![op_id], |row| row.get(0))?))
}
