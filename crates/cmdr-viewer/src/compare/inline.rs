//! The changed characters and words of one pair of lines, as UTF-16 ranges into each.
//!
//! Computed when rows are served, never at layout: a page of rows diffs at most a page
//! of pairs, each under [`INLINE_DEADLINE`], and a pair over [`INLINE_MAX_BYTES`] isn't
//! word-diffed at all: what lies between its shared head and tail is marked (linear, so a
//! multi-megabyte minified line answers in milliseconds).
//!
//! [`pair_marks`] is what a `Modified` row carries, with one rule the window relies on: a
//! line's marks are EMPTY exactly when it differs from its partner in nothing but its line
//! ending (the window then shows the ending as a tag). So whitespace is ignored in the
//! marks (a re-indented line doesn't light up), unless whitespace is ALL that changed and
//! "Ignore whitespace" is off, when the whitespace runs are marked; a line that still
//! differs with nothing to mark (a pure insertion on the other side, or whitespace the view
//! ignores) carries one empty range at its start; and so does a pair equal in text AND
//! ending (only the line diff's deadline fallback or a slider merge calls one modified), so
//! no false ending tag shows. An unpaired line is marked whole ([`unpaired_marks`]).
//!
//! A replaced word whose two spellings share a head or a tail (`value1` → `value2`) marks
//! only the characters between them.
//!
//! Tokens are our own: a run of letters and digits is one word, a run of whitespace is
//! one token, and every other character stands alone. Han, kana, and the other scripts
//! written without spaces count one character per token, so a changed character in a
//! Chinese sentence marks that character, not the sentence.
//!
//! **Decision**: a pair whose texts share less than [`INLINE_MIN_RATIO`] of their units
//! is marked as ONE range over each whole line (none for an empty line). **Why**: word
//! marks scattered over a line that's mostly new are noise, and an explicit whole-line
//! range keeps "no marks" meaning what it says: the texts are equal (a pair that
//! differs only in its line ending).

use super::diff::{Op, diff_tokens};
use super::{INLINE_DEADLINE, INLINE_MAX_BYTES, INLINE_MIN_RATIO, InlineRange, LineEnding};

/// Both cells' marks for one changed pair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InlineMarks {
    pub left: Vec<InlineRange>,
    pub right: Vec<InlineRange>,
}

/// One token of a line: its text and where it starts, in UTF-16 units.
#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    start: u32,
    units: u32,
}

impl Token<'_> {
    fn is_whitespace(&self) -> bool {
        self.text.chars().all(char::is_whitespace)
    }

    fn is_word(&self) -> bool {
        self.text.chars().all(|ch| class_of(ch) == Class::Word)
    }
}

/// One line of a changed pair: its text (no break) and how it ended.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PairLine<'a> {
    pub text: &'a str,
    pub ending: LineEnding,
}

/// A `Modified` row's marks for a pair of lines (see the module docs). `ignore_whitespace`
/// is the view's option.
pub(crate) fn pair_marks(left: PairLine<'_>, right: PairLine<'_>, ignore_whitespace: bool) -> InlineMarks {
    let empty_range = || vec![InlineRange { start: 0, len: 0 }];
    if left.text == right.text {
        // No marks would say "only the ending differs": true, or else one empty range each.
        if left.ending == right.ending {
            return InlineMarks {
                left: empty_range(),
                right: empty_range(),
            };
        }
        return InlineMarks::default();
    }
    let mut marks = if left.text.len() > INLINE_MAX_BYTES || right.text.len() > INLINE_MAX_BYTES {
        between_shared_ends(left.text, right.text)
    } else {
        let marks = inline_marks(left.text, right.text, true);
        if marks.left.is_empty() && marks.right.is_empty() && !ignore_whitespace {
            inline_marks(left.text, right.text, false)
        } else {
            marks
        }
    };
    for side in [&mut marks.left, &mut marks.right] {
        if side.is_empty() {
            *side = empty_range();
        }
    }
    marks
}

/// Marks what lies between two texts' shared head and tail: the cheap answer for a pair
/// too big to word-diff.
fn between_shared_ends(left: &str, right: &str) -> InlineMarks {
    let (head, tail) = shared_ends(left, right);
    let mut marks = InlineMarks::default();
    for (ranges, text) in [(&mut marks.left, left), (&mut marks.right, right)] {
        let units = text.encode_utf16().count() as u32;
        push_range(ranges, head, units - head - tail);
    }
    marks
}

/// The marks of a `Modified` line facing no line: the whole line, or for an empty line one
/// empty range (so it still reads as changed, not as a line-ending difference).
pub(crate) fn unpaired_marks(text: &str) -> Vec<InlineRange> {
    let units = text.encode_utf16().count() as u32;
    vec![InlineRange { start: 0, len: units }]
}

/// Marks what changed between `left` and `right`. `ignore_whitespace` leaves changed
/// whitespace unmarked, as the line diff ignored it.
pub(crate) fn inline_marks(left: &str, right: &str, ignore_whitespace: bool) -> InlineMarks {
    let left_tokens = tokens(left);
    let right_tokens = tokens(right);
    let left_texts: Vec<&str> = left_tokens.iter().map(|t| t.text).collect();
    let right_texts: Vec<&str> = right_tokens.iter().map(|t| t.text).collect();
    let ops = diff_tokens(&left_texts, &right_texts, INLINE_DEADLINE);

    let left_units = units_of(&left_tokens);
    let right_units = units_of(&right_tokens);
    let equal_units: u32 = ops
        .iter()
        .filter_map(|op| match *op {
            Op::Equal { left, len, .. } => Some(units_of(&left_tokens[left..left + len])),
            _ => None,
        })
        .sum();
    let total = left_units + right_units;
    let ratio = if total == 0 {
        1.0
    } else {
        2.0 * f64::from(equal_units) / f64::from(total)
    };
    if ratio < INLINE_MIN_RATIO {
        return InlineMarks {
            left: whole(left_units),
            right: whole(right_units),
        };
    }

    let mut marks = Marker::default();
    for op in ops {
        match op {
            Op::Equal { .. } => {}
            Op::Removed { left, len } => marks.left(&left_tokens[left..left + len], ignore_whitespace),
            Op::Added { right, len } => marks.right(&right_tokens[right..right + len], ignore_whitespace),
            Op::Replaced {
                left,
                left_len,
                right,
                right_len,
            } => {
                let (l, r) = (
                    &left_tokens[left..left + left_len],
                    &right_tokens[right..right + right_len],
                );
                match (l, r) {
                    ([a], [b]) if a.is_word() && b.is_word() => marks.refined(a, b),
                    _ => {
                        marks.left(l, ignore_whitespace);
                        marks.right(r, ignore_whitespace);
                    }
                }
            }
        }
    }
    marks.0
}

/// How many UTF-16 units `a` and `b` share at their heads and then at their tails (never
/// overlapping, never splitting a character).
fn shared_ends(a: &str, b: &str) -> (u32, u32) {
    let mut head = 0u32;
    let mut head_chars = 0usize;
    for (x, y) in a.chars().zip(b.chars()) {
        if x != y {
            break;
        }
        head += x.len_utf16() as u32;
        head_chars += 1;
    }
    let (a_rest, b_rest) = (a.chars().count() - head_chars, b.chars().count() - head_chars);
    let mut tail = 0u32;
    for (x, y) in a.chars().rev().zip(b.chars().rev()).take(a_rest.min(b_rest)) {
        if x != y {
            break;
        }
        tail += x.len_utf16() as u32;
    }
    (head, tail)
}

fn units_of(tokens: &[Token<'_>]) -> u32 {
    tokens.iter().map(|t| t.units).sum()
}

fn whole(units: u32) -> Vec<InlineRange> {
    if units == 0 {
        return Vec::new();
    }
    vec![InlineRange { start: 0, len: units }]
}

/// Collects marked tokens into ranges, merging touching ones.
#[derive(Default)]
struct Marker(InlineMarks);

impl Marker {
    fn left(&mut self, tokens: &[Token<'_>], ignore_whitespace: bool) {
        mark(&mut self.0.left, tokens, ignore_whitespace);
    }

    fn right(&mut self, tokens: &[Token<'_>], ignore_whitespace: bool) {
        mark(&mut self.0.right, tokens, ignore_whitespace);
    }

    /// One word replaced by another: only what lies between their shared head and tail.
    fn refined(&mut self, a: &Token<'_>, b: &Token<'_>) {
        let (head, tail) = shared_ends(a.text, b.text);
        push_range(&mut self.0.left, a.start + head, a.units - head - tail);
        push_range(&mut self.0.right, b.start + head, b.units - head - tail);
    }
}

/// Adds `[start, start + len)`, merged into the last range when they touch.
fn push_range(ranges: &mut Vec<InlineRange>, start: u32, len: u32) {
    if len == 0 {
        return;
    }
    match ranges.last_mut() {
        Some(last) if last.start + last.len == start => last.len += len,
        _ => ranges.push(InlineRange { start, len }),
    }
}

fn mark(ranges: &mut Vec<InlineRange>, tokens: &[Token<'_>], ignore_whitespace: bool) {
    for token in tokens {
        if ignore_whitespace && token.is_whitespace() {
            continue;
        }
        push_range(ranges, token.start, token.units);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Single,
}

fn class_of(ch: char) -> Class {
    if ch.is_whitespace() {
        Class::Space
    } else if (ch.is_alphanumeric() || ch == '_') && !written_without_spaces(ch) {
        Class::Word
    } else {
        Class::Single
    }
}

/// Han, kana, and the other CJK blocks, plus the supplementary ideograph planes.
fn written_without_spaces(ch: char) -> bool {
    matches!(ch, '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut out: Vec<Token<'_>> = Vec::new();
    let mut previous: Option<Class> = None;
    let mut byte_start = 0usize;
    let mut unit = 0u32;
    for (byte, ch) in text.char_indices() {
        let class = class_of(ch);
        let joins = class != Class::Single && previous == Some(class);
        if !joins && byte > 0 {
            push_token(&mut out, text, byte_start, byte, unit);
            byte_start = byte;
        }
        previous = Some(class);
        unit += ch.len_utf16() as u32;
    }
    if !text.is_empty() {
        push_token(&mut out, text, byte_start, text.len(), unit);
    }
    out
}

/// Pushes `text[from..to]`, which ends at UTF-16 unit `end_unit`.
fn push_token<'a>(out: &mut Vec<Token<'a>>, text: &'a str, from: usize, to: usize, end_unit: u32) {
    let piece = &text[from..to];
    let units = piece.encode_utf16().count() as u32;
    out.push(Token {
        text: piece,
        start: end_unit - units,
        units,
    });
}
