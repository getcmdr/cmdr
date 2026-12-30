//! The writer's half of what an operation was doing and whether it was stopped (`store/job_notes.rs`).

use std::sync::mpsc;
use std::time::Duration;

use rusqlite::Connection;

use super::{OperationLogWriter, WriteMessage};
use crate::store::OperationLogStoreError;
use crate::store::job_notes::{self, JobNote};
use crate::types::OperationId;

impl OperationLogWriter {
    /// Notes what `op_id` is doing on its row, or before it has one, that it waits in the queue. Doesn't
    /// wait. One that never lands costs the next launch's message its names, or a waiting job.
    pub fn note_job(&self, op_id: &OperationId, job: JobNote) {
        if let Err(e) = self.send(WriteMessage::NoteJob(op_id.clone(), job)) {
            log::warn!(target: "operation_log", "note_job({op_id}) failed: {e}");
        }
    }

    /// Notes that somebody stopped `run`, or that it ended before it had a row, so a crash before it wound down isn't told as one that cut it
    /// off. ❗ Never waits, since a person's Cancel stands behind it: a writer too far behind loses the
    /// note.
    pub fn note_stopped(&self, run: &OperationId) {
        match self.send_if_room(WriteMessage::NoteStopped(Some(run.clone()))) {
            Ok(true) => {}
            Ok(false) => log::warn!(target: "operation_log", "note_stopped({run}): the writer is too far behind"),
            Err(e) => log::warn!(target: "operation_log", "note_stopped({run}) failed: {e}"),
        }
    }

    /// Forgets every job that waited, for the open that read them. Blocks for the reply: one still on
    /// record is told again at the next open.
    pub(crate) fn forget_waiting(&self) -> Result<(), OperationLogStoreError> {
        let (tx, rx) = mpsc::channel();
        self.send(WriteMessage::ForgetWaiting(tx))?;
        rx.recv().map_err(super::writer_gone)?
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

pub(super) fn apply_forget_waiting(conn: &Connection, reply: &mpsc::Sender<Result<(), OperationLogStoreError>>) {
    let _ = reply.send(job_notes::stop_waiting(conn, None));
}

pub(super) fn apply_stopped(conn: &Connection, run: Option<&OperationId>) {
    if let Err(e) = job_notes::mark_stopped(conn, run) {
        log::warn!(target: "operation_log", "noting what was stopped on purpose failed: {e}");
    }
}
