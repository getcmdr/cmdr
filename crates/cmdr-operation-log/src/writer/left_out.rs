//! What an operation left out, whyever, once it's over. The host words the record: it alone hears the whole
//! ending, whose last part comes after the finalize. ❗ A row without one says that nobody knows, ❌ never that
//! nothing was left out: an older build ended it, or a crash came in between.

use rusqlite::Connection;

use super::{OperationLogWriter, WriteMessage};
use crate::types::OperationId;

/// `op_id` left out what `record` says.
pub(super) struct LeftOut {
    op_id: OperationId,
    record: String,
}

impl OperationLogWriter {
    /// What the ended `op_id` left out
    /// ([`OperationDetail::left_out`](crate::query::OperationDetail::left_out)). Doesn't wait. Nothing
    /// happens for an operation this log doesn't have.
    pub fn note_left_out(&self, op_id: &OperationId, record: String) {
        let sent = self.send(WriteMessage::NoteLeftOut(LeftOut {
            op_id: op_id.clone(),
            record,
        }));
        if let Err(e) = sent {
            log::warn!(target: "operation_log", "note_left_out({op_id}) failed: {e}");
        }
    }
}

pub(super) fn apply(conn: &Connection, left_out: &LeftOut) {
    if let Err(e) = conn.execute(
        "UPDATE operations SET left_out = ?2 WHERE op_id = ?1",
        rusqlite::params![left_out.op_id, left_out.record],
    ) {
        log::warn!(target: "operation_log", "note_left_out({}) failed: {e}", left_out.op_id);
    }
}
