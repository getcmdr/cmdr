//! The child index: every row position, sorted by its row's `parent_id`, so a folder's
//! children sit side by side and a scoped search walks down from its roots instead of
//! scanning the arena.
//!
//! Four bytes a row (~32 MB on 8 M rows), built when the arena is made and kept in
//! step by [`SearchIndex::append_created`], the arena's only other mutation. It lives
//! and drops with the arena. Why and what it buys: the crate's `DETAILS.md` § "Scan
//! cost".

use std::collections::HashSet;

use rayon::prelude::*;

use super::{ARENA_ROOT_ID, SearchEntry, SearchIndex};

/// Row positions sorted by `parent_id`: a folder's children are one run. The order
/// within a run doesn't matter, since the seek sorts what it found back into arena
/// order.
///
/// The key isn't stored (it would triple the size); each comparison reads it off the
/// row. ❌ Don't key it by parent POSITION: finding that is a binary search per row.
#[derive(Debug, Default)]
pub(super) struct ChildIndex {
    by_parent: Vec<u32>,
}

impl ChildIndex {
    /// The index over `entries`, with room for `spare` appended rows.
    pub(super) fn build(entries: &[SearchEntry], spare: usize) -> Self {
        assert!(
            u32::try_from(entries.len() + spare).is_ok(),
            "row positions are u32 (like name offsets), so an arena holds under 4 G rows"
        );
        let mut by_parent: Vec<u32> = Vec::with_capacity(entries.len() + spare);
        by_parent.extend(0..entries.len() as u32);
        by_parent.par_sort_unstable_by_key(|&pos| entries[pos as usize].parent_id);
        Self { by_parent }
    }

    /// A copy with room for `capacity` rows, for an arena copied to grow.
    pub(super) fn copy_with_capacity(&self, capacity: usize) -> Self {
        let mut by_parent = Vec::with_capacity(capacity.max(self.by_parent.len()));
        by_parent.extend_from_slice(&self.by_parent);
        Self { by_parent }
    }

    /// Bring the index in step with rows appended to `entries` from position `from` on.
    ///
    /// The new rows are few (a catch-up's worth), so each one binary-searches its place
    /// and the runs between move with one `copy_within` apiece: no key is read for the
    /// rows already indexed, which a plain merge would read all of, at random.
    pub(super) fn insert_appended(&mut self, entries: &[SearchEntry], from: usize) {
        let mut new: Vec<u32> = (from as u32..entries.len() as u32).collect();
        if new.is_empty() {
            return;
        }
        new.sort_unstable_by_key(|&pos| entries[pos as usize].parent_id);
        // Where each new row goes among the old ones: past every old row with a parent id
        // at or below its own.
        let old_len = self.by_parent.len();
        let slots: Vec<usize> = new
            .iter()
            .map(|&pos| {
                let parent = entries[pos as usize].parent_id;
                self.by_parent
                    .partition_point(|&old| entries[old as usize].parent_id <= parent)
            })
            .collect();
        self.by_parent.resize(old_len + new.len(), 0);
        // Back to front, so every old run moves once and into space already vacated.
        let mut old_end = old_len;
        for (k, (&pos, &slot)) in new.iter().zip(&slots).enumerate().rev() {
            let shift = k + 1;
            self.by_parent.copy_within(slot..old_end, slot + shift);
            self.by_parent[slot + k] = pos;
            old_end = slot;
        }
    }

    /// The bytes it holds, capacity included.
    pub(super) fn heap_bytes(&self) -> usize {
        self.by_parent.capacity() * size_of::<u32>()
    }

    /// The row positions of every entry the scope `roots` covers, in arena order.
    ///
    /// Answers exactly what the upward walk answers, row by row: an entry is in scope
    /// when its own id is a root, or when its id isn't the root sentinel or `0` and its
    /// parent is in scope by the same rule (a parent the arena lacks only when it's a
    /// root itself). So the walk down starts from the roots (held or not), takes every
    /// child whose id isn't terminal, and never descends into a terminal id. A child
    /// that is itself a root is left to its own walk, so nested roots don't count a row
    /// twice; and since a row has one parent, nothing else can reach a row twice, cycle
    /// or not.
    pub(super) fn subtree_rows(&self, index: &SearchIndex, roots: &HashSet<i64>) -> Vec<usize> {
        let mut root_ids: Vec<i64> = roots.iter().copied().collect();
        root_ids.sort_unstable();
        let mut rows: Vec<usize> = root_ids.iter().filter_map(|&id| index.index_of_id(id)).collect();
        let mut level = root_ids.clone();
        while !level.is_empty() {
            let (found, next) = if level.len() < PARALLEL_LEVEL {
                self.children_of(&index.entries, &level, &root_ids)
            } else {
                // A wide level splits across the workers; each piece finds its own start.
                let pieces: Vec<(Vec<usize>, Vec<i64>)> = level
                    .par_chunks(PARALLEL_LEVEL)
                    .map(|piece| self.children_of(&index.entries, piece, &root_ids))
                    .collect();
                let (mut found, mut next) = (Vec::new(), Vec::new());
                for (piece_rows, piece_next) in pieces {
                    found.extend(piece_rows);
                    next.extend(piece_next);
                }
                (found, next)
            };
            rows.extend(found);
            level = next;
            level.par_sort_unstable();
        }
        rows.par_sort_unstable();
        rows
    }

    /// The row positions of everything directly in `parent`, ascending.
    pub(super) fn children(&self, index: &SearchIndex, parent: i64) -> Vec<usize> {
        let parent_of = |pos: &u32| index.entries[*pos as usize].parent_id;
        let start = self.by_parent.partition_point(|pos| parent_of(pos) < parent);
        let mut rows: Vec<usize> = self.by_parent[start..]
            .iter()
            .take_while(|pos| parent_of(pos) == parent)
            .map(|&pos| pos as usize)
            // The root row names no parent of its own (`0`), and must never read as its own child.
            .filter(|&pos| index.entries[pos].id != ARENA_ROOT_ID)
            .collect();
        rows.sort_unstable();
        rows
    }

    /// The children of `parents` (ascending): their row positions, and their ids, which
    /// make the next level. Skips a child whose id is terminal or is itself a root
    /// (`root_ids`, ascending), per [`Self::subtree_rows`].
    fn children_of(&self, entries: &[SearchEntry], parents: &[i64], root_ids: &[i64]) -> (Vec<usize>, Vec<i64>) {
        let parent_of = |k: usize| entries[self.by_parent[k] as usize].parent_id;
        let len = self.by_parent.len();
        let (mut rows, mut ids) = (Vec::new(), Vec::new());
        // The parents ascend, so each one's run starts at or past the last one's end:
        // gallop from there rather than binary-searching the whole index again.
        let mut cursor = 0;
        for &parent in parents {
            let start = gallop(cursor, len, |k| parent_of(k) < parent);
            let end = gallop(start, len, |k| parent_of(k) == parent);
            for &pos in &self.by_parent[start..end] {
                let id = entries[pos as usize].id;
                if id == ARENA_ROOT_ID || id == 0 || root_ids.binary_search(&id).is_ok() {
                    continue;
                }
                rows.push(pos as usize);
                ids.push(id);
            }
            cursor = end;
        }
        (rows, ids)
    }
}

/// Parents per piece when a level of the seek splits across the workers: below it, the
/// level is walked on the calling thread, which is every level of a small scope.
const PARALLEL_LEVEL: usize = 4_096;

/// The first `k` in `from..len` where `before(k)` is false, given it's true for a
/// prefix of that range and false after: an exponential search from `from`, so a
/// short hop costs a few probes and a long one a binary search's worth.
fn gallop(from: usize, len: usize, before: impl Fn(usize) -> bool) -> usize {
    if from >= len || !before(from) {
        return from;
    }
    // `before(lo)` holds; widen until `hi` is past the boundary or the end.
    let (mut lo, mut step) = (from, 1);
    let mut hi = loop {
        let probe = lo + step;
        if probe >= len {
            break len;
        }
        if !before(probe) {
            break probe;
        }
        lo = probe;
        step *= 2;
    };
    // Boundary in (lo, hi]: `before(lo)` is true, `before(hi)` false or `hi == len`.
    lo += 1;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if before(mid) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallop_finds_the_boundary_from_every_start() {
        let values = [1, 1, 2, 3, 3, 3, 5, 8, 8, 13];
        for from in 0..=values.len() {
            for threshold in 0..15 {
                let expected = (from..values.len())
                    .find(|&k| values[k] >= threshold)
                    .unwrap_or(values.len().max(from));
                assert_eq!(
                    gallop(from, values.len(), |k| values[k] < threshold),
                    expected,
                    "from {from}, threshold {threshold}"
                );
            }
        }
    }
}
