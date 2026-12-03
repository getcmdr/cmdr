//! Which lines of a modified block face each other: for the aligned view, which lines up
//! each pair on one row (`layout.rs` splits a block into pair and gap segments), and for the
//! character marks (`serve.rs`).
//!
//! A block replacing three lines with four rarely pairs by index: a line was inserted in
//! the middle, or two were merged. So pairs are chosen by similarity: each line becomes a
//! multiset of character bigrams (whitespace dropped), two lines score their Dice
//! coefficient, and an alignment keeping both sides' order picks the pairs with the
//! greatest total score, leaving a line unpaired where nothing scores at least
//! [`PAIR_MIN_SIMILARITY`].
//!
//! Pairing runs once per diff, when it's laid out ([`pair_blocks`]), and the layout keeps
//! the pairs: nothing pairs a block a second time. A big block is cut into
//! [`CHUNK_LINES`]-line chunks, the same number on each side, cut at proportional places
//! (`Chunks`), and each chunk pairs on its own, which bounds a chunk's work (at most
//! `CHUNK_LINES²` scores of capped feature sets). A chunk whose scores would read more than
//! [`PAIRING_WORK_BUDGET`] bigrams pairs by index instead, and once the whole diff's pairing
//! has done [`PAIRING_GLOBAL_BUDGET`] of work, the block it's on and every block after it
//! pair by index ([`BlockPairs::ByIndex`]). Both budgets are counted from the lines, never
//! read off a clock, so the same diff always pairs (and lays out) the same way.

use std::ops::Range;

use super::text::TextSide;

/// Lines per side in one pairing chunk.
pub(crate) const CHUNK_LINES: u32 = 64;

/// Below this similarity two lines don't pair: each is marked whole instead.
pub(crate) const PAIR_MIN_SIMILARITY: f64 = 0.3;

/// The most bigram comparisons one chunk's scores may take (each score reads at most both
/// lines' bigrams) before the chunk settles for pairing by index. 64 × 64 typical code lines
/// read a few hundred thousand; it takes lines averaging over ~250 visible characters on both
/// sides to pass it (about 8 ms of scoring in a release build).
pub(crate) const PAIRING_WORK_BUDGET: u64 = 2_000_000;

/// The most work one diff's pairing may do, in the units `pair_lines_counted` counts
/// (characters read into features, alignment cells, bigram comparisons); past it, the
/// rest pairs by index. Bounds layout-time pairing to ~120 ms at the caps, where 10% of a
/// 1,000,000-line file changed spends ~4,000,000 (`docs/notes/performance/compare-diff-speed.md`).
pub(crate) const PAIRING_GLOBAL_BUDGET: u64 = 25_000_000;

/// The lines of one change block that face each other, as offsets into the block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BlockPairs {
    /// Past the global budget: line `i` faces line `i`, as far as both sides reach.
    ByIndex,
    /// `(left offset, right offset)` pairs, both increasing; any line not named is unpaired.
    Pairs(Vec<(u32, u32)>),
}

impl BlockPairs {
    /// The partner of line `offset` on side `side` (0 left, 1 right), in a block whose other
    /// side has `other_len` lines.
    pub fn partner(&self, side: usize, offset: u32, other_len: u32) -> Option<u32> {
        match self {
            Self::ByIndex => (offset < other_len).then_some(offset),
            Self::Pairs(pairs) => {
                let key = |pair: &(u32, u32)| if side == 0 { pair.0 } else { pair.1 };
                let at = pairs.partition_point(|pair| key(pair) < offset);
                pairs
                    .get(at)
                    .filter(|pair| key(pair) == offset)
                    .map(|pair| if side == 0 { pair.1 } else { pair.0 })
            }
        }
    }
}

/// Pairs the lines of each block in `blocks` (left lines, right lines), in order, under
/// [`PAIRING_GLOBAL_BUDGET`]. A block with no lines on a side has no pairs.
pub(crate) fn pair_blocks(sides: [&TextSide; 2], blocks: &[(Range<u32>, Range<u32>)]) -> Vec<BlockPairs> {
    pair_blocks_within(sides, blocks, PAIRING_GLOBAL_BUDGET)
}

/// [`pair_blocks`] under `budget` instead of [`PAIRING_GLOBAL_BUDGET`].
pub(crate) fn pair_blocks_within(
    sides: [&TextSide; 2],
    blocks: &[(Range<u32>, Range<u32>)],
    budget: u64,
) -> Vec<BlockPairs> {
    let mut spent = 0u64;
    blocks
        .iter()
        .map(|(left, right)| {
            if left.is_empty() || right.is_empty() {
                return BlockPairs::Pairs(Vec::new());
            }
            // One line for one line: pairing can't move it in the layout, and if the two share
            // little, its word marks mark both lines whole (`inline.rs`), as unpaired lines are.
            if left.len() == 1 && right.len() == 1 {
                return BlockPairs::ByIndex;
            }
            if spent > budget {
                return BlockPairs::ByIndex;
            }
            pair_block(sides, left.clone(), right.clone(), &mut spent, budget)
        })
        .collect()
}

/// One block's pairs, chunk by chunk, adding the work to `spent`; [`BlockPairs::ByIndex`]
/// once `spent` passes `budget` (so the whole diff does at most `budget` plus one chunk).
fn pair_block(sides: [&TextSide; 2], left: Range<u32>, right: Range<u32>, spent: &mut u64, budget: u64) -> BlockPairs {
    fn texts(side: &TextSide, start: u32, range: Range<u32>) -> Vec<&str> {
        range.map(|offset| side.line((start + offset) as usize)).collect()
    }
    let chunks = Chunks::new(left.end - left.start, right.end - right.start);
    let mut pairs = Vec::new();
    for chunk in 0..chunks.count {
        let (l, r) = chunks.lines(chunk);

        let (partners, work) = pair_lines_counted(
            &texts(sides[0], left.start, l.clone()),
            &texts(sides[1], right.start, r.clone()),
        );
        *spent += work;
        if *spent > budget {
            return BlockPairs::ByIndex;
        }
        pairs.extend(
            partners
                .iter()
                .enumerate()
                .filter_map(|(i, partner)| partner.map(|p| (l.start + i as u32, r.start + p))),
        );
    }
    BlockPairs::Pairs(pairs)
}

/// The most characters of a line its features read: a very long line is judged by its head.
const FEATURE_CHARS: usize = 400;

/// A block of `left` and `right` lines cut into the same number of chunks, each at most
/// [`CHUNK_LINES`] lines a side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chunks {
    left: u32,
    right: u32,
    count: u32,
}

impl Chunks {
    pub fn new(left: u32, right: u32) -> Self {
        Self {
            left,
            right,
            count: left.max(right).div_ceil(CHUNK_LINES).max(1),
        }
    }

    fn bound(len: u32, count: u32, chunk: u32) -> u32 {
        (u64::from(chunk) * u64::from(len) / u64::from(count)) as u32
    }

    /// Chunk `chunk`'s lines on each side, as offsets into the block.
    pub fn lines(&self, chunk: u32) -> (Range<u32>, Range<u32>) {
        let at = |len, chunk| Self::bound(len, self.count, chunk);
        (
            at(self.left, chunk)..at(self.left, chunk + 1),
            at(self.right, chunk)..at(self.right, chunk + 1),
        )
    }
}

/// For each of `left`'s lines, the index of the `right` line it faces, if any. Pairs keep
/// both sides' order. (One chunk's pairing; `pair_blocks` is the way in.)
#[cfg(test)]
pub(crate) fn pair_lines(left: &[&str], right: &[&str]) -> Vec<Option<u32>> {
    pair_lines_counted(left, right).0
}

/// [`pair_lines`], plus the work it did: characters read into features, alignment cells,
/// and bigram comparisons (an upper bound, counted from the features, not timed).
fn pair_lines_counted(left: &[&str], right: &[&str]) -> (Vec<Option<u32>>, u64) {
    let left_features: Vec<Vec<u32>> = left.iter().map(|line| features(line)).collect();
    let right_features: Vec<Vec<u32>> = right.iter().map(|line| features(line)).collect();
    let (m, n) = (left.len(), right.len());
    let read = scoring_work(&left_features, 1) + scoring_work(&right_features, 1);
    let scoring = scoring_work(&left_features, n) + scoring_work(&right_features, m);
    if scoring > PAIRING_WORK_BUDGET {
        return (by_index(m, n), read);
    }
    let work = read + (m * n) as u64 + scoring;
    // best[i][j]: the best total over left[..i] and right[..j]; a row-major (m+1)×(n+1) table.
    let width = n + 1;
    let mut best = vec![0.0f64; (m + 1) * width];
    let mut took = vec![Step::SkipLeft; (m + 1) * width];
    for i in 1..=m {
        for j in 1..=n {
            let skip_left = best[(i - 1) * width + j];
            let skip_right = best[i * width + j - 1];
            let similarity = dice(&left_features[i - 1], &right_features[j - 1]);
            let pair = (similarity >= PAIR_MIN_SIMILARITY).then(|| best[(i - 1) * width + j - 1] + similarity);
            let (score, step) = match pair {
                Some(pair) if pair >= skip_left && pair >= skip_right => (pair, Step::Pair),
                _ if skip_left >= skip_right => (skip_left, Step::SkipLeft),
                _ => (skip_right, Step::SkipRight),
            };
            best[i * width + j] = score;
            took[i * width + j] = step;
        }
    }
    let mut partners = vec![None; m];
    let (mut i, mut j) = (m, n);
    while i > 0 && j > 0 {
        match took[i * width + j] {
            Step::Pair => {
                partners[i - 1] = Some((j - 1) as u32);
                i -= 1;
                j -= 1;
            }
            Step::SkipLeft => i -= 1,
            Step::SkipRight => j -= 1,
        }
    }
    (partners, work)
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Pair,
    SkipLeft,
    SkipRight,
}

/// The bigrams one side's lines contribute to scoring against `others` lines each.
fn scoring_work(features: &[Vec<u32>], others: usize) -> u64 {
    features.iter().map(|f| f.len() as u64).sum::<u64>() * others as u64
}

fn by_index(m: usize, n: usize) -> Vec<Option<u32>> {
    (0..m).map(|i| (i < n).then_some(i as u32)).collect()
}

/// A line's character bigrams, whitespace dropped, hashed and sorted (a multiset). A line
/// of one character is that character; a blank line has none.
fn features(line: &str) -> Vec<u32> {
    let chars: Vec<char> = line
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .take(FEATURE_CHARS)
        .collect();
    let mut out: Vec<u32> = match chars.len() {
        0 => Vec::new(),
        1 => vec![chars[0] as u32],
        _ => chars
            .windows(2)
            .map(|pair| (pair[0] as u32).wrapping_mul(0x9E37_79B1) ^ (pair[1] as u32).rotate_left(16))
            .collect(),
    };
    out.sort_unstable();
    out
}

/// The Dice coefficient of two sorted multisets: twice the shared count over the total.
/// Two blank lines are alike; a blank line and a non-blank one aren't.
fn dice(a: &[u32], b: &[u32]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return if a.is_empty() && b.is_empty() { 1.0 } else { 0.0 };
    }
    let (mut i, mut j, mut shared) = (0, 0, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                i += 1;
                j += 1;
            }
        }
    }
    2.0 * shared as f64 / (a.len() + b.len()) as f64
}
