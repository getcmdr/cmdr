//! One side of a text compare: the whole file read through its held handle, decoded
//! the way the viewer decodes it, and split into lines that remember how they ended.

use crate::encoding::{DETECT_HEAD_BYTES, FileEncoding, decode_line, detect_from_head};
use crate::source::OpenedFile;
use crate::worker;

use super::{
    CompareError, CompareSide, LineEnding, READ_CHUNK, SEGMENT_UTF16, TEXT_COMPARE_MAX_BYTES, TEXT_COMPARE_MAX_LINES,
};

// A decoded byte takes at most three UTF-8 bytes (U+FFFD, a Windows-1252 `€`, half a
// UTF-16 unit), so a capped side's offsets always fit a `u32`.
const _: () = assert!(TEXT_COMPARE_MAX_BYTES * 3 < u32::MAX as u64);

/// A side's decoded text and its lines.
pub(crate) struct TextSide {
    text: String,
    /// Where each line ends in `text`, its line break included: the next line's start.
    /// One `u32` a line (a line's break is read back from the text), so the 1,000,000-line
    /// cap holds 4 MB of lines, not the 12 MB of a start, an end, and an ending each.
    ends: Vec<u32>,
    /// The lines that take more than one display row, ascending, with their rows: only a
    /// line over [`SEGMENT_UTF16`] bytes can, so this is sparse (empty for most files).
    multi_row: Vec<(u32, u32)>,
    /// `multi_row`'s extra rows (its rows less one) summed before each entry, plus the
    /// total, so the extra rows of any line range are two binary searches.
    extra_before: Vec<u32>,
    pub encoding: FileEncoding,
}

impl TextSide {
    /// Splits decoded `text` into lines. A final line break ends the last line; no empty
    /// line follows it (as in the viewer, `rows.rs`). A `\r` before a `\n` belongs to the
    /// break; a lone `\r` is text.
    pub fn from_text(text: String, encoding: FileEncoding) -> Self {
        let bytes = text.as_bytes();
        let mut ends: Vec<u32> = memchr::memchr_iter(b'\n', bytes)
            .map(|newline| newline as u32 + 1)
            .collect();
        if ends.last().map_or(0, |&end| end as usize) < bytes.len() {
            ends.push(bytes.len() as u32);
        }
        let mut side = Self {
            text,
            ends,
            multi_row: Vec::new(),
            extra_before: vec![0],
            encoding,
        };
        side.count_multi_row();
        side
    }

    /// Fills `multi_row` and `extra_before`: a walk over the line ends, and a UTF-16 count
    /// of each line over [`SEGMENT_UTF16`] bytes (a byte is at most one unit, so no shorter
    /// line can need a second row).
    fn count_multi_row(&mut self) {
        let mut start = 0u32;
        let mut extra = 0u32;
        for (index, &end) in self.ends.iter().enumerate() {
            if (end - start) as usize > SEGMENT_UTF16 {
                let rows = row_count(self.line(index));
                if rows > 1 {
                    self.multi_row.push((index as u32, rows));
                    extra += rows - 1;
                    self.extra_before.push(extra);
                }
            }
            start = end;
        }
    }

    /// The lines that take more than one display row, ascending, with their rows.
    pub fn multi_row_lines(&self) -> &[(u32, u32)] {
        &self.multi_row
    }

    /// Where `lines` sit in [`Self::multi_row_lines`]: the entries inside the range.
    pub fn multi_row_within(&self, lines: std::ops::Range<u32>) -> std::ops::Range<usize> {
        let at = |line: u32| self.multi_row.partition_point(|&(l, _)| l < line);
        at(lines.start)..at(lines.end)
    }

    /// The display rows of `lines`.
    pub fn rows_of(&self, lines: std::ops::Range<u32>) -> u32 {
        let within = self.multi_row_within(lines.clone());
        lines.end - lines.start + self.extra_before[within.end] - self.extra_before[within.start]
    }

    /// The extra rows (rows less one) of `multi_row` entries before entry `index`.
    pub fn extra_before(&self, index: usize) -> u32 {
        self.extra_before[index]
    }

    /// The display rows of line `line`.
    pub fn line_rows(&self, line: u32) -> u32 {
        match self.multi_row.binary_search_by_key(&line, |&(l, _)| l) {
            Ok(index) => self.multi_row[index].1,
            Err(_) => 1,
        }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Line `index`'s text, without its line break.
    pub fn line(&self, index: usize) -> &str {
        let (start, end, _) = self.span(index);
        &self.text[start..end]
    }

    /// Line `index`'s bytes, without its line break: [`Self::line`] without the
    /// character-boundary checks, for the diff's key comparisons.
    pub fn line_bytes(&self, index: usize) -> &[u8] {
        let (start, end, _) = self.span(index);
        &self.text.as_bytes()[start..end]
    }

    pub fn ending(&self, index: usize) -> LineEnding {
        self.span(index).2
    }

    /// Line `index`'s start and end (its break excluded) and how it ended.
    fn span(&self, index: usize) -> (usize, usize, LineEnding) {
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before] as usize);
        let end = self.ends[index] as usize;
        let line = &self.text.as_bytes()[start..end];
        match line {
            [.., b'\r', b'\n'] => (start, end - 2, LineEnding::CrLf),
            [.., b'\n'] => (start, end - 1, LineEnding::Lf),
            _ => (start, end, LineEnding::None),
        }
    }
}

/// Refuses a side too big for the text diff, before a byte of it is read.
pub(crate) fn check_size(side: CompareSide, size: u64) -> Result<(), CompareError> {
    if size > TEXT_COMPARE_MAX_BYTES {
        return Err(too_large(side, size, None));
    }
    Ok(())
}

fn too_large(side: CompareSide, size: u64, lines: Option<u64>) -> CompareError {
    CompareError::TooLargeForText {
        side,
        size,
        lines,
        max_bytes: TEXT_COMPARE_MAX_BYTES,
        max_lines: TEXT_COMPARE_MAX_LINES,
    }
}

/// One side read and decoded on its own: [`read_bytes`] then the decode (tests; the session
/// reads both sides, then decodes them at once with [`decode_pair`]).
#[cfg(test)]
pub(crate) fn read_side(
    opened: &OpenedFile,
    side: CompareSide,
    cancelled: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(u64),
) -> Result<TextSide, CompareError> {
    let bytes = read_bytes(opened, side, cancelled, on_progress)?;
    decode_side(side, opened.total_bytes, bytes)
}

/// Reads `opened` whole in [`READ_CHUNK`] pieces, telling `on_progress` the bytes read so
/// far and stopping once `cancelled` says so. Refuses a side over the size cap before any
/// is read.
pub(crate) fn read_bytes(
    opened: &OpenedFile,
    side: CompareSide,
    cancelled: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(u64),
) -> Result<Vec<u8>, CompareError> {
    check_size(side, opened.total_bytes)?;
    read_whole(opened, side, cancelled, on_progress)
}

/// One side's bytes, read whole, and the file's size (which the line cap's refusal names).
pub(crate) struct ReadSide {
    pub side: CompareSide,
    pub size: u64,
    pub bytes: Vec<u8>,
}

/// Decodes and splits both sides at once: each is a whole-file pass of its own, so the
/// pair costs the slower side rather than the sum.
pub(crate) fn decode_pair(left: ReadSide, right: ReadSide) -> Result<(TextSide, TextSide), CompareError> {
    let (left, right) = worker::both(
        || decode_side(left.side, left.size, left.bytes),
        || decode_side(right.side, right.size, right.bytes),
    );
    Ok((left?, right?))
}

/// A side's decode: the encoding sniffed from the head, the BOM dropped, the text split
/// into lines. Refuses a side over the line cap.
fn decode_side(side: CompareSide, size: u64, bytes: Vec<u8>) -> Result<TextSide, CompareError> {
    let encoding = detect_from_head(&bytes[..bytes.len().min(DETECT_HEAD_BYTES)]);
    let decoded = TextSide::from_text(decode_whole(bytes, encoding), encoding);
    if decoded.len() as u64 > TEXT_COMPARE_MAX_LINES {
        return Err(too_large(side, size, Some(decoded.len() as u64)));
    }
    Ok(decoded)
}

/// `decode_line` over a whole file, BOM dropped. Valid UTF-8 becomes the text in place,
/// with no second copy of the file; anything else decodes as the viewer decodes it.
fn decode_whole(mut bytes: Vec<u8>, encoding: FileEncoding) -> String {
    let bom = if bytes.starts_with(encoding.bom_bytes()) {
        encoding.bom_bytes().len()
    } else {
        0
    };
    if !encoding.is_utf8_family() {
        return decode_line(&bytes[bom..], encoding);
    }
    bytes.drain(..bom);
    String::from_utf8(bytes).unwrap_or_else(|invalid| decode_line(invalid.as_bytes(), encoding))
}

fn read_whole(
    opened: &OpenedFile,
    side: CompareSide,
    cancelled: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(u64),
) -> Result<Vec<u8>, CompareError> {
    let total = opened.total_bytes as usize;
    let mut bytes = vec![0u8; total];
    let mut filled = 0usize;
    while filled < total {
        if cancelled() {
            return Err(CompareError::Cancelled);
        }
        let end = (filled + READ_CHUNK).min(total);
        let read = opened
            .source
            .read_at(filled as u64, &mut bytes[filled..end])
            .map_err(|error| CompareError::Side { side, error })?;
        if read == 0 {
            break; // the file shrank under us: compare what's there
        }
        filled += read;
        on_progress(filled as u64);
    }
    bytes.truncate(filled);
    Ok(bytes)
}

/// One display row's slice of a line: its bytes, and its UTF-16 units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowPiece {
    pub byte_start: usize,
    pub byte_end: usize,
    pub utf16_start: usize,
    pub utf16_end: usize,
}

/// How many display rows `text` takes.
pub(crate) fn row_count(text: &str) -> u32 {
    // A UTF-8 byte is at most one UTF-16 unit, so a short line needs no walk.
    if text.len() <= SEGMENT_UTF16 {
        return 1;
    }
    row_pieces(text).len() as u32
}

/// `text` cut into rows of at most [`SEGMENT_UTF16`] units, never inside a surrogate pair.
/// An empty line is one empty row.
pub(crate) fn row_pieces(text: &str) -> Vec<RowPiece> {
    let mut out = Vec::new();
    let mut current = RowPiece {
        byte_start: 0,
        byte_end: 0,
        utf16_start: 0,
        utf16_end: 0,
    };
    for (byte, ch) in text.char_indices() {
        let units = ch.len_utf16();
        if current.utf16_end - current.utf16_start + units > SEGMENT_UTF16 {
            out.push(current);
            current = RowPiece {
                byte_start: byte,
                byte_end: byte,
                utf16_start: current.utf16_end,
                utf16_end: current.utf16_end,
            };
        }
        current.byte_end = byte + ch.len_utf8();
        current.utf16_end += units;
    }
    out.push(current);
    out
}
