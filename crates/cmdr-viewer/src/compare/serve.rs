//! One side's display rows as `compare_get_lines` answers them: the row's text slice, its
//! line number and ending, and on a `Modified` row its character marks.
//!
//! Marks are computed for the rows asked for, never at layout, from the pairs the layout
//! holds (`pairing.rs` paired every block once, when the diff was laid out), and cached per
//! line (`inline.rs`). A pair's two sides are marked together, so they agree. The cache
//! belongs to one layout and is dropped with it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::rt;

use super::inline::{PairLine, pair_marks, unpaired_marks};
use super::layout::{Layout, RowAt, side_index};
use super::text::{RowPiece, TextSide, row_pieces};
use super::{CompareLine, CompareSegmentKind, CompareSide, InlineRange, ROWS_PER_CALL, ROWS_TEXT_BUDGET};

/// Past this many cached lines' marks, the cache starts over.
const MARKS_CACHE_LINES: usize = 50_000;

/// Marks already worked out for this layout's modified lines, by side and line.
#[derive(Default)]
pub(crate) struct MarksCache {
    lines: HashMap<(usize, u32), Vec<InlineRange>>,
}

/// What serving rows reads besides the layout.
pub(crate) struct Serve<'a> {
    pub sides: [&'a TextSide; 2],
    pub layout: &'a Layout,
    pub marks: &'a Mutex<MarksCache>,
    pub ignore_whitespace: bool,
    /// How long working out marks may take before the answer stops short ([`MARKS_BUDGET`](super::MARKS_BUDGET)).
    pub marks_budget: Duration,
}

/// The last multi-row line's pieces, so a long line served over many rows is cut once.
struct PiecesCache {
    line: Option<u32>,
    pieces: Vec<RowPiece>,
}

impl Serve<'_> {
    /// Up to `count` of `side`'s rows from `from`, at most [`ROWS_PER_CALL`] and stopping
    /// once they hold [`ROWS_TEXT_BUDGET`] of text or working out their marks took longer
    /// than `marks_budget` (always at least one row). Empty past the last row.
    pub fn lines(&self, side: CompareSide, from: u32, count: u32) -> Vec<CompareLine> {
        let mut out = Vec::new();
        let mut text_bytes = 0usize;
        let mut marks_spent = Duration::ZERO;
        let mut pieces = PiecesCache {
            line: None,
            pieces: Vec::new(),
        };
        let end = from.saturating_add(count.min(ROWS_PER_CALL));
        let mut row = from;
        while row < end && text_bytes < ROWS_TEXT_BUDGET && marks_spent <= self.marks_budget {
            let Some(at) = self.layout.row_at(self.sides, side, row) else {
                break;
            };
            let line = self.line(side, at, &mut pieces, &mut marks_spent);
            text_bytes += line.text.len();
            out.push(line);
            row += 1;
        }
        out
    }

    /// One row; time spent working out its marks adds to `marks_spent`.
    fn line(&self, side: CompareSide, at: RowAt, pieces: &mut PiecesCache, marks_spent: &mut Duration) -> CompareLine {
        let (segment, kind, line, sub, line_rows) = match at {
            RowAt::Fold { fold } => {
                return CompareLine {
                    kind: CompareSegmentKind::Fold,
                    line_number: None,
                    text: String::new(),
                    inline: Vec::new(),
                    continues: false,
                    eol: None,
                    fold: Some(fold),
                };
            }
            RowAt::Line {
                segment,
                kind,
                line,
                sub,
                line_rows,
            } => (segment, kind, line, sub, line_rows),
        };
        let text_side = self.sides[side_index(side)];
        let full = text_side.line(line as usize);
        let piece = if line_rows == 1 {
            None
        } else {
            if pieces.line != Some(line) {
                pieces.pieces = row_pieces(full);
                pieces.line = Some(line);
            }
            pieces.pieces.get(sub as usize).copied()
        };
        let text = piece.map_or(full, |piece| &full[piece.byte_start..piece.byte_end]);
        let continues = sub + 1 < line_rows;
        let inline = if kind == CompareSegmentKind::Modified {
            let started = rt::now();
            let marks = self.marks_of(segment, side, line);
            *marks_spent += rt::since(started);
            clip(&marks, piece)
        } else {
            Vec::new()
        };
        CompareLine {
            kind,
            line_number: (sub == 0).then_some(line + 1),
            text: text.to_string(),
            inline,
            continues,
            eol: (!continues).then(|| text_side.ending(line as usize)),
            fold: None,
        }
    }

    /// Line `line` of `side` in a modified block (its segment `segment`): its marks against
    /// the partner the layout paired it with, or whole when it has none.
    fn marks_of(&self, segment: usize, side: CompareSide, line: u32) -> Vec<InlineRange> {
        let s = side_index(side);
        let mut cache = self.marks.lock_ignore_poison();
        if let Some(marks) = cache.lines.get(&(s, line)) {
            return marks.clone();
        }
        if cache.lines.len() > MARKS_CACHE_LINES {
            cache.lines.clear();
        }
        let (lefts, rights, pairs) = self.layout.block_of(segment);
        let starts = [lefts.start, rights.start];
        let lens = [lefts.end - lefts.start, rights.end - rights.start];
        let partner = pairs
            .partner(s, line - starts[s], lens[1 - s])
            .map(|offset| starts[1 - s] + offset);
        let Some(partner) = partner else {
            let marks = unpaired_marks(self.sides[s].line(line as usize));
            cache.lines.insert((s, line), marks.clone());
            return marks;
        };
        let (l, r) = if s == 0 { (line, partner) } else { (partner, line) };
        let pair_line = |s: usize, line: u32| PairLine {
            text: self.sides[s].line(line as usize),
            ending: self.sides[s].ending(line as usize),
        };
        let marks = pair_marks(pair_line(0, l), pair_line(1, r), self.ignore_whitespace);
        let mine = if s == 0 {
            marks.left.clone()
        } else {
            marks.right.clone()
        };
        cache.lines.insert((0, l), marks.left);
        cache.lines.insert((1, r), marks.right);
        mine
    }
}

/// The marks that fall inside `piece`, relative to its start (a one-row line keeps them as
/// they are). A row of a line that has marks, but none in this row, gets one empty range:
/// its marks being empty would mean only the ending differs.
fn clip(marks: &[InlineRange], piece: Option<RowPiece>) -> Vec<InlineRange> {
    let Some(piece) = piece else {
        return marks.to_vec();
    };
    let (from, to) = (piece.utf16_start as u32, piece.utf16_end as u32);
    let mut out: Vec<InlineRange> = marks
        .iter()
        .filter_map(|mark| {
            let start = mark.start.max(from);
            let end = (mark.start + mark.len).min(to);
            (start < end).then(|| InlineRange {
                start: start - from,
                len: end - start,
            })
        })
        .collect();
    if out.is_empty() && !marks.is_empty() {
        out.push(InlineRange { start: 0, len: 0 });
    }
    out
}
