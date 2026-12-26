//! Rows recorded BEFORE their item's write, and what became of each after it (`DETAILS.md` § "A
//! metadata write is recorded before it happens").

use std::sync::mpsc;

use rusqlite::Connection;

use super::{
    JournalItem, OperationLogWriter, SummaryBatch, WriteMessage, insert_one_item, read_row_facts, writer_gone,
};
use crate::store::{OperationLogStoreError, attributes_codec};
use crate::tree::summary::RowFacts;
use crate::types::{ItemOutcome, OperationId};

/// What became of a batch of pending rows.
pub(super) struct SettledRows {
    pub(super) op_id: OperationId,
    /// The rows whose write landed, each with the values it left.
    pub(super) written: Vec<JournalItem>,
    /// The `seq`s of the ones whose write never happened.
    pub(super) never_written: Vec<i64>,
}

impl OperationLogWriter {
    /// Commit `items` as pending rows, all of them or none, and wait until they are. ❌ Never call
    /// it with a lock another operation needs: a database another program holds keeps it waiting
    /// for the busy timeout.
    pub(crate) fn intend_items(
        &self,
        op_id: &OperationId,
        items: Vec<JournalItem>,
    ) -> Result<(), OperationLogStoreError> {
        let (tx, rx) = mpsc::channel();
        self.send(WriteMessage::IntendItems {
            op_id: op_id.clone(),
            items,
            reply: tx,
        })?;
        rx.recv().map_err(writer_gone)?
    }

    /// Say what became of rows [`Self::intend_items`] committed. Doesn't wait: what's sent after it
    /// is written after it.
    pub(crate) fn settle_items(
        &self,
        op_id: &OperationId,
        written: Vec<JournalItem>,
        never_written: Vec<i64>,
    ) -> Result<(), OperationLogStoreError> {
        self.send(WriteMessage::SettleItems(SettledRows {
            op_id: op_id.clone(),
            written,
            never_written,
        }))
    }
}

/// `IntendItems` on the writer thread. One row that won't insert takes the batch with it, so its
/// writer knows that every row is there or none is.
pub(super) fn apply_intend_items(
    conn: &mut Connection,
    op_id: &OperationId,
    items: &[JournalItem],
) -> Result<(), OperationLogStoreError> {
    let tx = conn.unchecked_transaction()?;
    // Pending rows count for nothing in the tree summary, so only its axis is needed.
    let axis = SummaryBatch::begin(&tx, op_id).axis();
    for item in items {
        insert_one_item(&tx, op_id, item, ItemOutcome::Pending, axis)?;
    }
    tx.commit()?;
    Ok(())
}

/// `SettleItems` on the writer thread. Rows the history refuses (another program holds the file for
/// longer than the writer waits) stay pending, which is still true of them, and go to `refused`:
/// an operation's end says them again ([`settle_again`]).
pub(super) fn settle_or_keep(conn: &mut Connection, refused: &mut Vec<SettledRows>, rows: SettledRows) {
    if let Err(e) = apply_settle_items(conn, &rows) {
        log::warn!(target: "operation_log", "settle_items({}) failed, so its rows stay pending for now: {e}", rows.op_id);
        refused.push(rows);
    }
}

/// Settle what [`settle_or_keep`] couldn't, before an operation ends. It gives up at the first refusal
/// and keeps the rest for the next end, so a history that still refuses costs one wait. A row an
/// undo has dealt with meanwhile isn't pending any more, so it's left alone.
pub(super) fn settle_again(conn: &mut Connection, refused: &mut Vec<SettledRows>) {
    while let Some(rows) = refused.first() {
        if let Err(e) = apply_settle_items(conn, rows) {
            log::warn!(target: "operation_log", "settle_items({}) failed again, so its rows stay pending: {e}", rows.op_id);
            return;
        }
        refused.remove(0);
    }
}

fn apply_settle_items(conn: &mut Connection, rows: &SettledRows) -> Result<(), OperationLogStoreError> {
    let tx = conn.unchecked_transaction()?;
    let mut summary = SummaryBatch::begin(&tx, &rows.op_id);
    {
        let mut settle = tx.prepare_cached(
            "UPDATE operation_items
             SET outcome = ?3, tags_before = ?4, tags_after = ?5, attrs_before = ?6, attrs_after = ?7
             WHERE op_id = ?1 AND seq = ?2 AND outcome = 'pending'",
        )?;
        for item in &rows.written {
            let settled = settle.execute(rusqlite::params![
                rows.op_id,
                item.seq,
                item.outcome.as_token(),
                item.tags.as_ref().map(|tags| tags.before.as_slice()),
                item.tags.as_ref().map(|tags| tags.after.as_slice()),
                item.attributes.map(|change| attributes_codec::encode(&change.before)),
                item.attributes.map(|change| attributes_codec::encode(&change.after)),
            ])?;
            if settled == 0 || !summary.maintains() {
                continue;
            }
            match read_row_facts(&tx, &rows.op_id, item.seq) {
                Ok(facts) => facts.iter().for_each(|facts: &RowFacts| summary.add_inserted(facts)),
                Err(e) => summary.fail(&rows.op_id, &e),
            }
        }
        let mut forget =
            tx.prepare_cached("DELETE FROM operation_items WHERE op_id = ?1 AND seq = ?2 AND outcome = 'pending'")?;
        for seq in &rows.never_written {
            forget.execute(rusqlite::params![rows.op_id, seq])?;
        }
    }
    summary.finish(&tx, &rows.op_id);
    tx.commit()?;
    Ok(())
}
