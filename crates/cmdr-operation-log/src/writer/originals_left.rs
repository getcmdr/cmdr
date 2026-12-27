//! The writer's half of a move that left originals standing though their copies landed: each one's row
//! gets the record an undo finishes by (`store/came_home.rs`; `DETAILS.md` § "A move that left both
//! files").

use std::collections::HashMap;
use std::sync::mpsc;

use cmdr_fs::volume::{NodeIdentity, VolumeId};
use rusqlite::Connection;

use super::{OperationLogWriter, WriteMessage, writer_gone};
use crate::store::{CameHome, FileLook, OperationLogStoreError, came_home, find_dir};
use crate::types::{EntryType, ItemOutcome, OperationId, RowRole};

/// Originals as their move read them, by where they stand: volume id, then folder, then name, spelled
/// as a row's source is.
pub(crate) type OriginalsLeft = HashMap<VolumeId, HashMap<String, HashMap<String, FileLook>>>;

impl OperationLogWriter {
    /// Notes each of `left` on the row of `op_id` it's the source of, as of `at`. Queued behind every
    /// row already sent, so send the last ones first. Blocks for the reply.
    pub(crate) fn record_originals_left(
        &self,
        op_id: &OperationId,
        left: OriginalsLeft,
        at: i64,
    ) -> Result<(), OperationLogStoreError> {
        let (tx, rx) = mpsc::channel();
        self.send(WriteMessage::RecordOriginalsLeft {
            op_id: op_id.clone(),
            left,
            at,
            reply: tx,
        })?;
        rx.recv().map_err(writer_gone)?
    }
}

impl OperationLogWriter {
    /// Counts `kept` more of what the move `op_id` did as copied and not moved, or fewer: their originals
    /// stay for want of a date, or went since. Doesn't wait for the write.
    pub(crate) fn count_originals_kept(&self, op_id: &OperationId, kept: i64) -> Result<(), OperationLogStoreError> {
        self.send(WriteMessage::CountOriginalsKept {
            op_id: op_id.clone(),
            kept,
        })
    }
}

pub(super) fn apply_kept(conn: &Connection, op_id: &OperationId, kept: i64) {
    let counted = conn.execute(
        "UPDATE operations SET originals_kept = MAX(COALESCE(originals_kept, 0) + ?2, 0) WHERE op_id = ?1",
        rusqlite::params![op_id, kept],
    );
    if let Err(e) = counted {
        log::warn!(target: "operation_log", "count_originals_kept({op_id}, {kept}) failed: {e}");
    }
}

/// The moved copy's side of each record is the row's own: what the move wrote down when it landed. The
/// outcome stays as it is, so the tree summary has nothing to hear.
pub(super) fn apply(
    conn: &mut Connection,
    op_id: &OperationId,
    left: &OriginalsLeft,
    at: i64,
) -> Result<(), OperationLogStoreError> {
    let mut by_folder = HashMap::new();
    for (volume_id, folders) in left {
        for (folder, names) in folders {
            if let Some(dir) = find_dir(conn, volume_id, folder)? {
                by_folder.insert(dir, names);
            }
        }
    }
    if by_folder.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    {
        let mut rows = tx.prepare(
            "SELECT seq, source_dir_id, source_name, size, mtime, dest_inode, dest_birth_ns FROM operation_items
             WHERE op_id = ?1 AND row_role = ?2 AND entry_type = ?3 AND outcome = ?4 AND dest_dir_id IS NOT NULL",
        )?;
        let mut note = tx.prepare("UPDATE operation_items SET came_home = ?3 WHERE op_id = ?1 AND seq = ?2")?;
        let mut rows = rows.query(rusqlite::params![
            op_id,
            RowRole::RollbackUnit.as_token(),
            EntryType::File.as_token(),
            ItemOutcome::Done.as_token(),
        ])?;
        while let Some(row) = rows.next()? {
            let (dir, name): (i64, String) = (row.get(1)?, row.get(2)?);
            let Some(home) = by_folder.get(&dir).and_then(|names| names.get(&name)) else {
                continue;
            };
            let unsigned = |value: Option<i64>| value.and_then(|value| u64::try_from(value).ok());
            let identity = match (row.get::<_, Option<i64>>(5)?, row.get(6)?) {
                (Some(inode), Some(birth_nanos)) => Some(NodeIdentity {
                    inode: inode as u64,
                    birth_nanos,
                }),
                _ => None,
            };
            let record = CameHome {
                home: *home,
                moved: FileLook {
                    size: unsigned(row.get(3)?),
                    modified_at: unsigned(row.get(4)?),
                    identity,
                },
                at,
            };
            note.execute(rusqlite::params![
                op_id,
                row.get::<_, i64>(0)?,
                came_home::encode(&record)
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}
