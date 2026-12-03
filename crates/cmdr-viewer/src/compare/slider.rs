//! Slides each ambiguous insert or delete to its most natural place: git's
//! `--indent-heuristic`, ported from xdiff's `xdl_change_compact` (git `xdiff/xdiffi.c`,
//! the version since git 2.14, read 2026-11-29).
//!
//! A block of inserted (or deleted) lines can often sit at several places with the same
//! diff: when the line just above the block equals its last line, the block slides up by
//! one, and so on. Myers picks one of these places arbitrarily, which is how a function
//! inserted between two others comes out starting at the previous function's closing
//! brace. Here, each side in turn:
//!
//! 1. Every block of changed lines slides up, then down, as far as it can, merging with
//!    any change it bumps into (repeated until its size settles).
//! 2. If it can sit opposite a change on the other side, it goes to the last such place
//!    (so a modification reads as one block, not a delete beside an insert).
//! 3. Otherwise the indent heuristic scores the two splits (above and below the block) at
//!    each place within the last 100 and picks the best: a split next to blank lines and
//!    before a less indented line wins.
//!
//! The scoring constants and rules are git's, unchanged, so a compare slides blocks exactly
//! where `git diff` does. O(n) over the lines plus O(1) work per slid position (each split
//! looks at most 20 blank lines away and 200 columns in).
//!
//! The changed-line marks keep a `false` sentinel before the first line and after the last,
//! as xdiff's do, so a group walk never needs a bounds check.

use super::diff::{LineKeyOptions, Op, same_key};
use super::text::TextSide;

/// Slides the blocks of `ops` (a diff of `left` against `right`) to their natural places.
/// Answers `ops` unchanged if they aren't a consistent script of these two sides.
pub(crate) fn slide(ops: Vec<Op>, left: &TextSide, right: &TextSide, options: LineKeyOptions) -> Vec<Op> {
    let Some((left_changed, right_changed)) = changed_marks(&ops, left.len(), right.len()) else {
        return ops;
    };
    let mut left_file = File {
        side: left,
        changed: left_changed,
        options,
    };
    let mut right_file = File {
        side: right,
        changed: right_changed,
        options,
    };
    if !has_change(&left_file) && !has_change(&right_file) {
        return ops;
    }
    if compact(&mut left_file, &mut right_file).is_err() || compact(&mut right_file, &mut left_file).is_err() {
        return ops;
    }
    rebuild(&left_file, &right_file).unwrap_or(ops)
}

/// One side: its lines and which are changed, with a `false` sentinel at each end
/// (`changed[i + 1]` is line `i`).
struct File<'a> {
    side: &'a TextSide,
    changed: Vec<bool>,
    options: LineKeyOptions,
}

impl File<'_> {
    fn lines(&self) -> usize {
        self.changed.len() - 2
    }

    /// Whether line `line` is changed; `-1` and `lines()` read the sentinels.
    fn is_changed(&self, line: isize) -> bool {
        self.changed[(line + 1) as usize]
    }

    fn set_changed(&mut self, line: usize, changed: bool) {
        self.changed[line + 1] = changed;
    }

    fn lines_match(&self, a: usize, b: usize) -> bool {
        same_key(self.side, a, b, self.options)
    }
}

fn has_change(file: &File<'_>) -> bool {
    file.changed.iter().any(|&changed| changed)
}

/// Each side's changed lines from `ops`, or `None` when the ops don't cover both sides
/// exactly once in order.
fn changed_marks(ops: &[Op], left_lines: usize, right_lines: usize) -> Option<(Vec<bool>, Vec<bool>)> {
    let mut left = vec![false; left_lines + 2];
    let mut right = vec![false; right_lines + 2];
    let (mut l, mut r) = (0usize, 0usize);
    let mark = |marks: &mut [bool], at: &mut usize, start: usize, len: usize| -> Option<()> {
        if start != *at || start + len > marks.len() - 2 {
            return None;
        }
        marks[start + 1..start + len + 1].fill(true);
        *at += len;
        Some(())
    };
    for op in ops {
        match *op {
            Op::Equal {
                left: ls,
                right: rs,
                len,
            } => {
                if ls != l || rs != r {
                    return None;
                }
                l += len;
                r += len;
            }
            Op::Removed { left: ls, len } => mark(&mut left, &mut l, ls, len)?,
            Op::Added { right: rs, len } => mark(&mut right, &mut r, rs, len)?,
            Op::Replaced {
                left: ls,
                left_len,
                right: rs,
                right_len,
            } => {
                mark(&mut left, &mut l, ls, left_len)?;
                mark(&mut right, &mut r, rs, right_len)?;
            }
        }
    }
    (l == left_lines && r == right_lines).then_some((left, right))
}

/// xdiff's `struct xdlgroup`: a block of changed lines `[start, end)`, or for an empty
/// group the unchanged line it sits above (`start == end`).
#[derive(Debug, Clone, Copy)]
struct Group {
    start: usize,
    end: usize,
}

/// xdiff reports a broken group sync as a `BUG`; here it gives up on sliding.
struct SyncBroken;

impl Group {
    /// `group_init`: the first group, possibly empty.
    fn first(file: &File<'_>) -> Self {
        let mut end = 0;
        while file.is_changed(end as isize) {
            end += 1;
        }
        Self { start: 0, end }
    }

    /// `group_next`: false past the last group.
    fn next(&mut self, file: &File<'_>) -> bool {
        if self.end == file.lines() {
            return false;
        }
        self.start = self.end + 1;
        self.end = self.start;
        while file.is_changed(self.end as isize) {
            self.end += 1;
        }
        true
    }

    /// `group_previous`: false before the first group.
    fn previous(&mut self, file: &File<'_>) -> bool {
        if self.start == 0 {
            return false;
        }
        self.end = self.start - 1;
        self.start = self.end;
        while file.is_changed(self.start as isize - 1) {
            self.start -= 1;
        }
        true
    }

    fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// `group_slide_down`: moves the block down one line if the line after it equals its
    /// first, absorbing a change it then touches.
    fn slide_down(&mut self, file: &mut File<'_>) -> bool {
        if self.end < file.lines() && file.lines_match(self.start, self.end) {
            file.set_changed(self.start, false);
            file.set_changed(self.end, true);
            self.start += 1;
            self.end += 1;
            while file.is_changed(self.end as isize) {
                self.end += 1;
            }
            true
        } else {
            false
        }
    }

    /// `group_slide_up`: the mirror of [`Self::slide_down`].
    fn slide_up(&mut self, file: &mut File<'_>) -> bool {
        if self.start > 0 && file.lines_match(self.start - 1, self.end - 1) {
            self.start -= 1;
            self.end -= 1;
            file.set_changed(self.start, true);
            file.set_changed(self.end, false);
            while file.is_changed(self.start as isize - 1) {
                self.start -= 1;
            }
            true
        } else {
            false
        }
    }
}

/// How far up from its lowest place the indent heuristic looks (`INDENT_HEURISTIC_MAX_SLIDING`).
const MAX_SLIDING: usize = 100;

/// `xdl_change_compact` for `file`, keeping `other`'s groups in step.
fn compact(file: &mut File<'_>, other: &mut File<'_>) -> Result<(), SyncBroken> {
    let mut g = Group::first(file);
    let mut go = Group::first(other);
    loop {
        if !g.is_empty() {
            let (groupsize, earliest_end, end_matching_other) = slide_fully(file, other, &mut g, &mut go)?;
            // The group sits as low as it can go; only upward shifts remain.
            if g.end == earliest_end {
                // It couldn't move at all.
            } else if end_matching_other.is_some() {
                // Back up to the last place it lines up with a change on the other side.
                while go.is_empty() {
                    if !g.slide_up(file) || !go.previous(other) {
                        return Err(SyncBroken);
                    }
                }
            } else {
                let best = best_shift(file, g.end, groupsize, earliest_end);
                while g.end > best {
                    if !g.slide_up(file) || !go.previous(other) {
                        return Err(SyncBroken);
                    }
                }
            }
        }
        if !g.next(file) {
            return Ok(());
        }
        if !go.next(other) {
            return Err(SyncBroken);
        }
    }
}

/// Slides `g` up as far as it goes, then down as far as it goes, until its size stops
/// changing (a slide may merge it with a neighbour). Answers its size, its end at the
/// highest place, and the last end at which it faced a non-empty group on the other side.
fn slide_fully(
    file: &mut File<'_>,
    other: &mut File<'_>,
    g: &mut Group,
    go: &mut Group,
) -> Result<(usize, usize, Option<usize>), SyncBroken> {
    loop {
        let groupsize = g.end - g.start;
        let mut end_matching_other = None;
        while g.slide_up(file) {
            if !go.previous(other) {
                return Err(SyncBroken);
            }
        }
        let earliest_end = g.end;
        if !go.is_empty() {
            end_matching_other = Some(g.end);
        }
        while g.slide_down(file) {
            if !go.next(other) {
                return Err(SyncBroken);
            }
            if !go.is_empty() {
                end_matching_other = Some(g.end);
            }
        }
        if groupsize == g.end - g.start {
            return Ok((groupsize, earliest_end, end_matching_other));
        }
    }
}

/// The group end (its lowest place `end`, its highest `earliest_end`) whose two splits
/// score best; on a tie the lower one wins, as in git.
fn best_shift(file: &File<'_>, end: usize, groupsize: usize, earliest_end: usize) -> usize {
    let mut shift = earliest_end;
    if end > groupsize && end - groupsize - 1 > shift {
        shift = end - groupsize - 1;
    }
    if end >= MAX_SLIDING && end - MAX_SLIDING > shift {
        shift = end - MAX_SLIDING;
    }
    let mut best: Option<(usize, SplitScore)> = None;
    for candidate in shift..=end {
        let mut score = SplitScore::default();
        score.add(&measure_split(file, candidate as isize));
        score.add(&measure_split(file, candidate as isize - groupsize as isize));
        if best.as_ref().is_none_or(|(_, best)| score.cmp(best) <= 0) {
            best = Some((candidate, score));
        }
    }
    best.map_or(end, |(shift, _)| shift)
}

const MAX_INDENT: i32 = 200;
const MAX_BLANKS: i32 = 20;

/// `struct split_measurement`: what surrounds a split before line `split`.
#[derive(Debug, Default)]
struct SplitMeasurement {
    /// The split is at the end of the file.
    end_of_file: bool,
    /// The indent of the line just after the split, `-1` if it's blank.
    indent: i32,
    /// How many blank lines sit just above the split.
    pre_blank: i32,
    /// The indent of the nearest non-blank line above, `-1` if none.
    pre_indent: i32,
    /// How many blank lines follow the line after the split.
    post_blank: i32,
    /// The indent of the nearest non-blank line after that, `-1` if none.
    post_indent: i32,
}

/// `get_indent`: a line's indent (a tab to the next multiple of 8), capped at
/// [`MAX_INDENT`], or `-1` for a line of only whitespace.
fn indent_of(file: &File<'_>, line: usize) -> i32 {
    let mut indent = 0;
    for &byte in file.side.line_bytes(line) {
        match byte {
            b' ' => indent += 1,
            b'\t' => indent += 8 - indent % 8,
            b'\n' | b'\r' | 0x0B | 0x0C => {}
            _ => return indent,
        }
        if indent >= MAX_INDENT {
            return MAX_INDENT;
        }
    }
    -1
}

/// `measure_split`.
fn measure_split(file: &File<'_>, split: isize) -> SplitMeasurement {
    let lines = file.lines() as isize;
    let mut m = SplitMeasurement::default();
    if split >= lines {
        m.end_of_file = true;
        m.indent = -1;
    } else {
        m.indent = indent_of(file, split as usize);
    }
    m.pre_indent = -1;
    let mut line = split - 1;
    while line >= 0 {
        m.pre_indent = indent_of(file, line as usize);
        if m.pre_indent != -1 {
            break;
        }
        m.pre_blank += 1;
        if m.pre_blank == MAX_BLANKS {
            m.pre_indent = 0;
            break;
        }
        line -= 1;
    }
    m.post_indent = -1;
    let mut line = split + 1;
    while line < lines {
        m.post_indent = indent_of(file, line as usize);
        if m.post_indent != -1 {
            break;
        }
        m.post_blank += 1;
        if m.post_blank == MAX_BLANKS {
            m.post_indent = 0;
            break;
        }
        line += 1;
    }
    m
}

const START_OF_FILE_PENALTY: i32 = 1;
const END_OF_FILE_PENALTY: i32 = 21;
const TOTAL_BLANK_WEIGHT: i32 = -30;
const POST_BLANK_WEIGHT: i32 = 6;
const RELATIVE_INDENT_PENALTY: i32 = -4;
const RELATIVE_INDENT_WITH_BLANK_PENALTY: i32 = 10;
const RELATIVE_OUTDENT_PENALTY: i32 = 24;
const RELATIVE_OUTDENT_WITH_BLANK_PENALTY: i32 = 17;
const RELATIVE_DEDENT_PENALTY: i32 = 23;
const RELATIVE_DEDENT_WITH_BLANK_PENALTY: i32 = 17;
const INDENT_WEIGHT: i32 = 60;

/// `struct split_score`: lower is better.
#[derive(Debug, Default, Clone, Copy)]
struct SplitScore {
    effective_indent: i32,
    penalty: i32,
}

impl SplitScore {
    /// `score_add_split`.
    fn add(&mut self, m: &SplitMeasurement) {
        if m.pre_indent == -1 && m.pre_blank == 0 {
            self.penalty += START_OF_FILE_PENALTY;
        }
        if m.end_of_file {
            self.penalty += END_OF_FILE_PENALTY;
        }
        // Blank lines after the split, the line right after it included.
        let post_blank = if m.indent == -1 { 1 + m.post_blank } else { 0 };
        let total_blank = m.pre_blank + post_blank;
        self.penalty += TOTAL_BLANK_WEIGHT * total_blank;
        self.penalty += POST_BLANK_WEIGHT * post_blank;
        let indent = if m.indent != -1 { m.indent } else { m.post_indent };
        let any_blanks = total_blank != 0;
        // -1 at the end of the file.
        self.effective_indent += indent;
        if indent == -1 || m.pre_indent == -1 {
            // No further adjustment.
        } else if indent > m.pre_indent {
            // Indented more than the line before it.
            self.penalty += if any_blanks {
                RELATIVE_INDENT_WITH_BLANK_PENALTY
            } else {
                RELATIVE_INDENT_PENALTY
            };
        } else if indent == m.pre_indent {
            // Same level as the line before it.
        } else if m.post_indent != -1 && m.post_indent > indent {
            // Indented less, and the next line more: likely a block's start.
            self.penalty += if any_blanks {
                RELATIVE_OUTDENT_WITH_BLANK_PENALTY
            } else {
                RELATIVE_OUTDENT_PENALTY
            };
        } else {
            // Indented less: likely the end of a block.
            self.penalty += if any_blanks {
                RELATIVE_DEDENT_WITH_BLANK_PENALTY
            } else {
                RELATIVE_DEDENT_PENALTY
            };
        }
    }

    /// `score_cmp`: negative when `self` is better.
    fn cmp(&self, other: &Self) -> i32 {
        let indents = (self.effective_indent > other.effective_indent) as i32
            - (self.effective_indent < other.effective_indent) as i32;
        INDENT_WEIGHT * indents + (self.penalty - other.penalty)
    }
}

/// The ops again from both sides' changed marks: unchanged lines pair up in order.
/// `None` if the counts of unchanged lines disagree (they can't, after a sound slide).
fn rebuild(left: &File<'_>, right: &File<'_>) -> Option<Vec<Op>> {
    let (n, m) = (left.lines(), right.lines());
    let changed_left = |i: usize| i < n && left.is_changed(i as isize);
    let changed_right = |j: usize| j < m && right.is_changed(j as isize);
    let mut ops = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n || j < m {
        if changed_left(i) || changed_right(j) {
            let (si, sj) = (i, j);
            while changed_left(i) {
                i += 1;
            }
            while changed_right(j) {
                j += 1;
            }
            ops.push(match (i - si, j - sj) {
                (len, 0) => Op::Removed { left: si, len },
                (0, len) => Op::Added { right: sj, len },
                (left_len, right_len) => Op::Replaced {
                    left: si,
                    left_len,
                    right: sj,
                    right_len,
                },
            });
        } else {
            let (si, sj) = (i, j);
            while i < n && j < m && !changed_left(i) && !changed_right(j) {
                i += 1;
                j += 1;
            }
            if i == si {
                return None;
            }
            ops.push(Op::Equal {
                left: si,
                right: sj,
                len: i - si,
            });
        }
    }
    Some(ops)
}
