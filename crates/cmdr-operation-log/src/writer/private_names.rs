//! What an operation's rows say once an item left stuck under a batch rename's private name has
//! a name again (`DETAILS.md` § "An item that was stuck under a private name"). The write
//! engine's leftover sweep gives it that name, long after the operation ended, so no journal is
//! open for it: the rows are found by the private name, whose random part makes it one of a kind.

use std::sync::mpsc;

use rusqlite::{Connection, OptionalExtension};

use super::{OperationLogWriter, WriteMessage, writer_gone};
use crate::store::{OperationLogStoreError, fold_name, items_awaiting_reversal, op_id_at};
use crate::tree::summary::mark_unbuilt;
use crate::types::{ItemOutcome, OpKind, OperationId, RollbackState, SkipReason};

/// An item that left a private name, each name a row's own spelling (`AppName::wire`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackFromPrivateName {
    /// The private name it was stuck under.
    pub private: String,
    /// The name it has now, in the same folder.
    pub now: String,
}

impl OperationLogWriter {
    /// Makes the rename that parked `back`'s item say where it is now, so undoing it does the
    /// right thing. Nothing happens when no row knows the private name: a crash usually takes
    /// them all. Blocks for the reply (a barrier).
    pub(crate) fn note_back_from_private_name(&self, back: BackFromPrivateName) -> Result<(), OperationLogStoreError> {
        let (tx, rx) = mpsc::channel();
        self.send(WriteMessage::BackFromPrivateName { back, reply: tx })?;
        rx.recv().map_err(writer_gone)
    }
}

/// One of the two rows that name a private name.
struct Hop {
    seq: i64,
    /// The name its item had before.
    from: String,
}

/// `BackFromPrivateName` on the writer thread, answering `reply` once it's done. A failure leaves the rows as they were: an undo then
/// finds the item missing, or a name taken, and says so.
pub(super) fn apply(conn: &mut Connection, back: &BackFromPrivateName, reply: &mpsc::Sender<()>) {
    if let Err(e) = follow(conn, back) {
        log::warn!(target: "operation_log", "a rename's rows don't say where its item is now: {e}");
    }
    let _ = reply.send(());
}

fn follow(conn: &mut Connection, back: &BackFromPrivateName) -> Result<(), OperationLogStoreError> {
    let private = fold_name(&back.private);
    let tx = conn.unchecked_transaction()?;
    // An undo journals the same names under an operation of its own, which nothing ever undoes.
    let op: Option<(OperationId, String)> = tx
        .query_row(
            "SELECT op.op_id, op.rollback_state FROM operation_items AS item JOIN operations AS op USING (op_id) \
             WHERE (item.source_name_folded = ?1 OR item.dest_name_folded = ?1) \
               AND op.kind = ?2 AND op.rolls_back_op_id IS NULL LIMIT 1",
            rusqlite::params![private, OpKind::Rename.as_token()],
            |row| Ok((op_id_at(row, 0)?, row.get(1)?)),
        )
        .optional()?;
    // An undo running right now keeps its own books.
    let Some((op_id, state)) = op.filter(|(_, state)| state != RollbackState::RollingBack.as_token()) else {
        return Ok(());
    };
    let onto = hop(&tx, "dest_name_folded", &op_id, &private)?;
    let off = hop(&tx, "source_name_folded", &op_id, &private)?;
    match (onto, off) {
        // An undo was cut off, and its item is home. It got there because its old name was
        // free, so the items between had all gone back.
        (Some(onto), Some(off)) if onto.from == back.now => {
            tx.execute(
                "UPDATE operation_items SET outcome = ?4, rollback_skip_reason = NULL \
                 WHERE op_id = ?1 AND seq BETWEEN ?2 AND ?3 \
                   AND (outcome = ?5 OR (outcome = ?6 AND rollback_skip_reason = ?7))",
                rusqlite::params![
                    op_id,
                    onto.seq,
                    off.seq,
                    ItemOutcome::RolledBack.as_token(),
                    ItemOutcome::Done.as_token(),
                    ItemOutcome::Skipped.as_token(),
                    SkipReason::AlreadyGone.as_token(),
                ],
            )?;
            if state != RollbackState::NotRollbackable.as_token() {
                let state = match items_awaiting_reversal(&tx, &op_id)? {
                    true => RollbackState::PartiallyRolledBack,
                    false => RollbackState::RolledBack,
                };
                super::op_state::apply_set_rollback_state(&tx, &op_id, state, None)?;
            }
        }
        // An undo was cut off, and its item has the name it had before, or one beside it: the
        // row that took it off the private name leads there, and waits again.
        (_, Some(off)) => {
            tx.execute(
                "UPDATE operation_items SET dest_name = ?3, dest_name_folded = ?4, self_dir_id = NULL, \
                                            outcome = ?5, rollback_skip_reason = NULL \
                 WHERE op_id = ?1 AND seq = ?2",
                rusqlite::params![
                    op_id,
                    off.seq,
                    back.now,
                    fold_name(&back.now),
                    ItemOutcome::Done.as_token()
                ],
            )?;
        }
        // The rename itself was cut off, so the hop off the private name has no row yet.
        (Some(onto), None) => {
            tx.execute(
                "INSERT INTO operation_items \
                    (op_id, seq, entry_type, row_role, source_dir_id, source_name, source_name_folded, \
                     dest_dir_id, dest_name, dest_name_folded, size, mtime, outcome, overwrote) \
                 SELECT op_id, (SELECT MAX(seq) + 1 FROM operation_items WHERE op_id = ?1), entry_type, row_role, \
                        dest_dir_id, dest_name, dest_name_folded, dest_dir_id, ?3, ?4, size, mtime, ?5, 0 \
                 FROM operation_items WHERE op_id = ?1 AND seq = ?2",
                rusqlite::params![
                    op_id,
                    onto.seq,
                    back.now,
                    fold_name(&back.now),
                    ItemOutcome::Done.as_token()
                ],
            )?;
        }
        (None, None) => return Ok(()),
    }
    // Rare enough to have the tree counted afresh the next time someone opens it.
    tx.execute(
        "UPDATE operations SET outcome_generation = outcome_generation + 1 WHERE op_id = ?1",
        rusqlite::params![op_id],
    )?;
    mark_unbuilt(&tx, &op_id)?;
    tx.commit()?;
    Ok(())
}

/// The last row of `op_id` whose `column` is the private name.
fn hop(
    conn: &Connection,
    column: &'static str,
    op_id: &OperationId,
    private: &str,
) -> Result<Option<Hop>, OperationLogStoreError> {
    let sql = format!(
        "SELECT seq, source_name FROM operation_items WHERE {column} = ?1 AND op_id = ?2 ORDER BY seq DESC LIMIT 1"
    );
    Ok(conn
        .query_row(&sql, rusqlite::params![private, op_id], |row| {
            Ok(Hop {
                seq: row.get(0)?,
                from: row.get(1)?,
            })
        })
        .optional()?)
}
