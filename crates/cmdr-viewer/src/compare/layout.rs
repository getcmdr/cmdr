//! A line diff laid out as segments over three row axes: each side's own display rows,
//! and the aligned rows of the "Align changes" view.
//!
//! Each side is a list of display rows: one per line, more for a line over
//! [`SEGMENT_UTF16`](super::SEGMENT_UTF16) units (continuation rows), and ONE row for a
//! folded unchanged stretch. Segments partition both sides' rows in file order, and each
//! takes `max(left rows, right rows)` aligned rows (a fold, one):
//!
//! - a change block (a run of ops that isn't equal) is `Inserted` (no left rows; its empty
//!   left range marks the insertion point), `Deleted`, or `Modified`. An inserted or deleted
//!   block is one segment. A modified block whose lines pair (`pairing.rs`) is cut into
//!   consecutive segments sharing its number: one per pair (its two lines' rows) and one per
//!   run of unpaired lines between pairs (a gap: either side may be empty, empty gaps are
//!   left out), so the aligned view lines each pair up on one row. With no pairs (or paired
//!   by index, past the pairing budget) it's one segment;
//! - an unchanged run longer than `2 * CONTEXT_LINES + 1` lines folds, keeping
//!   [`CONTEXT_LINES`] next to each change (none at the file's ends), unless the view
//!   shows all lines or expanded that fold (by its id, the first left line it hides);
//! - the rest of an unchanged run is `Equal`, cut around any line whose two sides take a
//!   different number of rows, so rows map 1:1 inside every equal segment.
//!
//! Held as one compact entry per segment (its kind and its start on every axis and side,
//! plus a sentinel holding the totals), each change block's segments, and its pairs, so
//! every query is a binary search plus the rows or segments it answers. A change block, not
//! a segment, is what's numbered, counted, stepped to, and drawn on the rulers.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use super::diff::Op;
use super::pairing::{BlockPairs, pair_blocks};
use super::text::TextSide;
use super::{
    CONTEXT_LINES, CompareAxis, CompareChangeTarget, CompareFold, CompareLayout, CompareSegment, CompareSegmentKind,
    CompareSide, CompareView, RULER_BUCKETS, RowRange, SEGMENTS_WINDOW_MAX,
};

const LEFT: usize = 0;
const RIGHT: usize = 1;
const ALIGNED: usize = 2;

fn axis_index(axis: CompareAxis) -> usize {
    match axis {
        CompareAxis::Left => LEFT,
        CompareAxis::Right => RIGHT,
        CompareAxis::Aligned => ALIGNED,
    }
}

pub(crate) fn side_index(side: CompareSide) -> usize {
    match side {
        CompareSide::Left => LEFT,
        CompareSide::Right => RIGHT,
    }
}

/// Where a segment starts: on the left, right, and aligned rows, and at which line of each
/// side (a fold: its first hidden line).
#[derive(Debug, Clone, Copy)]
struct Seg {
    kind: CompareSegmentKind,
    rows: [u32; 3],
    lines: [u32; 2],
}

/// A diff ready to lay out: its ops and each change block's pairs, worked out once per diff
/// (a fold or "Show all lines" lays the same diff out again without pairing it again).
pub(crate) struct Diff {
    pub ops: Vec<Op>,
    /// One entry per change block, in file order.
    pairs: Arc<[BlockPairs]>,
}

impl Diff {
    /// Pairs the modified blocks of `ops` (a diff of `left` against `right`).
    pub fn new(left: &TextSide, right: &TextSide, ops: Vec<Op>) -> Self {
        let blocks: Vec<(Range<u32>, Range<u32>)> = pieces_of(&ops)
            .into_iter()
            .filter_map(|piece| match piece {
                Piece::Change {
                    left,
                    left_len,
                    right,
                    right_len,
                } if left_len + right_len > 0 => Some((left..left + left_len, right..right + right_len)),
                _ => None,
            })
            .collect();
        let pairs = pair_blocks([left, right], &blocks).into();
        Self { ops, pairs }
    }

    /// `ops` with every block paired by index, as past the pairing budget.
    #[cfg(test)]
    pub fn paired_by_index(ops: Vec<Op>) -> Self {
        let blocks = pieces_of(&ops)
            .iter()
            .filter(|piece| matches!(piece, Piece::Change { left_len, right_len, .. } if left_len + right_len > 0))
            .count();
        Self {
            ops,
            pairs: vec![BlockPairs::ByIndex; blocks].into(),
        }
    }
}

/// A change block's segments, `first..past`.
#[derive(Debug, Clone, Copy)]
struct Block {
    first: u32,
    past: u32,
}

/// A text compare's segments.
pub(crate) struct Layout {
    /// One entry per segment, then a sentinel whose starts are the totals.
    segs: Vec<Seg>,
    /// Each change block's segments; its number is its place here plus one.
    changes: Vec<Block>,
    /// Each change block's pairs, as `Diff` worked them out.
    pairs: Arc<[BlockPairs]>,
    summary: CompareLayout,
}

/// One stretch of the diff at line level: unchanged, or a change block.
#[derive(Debug, Clone, Copy)]
enum Piece {
    Equal {
        left: u32,
        right: u32,
        len: u32,
    },
    Change {
        left: u32,
        left_len: u32,
        right: u32,
        right_len: u32,
    },
}

/// Where one display row of a side sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowAt {
    Fold {
        fold: CompareFold,
    },
    Line {
        segment: usize,
        kind: CompareSegmentKind,
        line: u32,
        /// The row's place among its line's rows.
        sub: u32,
        /// How many rows the line takes.
        line_rows: u32,
    },
}

impl Layout {
    /// Lays out `diff` (of `left` against `right`) for `view`.
    pub fn build(left: &TextSide, right: &TextSide, diff: &Diff, view: &CompareView) -> Self {
        let pieces = pieces_of(&diff.ops);
        let expanded: HashSet<u32> = view.expanded_folds.iter().copied().collect();
        let mut builder = Builder {
            sides: [left, right],
            segs: Vec::with_capacity(pieces.len() * 2 + 1),
            changes: Vec::new(),
            pairs: Arc::clone(&diff.pairs),
            cursor: Seg {
                kind: CompareSegmentKind::Equal,
                rows: [0; 3],
                lines: [0; 2],
            },
            counts: Counts::default(),
        };
        let last = pieces.len().saturating_sub(1);
        for (index, piece) in pieces.iter().enumerate() {
            match *piece {
                Piece::Change {
                    left,
                    left_len,
                    right,
                    right_len,
                } => builder.change(left..left + left_len, right..right + right_len),
                Piece::Equal { left, right, len } => {
                    let lead = if index == 0 { 0 } else { CONTEXT_LINES };
                    let trail = if index == last { 0 } else { CONTEXT_LINES };
                    let folds = !view.show_all && len > 2 * CONTEXT_LINES + 1 && !expanded.contains(&(left + lead));
                    if folds {
                        let hidden = len - lead - trail;
                        builder.equal(left, right, lead);
                        builder.fold(left + lead, right + lead, hidden);
                        builder.equal(left + lead + hidden, right + lead + hidden, trail);
                    } else {
                        builder.equal(left, right, len);
                    }
                }
            }
        }
        builder.finish()
    }

    pub fn summary(&self) -> &CompareLayout {
        &self.summary
    }

    /// How many segments there are.
    pub fn segment_count(&self) -> usize {
        self.segs.len() - 1
    }

    fn range(&self, index: usize, axis: usize) -> RowRange {
        RowRange {
            start: self.segs[index].rows[axis],
            end: self.segs[index + 1].rows[axis],
        }
    }

    /// Segment `index`'s lines on `side`: for a fold, the lines it hides.
    pub fn lines_of(&self, index: usize, side: CompareSide) -> Range<u32> {
        let side = side_index(side);
        self.segs[index].lines[side]..self.segs[index + 1].lines[side]
    }

    fn fold_of(&self, index: usize) -> CompareFold {
        let lines = self.lines_of(index, CompareSide::Left);
        CompareFold {
            fold_id: lines.start,
            hidden_lines: lines.end - lines.start,
        }
    }

    /// Segment `index` as the wire has it.
    pub fn segment(&self, index: usize) -> CompareSegment {
        let kind = self.segs[index].kind;
        CompareSegment {
            kind,
            left: self.range(index, LEFT),
            right: self.range(index, RIGHT),
            aligned: self.range(index, ALIGNED),
            change: kind
                .is_change()
                .then(|| self.changes.partition_point(|block| block.first as usize <= index) as u32),
            fold: (kind == CompareSegmentKind::Fold).then(|| self.fold_of(index)),
        }
    }

    /// The change block segment `index` belongs to (a change segment), with its lines on each
    /// side and its pairs.
    pub fn block_of(&self, index: usize) -> (Range<u32>, Range<u32>, &BlockPairs) {
        let block = self.changes.partition_point(|block| block.first as usize <= index) - 1;
        let Block { first, past } = self.changes[block];
        let (first, past) = (self.segs[first as usize], self.segs[past as usize]);
        (
            first.lines[LEFT]..past.lines[LEFT],
            first.lines[RIGHT]..past.lines[RIGHT],
            &self.pairs[block],
        )
    }

    /// The first segment index in `0..segment_count()` for which `pred` holds, given that
    /// it holds for every index after the first that does.
    fn first_where(&self, pred: impl Fn(usize) -> bool) -> usize {
        let (mut lo, mut hi) = (0usize, self.segment_count());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if pred(mid) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    }

    /// The segments overlapping rows `[from, to)` on `axis` (an empty range counts when it
    /// sits inside the window), plus the one just before and the one just after. The window
    /// is cut at [`SEGMENTS_WINDOW_MAX`] rows and the answer at `2 * (to - from) + 3`
    /// segments, keeping the first ones: the caller walks on from what it reached.
    pub fn segments(&self, axis: CompareAxis, from: u32, to: u32) -> Vec<CompareSegment> {
        let a = axis_index(axis);
        let to = to.min(from.saturating_add(SEGMENTS_WINDOW_MAX));
        let first = self.first_where(|i| self.range(i, a).end > from || self.range(i, a).start >= from);
        let past = self.first_where(|i| self.range(i, a).start >= to).max(first);
        let begin = first.saturating_sub(1);
        let end = (past + 1).min(self.segment_count());
        let cap = 2 * to.saturating_sub(from) as usize + 3;
        (begin..end).take(cap).map(|index| self.segment(index)).collect()
    }

    /// The first change block whose start on `axis` is strictly after `from_row`
    /// (`forward`), or the last one strictly before it. An empty range starts at its
    /// insertion point. No wrapping.
    pub fn find_change(&self, axis: CompareAxis, from_row: u32, forward: bool) -> Option<CompareChangeTarget> {
        let a = axis_index(axis);
        let start = |change: &Block| self.segs[change.first as usize].rows[a];
        let index = if forward {
            self.changes.partition_point(|c| start(c) <= from_row)
        } else {
            self.changes.partition_point(|c| start(c) < from_row).checked_sub(1)?
        };
        let rows = self.segs[self.changes.get(index)?.first as usize].rows;
        Some(CompareChangeTarget {
            change: index as u32 + 1,
            left_row: rows[LEFT],
            right_row: rows[RIGHT],
            aligned_row: rows[ALIGNED],
        })
    }

    /// What `side`'s display row `row` shows, `None` past its last row.
    pub fn row_at(&self, sides: [&TextSide; 2], side: CompareSide, row: u32) -> Option<RowAt> {
        let s = side_index(side);
        if row >= self.segs[self.segment_count()].rows[s] {
            return None;
        }
        // The last segment starting at or before `row`: an empty range is always followed by
        // a segment starting where it does, so this one holds the row.
        let segment = self.first_where(|i| self.segs[i].rows[s] > row) - 1;
        let kind = self.segs[segment].kind;
        if kind == CompareSegmentKind::Fold {
            return Some(RowAt::Fold {
                fold: self.fold_of(segment),
            });
        }
        let text = sides[s];
        let first_row = self.segs[segment].rows[s];
        let lines = self.lines_of(segment, side);
        let within = text.multi_row_within(lines.clone());
        let multi = &text.multi_row_lines()[within.clone()];
        let base = text.extra_before(within.start);
        // Where the multi-row line at `j` starts among the segment's rows.
        let row_of = |j: usize| first_row + (multi[j].0 - lines.start) + (text.extra_before(within.start + j) - base);
        // The last multi-row line starting at or before `row`.
        let (mut lo, mut hi) = (0usize, multi.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if row_of(mid) <= row {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let (line, sub, line_rows) = match lo.checked_sub(1) {
            None => (lines.start + (row - first_row), 0, 1),
            Some(j) => {
                let (long, rows) = multi[j];
                let at = row_of(j);
                if row < at + rows {
                    (long, row - at, rows)
                } else {
                    (long + 1 + (row - at - rows), 0, 1)
                }
            }
        };
        Some(RowAt::Line {
            segment,
            kind,
            line,
            sub,
            line_rows,
        })
    }
}

/// The ops as pieces: each run of ops that isn't equal merges into one change block.
fn pieces_of(ops: &[Op]) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::with_capacity(ops.len());
    for op in ops {
        let (left, left_len, right, right_len) = match *op {
            Op::Equal { left, right, len } => {
                if len > 0 {
                    pieces.push(Piece::Equal {
                        left: left as u32,
                        right: right as u32,
                        len: len as u32,
                    });
                }
                continue;
            }
            Op::Removed { left, len } => (left, len, None, 0),
            Op::Added { right, len } => (0, 0, Some(right), len),
            Op::Replaced {
                left,
                left_len,
                right,
                right_len,
            } => (left, left_len, Some(right), right_len),
        };
        if let Some(Piece::Change {
            left_len: before_left,
            right_len: before_right,
            ..
        }) = pieces.last_mut()
        {
            *before_left += left_len as u32;
            *before_right += right_len as u32;
            continue;
        }
        // A block's start on a side it has no lines on is where that side's next line is.
        let left = if left_len > 0 { left } else { next_line(&pieces, LEFT) };
        let right = match right {
            Some(right) if right_len > 0 => right,
            _ => next_line(&pieces, RIGHT),
        };
        pieces.push(Piece::Change {
            left: left as u32,
            left_len: left_len as u32,
            right: right as u32,
            right_len: right_len as u32,
        });
    }
    pieces
}

/// The line on `side` after the last piece.
fn next_line(pieces: &[Piece], side: usize) -> usize {
    match pieces.last() {
        None => 0,
        Some(Piece::Equal { left, right, len }) => (if side == LEFT { left } else { right } + len) as usize,
        Some(Piece::Change {
            left,
            left_len,
            right,
            right_len,
        }) => {
            if side == LEFT {
                (left + left_len) as usize
            } else {
                (right + right_len) as usize
            }
        }
    }
}

#[derive(Default)]
struct Counts {
    inserted: u32,
    deleted: u32,
    modified: u32,
}

struct Builder<'a> {
    sides: [&'a TextSide; 2],
    segs: Vec<Seg>,
    changes: Vec<Block>,
    pairs: Arc<[BlockPairs]>,
    /// Where the next segment starts.
    cursor: Seg,
    counts: Counts,
}

impl Builder<'_> {
    fn push(&mut self, kind: CompareSegmentKind, lines: [u32; 2], rows: [u32; 2]) {
        debug_assert_eq!(lines, self.cursor.lines, "segments must follow each other");
        self.segs.push(Seg { kind, ..self.cursor });
        self.cursor.rows[LEFT] += rows[LEFT];
        self.cursor.rows[RIGHT] += rows[RIGHT];
        self.cursor.rows[ALIGNED] += if kind == CompareSegmentKind::Fold {
            1
        } else {
            rows[LEFT].max(rows[RIGHT])
        };
    }

    fn advance_lines(&mut self, left: u32, right: u32) {
        self.cursor.lines[LEFT] += left;
        self.cursor.lines[RIGHT] += right;
    }

    /// An unchanged run, cut around each line whose sides take different row counts.
    fn equal(&mut self, left: u32, right: u32, len: u32) {
        if len == 0 {
            return;
        }
        let [l, r] = self.sides;
        let mut cuts: Vec<u32> = Vec::new();
        for &(line, _) in &l.multi_row_lines()[l.multi_row_within(left..left + len)] {
            cuts.push(line - left);
        }
        for &(line, _) in &r.multi_row_lines()[r.multi_row_within(right..right + len)] {
            cuts.push(line - right);
        }
        cuts.sort_unstable();
        cuts.dedup();
        let mut done = 0u32;
        for offset in cuts {
            if l.line_rows(left + offset) == r.line_rows(right + offset) {
                continue;
            }
            self.equal_run(left + done, right + done, offset - done);
            self.equal_run(left + offset, right + offset, 1);
            done = offset + 1;
        }
        self.equal_run(left + done, right + done, len - done);
    }

    fn equal_run(&mut self, left: u32, right: u32, len: u32) {
        if len == 0 {
            return;
        }
        let rows = [
            self.sides[LEFT].rows_of(left..left + len),
            self.sides[RIGHT].rows_of(right..right + len),
        ];
        self.push(CompareSegmentKind::Equal, [left, right], rows);
        self.advance_lines(len, len);
    }

    fn fold(&mut self, left: u32, right: u32, hidden: u32) {
        self.push(CompareSegmentKind::Fold, [left, right], [1, 1]);
        self.advance_lines(hidden, hidden);
    }

    fn change(&mut self, left: Range<u32>, right: Range<u32>) {
        let (left_len, right_len) = (left.end - left.start, right.end - right.start);
        let kind = match (left_len, right_len) {
            (0, 0) => return,
            (0, _) => CompareSegmentKind::Inserted,
            (_, 0) => CompareSegmentKind::Deleted,
            _ => CompareSegmentKind::Modified,
        };
        match kind {
            CompareSegmentKind::Inserted => self.counts.inserted += right_len,
            CompareSegmentKind::Deleted => self.counts.deleted += left_len,
            _ => self.counts.modified += left_len,
        }
        let first = self.segs.len() as u32;
        // A local handle, so the pairs can be read while segments are pushed.
        let all_pairs = Arc::clone(&self.pairs);
        match &all_pairs[self.changes.len()] {
            BlockPairs::Pairs(pairs) if kind == CompareSegmentKind::Modified && !pairs.is_empty() => {
                // Each pair its own segment, the unpaired lines before, between, and after them gaps.
                let (mut l, mut r) = (left.start, right.start);
                for &(pl, pr) in pairs {
                    let (pl, pr) = (left.start + pl, right.start + pr);
                    self.block_part(kind, l..pl, r..pr);
                    self.block_part(kind, pl..pl + 1, pr..pr + 1);
                    (l, r) = (pl + 1, pr + 1);
                }
                self.block_part(kind, l..left.end, r..right.end);
            }
            _ => self.block_part(kind, left, right),
        }
        self.changes.push(Block {
            first,
            past: self.segs.len() as u32,
        });
    }

    /// One segment of a change block: `left` and `right` lines; nothing when both are empty.
    fn block_part(&mut self, kind: CompareSegmentKind, left: Range<u32>, right: Range<u32>) {
        if left.is_empty() && right.is_empty() {
            return;
        }
        let rows = [
            self.sides[LEFT].rows_of(left.clone()),
            self.sides[RIGHT].rows_of(right.clone()),
        ];
        self.push(kind, [left.start, right.start], rows);
        self.advance_lines(left.end - left.start, right.end - right.start);
    }

    fn finish(mut self) -> Layout {
        self.segs.push(self.cursor);
        let totals = self.cursor.rows;
        let mut layout = Layout {
            segs: self.segs,
            changes: self.changes,
            pairs: self.pairs,
            summary: CompareLayout {
                left_rows: totals[LEFT],
                right_rows: totals[RIGHT],
                aligned_rows: totals[ALIGNED],
                identical: true,
                changes: 0,
                inserted_lines: self.counts.inserted,
                deleted_lines: self.counts.deleted,
                modified_lines: self.counts.modified,
                ruler_left: Vec::new(),
                ruler_right: Vec::new(),
                ruler_aligned: Vec::new(),
            },
        };
        layout.summary.changes = layout.changes.len() as u32;
        layout.summary.identical = layout.changes.is_empty();
        layout.summary.ruler_left = ruler(&layout, LEFT);
        layout.summary.ruler_right = ruler(&layout, RIGHT);
        layout.summary.ruler_aligned = ruler(&layout, ALIGNED);
        layout
    }
}

/// At most [`RULER_BUCKETS`] buckets over `axis`'s rows, each the strongest change in its
/// slice: `Modified` over `Inserted` / `Deleted` (the first seen wins a tie), nothing for
/// unchanged and folded rows. A block with no rows on this axis marks its insertion point.
fn ruler(layout: &Layout, axis: usize) -> Vec<Option<CompareSegmentKind>> {
    let total = layout.segs[layout.segment_count()].rows[axis];
    let buckets = total.min(RULER_BUCKETS);
    let mut out = vec![None; buckets as usize];
    if buckets == 0 {
        return out;
    }
    let bucket_of = |row: u32| (u64::from(row.min(total - 1)) * u64::from(buckets) / u64::from(total)) as usize;
    for block in &layout.changes {
        let kind = layout.segs[block.first as usize].kind;
        let range = RowRange {
            start: layout.segs[block.first as usize].rows[axis],
            end: layout.segs[block.past as usize].rows[axis],
        };
        let last = if range.end > range.start {
            range.end - 1
        } else {
            range.start
        };
        for slot in &mut out[bucket_of(range.start)..=bucket_of(last)] {
            if strength(kind) > slot.map_or(0, strength) {
                *slot = Some(kind);
            }
        }
    }
    out
}

fn strength(kind: CompareSegmentKind) -> u8 {
    match kind {
        CompareSegmentKind::Modified => 2,
        CompareSegmentKind::Inserted | CompareSegmentKind::Deleted => 1,
        CompareSegmentKind::Equal | CompareSegmentKind::Fold => 0,
    }
}
