//! Item rows going in: a batch in one transaction, each row's folders interned and its names folded,
//! with the tree summary's share of it.

use rusqlite::Connection;

use super::{JournalItem, SummaryBatch};
use crate::store::{OperationLogStoreError, attributes_codec, fold_name, intern_child_dir, intern_dir};
use crate::tree::TreeAxis;
use crate::tree::summary::RowFacts;
use crate::types::{EntryType, ItemOutcome, OperationId};

/// Insert an item batch in ONE transaction, interning dirs and folding names, with
/// the op's tree-summary delta for exactly the rows that inserted. A per-row error
/// logs and drops that row (a journal problem never fails the op); the surviving
/// rows still commit.
pub(super) fn apply_record_items(conn: &mut Connection, op_id: &OperationId, items: &[JournalItem]) {
    let tx = match conn.unchecked_transaction() {
        Ok(tx) => tx,
        Err(e) => {
            log::warn!(target: "operation_log", "record_items({op_id}): couldn't open transaction: {e}");
            return;
        }
    };
    let mut summary = SummaryBatch::begin(&tx, op_id);
    for item in items {
        match insert_one_item(&tx, op_id, item, item.outcome, summary.axis()) {
            Ok(facts) => summary.add_inserted(&facts),
            // Drop this row, keep going — the op must not fail for a journal
            // problem, and finalize's completeness count will catch the hole.
            Err(e) => {
                log::warn!(target: "operation_log", "record_items({op_id}): dropping item seq {}: {e}", item.seq);
            }
        }
    }
    summary.finish(&tx, op_id);
    if let Err(e) = tx.commit() {
        log::warn!(target: "operation_log", "record_items({op_id}): commit failed: {e}");
    }
}

/// Insert one row as `outcome` and answer what the tree summary reads of it. A DIR row's own
/// folder is interned on the op's `axis` (`self_dir_id`); if that fails the row still
/// inserts with none, and the summary batch marks the op unbuilt.
pub(super) fn insert_one_item(
    conn: &Connection,
    op_id: &OperationId,
    item: &JournalItem,
    outcome: ItemOutcome,
    axis: TreeAxis,
) -> Result<RowFacts, OperationLogStoreError> {
    let source_dir_id = intern_dir(conn, &item.source_volume_id, &item.source_dir)?;
    let (dest_dir_id, dest_name_folded) = match (&item.dest_volume_id, &item.dest_dir, &item.dest_name) {
        (Some(vol), Some(dir), Some(name)) => (Some(intern_dir(conn, vol, dir)?), Some(fold_name(name))),
        _ => (None, None),
    };
    let dest = dest_dir_id.zip(item.dest_name.clone());
    let self_dir_id = match item.entry_type {
        EntryType::Dir => {
            let (parent, name) = axis.side(
                (source_dir_id, &item.source_name),
                dest.as_ref().map(|(dir, name)| (*dir, name.as_str())),
            );
            intern_child_dir(conn, parent, name)
                .inspect_err(|e| {
                    log::warn!(target: "operation_log", "record_items({op_id}): seq {} has no own folder: {e}", item.seq);
                })
                .ok()
        }
        EntryType::File => None,
    };
    conn.execute(
        "INSERT INTO operation_items
            (op_id, seq, entry_type, row_role, source_dir_id, source_name, source_name_folded,
             dest_dir_id, dest_name, dest_name_folded, size, mtime, outcome, overwrote,
             dest_inode, dest_birth_ns, tags_before, tags_after, self_dir_id, attrs_before, attrs_after,
             source_mtime)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
        rusqlite::params![
            op_id,
            item.seq,
            item.entry_type.as_token(),
            item.row_role.as_token(),
            source_dir_id,
            item.source_name,
            fold_name(&item.source_name),
            dest_dir_id,
            item.dest_name,
            dest_name_folded,
            item.size,
            item.mtime,
            outcome.as_token(),
            item.overwrote as i64,
            item.dest_identity.map(|id| id.inode as i64),
            item.dest_identity.map(|id| id.birth_nanos),
            item.tags.as_ref().map(|tags| tags.before.as_slice()),
            item.tags.as_ref().map(|tags| tags.after.as_slice()),
            self_dir_id,
            item.attributes.map(|change| attributes_codec::encode(&change.before)),
            item.attributes.map(|change| attributes_codec::encode(&change.after)),
            item.source_mtime,
        ],
    )?;
    Ok(RowFacts {
        seq: item.seq,
        entry_type: item.entry_type,
        row_role: item.row_role,
        outcome,
        skip_reason: None,
        size: item.size,
        source_dir_id,
        source_name: item.source_name.clone(),
        dest,
        self_dir_id,
    })
}
