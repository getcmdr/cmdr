//! The two bounded steps a SLICED subtree aggregate is made of, for a subtree too
//! big to recompute in one writer message (#1499: 237,830 directories held a
//! Windows writer for 42 s). The writer drives them between messages
//! (`writer/pending_rollups/subtree_jobs.rs`); this file owns only the math and
//! its SQL.
//!
//! - [`read_child_dirs`]: one level of the subtree's directory tree, for a batch
//!   of parents. The job lists the tree breadth-first, a batch per step.
//! - [`recompute_dirs`]: a batch of directories, deepest first, each from the
//!   COMMITTED rows: its direct children's sums from `entries`, its child
//!   directories' totals from this batch or, failing that, from `dir_stats`.
//!
//! **Every value is absolute and read fresh**, which is what lets the writer run
//! live messages between two steps: a change that lands between them is either
//! already in the committed rows a later step reads, or applied as a delta on top
//! of a row an earlier step finished, the same argument the roll-up drain rests on
//! (`writer/DETAILS.md` § "Why deferring is race-free"). A directory that no longer
//! exists is skipped, never resurrected as a zeroed row.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::{ChildrenStatsMap, compute_bottom_up, write_changed_rows};
use crate::indexing::store::{DirStatsById, IndexStore, IndexStoreError};

/// Most ids one `IN (…)` list carries: under SQLite's oldest parameter ceiling (999).
const IN_LIST: usize = 900;

fn placeholders(n: usize) -> String {
    (1..=n).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ")
}

fn as_params(ids: &[i64]) -> Vec<&dyn rusqlite::types::ToSql> {
    ids.iter().map(|id| id as &dyn rusqlite::types::ToSql).collect()
}

/// Whether the directory tree under `root_id` (the root included) holds more than
/// `limit` directories. Stops reading at `limit + 1`, so asking costs at most that
/// many index steps whatever the subtree's size.
pub fn subtree_has_more_dirs_than(conn: &Connection, root_id: i64, limit: usize) -> Result<bool, IndexStoreError> {
    let count: i64 = conn.query_row(
        "WITH RECURSIVE d(id) AS (
            SELECT ?1
            UNION ALL
            SELECT e.id FROM entries e JOIN d ON e.parent_id = d.id WHERE e.is_directory = 1
            LIMIT ?2
        )
        SELECT COUNT(*) FROM d",
        rusqlite::params![root_id, limit as i64 + 1],
        |row| row.get(0),
    )?;
    Ok(count as usize > limit)
}

/// The child directories of `parents`, as `(parent, child)` pairs, read through
/// `idx_child_dirs`.
pub fn read_child_dirs(conn: &Connection, parents: &[i64]) -> Result<Vec<(i64, i64)>, IndexStoreError> {
    let mut out = Vec::new();
    for chunk in parents.chunks(IN_LIST) {
        let sql = format!(
            "SELECT parent_id, id FROM entries WHERE parent_id IN ({}) AND is_directory = 1",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(&*as_params(chunk), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}

/// What one [`recompute_dirs`] step learned.
#[derive(Debug, Default)]
pub struct Recomputed {
    /// Each recomputed directory's parent as the committed rows have it now, so the
    /// job can tell a directory something moved since it was listed.
    pub parents: Vec<(i64, i64)>,
    /// How many `dir_stats` rows changed.
    pub rows_written: u64,
}

/// Recompute `ids`, deepest first, from the committed rows, and write the rows that
/// changed.
///
/// Each directory's totals are its direct children's sums plus each child
/// directory's totals: from this step when the child came earlier in `ids`, else
/// from its stored `dir_stats` row (an earlier step's, or a live directory's). A
/// child with no row counts as nothing and drags `min_subtree_epoch` to `0`, the
/// same honest under-count `repair_dir_stats_upward` gives. An id that's no longer
/// a directory in `entries` is skipped.
pub fn recompute_dirs(conn: &Connection, ids: &[i64]) -> Result<Recomputed, IndexStoreError> {
    let mut alive: Vec<i64> = Vec::with_capacity(ids.len());
    let mut parents: Vec<(i64, i64)> = Vec::with_capacity(ids.len());
    let mut listed_epochs: HashMap<i64, u64> = HashMap::with_capacity(ids.len());
    {
        let mut found: HashMap<i64, (i64, u64)> = HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(IN_LIST) {
            let sql = format!(
                "SELECT id, parent_id, listed_epoch FROM entries WHERE id IN ({}) AND is_directory = 1",
                placeholders(chunk.len())
            );
            let mut stmt = conn.prepare_cached(&sql)?;
            let rows = stmt.query_map(&*as_params(chunk), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, u64>(2)?))
            })?;
            for row in rows {
                let (id, parent, epoch) = row?;
                found.insert(id, (parent, epoch));
            }
        }
        // Keep the caller's order: it's the deepest-first order the compute needs.
        for &id in ids {
            if let Some(&(parent, epoch)) = found.get(&id) {
                alive.push(id);
                parents.push((id, parent));
                listed_epochs.insert(id, epoch);
            }
        }
    }
    if alive.is_empty() {
        return Ok(Recomputed::default());
    }

    let mut direct_stats: ChildrenStatsMap = HashMap::with_capacity(alive.len());
    for chunk in alive.chunks(IN_LIST) {
        let sql = format!(
            "SELECT parent_id,
                    COALESCE(SUM(CASE WHEN is_directory = 0 THEN logical_size ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN is_directory = 0 THEN physical_size ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN is_directory = 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN is_directory = 1 THEN 1 ELSE 0 END), 0),
                    COALESCE(MAX(is_symlink), 0)
             FROM entries WHERE parent_id IN ({}) GROUP BY parent_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(&*as_params(chunk), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, u64>(2)?,
                row.get::<_, u64>(3)?,
                row.get::<_, u64>(4)?,
                row.get::<_, i32>(5)? != 0,
            ))
        })?;
        for row in rows {
            let (parent, logical, physical, files, dirs, symlinks) = row?;
            direct_stats.insert(parent, (logical, physical, files, dirs, symlinks));
        }
    }

    let mut child_dirs: HashMap<i64, Vec<i64>> = HashMap::new();
    for (parent, child) in read_child_dirs(conn, &alive)? {
        child_dirs.entry(parent).or_default().push(child);
    }

    // Child directories this step doesn't compute: their stored rows, read fresh.
    let in_step: HashSet<i64> = alive.iter().copied().collect();
    let outside: Vec<i64> = child_dirs
        .values()
        .flatten()
        .copied()
        .filter(|child| !in_step.contains(child))
        .collect();
    let mut stored: HashMap<i64, DirStatsById> = HashMap::with_capacity(outside.len());
    for chunk in outside.chunks(IN_LIST) {
        for row in IndexStore::get_dir_stats_batch_by_ids(conn, chunk)?
            .into_iter()
            .flatten()
        {
            stored.insert(row.entry_id, row);
        }
    }

    let computed = compute_bottom_up(
        &alive,
        &direct_stats,
        &child_dirs,
        &listed_epochs,
        Some(&stored),
        |_| {},
    );
    let rows: Vec<DirStatsById> = alive.iter().filter_map(|id| computed.get(id).cloned()).collect();
    let rows_written = write_changed_rows(conn, &rows)?;
    Ok(Recomputed { parents, rows_written })
}
