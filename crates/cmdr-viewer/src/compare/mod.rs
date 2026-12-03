//! Compare by content (#1135): two files side by side, tied together block by block with
//! the changed characters marked, or scanned byte for byte when either is binary.
//!
//! A compare is a session of its own, beside the viewer's (`session.rs`), opened per
//! compare window and freed by the same `close_session` choke point. The pieces:
//!
//! - `open.rs`: one side's file, opened the way a text session opens it.
//! - `text.rs`: a side read whole, decoded, and split into lines.
//! - `diff.rs`: the line diff (the only file that names `similar`).
//! - `slider.rs`: slides each ambiguous insert or delete to its natural boundary (git's
//!   indent heuristic).
//! - `layout.rs`: the diff as segments over each side's display rows and the aligned rows,
//!   with folds, change numbers, the rulers, and the summary.
//! - `serve.rs`: one side's display rows, as `compare_get_lines` answers them.
//! - `pairing.rs`: which lines of a modified block face each other, by similarity.
//! - `inline.rs`: the changed characters and words of one pair, in UTF-16 units.
//! - `bytes.rs`: the byte scan.
//! - `session.rs`: the `Viewer` methods and the compare session itself.
//!
//! `DETAILS.md` § "Compare by content" has the flow and the decisions.

mod bytes;
mod diff;
mod inline;
mod layout;
mod open;
mod pairing;
mod serve;
pub(crate) mod session;
mod slider;
mod text;
mod types;

#[cfg(test)]
mod bench;
#[cfg(test)]
mod bytes_test;
#[cfg(test)]
mod diff_test;
#[cfg(test)]
mod inline_test;
#[cfg(test)]
mod layout_test;
#[cfg(test)]
mod pairing_test;
#[cfg(test)]
mod serve_test;
#[cfg(test)]
mod session_test;
#[cfg(test)]
mod slider_test;
#[cfg(test)]
mod text_test;

use std::time::Duration;

pub use bytes::first_difference;
pub use session::{CompareOpenWatch, CompareRequest};
pub use types::*;

/// The biggest side the text diff reads whole. Past it the window offers the byte scan.
pub(crate) const TEXT_COMPARE_MAX_BYTES: u64 = 50 * 1024 * 1024;

/// The most lines a side may have for the text diff.
pub(crate) const TEXT_COMPARE_MAX_LINES: u64 = 1_000_000;

/// Unchanged lines kept visible on each side of a change when a long unchanged run folds.
pub(crate) const CONTEXT_LINES: u32 = 3;

/// How long the line diff may search before it settles for a coarser (still valid) answer.
pub(crate) const DIFF_DEADLINE: Duration = Duration::from_secs(5);

/// How long one changed pair's word diff may search, so a page of rows stays quick.
pub(crate) const INLINE_DEADLINE: Duration = Duration::from_millis(20);

/// Past this many bytes on either side, a changed pair isn't word-diffed: what lies between
/// the texts' shared head and tail is marked instead, so one huge line (a minified bundle)
/// can't hold up a rows answer.
pub(crate) const INLINE_MAX_BYTES: usize = 256 * 1024;

/// How long one `compare_get_lines` call may spend working out marks before it answers with
/// the rows served so far (always at least one), well inside the host's request timeout.
pub(crate) const MARKS_BUDGET: Duration = Duration::from_millis(300);

/// How much a read or a scan asks its source for at a time.
pub(crate) const READ_CHUNK: usize = 1024 * 1024;

/// Below this share of unchanged text, a changed pair is marked changed as a whole: word
/// marks over a line that's mostly new only add noise.
pub(crate) const INLINE_MIN_RATIO: f64 = 0.3;

/// The most UTF-16 units one display row holds; a longer line continues on further rows.
pub(crate) const SEGMENT_UTF16: usize = 20_000;

/// The most rows one `compare_get_lines` call answers; the window asks again from where it
/// stopped.
pub(crate) const ROWS_PER_CALL: u32 = 1_000;

/// Past this much row text, a `compare_get_lines` call stops early (after at least one row),
/// so a page of 20,000-unit rows stays a bounded answer.
pub(crate) const ROWS_TEXT_BUDGET: usize = 4 * 1024 * 1024;

/// The widest window of rows one `compare_get_segments` call covers; past it the window is
/// cut short and the caller walks on from what the answer reached.
pub(crate) const SEGMENTS_WINDOW_MAX: u32 = 10_000;

/// How many buckets each overview ruler has (fewer when an axis has fewer rows).
pub(crate) const RULER_BUCKETS: u32 = 512;

/// The most bytes `compare_bytes` answers in one call.
pub(crate) const COMPARE_BYTES_MAX: usize = 64 * 1024;
