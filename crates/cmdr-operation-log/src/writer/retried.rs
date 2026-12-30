//! The writer's half of a Retry: the operation that failed, or left files behind, names the one that
//! started in its place. ❗ On the OLD row, which has ended: the new one opens only once its turn comes.

use rusqlite::Connection;

use super::{OperationLogWriter, WriteMessage};
use crate::store::OperationLogStoreError;
use crate::types::OperationId;

/// `op_id` started again as `retried_as`.
pub(super) struct Retried {
    op_id: OperationId,
    retried_as: OperationId,
}

impl OperationLogWriter {
    /// Note that a Retry of `op_id` started `retried_as`. Doesn't wait.
    pub(crate) fn note_retried(
        &self,
        op_id: &OperationId,
        retried_as: &OperationId,
    ) -> Result<(), OperationLogStoreError> {
        self.send(WriteMessage::NoteRetried(Retried {
            op_id: op_id.clone(),
            retried_as: retried_as.clone(),
        }))
    }
}

pub(super) fn apply(conn: &Connection, retried: &Retried) {
    if let Err(e) = conn.execute(
        "UPDATE operations SET retried_as = ?2 WHERE op_id = ?1",
        rusqlite::params![retried.op_id, retried.retried_as],
    ) {
        log::warn!(target: "operation_log", "note_retried({}) failed: {e}", retried.op_id);
    }
}
