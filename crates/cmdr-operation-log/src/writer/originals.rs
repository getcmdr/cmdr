//! The writer's half of a compress's originals (`store/originals.rs`).

use rusqlite::Connection;

use super::{JournalItem, OperationLogWriter, WriteMessage};
use crate::store::{OperationLogStoreError, intern_dir};
use crate::types::OperationId;

/// Some of the originals one compress packed, and how many there are in all.
pub(super) struct OriginalsBatch {
    op_id: OperationId,
    total: u64,
    originals: Vec<JournalItem>,
}

impl OperationLogWriter {
    /// Record a batch of the originals a compress packed, out of `total` in all, for its
    /// undo to check. Of each item only the source side, entry type, size, date, and `seq`
    /// (its position among all of them, from 0) are kept. Fewer than `total` ever landing
    /// keeps the undo from deleting the archive. Blocks briefly under backpressure.
    pub(crate) fn record_originals(
        &self,
        op_id: &OperationId,
        total: u64,
        originals: Vec<JournalItem>,
    ) -> Result<(), OperationLogStoreError> {
        self.send(WriteMessage::RecordOriginals(OriginalsBatch {
            op_id: op_id.clone(),
            total,
            originals,
        }))
    }

    /// Note which original (by its `seq`) kept the archive when `op_id` was last undone, or
    /// `None` when no single one did. Doesn't wait: the skip's own outcome is written after it.
    pub(crate) fn note_original_held_by(
        &self,
        op_id: &OperationId,
        seq: Option<i64>,
    ) -> Result<(), OperationLogStoreError> {
        self.send(WriteMessage::NoteOriginalHeldBy(OriginalHeldBy {
            op_id: op_id.clone(),
            seq,
        }))
    }
}

/// Which original kept an operation's archive.
pub(super) struct OriginalHeldBy {
    op_id: OperationId,
    seq: Option<i64>,
}

pub(super) fn apply_note_original_held_by(conn: &Connection, note: &OriginalHeldBy) {
    if let Err(e) = conn.execute(
        "UPDATE operations SET original_held_by = ?2 WHERE op_id = ?1",
        rusqlite::params![note.op_id, note.seq],
    ) {
        log::warn!(target: "operation_log", "note_original_held_by({}) failed: {e}", note.op_id);
    }
}

/// Write one batch of originals and the operation's whole count, in one transaction.
///
/// A row that doesn't insert is logged and dropped, like an item row: a journal problem
/// never fails the operation. The count stays the one the driver gave, so the undo finds
/// fewer rows than it and keeps the archive.
pub(super) fn apply_record_originals(conn: &Connection, batch: &OriginalsBatch) {
    if let Err(e) = write_batch(conn, batch) {
        log::warn!(target: "operation_log", "record_originals({}) failed: {e}", batch.op_id);
    }
}

fn write_batch(conn: &Connection, batch: &OriginalsBatch) -> Result<(), OperationLogStoreError> {
    let op_id = &batch.op_id;
    let tx = conn.unchecked_transaction()?;
    tx.prepare_cached("UPDATE operations SET originals_total = ?2 WHERE op_id = ?1")?
        .execute(rusqlite::params![op_id, batch.total as i64])?;
    for original in &batch.originals {
        if let Err(e) = insert_original(&tx, op_id, original) {
            log::warn!(
                target: "operation_log",
                "record_originals({op_id}): dropping original seq {}: {e}", original.seq
            );
        }
    }
    tx.commit()?;
    Ok(())
}

fn insert_original(
    conn: &Connection,
    op_id: &OperationId,
    original: &JournalItem,
) -> Result<(), OperationLogStoreError> {
    let dir_id = intern_dir(conn, &original.source_volume_id, &original.source_dir)?;
    conn.prepare_cached(
        "INSERT INTO operation_originals (op_id, seq, entry_type, dir_id, name, size, mtime)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(rusqlite::params![
        op_id,
        original.seq,
        original.entry_type.as_token(),
        dir_id,
        original.source_name,
        original.size,
        original.mtime,
    ])?;
    Ok(())
}
