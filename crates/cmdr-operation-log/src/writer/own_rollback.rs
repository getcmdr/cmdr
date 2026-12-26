//! The writer's half of a rollback that was part of a cancel: each item it decided gets its
//! outcome on the row the operation wrote for it (`capture/own_rollback.rs`).

use std::collections::HashMap;
use std::sync::mpsc;

use rusqlite::Connection;

use super::{ItemOutcomeUpdate, OperationLogWriter, WriteMessage, apply_set_item_outcomes, writer_gone};
use crate::store::{OperationLogStoreError, find_dir, items_awaiting_reversal};
use crate::types::{ItemOutcome, OperationId, RowRole, SkipReason};

/// What became of each item, by where it had landed: volume id, then folder, then name.
pub(crate) type DecidedItems = HashMap<String, HashMap<String, DecidedNames>>;

/// The items of one folder, by name: the outcome of each one's row, with the reason it was left.
pub(crate) type DecidedNames = HashMap<String, (ItemOutcome, Option<SkipReason>)>;

impl OperationLogWriter {
    /// Set the outcome of every row of `op_id` that names one of `items` as its destination, and
    /// answer whether any row still waits for an undo. Queued behind every row already sent, so
    /// send the last ones first. Blocks for the reply: `Err` means the rows may still say `done`.
    pub(crate) fn record_own_rollback(
        &self,
        op_id: &OperationId,
        items: DecidedItems,
    ) -> Result<bool, OperationLogStoreError> {
        let (tx, rx) = mpsc::channel();
        self.send(WriteMessage::RecordOwnRollback {
            op_id: op_id.clone(),
            items,
            reply: tx,
        })?;
        rx.recv().map_err(writer_gone)?
    }
}

pub(super) fn apply(
    conn: &mut Connection,
    op_id: &OperationId,
    items: &DecidedItems,
) -> Result<bool, OperationLogStoreError> {
    let updates = decided_rows(conn, op_id, items)?;
    if !updates.is_empty() {
        apply_set_item_outcomes(conn, op_id, &updates)?;
    }
    items_awaiting_reversal(conn, op_id)
}

/// The rows of `op_id` that landed at one of `items`, in one pass over them. By the interned
/// folder, as `retract.rs` finds a source's rows, ❌ never by path text.
fn decided_rows(
    conn: &Connection,
    op_id: &OperationId,
    items: &DecidedItems,
) -> Result<Vec<ItemOutcomeUpdate>, OperationLogStoreError> {
    let mut by_folder: HashMap<i64, &DecidedNames> = HashMap::new();
    for (volume_id, folders) in items {
        for (folder, names) in folders {
            if let Some(dir) = find_dir(conn, volume_id, folder)? {
                by_folder.insert(dir, names);
            }
        }
    }
    let mut updates = Vec::new();
    if by_folder.is_empty() {
        return Ok(updates);
    }
    let mut stmt = conn.prepare(
        "SELECT seq, dest_dir_id, dest_name FROM operation_items
         WHERE op_id = ?1 AND row_role = ?2 AND dest_dir_id IS NOT NULL ORDER BY seq",
    )?;
    let mut rows = stmt.query(rusqlite::params![op_id, RowRole::RollbackUnit.as_token()])?;
    while let Some(row) = rows.next()? {
        let (seq, dir, name): (i64, i64, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let decided = by_folder.get(&dir).and_then(|names| names.get(&name));
        if let Some(&(outcome, skip_reason)) = decided {
            updates.push(ItemOutcomeUpdate {
                seq,
                outcome,
                skip_reason,
                came_home: None,
            });
        }
    }
    Ok(updates)
}
