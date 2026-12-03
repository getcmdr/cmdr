//! The compare window's wire vocabulary: what `compare_*` commands take and answer.
//!
//! This file is the contract between the Rust core (`compare/`), the IPC layer
//! (`apps/desktop/src-tauri/src/commands/file_compare.rs`), and the compare window
//! (`apps/desktop/src/routes/compare/`). Every text offset is UTF-16 code units, like
//! `SearchMatch`, so the frontend slices JS strings with them directly.

use serde::{Deserialize, Serialize};

use crate::ViewerError;
use crate::encoding::FileEncoding;

/// Which side of the compare a value belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompareSide {
    Left,
    Right,
}

/// What the person asked for. `Auto` diffs text and falls back to bytes when either
/// side is binary; `Bytes` skips the text diff (offered when text is over the cap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompareMode {
    Auto,
    Bytes,
}

/// How the text diff is computed and laid out. Changing these re-lays out (and,
/// for the two `ignore_*` flags, re-diffs) in Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareView {
    /// Lines that differ only in spaces and tabs count as equal.
    pub ignore_whitespace: bool,
    /// A CRLF line and an LF line with the same text count as equal.
    pub ignore_line_endings: bool,
    /// Show every unchanged line instead of folding long unchanged runs.
    pub show_all: bool,
    /// Folds the person expanded, by `CompareFold::fold_id`.
    pub expanded_folds: Vec<u32>,
}

/// Which comparison ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompareKind {
    Text,
    Bytes,
}

/// One side's facts, for the toolbar.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareFileInfo {
    pub file_name: String,
    pub total_bytes: u64,
    /// The encoding the text was decoded with (`None` for a byte compare).
    pub encoding: Option<FileEncoding>,
}

/// A text compare's shape after layout.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareLayout {
    pub left_rows: u32,
    pub right_rows: u32,
    pub aligned_rows: u32,
    pub identical: bool,
    /// Number of change blocks.
    pub changes: u32,
    // Lines only on the right.
    pub inserted_lines: u32,
    // Lines only on the left.
    pub deleted_lines: u32,
    // Lines in modified blocks, counted on the left.
    pub modified_lines: u32,
    /// 512-bucket overview of each side's rows: the strongest kind in each bucket (Modified > Inserted/Deleted), `None` = no change.
    pub ruler_left: Vec<Option<CompareSegmentKind>>,
    pub ruler_right: Vec<Option<CompareSegmentKind>>,
    /// The same overview over the aligned rows.
    pub ruler_aligned: Vec<Option<CompareSegmentKind>>,
}

/// A byte compare's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ByteVerdict {
    pub left_size: u64,
    pub right_size: u64,
    /// The first offset where the bytes differ, within the shorter file. `None`
    /// when the common prefix is identical (the files are identical if the sizes
    /// match too).
    pub first_difference: Option<u64>,
}

/// What `compare_open` answers.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareOpenResult {
    pub session_id: String,
    pub kind: CompareKind,
    pub left: CompareFileInfo,
    pub right: CompareFileInfo,
    /// Set for `CompareKind::Text`.
    pub layout: Option<CompareLayout>,
    /// Set for `CompareKind::Bytes`.
    pub bytes: Option<ByteVerdict>,
}

/// A changed stretch within a cell's text, in UTF-16 code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InlineRange {
    pub start: u32,
    pub len: u32,
}

/// How a source line ended, so a difference in line endings alone stays visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LineEnding {
    Lf,
    CrLf,
    /// The file's last line, with no line break after it.
    None,
}

/// A folded run of unchanged lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareFold {
    pub fold_id: u32,
    pub hidden_lines: u32,
}

/// What a segment, or a row inside it, is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompareSegmentKind {
    Equal,
    Fold,
    Inserted,
    Deleted,
    Modified,
}

impl CompareSegmentKind {
    /// Whether this is a change block (`Inserted`, `Deleted`, or `Modified`).
    pub fn is_change(self) -> bool {
        matches!(self, Self::Inserted | Self::Deleted | Self::Modified)
    }
}

/// Which row space a position is in: one side's rows, or the aligned view's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompareAxis {
    Left,
    Right,
    Aligned,
}

impl From<CompareSide> for CompareAxis {
    fn from(side: CompareSide) -> Self {
        match side {
            CompareSide::Left => Self::Left,
            CompareSide::Right => Self::Right,
        }
    }
}

/// A half-open range of one side's display rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RowRange {
    pub start: u32,
    pub end: u32,
}

impl RowRange {
    pub fn len(&self) -> u32 {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.end == self.start
    }
}

/// A run of rows tying the two sides together (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareSegment {
    pub kind: CompareSegmentKind,
    pub left: RowRange,
    pub right: RowRange,
    pub aligned: RowRange,
    /// The change's 1-based number for `Inserted` / `Deleted` / `Modified`, else `None`.
    pub change: Option<u32>,
    /// Set for `Fold`.
    pub fold: Option<CompareFold>,
}

impl CompareSegment {
    /// This segment's range on `axis`.
    pub fn on(&self, axis: CompareAxis) -> RowRange {
        match axis {
            CompareAxis::Left => self.left,
            CompareAxis::Right => self.right,
            CompareAxis::Aligned => self.aligned,
        }
    }
}

/// The segments overlapping a window of one axis's rows, in file order.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareSegmentsChunk {
    pub axis: CompareAxis,
    /// Segments overlapping `[from_row, to_row)` on `axis`, plus the one just before and the one just after (when they exist), so the frontend can draw a ribbon that enters or leaves the window.
    pub segments: Vec<CompareSegment>,
}

/// One display row of one side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareLine {
    pub kind: CompareSegmentKind,
    /// The file's 1-based line number; `None` on a fold row and on a continuation row after the first.
    pub line_number: Option<u32>,
    pub text: String,
    /// Changed spans within `text`, UTF-16 units, only on `Modified` rows (character/word level, whitespace-insensitive).
    pub inline: Vec<InlineRange>,
    /// More rows of the same line follow.
    pub continues: bool,
    /// The line's ending, on its last row (`none` when the file ends without one); `None` on a fold row.
    pub eol: Option<LineEnding>,
    /// Set on a fold row.
    pub fold: Option<CompareFold>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareLinesChunk {
    pub side: CompareSide,
    pub first_row: u32,
    /// May be shorter than asked (row and byte budgets); empty past the end.
    pub rows: Vec<CompareLine>,
}

/// Where a change-navigation step landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareChangeTarget {
    /// 1-based change number.
    pub change: u32,
    pub left_row: u32,
    pub right_row: u32,
    pub aligned_row: u32,
}

/// Why a compare couldn't open or answer. The frontend branches on `kind`, ❌ never
/// on a message.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompareError {
    /// One side couldn't be opened or read, for the viewer's own typed reason
    /// (`NeedsPassword`, `TooLargeToPreview`, `NotFound`, …).
    Side {
        side: CompareSide,
        error: ViewerError,
    },
    /// A side is too big for the text diff. The window offers the byte compare.
    TooLargeForText {
        side: CompareSide,
        size: u64,
        lines: Option<u64>,
        max_bytes: u64,
        max_lines: u64,
    },
    SessionNotFound {
        session_id: String,
    },
    Cancelled,
    TimedOut,
    /// A pull got no bytes for the stall limit.
    StoppedResponding,
}

/// How far an open has got, for the window's progress panel. The app wraps it in
/// its own event (`CompareOpenProgress`), so no type here shares that name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "stage", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompareProgress {
    /// Opening (or pulling) one side.
    Opening {
        side: CompareSide,
        bytes_done: u64,
        bytes_total: Option<u64>,
    },
    /// Reading one side's text.
    Reading {
        side: CompareSide,
        bytes_done: u64,
        bytes_total: u64,
    },
    Diffing,
    /// Scanning both sides byte for byte.
    Scanning {
        bytes_done: u64,
        bytes_total: u64,
    },
}
