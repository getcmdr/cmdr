//! A tag write's entry in the operation log, so the history can undo it.
//!
//! One user-level tag action is ONE `tag` operation, credited to whoever started it. It opens with
//! the action's first write, and every chunk of files is in the history before the first of them is
//! written ([`TagWrites::intend`]), with the raw `_kMDItemUserTags` value before and after, so a
//! crash in the middle keeps the undo. The mechanism and the undo are the operation log's
//! (`crates/cmdr-operation-log/DETAILS.md` § "A metadata write is recorded before it happens" and
//! § "A tag write restores the exact prior value"). macOS only, like the writers.

use cmdr_fs::volume::VolumeId;
use std::time::{SystemTime, UNIX_EPOCH};

use cmdr_fs::entry::TagsChange;
use cmdr_operation_log::capture::{FinalizeInputs, IntendedRows};
use cmdr_operation_log::types::{
    EntryType, ExecutionStatus, Initiator, ItemOutcome, NotRollbackableReason, OpKind, OperationId, RowRole,
};
use cmdr_operation_log::writer::{JournalItem, OpenOperation};
use cmdr_operation_log::{OpJournal, OperationLog};

use super::tags::encode_tags_plist;

/// One file a tag write is about to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TagWrite {
    volume_id: String,
    path: String,
    change: TagsChange,
}

/// The value a file with no tags attribute gets back on an undo: the empty array, which
/// reads as no tags everywhere. A restore can't REMOVE the attribute instead: a QNAP
/// answers success to that and keeps it (`crates/cmdr-file-tools/DETAILS.md` § "Finder tags").
fn no_tags_value() -> Vec<u8> {
    encode_tags_plist(&[]).expect("an empty plist array always encodes")
}

impl TagWrite {
    /// `path` on `volume_id` going from `before` (`None`: no attribute at all) to `after`.
    pub(super) fn new(volume_id: &str, path: &str, before: Option<&[u8]>, after: Vec<u8>) -> Self {
        let before = before.map_or_else(no_tags_value, <[u8]>::to_vec);
        Self {
            volume_id: volume_id.to_string(),
            path: path.to_string(),
            change: TagsChange { before, after },
        }
    }

    fn row(&self) -> JournalItem {
        use cmdr_fs::app_path::PathArithmetic;
        // The row's folder and name as the journal keeps an app path.
        let path = cmdr_fs::app_path::app_text::parse_on_volume(&self.path).ok();
        let path = path.as_deref();
        JournalItem {
            seq: 0,
            entry_type: EntryType::File,
            row_role: RowRole::RollbackUnit,
            source_volume_id: VolumeId::from_wire(self.volume_id.clone()),
            source_dir: path
                .and_then(PathArithmetic::parent)
                .map(|dir| dir.wire().into_owned())
                .unwrap_or_default(),
            source_name: path
                .and_then(PathArithmetic::file_name)
                .map(|name| name.wire().into_owned())
                .unwrap_or_default(),
            dest_volume_id: None,
            dest_dir: None,
            dest_name: None,
            size: None,
            mtime: None,
            outcome: ItemOutcome::Done,
            overwrote: false,
            dest_identity: None,
            tags: Some(self.change.clone()),
            attributes: None,
            source_mtime: None,
        }
    }
}

/// One user-level tag action's operation, from before its first write to its end.
pub struct TagWrites {
    log: OperationLog,
    initiator: Initiator,
    /// The operation, once a write is due: an action that changes nothing leaves no entry.
    operation: Option<OpJournal>,
    changed: usize,
}

/// A chunk of tag writes the history knows of already, its files in the order they're written.
pub(super) struct IntendedTags {
    /// `None` when the chunk couldn't be recorded, and the operation says so.
    rows: Option<IntendedRows>,
    files: Vec<TagWrite>,
}

impl IntendedTags {
    /// The write of file `at` landed.
    pub(super) fn wrote(&mut self, at: usize) {
        if let Some(rows) = &mut self.rows {
            rows.wrote(at, self.files[at].row());
        }
    }

    /// The volume left in the middle of file `at`'s write, so nobody knows whether it landed.
    pub(super) fn in_doubt(&mut self, at: usize) {
        if let Some(rows) = &mut self.rows {
            rows.in_doubt(at);
        }
    }
}

impl TagWrites {
    /// An action by `initiator`, journaled on the app's log.
    pub fn by(initiator: Initiator) -> Self {
        Self::on((super::from_app::from_app().operation_log)(), initiator)
    }

    /// An action by `initiator`, journaled on `log`.
    pub(crate) fn on(log: &OperationLog, initiator: Initiator) -> Self {
        Self {
            log: log.clone(),
            initiator,
            operation: None,
            changed: 0,
        }
    }

    /// An action that leaves no history, for a cell about the files alone.
    #[cfg(any(test, feature = "testing"))]
    pub fn unrecorded() -> Self {
        Self::on(&OperationLog::detached(), Initiator::User)
    }

    /// How many files the action changed: what an undo would put back.
    pub fn changed_count(&self) -> usize {
        self.changed
    }

    /// Record `files` as about to be written, in this order, and wait until the history has them,
    /// off the async worker. The first chunk opens the operation, which plans `planned` files.
    pub(super) async fn intend(&mut self, files: Vec<TagWrite>, planned: usize) -> IntendedTags {
        let operation = self.operation.clone();
        let (log, initiator) = (self.log.clone(), self.initiator);
        let rows: Vec<JournalItem> = files.iter().map(TagWrite::row).collect();
        let recorded = tokio::task::spawn_blocking(move || {
            let operation = operation.unwrap_or_else(|| open(&log, initiator, &rows, planned));
            let rows = operation.intend(rows);
            (operation, rows)
        });
        let rows = match recorded.await {
            Ok((operation, rows)) => {
                self.operation = Some(operation);
                Some(rows)
            }
            Err(e) => {
                log::warn!(target: "tags", "a tag write wasn't recorded ahead: {e}");
                if let Some(operation) = &self.operation {
                    operation.note_not_rollbackable(NotRollbackableReason::JournalIncomplete);
                }
                None
            }
        };
        IntendedTags { rows, files }
    }

    /// The chunk is over: `written` of its files changed, and what wasn't reported never was.
    pub(super) fn settle(&mut self, chunk: IntendedTags, written: usize) {
        self.changed += written;
        if let Some(rows) = chunk.rows {
            rows.settle();
        }
    }

    /// End the operation. `finished` is false when a write failed partway: the files before it still
    /// changed, so the operation keeps them, as a `failed` one.
    ///
    /// Answers its id when the log holds something of it (nothing changed, recording is off, or the
    /// log never opened ⇒ `None`). Blocks on the log's writer, so an async caller goes through
    /// [`Self::finish_off_thread`].
    pub(crate) fn finish(self, finished: bool) -> Option<OperationId> {
        let operation = self.operation?;
        let op_id = operation.op_id().clone();
        let count = self.changed as u64;
        let outcome = operation.finalize(FinalizeInputs {
            execution_status: if finished {
                ExecutionStatus::Done
            } else {
                ExecutionStatus::Failed
            },
            kind: OpKind::Tag,
            archive_subkind: None,
            net_new: false,
            ended_at: now_secs(),
            // A failed one keeps the plan it opened with, so the history can say how far it got.
            item_count: finished.then_some(count),
            items_done: count,
            items_skipped: None,
            landed: count,
            bytes_total: 0,
            dev_summary: None,
        });
        (outcome.rollback_unit_rows > 0).then_some(op_id)
    }

    /// [`Self::finish`] off the async worker (the finalize waits on the writer thread's reply).
    pub async fn finish_off_thread(self, finished: bool) -> Option<OperationId> {
        self.operation.as_ref()?;
        match tokio::task::spawn_blocking(move || self.finish(finished)).await {
            Ok(op_id) => op_id,
            Err(e) => {
                log::warn!(target: "tags", "couldn't end a tag write's operation: {e}");
                None
            }
        }
    }
}

/// Open a tag operation whose first files are `rows`.
fn open(log: &OperationLog, initiator: Initiator, rows: &[JournalItem], planned: usize) -> OpJournal {
    log.journal_open(OpenOperation {
        op_id: cmdr_operation_log::new_operation_id(),
        kind: OpKind::Tag,
        archive_subkind: None,
        initiator,
        source_volume_id: rows.first().map(|row| row.source_volume_id.clone()),
        dest_volume_id: None,
        item_count: planned as u64,
        started_at: now_secs(),
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    })
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

#[cfg(test)]
#[path = "tags_journal_test.rs"]
mod tests;
