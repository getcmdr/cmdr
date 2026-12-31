//! What a copy or move couldn't transfer (`operation_not_transferred`, outside the ladder;
//! `DETAILS.md` § "What a job left behind"): written with the operation's ending, read back whole.
//!
//! Paths are plain text, ❌ not interned: a version without this table collects the folders nothing it
//! knows of names, and would leave these rows without theirs.

use rusqlite::{Connection, OptionalExtension};

use super::OperationLogStoreError;
use crate::types::{
    LoggedNotSureItem, LoggedNotTransferred, LoggedNotTransferredItem, NotTransferredReason, OperationId,
};

/// The table, made at open where it's missing. A row with a `place` is one nobody can tell about, and
/// has no `reason`. Goes with its operation, whichever version deletes that.
pub(super) const TABLE: &str = "CREATE TABLE IF NOT EXISTS operation_not_transferred (
    op_id           TEXT    NOT NULL REFERENCES operations(op_id) ON DELETE CASCADE,
    seq             INTEGER NOT NULL,
    path            TEXT    NOT NULL,
    is_folder       INTEGER NOT NULL,
    files           INTEGER NOT NULL,
    holds_uncounted INTEGER NOT NULL,
    reason          TEXT,
    original_stands INTEGER NOT NULL,
    place           TEXT,
    PRIMARY KEY (op_id, seq)
) WITHOUT ROWID;";

/// Replaces what `op_id` has on record. ❗ Inside the transaction that ends the operation, so its status
/// never stands without its list.
pub(crate) fn write(
    tx: &Connection,
    op_id: &OperationId,
    list: &LoggedNotTransferred,
) -> Result<(), OperationLogStoreError> {
    tx.execute("DELETE FROM operation_not_transferred WHERE op_id = ?1", [op_id])?;
    tx.execute(
        "UPDATE operations SET files_not_transferred = ?2 WHERE op_id = ?1",
        rusqlite::params![op_id, list.files as i64],
    )?;
    let mut insert = tx.prepare_cached(
        "INSERT INTO operation_not_transferred
            (op_id, seq, path, is_folder, files, holds_uncounted, reason, original_stands, place)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    let mut seq = 0_i64;
    for item in &list.items {
        insert.execute(rusqlite::params![
            op_id,
            seq,
            item.path,
            item.is_folder,
            item.files as i64,
            item.holds_uncounted,
            item.reason.as_token(),
            item.original_stands,
            None::<String>,
        ])?;
        seq += 1;
    }
    for item in &list.not_sure {
        insert.execute(rusqlite::params![
            op_id,
            seq,
            item.path,
            item.is_folder,
            0,
            false,
            None::<String>,
            false,
            item.place,
        ])?;
        seq += 1;
    }
    Ok(())
}

/// What `op_id` couldn't transfer. `None` for one that left nothing behind for a failure, and for one
/// from before the log kept it.
pub(crate) fn read_not_transferred(
    conn: &Connection,
    op_id: &OperationId,
) -> Result<Option<LoggedNotTransferred>, OperationLogStoreError> {
    let files: Option<Option<i64>> = conn
        .prepare_cached("SELECT files_not_transferred FROM operations WHERE op_id = ?1")?
        .query_row([op_id], |row| row.get(0))
        .optional()?;
    let Some(files) = files.flatten() else {
        return Ok(None);
    };
    let mut list = LoggedNotTransferred {
        files: files as u64,
        ..LoggedNotTransferred::default()
    };
    let mut stmt = conn.prepare_cached(
        "SELECT path, is_folder, files, holds_uncounted, reason, original_stands, place
         FROM operation_not_transferred WHERE op_id = ?1 ORDER BY seq",
    )?;
    let mut rows = stmt.query([op_id])?;
    while let Some(row) = rows.next()? {
        let (path, is_folder) = (row.get(0)?, row.get(1)?);
        if let Some(place) = row.get(6)? {
            list.not_sure.push(LoggedNotSureItem { path, is_folder, place });
            continue;
        }
        let reason: Option<String> = row.get(4)?;
        // A reason only a newer version knows still says that the item stayed.
        let reason = reason.as_deref().and_then(NotTransferredReason::from_token);
        list.items.push(LoggedNotTransferredItem {
            path,
            is_folder,
            files: row.get::<_, i64>(2)? as u64,
            holds_uncounted: row.get(3)?,
            reason: reason.unwrap_or(NotTransferredReason::Other),
            original_stands: row.get(5)?,
        });
    }
    Ok(Some(list))
}

/// The operation a Retry of `op_id` started (`writer/retried.rs`).
pub(crate) fn read_retried_as(
    conn: &Connection,
    op_id: &OperationId,
) -> Result<Option<String>, OperationLogStoreError> {
    let retried_as: Option<Option<String>> = conn
        .prepare_cached("SELECT retried_as FROM operations WHERE op_id = ?1")?
        .query_row([op_id], |row| row.get(0))
        .optional()?;
    Ok(retried_as.flatten())
}

/// What `op_id` left out, as the host wrote it down (`writer/left_out.rs`).
pub(crate) fn read_left_out(conn: &Connection, op_id: &OperationId) -> Result<Option<String>, OperationLogStoreError> {
    let left_out: Option<Option<String>> = conn
        .prepare_cached("SELECT left_out FROM operations WHERE op_id = ?1")?
        .query_row([op_id], |row| row.get(0))
        .optional()?;
    Ok(left_out.flatten())
}

#[cfg(test)]
#[path = "not_transferred_tests.rs"]
mod tests;
