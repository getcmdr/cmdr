//! Taking back the rows a staged write recorded for a source it then left alone.
//!
//! A local move across filesystems copies into a staging folder and records each file where it
//! will LIVE; the move into place comes later, and a clash found there can still end in a Skip.
//! Those rows then name a destination that holds somebody else's file, so they're taken back,
//! with the tree summary they counted in, in ONE transaction (`DETAILS.md` § "A staged write
//! records where the file will LIVE").

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};

use crate::store::{OperationLogStoreError, find_dir};
use crate::tree::summary::{FACT_COLUMNS, RowFacts, map_facts};
use crate::types::RowRole;

use super::tree_summary::SummaryBatch;
use super::{JournalItem, OperationLogWriter, WriteMessage, writer_gone};
use crate::types::OperationId;
use std::sync::mpsc;

/// A source item a staged write's rows are named by: the item itself and everything under it.
/// What [`OperationLogWriter::retract_sources`] takes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceItem {
    pub(crate) volume_id: String,
    /// The parent directory path of the item, spelled as a row's `source_dir` is.
    pub(crate) dir: String,
    pub(crate) name: String,
}

impl SourceItem {
    /// `items` as a journal is handed them: folder and leaf name, all on `volume_id`.
    pub(crate) fn on_volume(volume_id: &str, items: Vec<(String, String)>) -> Vec<Self> {
        let item = |(dir, name)| Self {
            volume_id: volume_id.to_string(),
            dir,
            name,
        };
        items.into_iter().map(item).collect()
    }

    /// The path text the item's own folder spells: where its children's rows have their `source_dir`.
    fn path_text(&self) -> String {
        crate::store::join_leaf_text(&self.dir, &self.name)
    }
}

/// Source items keyed for one pass over an op's rows, so taking back a thousand costs what taking
/// back one does. An item given under another keeps the outer one's rows for the outer.
pub(crate) struct SourceItems<'a> {
    by_item: HashMap<(&'a str, &'a str, &'a str), usize>,
    by_folder: HashMap<(&'a str, String), usize>,
}

impl<'a> SourceItems<'a> {
    pub(crate) fn new(sources: &'a [SourceItem]) -> Self {
        let mut keyed = Self {
            by_item: HashMap::with_capacity(sources.len()),
            by_folder: HashMap::with_capacity(sources.len()),
        };
        for (at, source) in sources.iter().enumerate() {
            keyed.by_item.insert((&source.volume_id, &source.dir, &source.name), at);
            let folder = source.path_text().trim_end_matches('/').to_string();
            keyed.by_folder.insert((&source.volume_id, folder), at);
        }
        keyed
    }

    /// Which source `item`'s row belongs to: the source's own row, or one under it, by the spelling
    /// the rows carry (the DB side matches the same way, by interned folder).
    pub(crate) fn covering(&self, item: &JournalItem) -> Option<usize> {
        let volume = item.source_volume_id.as_str();
        if let Some(&at) = (self.by_item).get(&(volume, item.source_dir.as_str(), item.source_name.as_str())) {
            return Some(at);
        }
        let mut folder = item.source_dir.trim_end_matches('/');
        loop {
            if let Some(&at) = self.by_folder.get(&(volume, folder.to_string())) {
                return Some(at);
            }
            folder = &folder[..folder.rfind('/')?];
        }
    }
}

/// How many rows a retraction took back.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct RetractedRows {
    /// `rollback_unit` rows taken back.
    pub(crate) rollback_unit: u64,
    /// `search_only` rows taken back.
    pub(crate) search_only: u64,
    /// The rows of both roles, per source as given.
    pub(crate) per_source: Vec<u64>,
}

impl OperationLogWriter {
    /// Take back every row of `op_id` named by one of `sources` or by anything under it, in ONE
    /// transaction with the tree-summary change those rows made (a staged write recorded
    /// them where the file would live, and it never got there). Queued behind every row
    /// already sent, so it sees them. Blocks for the reply: `Err` means the rows may still
    /// be there, and the caller must not claim they aren't.
    pub(crate) fn retract_sources(
        &self,
        op_id: &OperationId,
        sources: Vec<SourceItem>,
    ) -> Result<RetractedRows, OperationLogStoreError> {
        let (tx, rx) = mpsc::channel();
        self.send(WriteMessage::RetractSources {
            op_id: op_id.clone(),
            sources,
            reply: tx,
        })?;
        rx.recv().map_err(writer_gone)?
    }
}

/// Delete every row of `op_id` that one of `sources` names, or something under it, and move the
/// summary by exactly those rows. Nothing named is a success: `Ok` with zero counts.
///
/// A row is under a source when its source folder is the item's own folder or any folder below
/// it (found by the interned folder tree, ❌ never by path text, so a case twin or a root's
/// spelling matches the way recording matched it), or when it names the item itself.
pub(super) fn apply_retract_sources(
    conn: &mut Connection,
    op_id: &OperationId,
    sources: &[SourceItem],
) -> Result<RetractedRows, OperationLogStoreError> {
    retract(conn, op_id, sources)
        .inspect_err(|e| log::warn!(target: "operation_log", "retract_sources({op_id}) failed: {e}"))
}

fn retract(
    conn: &mut Connection,
    op_id: &OperationId,
    sources: &[SourceItem],
) -> Result<RetractedRows, OperationLogStoreError> {
    let tx = conn.unchecked_transaction()?;
    let facts = rows_under(&tx, op_id, sources)?;
    let mut taken = RetractedRows {
        per_source: vec![0; sources.len()],
        ..RetractedRows::default()
    };
    if facts.is_empty() {
        return Ok(taken);
    }
    let mut summary = SummaryBatch::begin(&tx, op_id);
    {
        let mut delete = tx.prepare_cached("DELETE FROM operation_items WHERE op_id = ?1 AND seq = ?2")?;
        for (at, row) in &facts {
            delete.execute(rusqlite::params![op_id, row.seq])?;
            summary.add_removed(row);
            taken.per_source[*at] += 1;
            match row.row_role {
                RowRole::RollbackUnit => taken.rollback_unit += 1,
                RowRole::SearchOnly => taken.search_only += 1,
            }
        }
    }
    summary.finish(&tx, op_id);
    tx.commit()?;
    Ok(taken)
}

/// The rows of `op_id` under one of `sources`, each with that source's place in the list, in one
/// pass over the op's rows.
fn rows_under(
    conn: &Connection,
    op_id: &OperationId,
    sources: &[SourceItem],
) -> Result<Vec<(usize, RowFacts)>, OperationLogStoreError> {
    let mut by_item: HashMap<(i64, &str), usize> = HashMap::with_capacity(sources.len());
    // Each folder met, to the source it's in, if any: climbed from the op's own rows, ❌ never
    // walked down from the source, which holds every folder any operation ever recorded there.
    let mut by_folder: HashMap<i64, Option<usize>> = HashMap::new();
    for (at, source) in sources.iter().enumerate() {
        if let Some(parent) = find_dir(conn, &source.volume_id, &source.dir)? {
            by_item.insert((parent, &source.name), at);
        }
        if let Some(own) = find_dir(conn, &source.volume_id, &source.path_text())? {
            by_folder.insert(own, Some(at));
        }
    }
    let mut parent_of = conn.prepare_cached("SELECT parent_dir_id FROM dirs WHERE dir_id = ?1")?;
    let mut source_above = |dir: i64| -> Result<Option<usize>, OperationLogStoreError> {
        let mut climbed = Vec::new();
        let mut next = Some(dir);
        let mut found = None;
        while let Some(at) = next {
            if let Some(&known) = by_folder.get(&at) {
                found = known;
                break;
            }
            climbed.push(at);
            next = parent_of.query_row([at], |row| row.get(0)).optional()?.flatten();
        }
        by_folder.extend(climbed.into_iter().map(|dir| (dir, found)));
        Ok(found)
    };
    let sql = format!("SELECT {FACT_COLUMNS} FROM operation_items WHERE op_id = ?1 ORDER BY seq");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([op_id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let facts = map_facts(row)?;
        let own = by_item.get(&(facts.source_dir_id, facts.source_name.as_str())).copied();
        let covering = match own {
            Some(at) => Some(at),
            None => source_above(facts.source_dir_id)?,
        };
        if let Some(at) = covering {
            out.push((at, facts));
        }
    }
    Ok(out)
}

/// Delete the folder rows a retraction left empty (no files in them, no folder below them, no
/// DIR row of their own), walking up, and take each from its parent's `child_dirs`: what a
/// from-scratch aggregate of the surviving rows has no row for.
pub(super) fn prune_emptied_folders(
    conn: &Connection,
    op_id: &OperationId,
    placements: &[i64],
) -> Result<(), OperationLogStoreError> {
    for &start in placements {
        let mut current = Some(start);
        while let Some(dir_id) = current {
            let row: Option<(Option<i64>, i64, i64, Option<i64>)> = conn
                .prepare_cached(
                    "SELECT parent_dir_id, child_dirs, direct_files, self_seq
                     FROM operation_tree_dirs WHERE op_id = ?1 AND dir_id = ?2",
                )?
                .query_row(rusqlite::params![op_id, dir_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()?;
            let Some((parent, 0, 0, None)) = row else { break };
            conn.prepare_cached("DELETE FROM operation_tree_dirs WHERE op_id = ?1 AND dir_id = ?2")?
                .execute(rusqlite::params![op_id, dir_id])?;
            if let Some(parent) = parent {
                conn.prepare_cached(
                    "UPDATE operation_tree_dirs SET child_dirs = child_dirs - 1 WHERE op_id = ?1 AND dir_id = ?2",
                )?
                .execute(rusqlite::params![op_id, parent])?;
            }
            current = parent;
        }
    }
    Ok(())
}
