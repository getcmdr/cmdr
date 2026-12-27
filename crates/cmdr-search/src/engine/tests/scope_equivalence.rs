//! A scoped search answers exactly what the whole-volume search answers, filtered to
//! the scope's paths afterward: same rows, same order, same total, same hidden count.
//! Pins the subtree seek (`SearchIndex::subtree_rows`, walking the child index down
//! from the roots) to the plain upward ancestor walk it replaced, on a tree whose
//! sibling folders share name prefixes (`/a/b` beside `/a/bc` and `/a/b c`) and whose
//! ids don't follow the tree (a moved folder keeps a low id under a parent created
//! later), and across what the arena goes through: catch-up appends (in place and
//! copied) and deleted rows (an id gap, a folder gone from under its files).

use super::*;
use crate::arena::FixtureRow;
use crate::types::PatternType;

/// Sibling names that share prefixes, so a path-prefix slip (`/a/b` matching
/// `/a/bc`) shows, plus a name the default system tier excludes.
const NAMES: [&str; 7] = ["b", "bc", "b c", "b.d", "node_modules", "B", "bb"];

/// One owned fixture row, before it's borrowed into a [`FixtureRow`].
type OwnedRow = (i64, i64, String, bool, Option<u64>, Option<u64>);

/// A deterministic tree of ~3,000 rows: folders four levels deep, files in every
/// folder, and a few folders re-parented under a folder with a higher id.
fn prefix_tree() -> (SearchIndex, Vec<i64>) {
    let mut rows: Vec<OwnedRow> = vec![(1, 0, String::new(), true, None, None)];
    let mut next_id = 2;
    let mut level = vec![1_i64];
    let mut folders = Vec::new();
    for depth in 0..4 {
        let mut next_level = Vec::new();
        for (p, &parent) in level.iter().enumerate() {
            let fanout = if depth == 0 { 3 } else { 2 + (p + depth) % 4 };
            for k in 0..fanout.min(NAMES.len()) {
                let name = if depth == 0 {
                    ["a", "ab", "a b"][k].to_string()
                } else {
                    NAMES[(k + p) % NAMES.len()].to_string()
                };
                // Unique per parent: NAMES rotates from a per-parent offset.
                rows.push((next_id, parent, name, true, None, Some(1_000 + next_id as u64)));
                folders.push(next_id);
                next_level.push(next_id);
                next_id += 1;
            }
        }
        level = next_level;
    }
    for (n, &folder) in folders.iter().enumerate() {
        for f in 0..(1 + n % 3) {
            let id = next_id;
            next_id += 1;
            let size = (id as u64 * 7_919) % 100_000;
            rows.push((
                id,
                folder,
                format!("file-{f}.txt"),
                false,
                Some(size),
                Some(5_000 + (id as u64 * 31) % 997),
            ));
        }
    }
    // Moved folders: a low-id folder now lives under one created after it.
    for (moved, new_parent) in [
        (folders[5], folders[folders.len() - 1]),
        (folders[9], folders[folders.len() - 7]),
    ] {
        let row = rows.iter_mut().find(|row| row.0 == moved).expect("folder row");
        row.1 = new_parent;
        row.2 = "moved".to_string();
    }
    let fixture: Vec<FixtureRow<'_>> = rows
        .iter()
        .map(|(id, parent, name, dir, size, modified)| (*id, *parent, name.as_str(), *dir, *size, *modified))
        .collect();
    (arena_of(&fixture, 1), folders)
}

fn query(sort_by: Option<SearchSort>, exclude_system_dirs: bool, limit: u32) -> SearchQuery {
    SearchQuery {
        name_pattern: Some("*".to_string()),
        pattern_type: PatternType::Glob,
        min_size: None,
        max_size: None,
        modified_after: None,
        modified_before: None,
        is_directory: None,
        include_paths: None,
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit,
        case_sensitive: Some(true),
        exclude_system_dirs: Some(exclude_system_dirs),
        sort_by,
    }
}

fn is_under(path: &str, roots: &[String]) -> bool {
    roots.iter().any(|root| {
        root == "/"
            || path == root
            || path
                .strip_prefix(root.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Every row the whole-volume search returns for `q`, unlimited.
fn whole(index: &SearchIndex, q: &SearchQuery) -> Vec<SearchResultEntry> {
    search(
        index,
        &SearchQuery {
            limit: u32::MAX,
            ..q.clone()
        },
        &ImportanceWeights::empty(),
    )
    .expect("whole search")
    .entries
}

/// The whole-volume answer cut to `roots`: its rows under them, then the first `limit`.
fn filtered_full(all: &[SearchResultEntry], limit: u32, roots: &[String]) -> (Vec<SearchResultEntry>, u32) {
    let inside: Vec<SearchResultEntry> = all
        .iter()
        .filter(|&entry| is_under(&entry.path, roots))
        .cloned()
        .collect();
    let total = inside.len() as u32;
    (inside.into_iter().take(limit as usize).collect(), total)
}

#[test]
fn a_scoped_search_matches_the_filtered_whole_volume_search() {
    let (index, folders) = prefix_tree();
    // Every folder alone, plus pairs (nested: a folder and its child; siblings), a
    // spread of three, and the root sentinel.
    let mut scopes: Vec<Vec<i64>> = folders.iter().map(|&f| vec![f]).collect();
    for pair in folders.windows(2).step_by(3) {
        scopes.push(pair.to_vec());
    }
    scopes.push(vec![folders[0], folders[3], folders[40]]);
    scopes.push(vec![ARENA_ROOT_ID]);

    let mut checked = 0;
    for exclude_system_dirs in [false, true] {
        for sort_by in [None, Some(SearchSort::Size)] {
            for limit in [5, 10_000] {
                let q = query(sort_by, exclude_system_dirs, limit);
                let all = whole(&index, &q);
                let all_unexcluded = whole(&index, &query(sort_by, false, limit));
                for ids in &scopes {
                    let roots: Vec<String> = ids.iter().map(|&id| reconstruct_path_from_index(&index, id)).collect();
                    let scoped = search(
                        &index,
                        &SearchQuery {
                            include_path_ids: Some(ids.clone()),
                            ..q.clone()
                        },
                        &ImportanceWeights::empty(),
                    )
                    .expect("scoped search");
                    let (expected, total) = filtered_full(&all, limit, &roots);
                    assert_eq!(
                        format!("{:?}", scoped.entries),
                        format!("{expected:?}"),
                        "rows for scope {roots:?}, {sort_by:?}, excludes {exclude_system_dirs}"
                    );
                    assert_eq!(scoped.total_count, total, "total for scope {roots:?}");
                    // Hidden = what the excludes took out of this scope's matches.
                    let (_, unexcluded) = filtered_full(&all_unexcluded, limit, &roots);
                    assert_eq!(
                        scoped.hidden_by_excludes,
                        unexcluded - total,
                        "hidden for scope {roots:?}"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 500, "the sweep ran short: {checked}");
}

/// The include check as the upward walk: from the entry, one binary search per
/// ancestor, until a root or the top. The reference the seek must agree with on every row.
fn walked_inside(ids: &HashSet<i64>, index: &SearchIndex, entry_idx: usize) -> bool {
    let mut current_id = index.id(entry_idx);
    loop {
        if ids.contains(&current_id) {
            return true;
        }
        if current_id == ARENA_ROOT_ID || current_id == 0 {
            return false;
        }
        match index.index_of_id(current_id) {
            Some(idx) => current_id = index.parent_id(idx),
            None => return false,
        }
    }
}

/// Every row of `index` as an owned fixture row.
fn rows_of(index: &SearchIndex) -> Vec<OwnedRow> {
    (0..index.len())
        .map(|i| {
            (
                index.id(i),
                index.parent_id(i),
                index.name(i).to_string(),
                index.is_directory(i),
                index.size(i),
                index.modified_at(i),
            )
        })
        .collect()
}

fn arena_from(rows: &[OwnedRow]) -> SearchIndex {
    let fixture: Vec<FixtureRow<'_>> = rows
        .iter()
        .map(|(id, parent, name, dir, size, modified)| (*id, *parent, name.as_str(), *dir, *size, *modified))
        .collect();
    arena_of(&fixture, 1)
}

/// The seek's rows for `ids` are exactly the rows the upward walk keeps.
fn assert_seek_matches_walk(index: &SearchIndex, ids: &[i64]) {
    let set: HashSet<i64> = ids.iter().copied().collect();
    let walked: Vec<usize> = (0..index.len()).filter(|&i| walked_inside(&set, index, i)).collect();
    assert_eq!(index.subtree_rows(&set), walked, "rows under {ids:?}");
}

/// The prefix tree plus the ground a path can't describe: orphans (a parent the arena
/// doesn't hold) and a row under `0`.
fn tree_with_edges() -> (Vec<OwnedRow>, Vec<i64>, i64) {
    let (tree, folders) = prefix_tree();
    let mut rows = rows_of(&tree);
    let last = rows.last().expect("rows").0;
    let row = |id: i64, parent: i64, name: &str, dir: bool| (id, parent, name.to_string(), dir, Some(1), Some(1));
    // An orphaned folder (parent 900,000 isn't here) with a file, and a row under `0`.
    rows.push(row(last + 1, 900_000, "orphan", true));
    rows.push(row(last + 2, last + 1, "lost.txt", false));
    rows.push(row(last + 3, 0, "beside-root", true));
    rows.push(row(last + 4, last + 3, "under-zero.txt", false));
    (rows, folders, last)
}

fn edge_scopes(folders: &[i64], last: i64) -> Vec<Vec<i64>> {
    vec![
        vec![folders[0]],
        vec![folders[2], folders[30]],
        vec![folders[1], folders[folders.len() - 1]],
        vec![folders[0], folders[3], folders[4]],
        vec![900_000],
        vec![last + 1],
        vec![ARENA_ROOT_ID],
        vec![0],
        vec![0, folders[4]],
        vec![ARENA_ROOT_ID, folders[7]],
        vec![],
    ]
}

/// The ground a path can't describe: orphans, an include root the arena doesn't hold,
/// the root sentinel, `0` above it, and nested roots. Every row.
#[test]
fn the_subtree_seek_agrees_with_the_ancestor_walk_on_every_row() {
    let (rows, folders, last) = tree_with_edges();
    let index = arena_from(&rows);
    for ids in edge_scopes(&folders, last) {
        assert_seek_matches_walk(&index, &ids);
    }
    // Every folder alone, too.
    for &folder in &folders {
        assert_seek_matches_walk(&index, &[folder]);
    }
}

/// Deleted rows: the index never reuses an id, so a delete leaves a gap, and a folder
/// deleted before its files were read (or between the load's ranges) leaves them
/// orphaned. The seek keeps exactly what the walk keeps.
#[test]
fn the_subtree_seek_agrees_with_the_walk_after_deletes() {
    let (mut rows, folders, last) = tree_with_edges();
    let gone: HashSet<i64> = [folders[1], folders[6], folders[20], folders[folders.len() - 2]]
        .into_iter()
        .chain((0..rows.len() as i64).filter(|id| id % 17 == 0).map(|id| id + 1_000))
        .collect();
    rows.retain(|row| !gone.contains(&row.0));
    let index = arena_from(&rows);
    for ids in edge_scopes(&folders, last) {
        assert_seek_matches_walk(&index, &ids);
    }
    for &folder in &folders {
        assert_seek_matches_walk(&index, &[folder]);
    }
}

/// Catch-up appends: rows created after the load land under old folders, under new
/// folders, and under folders the batch itself creates, in two batches, both in place
/// (the arena is owned and has room) and through a copy (someone else holds it). The
/// grown arena answers what an arena loaded from all the rows at once answers.
#[test]
fn the_subtree_seek_holds_across_catch_up_appends() {
    use std::sync::Arc;

    let (rows, folders, last) = tree_with_edges();
    let mut next_id = last + 100;
    let mut batch = |parents: &[i64]| {
        let mut created = Vec::new();
        for (n, &parent) in parents.iter().enumerate() {
            let folder = next_id;
            created.push((folder, parent, format!("new-{n}"), true, None, Some(9)));
            created.push((folder + 1, folder, "inner.txt".to_string(), false, Some(3), Some(9)));
            created.push((folder + 2, parent, format!("new-{n}.txt"), false, Some(4), Some(9)));
            next_id += 3;
        }
        created
    };
    let first = batch(&[folders[0], folders[2], folders[30], ARENA_ROOT_ID, last + 1]);
    let second_parents = [first[0].0, folders[0], folders[folders.len() - 1], 900_000];
    let second = batch(&second_parents);
    let builder_of = |rows: &[OwnedRow]| {
        let mut builder = ArenaBuilder::new();
        for (id, parent, name, dir, size, modified) in rows {
            builder.push(*id, *parent, name, *dir, *size, *modified);
        }
        builder
    };

    for shared in [false, true] {
        let mut index = Arc::new(arena_from(&rows));
        let held = shared.then(|| Arc::clone(&index));
        let before = index.rows_address();
        assert_eq!(SearchIndex::append_created(&mut index, builder_of(&first)), first.len());
        assert_eq!(
            index.rows_address() == before,
            !shared,
            "in place only when nobody else holds it"
        );
        assert_eq!(
            SearchIndex::append_created(&mut index, builder_of(&second)),
            second.len()
        );
        drop(held);

        let all: Vec<OwnedRow> = rows.iter().chain(&first).chain(&second).cloned().collect();
        let fresh = arena_from(&all);
        let mut scopes = edge_scopes(&folders, last);
        scopes.push(vec![first[0].0]);
        scopes.push(vec![first[0].0, folders[0]]);
        for ids in &scopes {
            assert_seek_matches_walk(&index, ids);
            let set: HashSet<i64> = ids.iter().copied().collect();
            assert_eq!(
                index.subtree_rows(&set),
                fresh.subtree_rows(&set),
                "{ids:?}, shared {shared}"
            );
        }
    }
}

/// Two folders each other's parent can't come out of the index, but the seek mustn't
/// hang if they ever did: rooted on the loop, it ends with both rows once. (The upward
/// walk never ends there, so it can't be the reference.)
#[test]
fn the_subtree_seek_ends_on_a_parent_cycle() {
    let index = arena_from(&[
        (1, 0, String::new(), true, None, None),
        (2, 3, "loop-a".to_string(), true, None, None),
        (3, 2, "loop-b".to_string(), true, None, None),
        (4, 3, "inside.txt".to_string(), false, Some(1), None),
    ]);
    for root in [2, 3] {
        let rows: Vec<i64> = index
            .subtree_rows(&HashSet::from([root]))
            .into_iter()
            .map(|i| index.id(i))
            .collect();
        assert_eq!(rows, vec![2, 3, 4], "rooted at {root}");
    }
}
