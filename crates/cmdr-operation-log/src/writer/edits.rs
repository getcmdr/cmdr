//! The one entry of an editing session: a file on a server, edited in the person's own app and
//! uploaded save after save (`DETAILS.md` § "An edit is one entry per session").
//!
//! No journal stays open for it, since a session can last days and outlive the app. Each landed
//! save is ONE transaction instead, which makes the entry (its header, its row, and its ending
//! together) or brings the one there up to date. So a crash leaves the entry as of the last save
//! it heard of, ❌ never half of one, and never one that reads as still running.

use std::sync::mpsc;

use cmdr_fs::volume::VolumeId;
use rusqlite::{Connection, OptionalExtension};

use super::items::insert_one_item;
use super::op_state::{apply_open, finalize_in};
use super::tree_summary::{SummaryBatch, read_row_facts};
use super::{FinalizeOperation, JournalItem, OpenOperation, OperationLogWriter, WriteMessage, writer_gone};
use crate::store::{OperationLogStoreError, stamp_holds_an_edit};
use crate::tree::summary::RowFacts;
use crate::types::{
    EntryType, ExecutionStatus, Initiator, ItemOutcome, NotRollbackableReason, OpKind, OperationId, RollbackState,
    RowRole, SearchCoverage,
};

/// The `seq` of a session's only row.
const THE_FILE: i64 = 0;

/// What there is to put back when the edit is undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOriginal {
    /// The version from before the session is kept, and the host hands it over for an undo.
    Kept,
    /// It was over the size limit for keeping one.
    TooBig,
    /// Keeping originals is switched off.
    Off,
    /// It was kept, and isn't any more.
    NoLongerKept,
}

impl EditOriginal {
    fn eligibility(self) -> (RollbackState, Option<NotRollbackableReason>) {
        let reason = match self {
            Self::Kept => return (RollbackState::Rollbackable, None),
            Self::TooBig => NotRollbackableReason::OriginalTooBig,
            Self::Off => NotRollbackableReason::OriginalsOff,
            Self::NoLongerKept => NotRollbackableReason::OriginalNoLongerKept,
        };
        (RollbackState::NotRollbackable, Some(reason))
    }
}

/// One landed save of an editing session.
#[derive(Debug, Clone)]
pub struct EditSave {
    /// The session's operation id, the same for each of its saves.
    pub op_id: OperationId,
    /// Who edits it.
    pub initiator: Initiator,
    /// The volume the file is on.
    pub volume_id: VolumeId,
    /// The folder the file is in, as the person opened it (a link's own folder, ❌ not its target's).
    pub dir: String,
    /// The file's name there.
    pub name: String,
    /// The size the save left, which the undo checks.
    pub size: Option<i64>,
    /// The date the save left, in whole seconds, which the undo checks.
    pub mtime: Option<i64>,
    /// When the save landed.
    pub saved_at: i64,
    /// Whether the undo has something to put back. Read when the entry is made; later saves leave
    /// it as it is.
    pub original: EditOriginal,
    /// It put the session's kept original back: the entry was rolled back by this, and stays so.
    pub puts_original_back: bool,
}

/// What [`OperationLog::record_edit_save`](crate::OperationLog::record_edit_save) came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditRecorded {
    /// The session's entry is there now.
    Created,
    /// The entry that was there says how this save left the file.
    Refreshed,
    /// The save put the original back, and the session's entry says so. The next one belongs under a new id.
    RolledBack,
    /// The session's entry was rolled back, and stays so: it tells of the saves before that. This
    /// one belongs under a new id.
    AlreadyRolledBack,
    /// Nothing was written: recording is off and the session has no entry yet, the log isn't
    /// open, or it couldn't take it.
    NotRecorded,
}

impl OperationLogWriter {
    /// Records one landed save, making the session's entry only when `may_create`. Blocks for the
    /// reply: on return it's in the journal.
    pub(crate) fn record_edit_save(
        &self,
        save: EditSave,
        may_create: bool,
    ) -> Result<EditRecorded, OperationLogStoreError> {
        let (tx, rx) = mpsc::channel();
        self.send(WriteMessage::RecordEditSave {
            save: Box::new(save),
            may_create,
            reply: tx,
        })?;
        rx.recv().map_err(writer_gone)?
    }

    /// The original kept for edit `op_id` is gone, so it can't be undone any more. Answers whether
    /// that changed the entry: ❌ never one that was rolled back, is being rolled back, or already
    /// says why it can't be. Blocks for the reply.
    pub(crate) fn note_edit_original_gone(&self, op_id: &OperationId) -> Result<bool, OperationLogStoreError> {
        let (tx, rx) = mpsc::channel();
        self.send(WriteMessage::EditOriginalGone {
            op_id: op_id.clone(),
            reply: tx,
        })?;
        rx.recv().map_err(writer_gone)?
    }
}

/// `RecordEditSave` on the writer thread.
pub(super) fn apply_record_edit_save(
    conn: &Connection,
    save: &EditSave,
    may_create: bool,
) -> Result<EditRecorded, OperationLogStoreError> {
    let tx = conn.unchecked_transaction()?;
    let recorded = match entry_state(&tx, &save.op_id)? {
        // Nothing to say was undone: an entry made for this would claim an edit.
        None if !may_create || save.puts_original_back => EditRecorded::NotRecorded,
        None => {
            create(&tx, save)?;
            EditRecorded::Created
        }
        Some(RollbackState::RolledBack) => EditRecorded::AlreadyRolledBack,
        Some(RollbackState::Rollbackable | RollbackState::PartiallyRolledBack) if save.puts_original_back => {
            roll_back(&tx, &save.op_id)?;
            EditRecorded::RolledBack
        }
        Some(state) => {
            refresh(&tx, save, state)?;
            EditRecorded::Refreshed
        }
    };
    tx.commit()?;
    Ok(recorded)
}

/// The rollback state of the session's entry, `None` while it has none.
fn entry_state(conn: &Connection, op_id: &OperationId) -> Result<Option<RollbackState>, OperationLogStoreError> {
    let state: Option<String> = conn
        .query_row(
            "SELECT rollback_state FROM operations WHERE op_id = ?1 AND kind = ?2",
            rusqlite::params![op_id, OpKind::Edit.as_token()],
            |row| row.get(0),
        )
        .optional()?;
    // An unreadable state counts as one nothing may be undone from; the refresh leaves it alone.
    Ok(state.map(|token| RollbackState::from_token(&token).unwrap_or(RollbackState::NotRollbackable)))
}

fn create(conn: &Connection, save: &EditSave) -> Result<(), OperationLogStoreError> {
    stamp_holds_an_edit(conn)?;
    apply_open(
        conn,
        &OpenOperation {
            op_id: save.op_id.clone(),
            kind: OpKind::Edit,
            archive_subkind: None,
            initiator: save.initiator,
            source_volume_id: Some(save.volume_id.clone()),
            dest_volume_id: None,
            item_count: 1,
            started_at: save.saved_at,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        },
    )?;
    let mut summary = SummaryBatch::begin(conn, &save.op_id);
    let facts = insert_one_item(conn, &save.op_id, &row_of(save), ItemOutcome::Done, summary.axis())?;
    summary.add_inserted(&facts);
    summary.finish(conn, &save.op_id);
    let (rollback_state, not_rollbackable_reason) = save.original.eligibility();
    finalize_in(
        conn,
        &FinalizeOperation {
            op_id: save.op_id.clone(),
            execution_status: ExecutionStatus::Done,
            rollback_state,
            not_rollbackable_reason,
            archive_subkind: None,
            search_coverage: SearchCoverage::Full,
            search_coverage_reason: None,
            ended_at: save.saved_at,
            item_count: Some(1),
            items_done: 1,
            items_skipped: Some(0),
            items_brought_before: 0,
            bytes_total: bytes_of(save),
            dev_summary: None,
            not_transferred: None,
        },
    )?;
    Ok(())
}

/// The session put its original back by itself, so the entry reads as after an undo from the log: its time
/// and size stay the last save's.
fn roll_back(conn: &Connection, op_id: &OperationId) -> Result<(), OperationLogStoreError> {
    let mut summary = SummaryBatch::begin(conn, op_id);
    let before = read_row_facts(conn, op_id, THE_FILE);
    conn.execute(
        "UPDATE operation_items SET outcome = ?3, rollback_skip_reason = NULL WHERE op_id = ?1 AND seq = ?2",
        rusqlite::params![op_id, THE_FILE, ItemOutcome::RolledBack.as_token()],
    )?;
    super::op_state::apply_set_rollback_state(conn, op_id, RollbackState::RolledBack)?;
    conn.execute(
        "UPDATE operations SET outcome_generation = outcome_generation + 1 WHERE op_id = ?1",
        rusqlite::params![op_id],
    )?;
    match before {
        Ok(rows) => {
            for old in rows {
                let new = RowFacts {
                    outcome: ItemOutcome::RolledBack,
                    skip_reason: None,
                    ..old.clone()
                };
                summary.add_change(&old, &new);
            }
        }
        Err(e) => summary.fail(op_id, &e),
    }
    summary.finish(conn, op_id);
    Ok(())
}

fn refresh(conn: &Connection, save: &EditSave, state: RollbackState) -> Result<(), OperationLogStoreError> {
    // An undo that found the file changed left it. This save is the session's own, on top of what
    // was there, so the next undo may take it up like the first. An undo running right now keeps
    // its own books.
    let was_held_back = state == RollbackState::PartiallyRolledBack;
    let mut summary = SummaryBatch::begin(conn, &save.op_id);
    let before = read_row_facts(conn, &save.op_id, THE_FILE);
    conn.execute(
        "UPDATE operation_items SET size = ?3, mtime = ?4 WHERE op_id = ?1 AND seq = ?2",
        rusqlite::params![save.op_id, THE_FILE, save.size, save.mtime],
    )?;
    if was_held_back {
        conn.execute(
            "UPDATE operation_items SET outcome = ?3, rollback_skip_reason = NULL WHERE op_id = ?1 AND seq = ?2",
            rusqlite::params![save.op_id, THE_FILE, ItemOutcome::Done.as_token()],
        )?;
        super::op_state::apply_set_rollback_state(conn, &save.op_id, RollbackState::Rollbackable)?;
    }
    conn.execute(
        "UPDATE operations SET ended_at = ?2, bytes_total = ?3, outcome_generation = outcome_generation + 1
         WHERE op_id = ?1",
        rusqlite::params![save.op_id, save.saved_at, bytes_of(save) as i64],
    )?;
    match before {
        Ok(rows) => {
            for old in rows {
                let mut new = RowFacts {
                    size: save.size,
                    ..old.clone()
                };
                if was_held_back {
                    new.outcome = ItemOutcome::Done;
                    new.skip_reason = None;
                }
                summary.add_change(&old, &new);
            }
        }
        Err(e) => summary.fail(&save.op_id, &e),
    }
    summary.finish(conn, &save.op_id);
    Ok(())
}

/// `EditOriginalGone` on the writer thread.
pub(super) fn apply_edit_original_gone(conn: &Connection, op_id: &OperationId) -> Result<bool, OperationLogStoreError> {
    let changed = conn.execute(
        "UPDATE operations SET rollback_state = ?2, not_rollbackable_reason = ?3
         WHERE op_id = ?1 AND kind = ?4 AND rolls_back_op_id IS NULL AND rollback_state IN (?5, ?6)",
        rusqlite::params![
            op_id,
            RollbackState::NotRollbackable.as_token(),
            NotRollbackableReason::OriginalNoLongerKept.stored(),
            OpKind::Edit.as_token(),
            RollbackState::Rollbackable.as_token(),
            RollbackState::PartiallyRolledBack.as_token(),
        ],
    )?;
    Ok(changed == 1)
}

fn bytes_of(save: &EditSave) -> u64 {
    save.size.unwrap_or(0).max(0) as u64
}

fn row_of(save: &EditSave) -> JournalItem {
    JournalItem {
        seq: THE_FILE,
        entry_type: EntryType::File,
        row_role: RowRole::RollbackUnit,
        source_volume_id: save.volume_id.clone(),
        source_dir: save.dir.clone(),
        source_name: save.name.clone(),
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        size: save.size,
        mtime: save.mtime,
        source_mtime: None,
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: None,
    }
}

#[cfg(test)]
#[path = "edits_tests.rs"]
mod tests;
