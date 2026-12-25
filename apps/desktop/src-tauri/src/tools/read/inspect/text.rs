//! The text kind: a line window read through the viewer's own backends, or, with `find`,
//! the matching lines.
//!
//! `read_text` opens the backend the viewer would use (`file_viewer::headless`) and either
//! asks it for the requested lines, which `window_from_chunk` shapes into the model-facing
//! window (lines joined with `\n`, a trailing `\r` stripped, the caps applied, every cut
//! named), or hands it to `find::find_hits`. Never `range_read`: that stitches a selection
//! by UTF-16 offsets for the copy flow, and a line window needs none of it.

use std::sync::atomic::AtomicBool;

use serde::Serialize;

use super::find::{KeyScan, find_hits_within, prescan_for_private_key};
use super::held::FileAt;
use super::{MAX_LINE_CHARS, MAX_READ_ON_CHARS, MAX_WINDOW_CHARS, ReadFailure, TextAsk, TextContent, WindowOpts};
use crate::file_viewer::encoding::FileEncoding;
use crate::file_viewer::{ChunkEnd, FileViewerBackend, LineChunk, SeekTarget};
use crate::search::format_size;
use crate::tools::read::is_false;
use crate::tools::sensitive::{Protected, refuse_private_key_text};

/// A place in a text file, spelled as the parameters that read on from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextPosition {
    /// 1-based, counted as `startLine` counts.
    pub start_line: usize,
    /// 1-based, in characters.
    pub start_char: usize,
}

/// A window of lines from a text file, as the model reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextWindow {
    /// 1-based line the window starts at. Where `lineNumbersApproximate` is set, this is
    /// the backend's estimate, not the line asked for.
    pub start_line: usize,
    /// How many lines `content` holds, a cut one included.
    pub returned_lines: usize,
    /// The lines joined with `\n`. No trailing newline.
    pub content: String,
    /// `true` when the file goes on past the lines read, or the char cap stopped the join early.
    pub truncated: bool,
    /// `true` when at least one line was cut at [`MAX_LINE_CHARS`] (or [`MAX_READ_ON_CHARS`]):
    /// the model must know a minified bundle IS one line, without reading all of it.
    pub lines_cut: bool,
    /// Where the first cut line goes on: these two as `startLine` and `startChar` read on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut_at: Option<TextPosition>,
    /// The first line past the window, as `startLine`. Absent when nothing follows, and when the
    /// rows read ended inside one long line (then `cutAt` is the way on).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_line: Option<usize>,
    /// `true` when the deadline stopped the private-key pre-scan before this window's end, so
    /// the lines past `bytesScanned` were left out: they weren't checked.
    #[serde(skip_serializing_if = "is_false")]
    pub scan_incomplete: bool,
    /// Where the pre-scan stopped, when that cut this window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_scanned: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_scanned_human: Option<String>,
}

/// Open the viewer backend for `file` and answer `ask`.
///
/// A private key refuses the whole file, so both asks start with `find`'s pre-scan on
/// `open_scan_backend`. A `find` stays on that backend: the scan streams from byte 0 and numbers
/// lines exactly as it goes, so it needs no index. A window then rides `open_text_backend` (the
/// line index, for exact line seeking), so a window on a large file reads it twice, and the
/// pre-scan spends the deadline first: when it leaves too little for the index, the window falls
/// back to approximate line numbers.
pub(super) fn read_text(
    file: FileAt<'_>,
    encoding: FileEncoding,
    ask: &TextAsk,
    cancel: &AtomicBool,
) -> Result<TextContent, ReadFailure> {
    let scan_backend = file.scan_backend(encoding)?;
    let clean_until = match prescan_for_private_key(scan_backend.as_ref(), cancel)? {
        KeyScan::Clean => None,
        KeyScan::Found => return Err(Protected::PrivateKey.into()),
        KeyScan::StoppedAt(scanned) => Some(scanned),
    };
    match ask {
        TextAsk::Window(opts) => {
            drop(scan_backend);
            let opened = file.text_backend(encoding, cancel)?;
            let window = window_within(opened.backend.as_ref(), *opts, clean_until)?;
            Ok(TextContent {
                encoding: encoding.label().to_string(),
                total_lines: opened.backend.total_lines(),
                line_numbers_approximate: !opened.line_numbers_exact,
                window: Some(window),
                find: None,
            })
        }
        TextAsk::Find(matcher) => {
            let backend = scan_backend;
            Ok(TextContent {
                encoding: encoding.label().to_string(),
                total_lines: backend.total_lines(),
                line_numbers_approximate: false,
                window: None,
                find: Some(find_hits_within(backend.as_ref(), matcher, cancel, clean_until)?),
            })
        }
    }
}

/// The asked-for window, holding no line past `clean_until`, where a stopped pre-scan got to: a
/// key's body always follows its `BEGIN`, so what's before that byte is known clean and what's
/// after it isn't. The armor check over the fetched rows is on top of the pre-scan: it joins rows
/// the scan reads apart, so it sees armor straddling a segment break.
pub(super) fn window_within(
    backend: &dyn FileViewerBackend,
    opts: WindowOpts,
    clean_until: Option<u64>,
) -> Result<TextWindow, ReadFailure> {
    // One line more than the window tells us exactly whether more exist, on every backend,
    // without leaning on `total_lines` (unknown on the ByteSeek fallback). Not the call's cancel
    // flag: a deadline that stopped the pre-scan or the line index has set it, and this fetch is
    // bounded.
    let mut chunk = backend.get_lines(
        &SeekTarget::Row(opts.start_line - 1),
        opts.max_lines + 1,
        &AtomicBool::new(false),
    )?;
    refuse_private_key_text(&joined_rows(&chunk))?;
    let Some(limit) = clean_until else {
        return Ok(window_from_chunk(&chunk, opts, WindowCaps::DEFAULT));
    };
    let fetched = chunk.rows.len();
    let kept = rows_ending_by(&chunk, limit);
    chunk.rows.truncate(kept);
    if kept < fetched {
        // The cut chunk no longer reaches the end of the file, so its last row's newline
        // isn't the file's final one to show.
        chunk.end = ChunkEnd::CountReached;
    }
    let mut window = window_from_chunk(&chunk, opts, WindowCaps::DEFAULT);
    if kept < fetched {
        window.truncated = true;
    }
    // The extra row being the only one cut leaves every line asked for: nothing's missing.
    if kept < fetched && kept < opts.max_lines {
        window.scan_incomplete = true;
        window.bytes_scanned = Some(limit);
        window.bytes_scanned_human = Some(format_size(limit));
    }
    Ok(window)
}

/// How many of a chunk's leading rows end at or before `limit`.
fn rows_ending_by(chunk: &LineChunk, limit: u64) -> usize {
    let row_end = |index: usize| {
        chunk
            .rows
            .get(index + 1)
            .map_or(chunk.end_byte_offset, |next| next.byte_offset)
    };
    (0..chunk.rows.len())
        .take_while(|&index| row_end(index) <= limit)
        .count()
}

/// A chunk's rows as the file holds them: a row Cmdr broke at a segment boundary continues into
/// the next, so armor straddling one still reads whole.
fn joined_rows(chunk: &LineChunk) -> String {
    let mut text = String::new();
    for row in &chunk.rows {
        text.push_str(&row.text);
        if !row.continues {
            text.push('\n');
        }
    }
    text
}

/// What one window may hold, in chars.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WindowCaps {
    /// All of it.
    pub window: usize,
    /// One line, from its start.
    pub line: usize,
    /// The first line, when `start_char` reads on in it.
    pub read_on: usize,
}

impl WindowCaps {
    pub(crate) const DEFAULT: Self = Self {
        window: MAX_WINDOW_CHARS,
        line: MAX_LINE_CHARS,
        read_on: MAX_READ_ON_CHARS,
    };
}

/// Shape a chunk (fetched with `opts.max_lines + 1` rows) into a window. Pure.
///
/// ❗ The chunk holds ROWS: a line past the viewer's segment size is several, all but the last
/// with `continues` set. They're one line here, under one line cap, so `maxLines: 5` on a one-line
/// file is one bounded piece of it, ❌ never five pieces stitched with the gaps unsaid.
///
/// - A request past the end of the file is an empty window with `truncated: false`. The
///   exact backends clamp a past-the-end target to the last line, so the tell is
///   `total_lines` (when known) or an empty chunk.
/// - `truncated` is set when the chunk held more rows than the window (or its byte budget ended
///   it), or when the window cap stopped the join before every candidate line was emitted.
/// - Each line loses one trailing `\r` (the backends keep it on CRLF files; the model
///   gains nothing from it) and is cut at its cap, which sets `lines_cut` and `cut_at`.
/// - `opts.start_char` skips into the first line, across its rows when it's that long.
pub(crate) fn window_from_chunk(chunk: &LineChunk, opts: WindowOpts, caps: WindowCaps) -> TextWindow {
    let requested = opts.start_line - 1;
    let past_eof = (chunk.total_rows.is_exact() && requested >= chunk.total_rows.rows()) || chunk.rows.is_empty();
    let mut window = TextWindow {
        start_line: opts.start_line,
        returned_lines: 0,
        content: String::new(),
        truncated: false,
        lines_cut: false,
        cut_at: None,
        next_line: None,
        scan_incomplete: false,
        bytes_scanned: None,
        bytes_scanned_human: None,
    };
    if past_eof {
        return window;
    }
    window.start_line = chunk.first_row_number + 1;

    let candidates = chunk.rows.len().min(opts.max_lines);
    let mut chars_used = 0usize;
    let mut to_skip = opts.start_char - 1;
    let mut line_left = if to_skip > 0 { caps.read_on } else { caps.line };
    // Whether the row at hand goes on with the line before it, and whether that line was cut.
    let mut continuing = false;
    let mut line_was_cut = false;
    let mut stopped_at = None;
    for (index, row) in chunk.rows[..candidates].iter().enumerate() {
        let text = row.text.strip_suffix('\r').unwrap_or(&row.text);
        if !continuing {
            if index > 0 {
                line_left = caps.line;
                to_skip = 0;
                // The separator counts too; the first line always fits.
                let line_chars = text.chars().take(caps.line).count();
                if chars_used + 1 + line_chars > caps.window {
                    stopped_at = Some(index);
                    break;
                }
                window.content.push('\n');
                chars_used += 1;
            }
            window.returned_lines += 1;
            line_was_cut = false;
        }
        if !line_was_cut {
            let row_chars = text.chars().count();
            let piece_from = to_skip.min(row_chars);
            to_skip -= piece_from;
            let room = line_left.min(caps.window.saturating_sub(chars_used));
            let taken = (row_chars - piece_from).min(room);
            window.content.extend(text.chars().skip(piece_from).take(taken));
            chars_used += taken;
            line_left -= taken;
            if piece_from + taken < row_chars {
                line_was_cut = true;
                window.lines_cut = true;
                window.cut_at.get_or_insert(TextPosition {
                    start_line: window.start_line + index,
                    start_char: piece_from + taken + 1,
                });
            }
        }
        continuing = row.continues;
    }

    let consumed = stopped_at.unwrap_or(candidates);
    window.truncated = consumed < chunk.rows.len() || chunk.end == ChunkEnd::BudgetReached;
    if continuing && !line_was_cut {
        // The rows ran out inside a line, so it goes on at the next row's start (or past it, when
        // `start_char` pointed further than the rows read).
        window.lines_cut = true;
        window.cut_at.get_or_insert(TextPosition {
            start_line: window.start_line + consumed,
            start_char: to_skip + 1,
        });
    }
    if !continuing && consumed < chunk.rows.len() {
        window.next_line = Some(window.start_line + consumed);
    }
    // A window that reaches the end of a file ending in a newline carries that newline:
    // no empty row follows it, so the last row's own flag is where the fact lives.
    let reached_eof = consumed == chunk.rows.len() && chunk.end == ChunkEnd::EndOfFile && !line_was_cut;
    if reached_eof && chunk.rows.last().is_some_and(|row| row.ends_at_newline) {
        window.content.push('\n');
    }
    window
}

/// Cut `line` to `max` chars (never mid-codepoint), reporting whether it was cut.
pub(super) fn cut_chars(line: &str, max: usize) -> (&str, bool) {
    match line.char_indices().nth(max) {
        Some((byte_idx, _)) => (&line[..byte_idx], true),
        None => (line, false),
    }
}
