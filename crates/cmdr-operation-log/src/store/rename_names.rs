//! What a batch rename's rows say about its names: who had one first, and where a rotation went
//! onto its private name and off it again. For its undo (`crate::rollback`'s `names.rs` and
//! `rotation.rs`).

use cmdr_fs::name_fold::normalize_for_comparison;
use rusqlite::Connection;

use super::{
    AWAITS_REVERSAL_SQL, ITEM_COLUMNS, OperationItemRow, OperationLogStoreError, awaits_reversal, fold_name,
    map_item_row,
};
use crate::types::{ItemOutcome, OperationId, RowRole, SkipReason};

/// The item a name went back to, by the row of the rename that had freed it.
pub(crate) struct FirstOwner {
    /// Its size and date, as its row has them.
    pub(crate) size: Option<i64>,
    pub(crate) mtime: Option<i64>,
    /// Set where no row says it's back: it is only if nothing is at this place (a folder and a
    /// name) any more. It left that for its old name, and a quit came before the row could say so.
    pub(crate) left: Option<(i64, String)>,
}

/// The item that had `row`'s new name before `row`'s operation, a batch rename, if it's back
/// under it: that rename freed the name first (a lower `seq`), and an undo reversed it. Then
/// whatever sits there isn't `row`'s item, which a folder's row has nothing else to tell by.
/// Names match as the batch's plan matched them, by the host's own folding.
pub(crate) fn name_given_back(
    conn: &Connection,
    row: &OperationItemRow,
) -> Result<Option<FirstOwner>, OperationLogStoreError> {
    let (Some(dir_id), Some(name)) = (row.dest_dir_id, row.dest_name.as_deref()) else {
        return Ok(None);
    };
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM operation_items \
         WHERE source_name_folded = ?1 AND op_id = ?2 AND source_dir_id = ?3 AND seq < ?4"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query(rusqlite::params![fold_name(name), row.op_id, dir_id, row.seq])?;
    let own = normalize_for_comparison(name);
    let mut maybe = None;
    while let Some(freed) = rows.next()? {
        let freed = map_item_row(freed)?;
        if normalize_for_comparison(&freed.source_name) != own {
            continue;
        }
        let is_back =
            freed.outcome == ItemOutcome::RolledBack || freed.rollback_skip_reason == Some(SkipReason::AlreadyGone);
        if is_back {
            return Ok(Some(FirstOwner {
                size: freed.size,
                mtime: freed.mtime,
                left: None,
            }));
        }
        // Only when an earlier undo found `row`'s item gone: else it may well be the one there.
        if row.rollback_skip_reason == Some(SkipReason::Vanished)
            && freed.rollback_skip_reason != Some(SkipReason::Vanished)
            && awaits_reversal(freed.outcome, freed.rollback_skip_reason)
            && let (Some(dir_id), Some(name)) = (freed.dest_dir_id, freed.dest_name)
        {
            maybe = Some(FirstOwner {
                size: freed.size,
                mtime: freed.mtime,
                left: Some((dir_id, name)),
            });
        }
    }
    Ok(maybe)
}

/// Whether a row of `op_id` that takes an item FROM the name `name` still awaits its reversal.
/// Only asked about a batch rename's private name, whose random part makes it the one row.
pub(crate) fn awaits_leaving(
    conn: &Connection,
    op_id: &OperationId,
    name: &str,
) -> Result<bool, OperationLogStoreError> {
    let sql = format!(
        "SELECT EXISTS (SELECT 1 FROM operation_items \
         WHERE source_name_folded = ?1 AND op_id = ?2 AND {AWAITS_REVERSAL_SQL})"
    );
    Ok(conn.prepare_cached(&sql)?.query_row(
        rusqlite::params![
            fold_name(name),
            op_id,
            ItemOutcome::Done.as_token(),
            ItemOutcome::Skipped.as_token()
        ],
        |row| row.get(0),
    )?)
}

/// Whether any row of `op_id` still awaits its reversal: the rows
/// [`super::read_rollback_rows_page`] streams, asked for one.
pub(crate) fn items_awaiting_reversal(conn: &Connection, op_id: &OperationId) -> Result<bool, OperationLogStoreError> {
    let sql = format!(
        "SELECT EXISTS (SELECT 1 FROM operation_items WHERE op_id = ?1 AND row_role = ?2 AND {AWAITS_REVERSAL_SQL})"
    );
    Ok(conn.query_row(
        &sql,
        rusqlite::params![
            op_id,
            RowRole::RollbackUnit.as_token(),
            ItemOutcome::Done.as_token(),
            ItemOutcome::Skipped.as_token()
        ],
        |row| row.get(0),
    )?)
}

/// The `seq` of `op_id`'s row that took an item TO the name `name`, asked like
/// [`awaits_leaving`] about a private name only.
pub(crate) fn row_leading_to(
    conn: &Connection,
    op_id: &OperationId,
    name: &str,
) -> Result<Option<i64>, OperationLogStoreError> {
    Ok(conn
        .prepare_cached("SELECT MIN(seq) FROM operation_items WHERE dest_name_folded = ?1 AND op_id = ?2")?
        .query_row(rusqlite::params![fold_name(name), op_id], |row| row.get(0))?)
}

/// The rows of `op_id` that went onto a name starting with `prefix` and off it again, both
/// `seq`s, where an undo of version 0.65 or older called one of the two done and the other not.
/// Where it left only the way off that name to undo, there's nothing to hold together, unless a
/// row between them waits too.
pub(crate) fn half_undone_pairs(
    conn: &Connection,
    op_id: &OperationId,
    prefix: &str,
) -> Result<Vec<[i64; 2]>, OperationLogStoreError> {
    let waits =
        |row: &str| format!("({row}.outcome = ?4 OR ({row}.outcome = ?5 AND {row}.rollback_skip_reason IS NOT NULL))");
    let sql = format!(
        "SELECT onto.seq, off.seq FROM operation_items AS onto \
         JOIN operation_items AS off ON off.source_name_folded = onto.dest_name_folded AND off.op_id = onto.op_id \
         WHERE onto.op_id = ?1 AND substr(onto.dest_name, 1, length(?2)) = ?2 \
           AND ((onto.outcome = ?3 AND {off_waits}) \
             OR (off.outcome = ?3 AND onto.outcome = ?5 AND onto.rollback_skip_reason IS NOT NULL \
                 AND EXISTS (SELECT 1 FROM operation_items AS mid \
                             WHERE mid.op_id = ?1 AND mid.seq > onto.seq AND mid.seq < off.seq AND {mid_waits})))",
        off_waits = waits("off"),
        mid_waits = waits("mid"),
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let pairs = stmt.query_map(
        rusqlite::params![
            op_id,
            prefix,
            ItemOutcome::RolledBack.as_token(),
            ItemOutcome::Done.as_token(),
            ItemOutcome::Skipped.as_token()
        ],
        |row| Ok([row.get(0)?, row.get(1)?]),
    )?;
    Ok(pairs.collect::<Result<_, _>>()?)
}
