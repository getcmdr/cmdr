//! Which outside agent an operation is credited to, stored by the writer.
//!
//! The host credits an operation around its start, but the operation opens its journal row
//! only when it RUNS, which for a queued one can be much later or never. So a credit that
//! finds no row waits here, in memory, and lands in the open's own transaction. That's also
//! why recording switched off stores nothing: no row, no credit.

use std::collections::BTreeMap;
#[cfg(not(target_family = "wasm"))]
use std::sync::mpsc;

use rusqlite::{Connection, Transaction};

use super::op_state::apply_open;
#[cfg(not(target_family = "wasm"))]
use super::writer_gone;
use super::{OpenOperation, OperationLogWriter, SettledRows, WriteMessage};
use crate::store::{OperationLogStoreError, agents};
use crate::types::{OperationAgent, OperationId};

/// The most credits held for operations with no row yet. The host releases a credit when its
/// operation is over, so what's left is agents' queued operations: this is a backstop
/// against a host that never does.
pub(super) const MAX_HELD: usize = 16_384;

impl OperationLogWriter {
    /// Credit `op_id` to `agent`. Callable before the operation's row exists (a queued
    /// operation opens its row only when it runs): the credit then waits in memory and
    /// lands in the open's own transaction. An operation that never opens a row (recording
    /// is off, or it was cancelled in the queue) stores nothing. The first credit stands.
    /// Fire-and-forget, and never an operation's problem: a credit that can't be stored
    /// logs and is dropped.
    pub fn attribute_operation(
        &self,
        op_id: &OperationId,
        agent: OperationAgent,
    ) -> Result<(), OperationLogStoreError> {
        self.send(WriteMessage::AttributeOperation(op_id.clone(), agent))
    }

    /// Stop holding the credits of `op_ids`, which are over: any row they were going to
    /// open is open. `done` runs once every earlier credit is stored, on the writer's
    /// thread, so it must be quick and ❌ never wait on this writer.
    ///
    /// Never waits, unlike every other send: the host asks from the queue's own
    /// announcement, which a person's Cancel stands behind. `Ok(false)` means the writer is
    /// too far behind to take it (another program holds the file): nothing changed and
    /// `done` won't run, so ask again later.
    pub fn release_attributions(
        &self,
        op_ids: Vec<OperationId>,
        done: Box<dyn FnOnce() + Send>,
    ) -> Result<bool, OperationLogStoreError> {
        self.send_if_room(WriteMessage::ReleaseAttributions(op_ids, done))
    }

    /// [`Self::send`] unless that would wait: `Ok(false)`, and the message is gone.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn send_if_room(&self, msg: WriteMessage) -> Result<bool, OperationLogStoreError> {
        match self.sender.try_send(msg) {
            Ok(()) => Ok(true),
            Err(mpsc::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(writer_gone(mpsc::RecvError)),
        }
    }

    /// The browser build applies it now: nothing queues.
    #[cfg(target_family = "wasm")]
    pub(super) fn send_if_room(&self, msg: WriteMessage) -> Result<bool, OperationLogStoreError> {
        self.send(msg).map(|()| true)
    }
}

/// What the writer owns: the one write connection, the credits still waiting for their
/// operation's row, and the settled rows the history refused.
pub(super) struct WriterState {
    pub(super) conn: Connection,
    pub(super) held: HeldAttributions,
    pub(super) refused: Vec<SettledRows>,
}

impl WriterState {
    pub(super) fn new(conn: Connection) -> Self {
        Self {
            conn,
            held: HeldAttributions::new(),
            refused: Vec::new(),
        }
    }
}

/// The credits waiting for their operation's row, by operation id.
pub(super) struct HeldAttributions(BTreeMap<OperationId, OperationAgent>);

impl HeldAttributions {
    pub(super) fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Takes the credit held for `op_id`, if any.
    pub(super) fn take(&mut self, op_id: &OperationId) -> Option<OperationAgent> {
        self.0.remove(op_id)
    }

    /// Lets go of the credits of operations that are over, then says so.
    pub(super) fn release(&mut self, op_ids: &[OperationId], done: Box<dyn FnOnce() + Send>) {
        for op_id in op_ids {
            self.take(op_id);
        }
        done();
    }

    /// Holds a credit (the first one stands). Past the bound the oldest goes: ids are UUIDv7,
    /// so the smallest is the oldest.
    pub(super) fn hold(&mut self, op_id: OperationId, agent: OperationAgent) {
        self.0.entry(op_id).or_insert(agent);
        if self.0.len() > MAX_HELD
            && let Some((dropped, _)) = self.0.pop_first()
        {
            log::warn!(target: "operation_log", "too many credits wait for their operation; dropped {dropped}'s");
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
}

/// Store a credit, or hold it while the operation has no row. A failure logs and drops it.
pub(super) fn apply_attribute(
    conn: &Connection,
    held: &mut HeldAttributions,
    op_id: OperationId,
    agent: OperationAgent,
) {
    let stored = match has_row(conn, &op_id) {
        Ok(true) => agents::insert(conn, &op_id, &agent),
        Ok(false) => return held.hold(op_id, agent),
        Err(e) => Err(e),
    };
    if let Err(e) = stored {
        log::warn!(target: "operation_log", "attribute_operation({op_id}) failed: {e}");
    }
}

/// Open the operation's row, credited to `agent` in the same transaction when a credit was
/// waiting for it. A credit that can't be stored never costs the operation its row.
pub(super) fn apply_open_credited(
    conn: &Connection,
    open: &OpenOperation,
    agent: Option<OperationAgent>,
) -> Result<(), OperationLogStoreError> {
    let Some(agent) = agent else {
        return apply_open(conn, open);
    };
    let tx = conn.unchecked_transaction()?;
    apply_open(&tx, open)?;
    match credit_and_commit(tx, &open.op_id, &agent) {
        Ok(()) => Ok(()),
        // The row went with its transaction (a full disk ends all of it, whichever statement
        // found it full), so it opens again by itself.
        Err(e) => {
            log::warn!(target: "operation_log", "attribute_operation({}) failed: {e}", open.op_id);
            apply_open(conn, open)
        }
    }
}

fn credit_and_commit(
    tx: Transaction<'_>,
    op_id: &OperationId,
    agent: &OperationAgent,
) -> Result<(), OperationLogStoreError> {
    agents::insert(&tx, op_id, agent)?;
    Ok(tx.commit()?)
}

fn has_row(conn: &Connection, op_id: &OperationId) -> Result<bool, OperationLogStoreError> {
    Ok(conn
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM operations WHERE op_id = ?1)")?
        .query_row(rusqlite::params![op_id], |row| row.get(0))?)
}
