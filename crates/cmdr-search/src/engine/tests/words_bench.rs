//! What a words query costs beside the plain text it replaced, on a synthetic 8 M-row arena
//! (`testing::build_synthetic_index`): its files are dealt round-robin over a million
//! folders, so a scan chunk almost never meets one folder twice, the folder answers' worst
//! case.
//!
//! `cargo test --release -p cmdr-search --lib bench_words -- --ignored --nocapture` (nextest's 8 s
//! cap stops it). The app's `search::bench` has the same queries for a real index.

use std::time::Duration;

use super::*;
use crate::testing::{build_synthetic_index, synthetic_weights};
use crate::types::PatternType;

fn ask(text: &str, pattern_type: PatternType) -> SearchQuery {
    SearchQuery {
        name_pattern: Some(text.to_string()),
        pattern_type,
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
        limit: 30,
        case_sensitive: None,
        exclude_system_dirs: None,
        sort_by: None,
    }
}

#[test]
#[ignore = "benchmark; run in release"]
#[allow(
    clippy::print_stderr,
    reason = "an ignored measurement harness prints its table for `--no-capture`"
)]
fn bench_words() {
    let rows: usize = std::env::var("CMDR_WORDS_BENCH_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8_000_000);
    let index = build_synthetic_index(rows);
    let weights = synthetic_weights(&index);
    let ctx = SearchContext::for_test(&weights);
    eprintln!(
        "\n  {} rows, {} threads, best and median of 7",
        index.len(),
        rayon::current_num_threads()
    );
    for (label, text, pattern_type) in [
        ("plain: no match", "zqxj", PatternType::Glob),
        ("plain: common word", "report", PatternType::Glob),
        ("plain: one letter", "e", PatternType::Glob),
        ("words: no match", "zqxj wvut", PatternType::Words),
        ("words: one common", "report", PatternType::Words),
        ("words: rare + common", "1234567 report", PatternType::Words),
        ("words: two common", "report invoice", PatternType::Words),
        ("words: three common", "report invoice pdf", PatternType::Words),
        ("words: letter + common", "e report", PatternType::Words),
    ] {
        let query = ask(text, pattern_type);
        let counting = SearchQuery {
            count_only: true,
            ..query.clone()
        };
        let time = |query: &SearchQuery| {
            let mut total = 0;
            let mut runs: Vec<Duration> = (0..7)
                .map(|_| {
                    let started = cmdr_fs::rt::now();
                    total = search_ranked(&index, query, &ResolvedScope::Whole, &ctx, "", None)
                        .expect("the query runs")
                        .total_count;
                    cmdr_fs::rt::since(started)
                })
                .collect();
            runs.sort();
            (total, runs[0], runs[runs.len() / 2])
        };
        let (total, scan, _) = time(&counting);
        let (_, best, median) = time(&query);
        eprintln!("  {label:<24} {total:>9} found  scan {scan:>9.2?}  whole {best:>9.2?}, median {median:>9.2?}");
    }
}
