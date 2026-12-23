//! What a fresh compress packed, journaled for its undo: it deletes the archive only while
//! every original is still in place, unchanged (`crates/cmdr-operation-log/DETAILS.md` § "A
//! compress's originals must still be there").

use std::time::UNIX_EPOCH;

use cmdr_fs::app_path::AppPath;
use cmdr_operation_log::types::{EntryType, ItemOutcome, RowRole};
use cmdr_operation_log::writer::JournalItem;

use super::{OpScope, journal_split_app};

/// One thing a fresh compress packs, as its undo must find it again.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PackedOriginal<'a> {
    pub path: &'a AppPath,
    pub is_directory: bool,
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
}

/// Originals handed to the journal's writer per message: one transaction each.
const ORIGINALS_BATCH: usize = 512;

/// Record everything a compress packs, on `source_volume_id`: the undo deletes the archive
/// only while each one is still in place, unchanged. An empty plan records its zero, so it
/// reads as "packed nothing" and never as "didn't say".
pub(crate) fn record_packed_originals<'a>(
    scope: &OpScope,
    source_volume_id: &str,
    originals: impl ExactSizeIterator<Item = PackedOriginal<'a>>,
) {
    let Some(journal) = scope.journal() else { return };
    let total = originals.len() as u64;
    let mut rows = (0i64..).zip(originals).map(|(seq, original)| {
        let (source_dir, source_name) = journal_split_app(original.path);
        JournalItem {
            seq,
            entry_type: if original.is_directory {
                EntryType::Dir
            } else {
                EntryType::File
            },
            row_role: RowRole::SearchOnly,
            source_volume_id: source_volume_id.to_string(),
            source_dir,
            source_name,
            dest_volume_id: None,
            dest_dir: None,
            dest_name: None,
            size: i64::try_from(original.size).ok(),
            mtime: original
                .modified
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .and_then(|since| i64::try_from(since.as_secs()).ok()),
            outcome: ItemOutcome::Done,
            overwrote: false,
            dest_identity: None,
            tags: None,
            attributes: None,
            source_mtime: None,
        }
    });
    loop {
        let batch: Vec<JournalItem> = rows.by_ref().take(ORIGINALS_BATCH).collect();
        let last = batch.len() < ORIGINALS_BATCH;
        journal.record_originals(total, batch);
        if last {
            break;
        }
    }
}
