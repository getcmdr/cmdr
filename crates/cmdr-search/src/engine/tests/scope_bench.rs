//! What a folder-scoped search costs against the whole arena, on a synthetic
//! 8 M-row one (`testing::build_synthetic_index`): the card's "largest files under
//! this folder" query (files, size-sorted, eight rows), scoped to the whole volume,
//! a huge top-level folder (~2.4 M files), a medium one (tens of thousands), and a
//! deep one (six files). Also times finishing the arena (`ArenaBuilder::finish`), the
//! load's in-memory step.
//!
//! `cargo test --release -p cmdr-search --lib bench_scoped_search -- --ignored --nocapture` (nextest's
//! 8 s cap stops it: it builds two 8 M-row arenas and finishes each three more times).

use std::time::Duration;

use super::*;
use crate::arena::{ARENA_ROOT_ID, ArenaBuilder};
use crate::testing::build_synthetic_index;
use crate::types::PatternType;

/// The same tree shape as `build_synthetic_index` (fanout six, ~1/8 folders), but
/// each folder's files take consecutive ids, the way a scan writes a listing.
/// `build_synthetic_index` deals files round-robin over every folder instead, so a
/// scan chunk there almost never sees one parent twice: the include memo's worst case.
fn clustered_index(n: usize) -> SearchIndex {
    let mut arena = ArenaBuilder::with_capacity(n + 1, n * 20);
    arena.push(ARENA_ROOT_ID, 0, "", true, None, None);
    let mut dirs: Vec<i64> = Vec::new();
    let mut level = vec![ARENA_ROOT_ID];
    let mut next_id = ARENA_ROOT_ID + 1;
    while dirs.len() < n / 8 {
        let mut next_level = Vec::new();
        for &parent in &level {
            for k in 0..6 {
                if dirs.len() >= n / 8 {
                    break;
                }
                arena.push(next_id, parent, &format!("dir-{k}-{next_id}"), true, None, Some(1));
                dirs.push(next_id);
                next_level.push(next_id);
                next_id += 1;
            }
        }
        level = next_level;
    }
    let per_dir = (n - arena.len()).div_ceil(dirs.len());
    for &dir in &dirs {
        for f in 0..per_dir {
            if arena.len() >= n {
                break;
            }
            let size = (next_id as u64 * 7_919) % 50_000_000;
            arena.push(next_id, dir, &format!("file-{f}.txt"), false, Some(size), Some(1));
            next_id += 1;
        }
    }
    arena.finish(1)
}

fn largest_files(limit: u32) -> SearchQuery {
    SearchQuery {
        name_pattern: None,
        pattern_type: PatternType::Glob,
        min_size: None,
        max_size: None,
        modified_after: None,
        modified_before: None,
        is_directory: Some(false),
        include_paths: None,
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit,
        case_sensitive: None,
        exclude_system_dirs: Some(false),
        sort_by: Some(SearchSort::Size),
    }
}

#[test]
#[ignore = "benchmark; run in release"]
#[allow(
    clippy::print_stderr,
    reason = "an ignored measurement harness prints its table for `--no-capture`"
)]
fn bench_scoped_search() {
    let rows: usize = std::env::var("CMDR_SCOPE_BENCH_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8_000_000);
    let weights = ImportanceWeights::empty();
    let ctx = SearchContext::for_test(&weights);
    for (shape, index) in [
        ("round-robin files", build_synthetic_index(rows)),
        ("clustered files", clustered_index(rows)),
    ] {
        bench_one(shape, &index, &ctx);
    }
}

#[allow(
    clippy::print_stderr,
    reason = "an ignored measurement harness prints its table for `--no-capture`"
)]
fn bench_one(shape: &str, index: &SearchIndex, ctx: &SearchContext<'_>) {
    // Id 2 is the first top-level folder; the last folder pushed sits at the deepest level.
    let deep = (0..index.len())
        .filter(|&i| index.is_directory(i))
        .map(|i| index.id(i))
        .next_back()
        .expect("a folder");
    let query = largest_files(8);
    let medium = medium_folder(index, ctx);
    eprintln!("\n  {shape}, {} rows, best and median of 7", index.len());
    eprintln!("  finishing the arena  {:>9.2?}", finish_time(index));
    for (label, scope) in [
        ("whole volume", ResolvedScope::Whole),
        ("huge folder", ResolvedScope::Ids(vec![2])),
        ("medium folder", ResolvedScope::Ids(vec![medium])),
        ("deep folder", ResolvedScope::Ids(vec![deep])),
    ] {
        let mut runs: Vec<Duration> = Vec::new();
        let mut total = 0;
        for _ in 0..7 {
            let started = cmdr_fs::rt::now();
            total = search_ranked(index, &query, &scope, ctx, "", None)
                .expect("search")
                .total_count;
            runs.push(cmdr_fs::rt::since(started));
        }
        runs.sort_unstable();
        eprintln!(
            "  {label:<18} {total:>10} files  min {:>9.2?}  median {:>9.2?}",
            runs[0], runs[3]
        );
    }
}

/// A folder holding tens of thousands of files: down from the first top-level folder,
/// through each one's first subfolder, until the files under it number under 150,000.
fn medium_folder(index: &SearchIndex, ctx: &SearchContext<'_>) -> i64 {
    let count = |id: i64| {
        let query = SearchQuery {
            count_only: true,
            skip_index: false,
            ..largest_files(8)
        };
        search_ranked(index, &query, &ResolvedScope::Ids(vec![id]), ctx, "", None)
            .expect("count")
            .total_count
    };
    let mut folder = 2;
    while count(folder) > 150_000 {
        folder = (0..index.len())
            .find(|&i| index.parent_id(i) == folder && index.is_directory(i))
            .map(|i| index.id(i))
            .expect("a subfolder");
    }
    folder
}

/// The best of three `ArenaBuilder::finish` runs over a copy of `index`'s rows.
fn finish_time(index: &SearchIndex) -> Duration {
    (0..3)
        .map(|_| {
            let mut builder = ArenaBuilder::with_capacity(index.len(), index.len() * 20);
            for i in 0..index.len() {
                builder.push(
                    index.id(i),
                    index.parent_id(i),
                    index.name(i),
                    index.is_directory(i),
                    index.size(i),
                    index.modified_at(i),
                );
            }
            let started = cmdr_fs::rt::now();
            let finished = builder.finish(1);
            let took = cmdr_fs::rt::since(started);
            drop(finished);
            took
        })
        .min()
        .expect("three runs")
}
