//! The writer's half of what an operation was doing and whether it was stopped (`store/job_notes.rs`).

use std::sync::mpsc;
use std::time::Duration;

use rusqlite::Connection;

use super::{OperationLogWriter, WriteMessage};
use crate::store::job_notes::{self, JobNote};
use crate::types::OperationId;

impl OperationLogWriter {
    /// Notes what `op_id` is doing on its row. Doesn't wait. One that never lands costs the next launch's
    /// message its names, nothing else.
    pub fn note_job(&self, op_id: &OperationId, job: JobNote) {
        if let Err(e) = self.send(WriteMessage::NoteJob(op_id.clone(), job)) {
            log::warn!(target: "operation_log", "note_job({op_id}) failed: {e}");
        }
    }

    /// Notes that somebody stopped `run`, so a crash before it wound down isn't told as one that cut it
    /// off. ❗ Never waits, since a person's Cancel stands behind it: a writer too far behind loses the
    /// note.
    pub fn note_stopped(&self, run: &OperationId) {
        match self.send_if_room(WriteMessage::NoteStopped(Some(run.clone()))) {
            Ok(true) => {}
            Ok(false) => log::warn!(target: "operation_log", "note_stopped({run}): the writer is too far behind"),
            Err(e) => log::warn!(target: "operation_log", "note_stopped({run}) failed: {e}"),
        }
    }

    /// Cmdr is quitting: whatever is still under way was stopped on purpose, so the next open doesn't
    /// hand it out as cut off. Waits until that and every ending before it is written, `limit` at most.
    pub fn note_quit(&self, limit: Duration) {
        let (tx, rx) = mpsc::channel();
        let sent = matches!(self.send_if_room(WriteMessage::NoteStopped(None)), Ok(true))
            && matches!(self.send_if_room(WriteMessage::Flush(tx)), Ok(true));
        if !sent || rx.recv_timeout(limit).is_err() {
            log::warn!(target: "operation_log", "quitting before the operation log wrote everything down");
        }
    }
}

pub(super) fn apply_job(conn: &Connection, op_id: &OperationId, job: &JobNote) {
    if let Err(e) = job_notes::write(conn, op_id, job) {
        log::warn!(target: "operation_log", "note_job({op_id}) failed: {e}");
    }
}

pub(super) fn apply_stopped(conn: &Connection, run: Option<&OperationId>) {
    if let Err(e) = job_notes::mark_stopped(conn, run) {
        log::warn!(target: "operation_log", "noting what was stopped on purpose failed: {e}");
    }
}
