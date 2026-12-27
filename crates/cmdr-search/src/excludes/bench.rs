//! What the exclude check costs, alone and inside a whole search.
//!
//! The check runs per ancestor per match, ~15 M times for a one-letter query, so it's
//! timed bare over names shaped like a real volume's folders, then inside a count-only
//! one-letter search over a synthetic arena.
//!
//! `cargo test --release -p cmdr-search --lib bench_the_exclude_check -- --ignored --nocapture`.
//! To compare two versions, build each one's test binary and alternate their runs. Where the clock
//! is too noisy to tell them apart, `CMDR_EXCLUDE_BENCH_SHRINK=100` makes a run small enough to
//! count its instructions (`valgrind --tool=callgrind`).

use std::hint::black_box;
use std::time::Duration;

use super::tests::{query, with_excludes};
use super::*;
use crate::engine::search;
use crate::name_rules::NameRules;
use crate::ranking::ImportanceWeights;
use crate::testing::build_synthetic_index;

/// Checks per timed pass: about what a one-letter query on a boot volume asks.
const CHECKS: usize = 15_000_000;
const PASSES: usize = 7;
/// Rows in the arena the whole search scans.
const ROWS: usize = 2_000_000;

/// How many times smaller to make the run.
fn shrink() -> usize {
    std::env::var("CMDR_EXCLUDE_BENCH_SHRINK")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1)
}

/// Folder names as a volume holds them: mostly ASCII, a few excluded, one in a hundred not
/// ASCII (the general fold's share).
fn folder_names() -> Vec<String> {
    (0..1_000)
        .map(|i| match i % 100 {
            0 => format!("Caf\u{e9} {i}"),
            1..=4 => SYSTEM_DIR_EXCLUDES[i % SYSTEM_DIR_EXCLUDES.len()].to_string(),
            5..=40 => format!("Project-{i}"),
            _ => format!("com.example.component_{i}"),
        })
        .collect()
}

/// Best and median of [`PASSES`] runs of `f`.
fn timed(mut f: impl FnMut()) -> (Duration, Duration) {
    let mut runs: Vec<Duration> = (0..PASSES)
        .map(|_| {
            let started = cmdr_fs::rt::now();
            f();
            cmdr_fs::rt::since(started)
        })
        .collect();
    runs.sort_unstable();
    (runs[0], runs[PASSES / 2])
}

#[test]
#[ignore = "benchmark; run in release"]
#[allow(
    clippy::print_stderr,
    reason = "an ignored measurement harness prints its table for `--no-capture`"
)]
fn bench_the_exclude_check() {
    let names = folder_names();
    let checks = CHECKS / shrink();
    let with_tier = |names: &[&str]| SearchQuery {
        exclude_system_dirs: None,
        ..with_excludes(names)
    };
    let shapes = [
        ("boring folders, folding case", query(), true),
        ("boring folders, case-sensitive", query(), false),
        (
            "plus two names and a glob",
            with_tier(&["Archive", "old", "*.bundle"]),
            true,
        ),
        ("one name, no boring folders", with_excludes(&["Archive"]), true),
    ];
    eprintln!("\n  best and median of {PASSES}, checks per pass: {checks}");
    for (label, query, case_insensitive) in &shapes {
        let rules = ExcludeRules::from_query(query, *case_insensitive, NameRules::MACOS.fold).expect("rules compile");
        let (best, median) = timed(|| {
            let excluded = names
                .iter()
                .cycle()
                .take(checks)
                .filter(|name| rules.excludes_dir_name(black_box(name)))
                .count();
            black_box(excluded);
        });
        eprintln!("  {label:<32} best {best:>9.2?}  median {median:>9.2?}");
    }

    let index = build_synthetic_index(ROWS / shrink());
    eprintln!("  a count-only one-letter search, {} rows", index.len());
    for (label, base) in [
        ("boring folders", query()),
        ("plus two names and a glob", shapes[2].1.clone()),
    ] {
        let query = SearchQuery {
            name_pattern: Some("e".to_string()),
            count_only: true,
            skip_index: false,
            ..base
        };
        let mut matches = 0;
        let (best, median) = timed(|| {
            matches = search(&index, &query, &ImportanceWeights::empty())
                .expect("search")
                .total_count;
        });
        eprintln!("  {label:<32} best {best:>9.2?}  median {median:>9.2?}  {matches} matches");
    }
}
