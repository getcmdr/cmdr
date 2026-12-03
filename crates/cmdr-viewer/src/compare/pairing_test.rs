//! Pairing the lines of a modified block: by similarity, in order, chunked consistently.

use proptest::prelude::*;

use std::ops::Range;

use super::layout_test::side;
use super::pairing::{BlockPairs, CHUNK_LINES, Chunks, pair_blocks_within, pair_lines};
use super::text::TextSide;

#[test]
fn similar_lines_pair_and_a_dissimilar_one_stays_alone() {
    let left = ["let total = 0;", "for item in items {"];
    let right = [
        "let total = 1;",
        "// something unrelated entirely",
        "for item in all_items {",
    ];
    assert_eq!(pair_lines(&left, &right), [Some(0), Some(2)]);
}

#[test]
fn nothing_alike_pairs_nothing() {
    assert_eq!(pair_lines(&["aaaa"], &["zzzz"]), [None]);
    assert_eq!(pair_lines(&[], &["x"]), Vec::<Option<u32>>::new());
}

#[test]
fn two_blank_lines_pair() {
    assert_eq!(pair_lines(&["", "x y z"], &["  ", "q r s"]), [Some(0), None]);
}

#[test]
fn a_big_block_cuts_into_chunks_of_at_most_the_chunk_size_on_both_sides() {
    let chunks = Chunks::new(1000, 300);
    let count = 1000u32.div_ceil(CHUNK_LINES);
    let (mut left_at, mut right_at) = (0, 0);
    for chunk in 0..count {
        let (left, right) = chunks.lines(chunk);
        assert_eq!((left.start, right.start), (left_at, right_at));
        assert!(left.len() as u32 <= CHUNK_LINES && right.len() as u32 <= CHUNK_LINES);
        (left_at, right_at) = (left.end, right.end);
    }
    assert_eq!((left_at, right_at), (1000, 300));
}

proptest! {
    /// Pairs keep both sides' order and never reuse a line.
    #[test]
    fn pairs_keep_order(
        left in prop::collection::vec("[ab ]{0,6}", 0..12),
        right in prop::collection::vec("[ab ]{0,6}", 0..12),
    ) {
        let left: Vec<&str> = left.iter().map(String::as_str).collect();
        let right: Vec<&str> = right.iter().map(String::as_str).collect();
        let partners = pair_lines(&left, &right);
        prop_assert_eq!(partners.len(), left.len());
        let taken: Vec<u32> = partners.into_iter().flatten().collect();
        prop_assert!(taken.windows(2).all(|w| w[0] < w[1]));
        prop_assert!(taken.iter().all(|&r| (r as usize) < right.len()));
    }
}

/// `count` lines of `chars` letters each, unrelated to each other, from a fixed seed.
fn unrelated_lines(seed: u64, count: usize, chars: usize) -> Vec<String> {
    let mut state = seed;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    (0..count)
        .map(|_| (0..chars).map(|_| char::from(b'a' + (next() % 26) as u8)).collect())
        .collect()
}

#[test]
fn a_chunk_over_the_work_budget_pairs_by_index_whatever_the_load() {
    // 64 long lines a side: every pair would read hundreds of bigrams, past the budget.
    let left = unrelated_lines(1, CHUNK_LINES as usize, 2_000);
    let right = unrelated_lines(2, CHUNK_LINES as usize, 2_000);
    let (left, right): (Vec<&str>, Vec<&str>) = (
        left.iter().map(String::as_str).collect(),
        right.iter().map(String::as_str).collect(),
    );
    let by_index: Vec<Option<u32>> = (0..CHUNK_LINES).map(Some).collect();
    assert_eq!(pair_lines(&left, &right), by_index);
}

#[test]
fn a_huge_chunk_finishes_quickly() {
    // 64 lines of 1 MB a side: the features read only each line's head, and the budget check runs first.
    let line = "x".repeat(1024 * 1024);
    let left: Vec<&str> = vec![line.as_str(); CHUNK_LINES as usize];
    let started = cmdr_fs::rt::now();
    let _ = pair_lines(&left, &left);
    assert!(cmdr_fs::rt::since(started) < std::time::Duration::from_millis(500));
}

#[test]
fn a_chunk_under_the_budget_still_pairs_by_similarity() {
    // Typical code lines: 64 × 64 pairs of ~40 bigrams is well within the budget.
    let left: Vec<String> = (0..CHUNK_LINES)
        .map(|i| format!("let value_{i} = compute({i});"))
        .collect();
    let mut right = left.clone();
    right.insert(0, "// a brand new opening comment".to_string());
    right.pop();
    let (left, right): (Vec<&str>, Vec<&str>) = (
        left.iter().map(String::as_str).collect(),
        right.iter().map(String::as_str).collect(),
    );
    let partners = pair_lines(&left, &right);
    assert_eq!(partners[0], Some(1), "the inserted comment shifts the pairs");
    assert_eq!(partners[10], Some(11));
}

/// One block's left and right lines.
type BlockLines = (Range<u32>, Range<u32>);

/// `blocks` modified blocks of three edited lines a side, one after another.
fn edited_blocks(blocks: u32) -> (TextSide, TextSide, Vec<BlockLines>) {
    let line = |i: u32, tag: &str| format!("let value_{i} = compute_{tag}(alpha, beta, {i});\n");
    let left: String = (0..blocks * 3).map(|i| line(i, "old")).collect();
    let right: String = (0..blocks * 3).map(|i| line(i, "new")).collect();
    let ranges = (0..blocks).map(|b| (b * 3..b * 3 + 3, b * 3..b * 3 + 3)).collect();
    (side(&left), side(&right), ranges)
}

#[test]
fn the_global_budget_pairs_the_first_blocks_by_similarity_and_every_later_one_by_index() {
    let (left, right, blocks) = edited_blocks(200);
    let paired = pair_blocks_within([&left, &right], &blocks, 20_000);
    let first_by_index = paired
        .iter()
        .position(|pairs| *pairs == BlockPairs::ByIndex)
        .expect("the budget runs out");
    assert!(first_by_index > 0, "the first blocks pair by similarity");
    assert!(
        paired[..first_by_index]
            .iter()
            .all(|p| *p == BlockPairs::Pairs(vec![(0, 0), (1, 1), (2, 2)]))
    );
    assert!(paired[first_by_index..].iter().all(|p| *p == BlockPairs::ByIndex));
    // Counted work, not time: the same diff always runs out at the same block.
    assert_eq!(pair_blocks_within([&left, &right], &blocks, 20_000), paired);
}

#[test]
fn a_block_with_an_empty_side_has_no_pairs_and_costs_nothing() {
    let (left, right, _) = edited_blocks(1);
    let paired = pair_blocks_within([&left, &right], &[(0..0, 0..3), (0..3, 3..3)], 0);
    assert_eq!(paired, [BlockPairs::Pairs(Vec::new()), BlockPairs::Pairs(Vec::new())]);
}

#[test]
fn a_partner_is_found_from_either_side() {
    let pairs = BlockPairs::Pairs(vec![(0, 3), (2, 4)]);
    assert_eq!(pairs.partner(0, 0, 5), Some(3));
    assert_eq!(pairs.partner(0, 1, 5), None);
    assert_eq!(pairs.partner(1, 4, 3), Some(2));
    assert_eq!(pairs.partner(1, 0, 3), None);
    assert_eq!(BlockPairs::ByIndex.partner(0, 2, 2), None);
    assert_eq!(BlockPairs::ByIndex.partner(1, 1, 2), Some(1));
}
