//! The rows of a metadata edit that changes items where they are (Change attributes, a tag rename):
//! a chunk of them goes to the history before the first of its writes, and each then says what its
//! write left (`crates/cmdr-operation-log/DETAILS.md` § "A metadata write is recorded before it
//! happens").

use cmdr_fs::app_path::AppPath;
use cmdr_operation_log::capture::IntendedRows;
use cmdr_operation_log::types::{EntryType, ItemOutcome, NotRollbackableReason, RowRole};
use cmdr_operation_log::writer::JournalItem;

use super::journal_split_app;
use crate::scope::OpScope;

/// How many writes a walk intends at a time.
pub(crate) const INTENDED_CHUNK: usize = cmdr_operation_log::OpJournal::INTENDED_CHUNK;

/// What an in-place write changed on one item, for its journal row: its attributes (Change
/// attributes) or its tags value (a tag rename).
pub(crate) enum InPlaceChange {
    Attributes(cmdr_fs::metadata::AttributesChange),
    #[cfg(not(target_family = "wasm"))]
    Tags(cmdr_fs::entry::TagsChange),
}

/// One in-place row: the item at `path` on `volume_id` (its REAL id), what it held before the write,
/// and what the write leaves.
pub(crate) fn in_place_row(
    entry_type: EntryType,
    volume_id: &str,
    path: &AppPath,
    change: InPlaceChange,
) -> JournalItem {
    let (source_dir, source_name) = journal_split_app(path);
    let (attributes, tags) = match change {
        InPlaceChange::Attributes(change) => (Some(change), None),
        #[cfg(not(target_family = "wasm"))]
        InPlaceChange::Tags(change) => (None, Some(change)),
    };
    JournalItem {
        seq: 0,
        entry_type,
        row_role: RowRole::RollbackUnit,
        source_volume_id: volume_id.to_string(),
        source_dir,
        source_name,
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        size: None,
        mtime: None,
        source_mtime: None,
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags,
        attributes,
    }
}

/// A chunk of in-place writes the history knows of already. ❗ Make them in the rows' order: `seq` is
/// the order of writing, and the undo's `seq DESC` stream relies on it to restore folders in an
/// access-safe order (`attributes/DETAILS.md` § "Access order").
pub(crate) struct IntendedWrites(Option<IntendedRows>);

impl IntendedWrites {
    /// Record `rows` as about to be written, and wait until the history has them. Where it can't
    /// take them, the writes go on all the same.
    pub(crate) async fn record(scope: &OpScope, rows: Vec<JournalItem>) -> Self {
        let Some(journal) = scope.journal().filter(|_| !rows.is_empty()) else {
            return Self(None);
        };
        // The wait is the database's, so it's off the async workers.
        let recorder = journal.clone();
        let recorded = scope.host().runtime().spawn_blocking(move || recorder.intend(rows));
        match recorded.await {
            Ok(rows) => Self(Some(rows)),
            Err(e) => {
                log::warn!(target: "operation_log", "a chunk of rows wasn't recorded ahead of its writes: {e}");
                journal.note_not_rollbackable(NotRollbackableReason::JournalIncomplete);
                Self(None)
            }
        }
    }

    /// The write of row `at` landed, and `row` is what it left.
    pub(crate) fn wrote(&mut self, at: usize, row: JournalItem) {
        if let Some(rows) = &mut self.0 {
            rows.wrote(at, row);
        }
    }

    /// The volume left in the middle of row `at`'s write, so nobody knows whether it landed.
    pub(crate) fn in_doubt(&mut self, at: usize) {
        if let Some(rows) = &mut self.0 {
            rows.in_doubt(at);
        }
    }

    /// The chunk is over: what wasn't reported was never written.
    pub(crate) fn settle(self) {
        if let Some(rows) = self.0 {
            rows.settle();
        }
    }
}
