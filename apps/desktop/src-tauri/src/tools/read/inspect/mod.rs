//! The `inspect_file` agent tool: "what's in this file?", answered from the file itself,
//! for up to [`MAX_PATHS`] files in one call.
//!
//! Each row carries metadata (size, modified, extension, MIME guess), the kind the BYTES
//! say the file is (the viewer's classifier, never the extension alone), and a typed
//! `content` per kind:
//!
//! - **text**: a line window (`startLine` + `maxLines`, capped in chars per line and in
//!   all; `startChar` reads on in a line that was cut) read through the
//!   viewer's own line backends and encoding detection, so a UTF-16 or Windows-1252 file
//!   reads as text, exactly as the viewer shows it. Every cut is named. With `find`, the
//!   matching lines take the window's place (`find.rs`), found with the viewer's search.
//! - **image**: format and dimensions from the header, the camera's EXIF (date taken,
//!   make and model, lens, exposure, orientation, GPS) when the container carries one
//!   (`exif.rs`, through `cmdr_media_meta`'s one EXIF reader), cut to the keys `fields`
//!   names, and a pointer to `image_facts` for what's IN the picture. Image BYTES never
//!   cross (the DTO is text-only).
//! - **archive**: the immediate children of a `.zip` / tar / 7z, or of a directory inside
//!   one, listed through the same volume routing the pane browses with; a FILE inside an
//!   archive is extracted to the viewer's bounded temp and read as its own kind
//!   (`archive.rs`). With `find`, the entries at any depth whose names match take the
//!   listing's place (`archive_entries.rs`). With `photoDates`, when every photo and video
//!   under it was taken, from names and from a bounded prefix of each photo's bytes
//!   (`photo_dates.rs`).
//! - **pdf**: the header version, the exact page count, title and author, and the text of
//!   a page range (`pageStart` + `maxPages`, default three), or with `find` the matching
//!   lines with their page (`pdf.rs`). A scan says `hasTextLayer: false`; an encrypted or
//!   damaged file says why its text is missing.
//! - **spreadsheet** (`.xlsx` and its twins): the sheet names, and one sheet's rows as text from
//!   `startLine` on (`sheet` picks it), or with `find` the matching rows of every sheet
//!   (`spreadsheet/`). Stored values only.
//! - **empty** / **binary**: metadata only.
//!
//! Every path gets a typed status (`ok` / `folder` / `missing` / `noVolumeAtPath` /
//! `unreadable` / `unreachable` / `unsupportedVolume` / `protected`) and the `volumeId` it's on
//! (`place.rs`), the whole answer is cut to the tool-result budget, and `unanswered`
//! names each path that got no row, so the model can ask again for the rest. Reuse map and the seams this rides: `../../DETAILS.md` § Reading a file
//! the way the viewer does.
//!
//! ## Privacy
//!
//! The one tool that hands a provider the CONTENTS of arbitrary user files (bounded, on
//! request). It rides the Ask Cmdr consent gate; the consent copy has to name it before
//! this ships to users. Credentials, browser data, message stores, Cmdr's own data, and any
//! file holding a private key answer `protected` instead (`../sensitive.rs`).
//!
//! ## Never hangs the turn
//!
//! Each path reads on a blocking thread under [`PATH_TIMEOUT`], four at a time, inside
//! [`CALL_TIMEOUT`] for the call. A dead mount answers `unreachable`, never a wedged turn
//! (principle 2, Rock solid). What the tool does with the thread it can't stop: `runner`.
//! The members of one solid or compressed archive share one decode (`one_pass`).

mod archive;
mod archive_entries;
#[cfg(test)]
mod archive_entries_tests;
#[cfg(test)]
mod archive_tests;
mod exif;
#[cfg(test)]
mod exif_tests;
mod find;
#[cfg(test)]
mod find_tests;
#[cfg(test)]
mod git_snapshot_tests;
mod held;
mod held_rows;
#[cfg(all(test, unix))] // the cells swap real folders for links
mod held_tests;
mod one_pass;
#[cfg(test)]
mod one_pass_tests;
mod params;
mod pdf;
#[cfg(test)]
mod pdf_tests;
mod photo_dates;
#[cfg(test)]
mod photo_dates_tests;
mod place;
#[cfg(test)]
mod restic_snapshot_tests;
mod runner;
#[cfg(test)]
mod sensitive_tests;
mod spreadsheet;
#[cfg(test)]
mod tests;
mod text;

use std::collections::HashSet;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, PathArithmetic};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Runtime};

use cmdr_media_meta::PHOTO_HEAD_LEN;

use crate::file_viewer::materialize::{MaterializedFile, extract_if_routed_for_inspect, materialize_for_inspect};
use crate::security_log::ContentTool;
use crate::tools::sensitive::{self, GateStop, PROTECTED_NOTE, Protected};
use crate::tools::{ToolCtx, ToolError, ToolResult, fit_to_result_budget, is_virtual_path};
use crate::volume_registry::get_volume_manager;
use cmdr_agent_tools::zone::{format_local_date, format_local_datetime};
use cmdr_search::query::format_size;
use cmdr_viewer::content_kind::{
    CLASSIFY_HEAD_LEN, ViewerContentKind, classify_viewer_content, looks_binary, media_mime,
};
use cmdr_viewer::encoding::detect_from_head;
use cmdr_viewer::{ArchiveFailureKind, ViewerError};

pub use archive::ArchiveContent;
use archive::{ExtractFn, Routed};
pub use archive_entries::{ArchiveEntries, ArchiveEntry, EntryFacts, EntryPage, NameMatch, NameMatches};
use exif::ExifFields;
pub use exif::{Degrees, ExifFacts, GpsCoordinates, Orientation};
pub use find::{FindHits, FindLine};
use held::FileAt;
pub(crate) use held::Held;
pub use params::inspect_file_schema;
use params::parse_params;
pub(crate) use params::{Ask, MediaAsk, TextAsk, WindowOpts};
pub use pdf::{PdfContent, PdfPage, PdfTextUnavailable, PdfWindow};
pub use photo_dates::{DateSource, DayCount, PhotoDates, PhotoEntry, StopReason, Stopped, Unread};
pub use place::InspectRow;
use place::{PlacedRows, needs_facts, place_rows, registry_owner};
use runner::{InspectFn, RunnerConfig};
pub use spreadsheet::{SheetWindow, SpreadsheetContent, SpreadsheetTextUnavailable, StoppedBy};
pub use text::{TextPosition, TextWindow};

/// The most paths one call accepts; over it is `INVALID_PARAMS`, never a silent cut
/// (mirrors `image_facts::MAX_PATHS`). The answer's SIZE is bounded separately, by
/// `fit_to_result_budget`.
pub(crate) const MAX_PATHS: usize = 200;
/// Lines in the window when the caller doesn't say.
const DEFAULT_MAX_LINES: usize = 200;
/// The most lines one window holds; a larger ask is clamped (the window reports what it
/// returned, so the clamp is visible).
const MAX_MAX_LINES: usize = 2_000;
/// The most text one row returns, in chars, whatever the line count. The outer
/// `fit_to_result_budget` still decides how many rows fit.
pub(crate) const MAX_WINDOW_CHARS: usize = 16_000;
/// A single line longer than this is cut and the row says so (`linesCut`, `cutAt`). A minified
/// bundle or a data export is one line of 4 MB; its first 1,000 chars say what it is, and
/// whatever personal data the rest holds stays home until the model asks to read on. A prose
/// paragraph kept on one line almost always fits.
pub(crate) const MAX_LINE_CHARS: usize = 1_000;
/// How much of a line one call reads when the model reads on in it (`startChar`).
pub(crate) const MAX_READ_ON_CHARS: usize = 4_000;
/// Bytes read once from the head: 64 KB is what `encoding::detect_from_head` wants, and
/// the classifier takes the first [`CLASSIFY_HEAD_LEN`] of the same buffer.
const HEAD_LEN: usize = 64 * 1024;
/// A path's whole budget. Past it the row is `unreachable`: a disconnected drive or a
/// hung mount, not a slow disk.
const PATH_TIMEOUT: Duration = Duration::from_secs(5);
/// Of that budget, how long after the cancel flag flips a path may still hand back a
/// partial, flagged window (the ByteSeek fallback opens in milliseconds on a live disk).
const CANCEL_GRACE: Duration = Duration::from_secs(1);
/// The whole call. Past it no new path starts and the rest lands in `unanswered`.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
/// Paths read at once: enough to overlap disk latency, few enough that a dead mount
/// parks at most this many blocking threads.
const PATH_CONCURRENCY: usize = 4;
/// Where a picture's contents live.
const IMAGE_HINT: &str = "For recognized text and tags inside the picture, call image_facts with this path.";

// ── Result DTOs ─────────────────────────────────────────────────────────────

/// Why a file that exists couldn't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UnreadableReason {
    /// EACCES, or a Full Disk Access refusal: the two aren't distinguishable from
    /// `std::io::Error`, so the enum doesn't pretend to.
    Permission,
    /// Any other I/O failure (a failing disk, a symlink loop, a read that panicked).
    Io,
    /// A password-protected archive, or an encrypted entry inside one. The tool has no
    /// password path (the viewer prompts the user; the agent can't).
    Encrypted,
    /// An archive whose parse found a damaged structure (the archive layer's `ArchiveDamaged`).
    Corrupt,
    /// An archive the archive layer can't serve: an unsupported codec, or a file that
    /// isn't the archive its name claims (its `NotSupported`), or a link inside one, which
    /// has no contents. Not a damaged file, so
    /// never reported as one.
    Unsupported,
    /// An archive past what Cmdr spends on reading one (its `ArchiveTooLarge`): it may be
    /// perfectly fine, and another app may open it. `list_dir` says the same.
    TooLargeToBrowse,
    /// A file inside an archive over the viewer's 256 MiB extraction cap
    /// (`materialize::PREVIEW_CAP_BYTES`), refused before any byte was extracted.
    TooLargeToExtract,
}

/// What the header of an image says. Never pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageContent {
    /// `content_kind::media_mime` from the magic bytes: `image/jpeg`, `image/heic`, ...
    pub format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// What the camera wrote, when the container carries an EXIF block that parses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exif: Option<ExifFacts>,
    pub hint: &'static str,
}

/// A text file: its encoding, how many lines it has when that's known, and either one
/// window or the lines matching `find`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextContent {
    /// `FileEncoding::label()`: "UTF-8", "UTF-16 LE", "Western (Windows-1252)", ...
    pub encoding: String,
    /// Known for a fully loaded file or a finished line index; absent on the ByteSeek
    /// fallback and on a `find` over a large file (a scan builds no index). Counts lines
    /// as the viewer's line numbers do (a final newline starts no extra line), so
    /// "line 812" here is line 812 in the viewer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_lines: Option<usize>,
    /// `true` only when the line index didn't finish in time and the window was read by
    /// byte estimate: `startLine` and `totalLines` are then not to be quoted as exact.
    /// Never set on a `find` row: the scan numbers lines exactly on every backend.
    #[serde(skip_serializing_if = "super::is_false")]
    pub line_numbers_approximate: bool,
    /// The line window. Absent when `find` is present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<TextWindow>,
    /// The matching lines. Present exactly when the call carried `find`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub find: Option<FindHits>,
}

/// The per-kind content section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Content {
    Empty {},
    Binary {},
    Text(TextContent),
    Image(ImageContent),
    Archive(ArchiveContent),
    Pdf(PdfContent),
    Spreadsheet(SpreadsheetContent),
}

/// A file that was read: its metadata and per-kind content. Boxed inside [`FileRow::Ok`]
/// so the enum stays the size of its small status variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectedFile {
    /// The path exactly as requested (after `~` expansion), so the caller can join back.
    pub path: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
    /// Absent only for a directory inside an archive, which has no size to report.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_human: Option<String>,
    /// Last modified, RFC 3339 seconds in the user's zone with its offset
    /// (`2026-03-29T14:00:00+02:00`). Absent when the filesystem doesn't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// The same instant as `YYYY-MM-DD` on the user's calendar, so the model never does date arithmetic.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_human: Option<String>,
    /// MIME type guessed from the extension. Beside `content.kind` / `format` so a lying
    /// extension shows. Absent when the extension is unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    pub content: Content,
}

/// One requested path's answer: a typed status the model relays honestly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum FileRow {
    /// The file was read; its fields sit beside `status` (serde flattens the boxed struct).
    Ok(Box<InspectedFile>),
    /// The path is a folder: use `list_dir` for its children.
    Folder { path: String },
    /// Nothing at that path.
    Missing { path: String },
    /// The path is under a mount point with nothing mounted there: the volume isn't
    /// connected, so there's no file to find. The call's `nearby` says where to look.
    NoVolumeAtPath { path: String },
    /// The file exists but Cmdr can't read it.
    Unreadable { path: String, reason: UnreadableReason },
    /// [`PATH_TIMEOUT`] passed: a disconnected drive or a hung mount.
    Unreachable { path: String },
    /// A virtual path with no registered owning volume, so there is no connection to
    /// read it through. Connected volumes are materialized into a bounded local temp.
    UnsupportedVolume { path: String },
    /// The sensitive-content gate refused the file: its name may flow, its contents don't.
    Protected {
        path: String,
        reason: Protected,
        note: &'static str,
    },
}

impl FileRow {
    fn protected(path: String, reason: Protected) -> Self {
        Self::Protected {
            path,
            reason,
            note: PROTECTED_NOTE,
        }
    }

    /// The requested path this row answers for.
    pub(crate) fn path(&self) -> &str {
        match self {
            Self::Ok(file) => &file.path,
            Self::Folder { path }
            | Self::Missing { path }
            | Self::NoVolumeAtPath { path }
            | Self::Unreadable { path, .. }
            | Self::Unreachable { path }
            | Self::UnsupportedVolume { path }
            | Self::Protected { path, .. } => path,
        }
    }
}

/// The call result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum InspectResult {
    Ok {
        /// One row per answered path, in request order, possibly with gaps (see `unanswered`).
        files: Vec<InspectRow>,
        /// Paths asked about.
        total: usize,
        /// Rows carried.
        returned: usize,
        /// `returned < total`: rows were cut by the size ceiling, or paths never finished
        /// inside the call deadline. Ask again for `unanswered`.
        truncated: bool,
        /// Every requested path with no row in this answer.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        unanswered: Vec<String>,
        /// Where to look instead, for the first `noVolumeAtPath` row: each entry's
        /// `candidate` is that path on another volume. Once per call, never per row.
        #[serde(skip_serializing_if = "Option::is_none")]
        nearby: Option<Vec<cmdr_agent_tools::place::NearbyVolume>>,
    },
}

// ── One path, on a blocking thread ────────────────────────────────────────────

/// Why one path's read stopped short of a row.
#[derive(Debug)]
pub(crate) enum ReadFailure {
    Io(std::io::Error),
    Viewer(ViewerError),
    /// The text being read holds a private key.
    Protected(Protected),
}

impl From<Protected> for ReadFailure {
    fn from(reason: Protected) -> Self {
        Self::Protected(reason)
    }
}

impl From<std::io::Error> for ReadFailure {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<ViewerError> for ReadFailure {
    fn from(e: ViewerError) -> Self {
        Self::Viewer(e)
    }
}

/// Inspect one path. Blocking: runs on the pool under the runner's deadline, which flips
/// `cancel` when the path is out of time (the line-index build and the search check it).
pub(crate) fn inspect_path(path: &str, ask: &TextAsk, cancel: &AtomicBool) -> FileRow {
    inspect_path_asking(path, &Ask::from(ask.clone()), cancel)
}

/// [`inspect_path`] with the whole [`Ask`], the media half included.
pub(crate) fn inspect_path_asking(path: &str, ask: &Ask, cancel: &AtomicBool) -> FileRow {
    inspect_path_with(path, ask, cancel, &extract_if_routed_for_inspect)
}

/// [`inspect_path`] with the archive extract step injected (tests shrink its cap and
/// redirect its temp).
pub(crate) fn inspect_path_with(path: &str, ask: &Ask, cancel: &AtomicBool, extract: ExtractFn) -> FileRow {
    let owned = path.to_string();
    if let Some(held) = &ask.held
        && let Some(native) = cmdr_fs::app_path::app_text::native(path).filter(|native| held.covers(native))
    {
        return held_rows::inspect(held, path, &native, ask, cancel);
    }
    // Before anything opens the file, an archive's temp extraction included. A hung mount holds
    // this thread, and the runner abandons it (`unreachable`), which reads nothing either.
    match sensitive::path_gate(path) {
        Ok(()) => {}
        Err(GateStop::Protected(reason)) => return FileRow::protected(owned, reason),
        // Nothing proves where the path goes: refused, ❌ never read on its name alone.
        Err(GateStop::Unresolved | GateStop::TimedOut) => {
            return FileRow::Unreadable {
                path: owned,
                reason: UnreadableReason::Io,
            };
        }
    }
    // The volume that holds the path: the longest registered mount root over it, else the
    // main drive. It is the archive's parent for routing, and the one place a path with no
    // scheme can still be unreadable through `std::fs` (a device volume's namespace).
    let manager = get_volume_manager();
    let owning_volume = manager.mount_id_for_path(path);
    if owning_volume.is_none() && is_virtual_path(path) {
        return FileRow::UnsupportedVolume { path: owned };
    }
    let volume_id = owning_volume.unwrap_or_else(cmdr_fs::volume::root_volume_id);
    if let Routed::Row(row) = archive::route_archive_path(path, volume_id.as_str(), ask, cancel, extract) {
        return row;
    }

    // The route and the materializer read the app path; text that's none names no file.
    let Ok(at) = cmdr_fs::app_path::app_text::parse_on_volume(path) else {
        return status_for(owned, ReadFailure::Io(ErrorKind::NotFound.into()));
    };
    if let Some(row) = inspect_routed_path(&owned, &at, volume_id.as_str(), ask, cancel, extract) {
        return row;
    }
    match materialize_for_inspect(&at, volume_id.as_str(), cancel) {
        Ok(Some(materialized)) => return inspect_materialized(&owned, &at, ask, cancel, materialized),
        Ok(None) => {}
        Err(e) => return status_for(owned, ReadFailure::Viewer(e)),
    }

    // The plain pipeline opens the file itself: the app path crosses to its native file here.
    // Text with none (a place the OS can't name) is a file that isn't there.
    let Some(native) = cmdr_fs::app_path::app_text::native(path) else {
        return status_for(owned, ReadFailure::Io(ErrorKind::NotFound.into()));
    };
    let meta = match std::fs::metadata(&native) {
        Ok(m) => m,
        Err(e) => return status_for(owned, ReadFailure::Io(e)),
    };
    if meta.is_dir() {
        return FileRow::Folder { path: owned };
    }
    let size = meta.len();
    match read_content(&native, size, ask, cancel) {
        Ok(content) => ok_row(owned, &at, Some(size), modified_secs(&meta), content),
        Err(failure) => status_for(owned, failure),
    }
}

/// The row for a file only a ROUTE can serve, or `None` when no route does and the
/// plain `std::fs` pipeline should answer.
///
/// The archive family is handled before this by `archive::route_archive_path`, which
/// has richer rows to give (the entry list, the encrypted and corrupt verdicts). What
/// reaches here is a repo's `.git` snapshot: no inode to `stat`, so the entry is
/// streamed to a bounded temp and read from there, exactly as the viewer does it. A
/// path the confirm rejects (a mislabeled `.zip`, a `.git` that isn't a repository)
/// falls through to the plain pipeline.
///
/// ❗ No `modified`: the temp was written a moment ago, and quoting its mtime would
/// report today's date for a file committed years back.
fn inspect_routed_path(
    owned: &str,
    at: &AppPath,
    volume_id: &str,
    ask: &Ask,
    cancel: &AtomicBool,
    extract: ExtractFn,
) -> Option<FileRow> {
    use crate::volume_registry::app_path_routes_over_its_parent;

    if !app_path_routes_over_its_parent(at) {
        return None;
    }
    let materialized = match extract(at, volume_id, cancel) {
        Ok(Some(entry)) => entry,
        Ok(None) => return None,
        Err(e) => return Some(status_for(owned.to_string(), ReadFailure::Viewer(e))),
    };
    Some(inspect_materialized(owned, at, ask, cancel, materialized))
}

/// Inspect a bounded local snapshot without reporting the temp's freshly-written mtime
/// as the source file's. The guard removes the snapshot however classification ends.
fn inspect_materialized(
    owned: &str,
    source_path: &AppPath,
    ask: &Ask,
    cancel: &AtomicBool,
    materialized: MaterializedFile,
) -> FileRow {
    let _cleanup = archive::TempCleanup(materialized.cleanup_dir);
    let size = std::fs::metadata(&materialized.temp_file).map(|m| m.len()).unwrap_or(0);
    match read_content(&materialized.temp_file, size, &ask.of_a_temp(), cancel) {
        Ok(content) => ok_row(owned.to_string(), source_path, Some(size), None, content),
        Err(failure) => status_for(owned.to_string(), failure),
    }
}

/// An `ok` row: the metadata every kind shares, named after the requested path `at` (its
/// name, and the extension the MIME guess reads, as `Path::extension` reads one).
fn ok_row(path: String, at: &AppPath, size: Option<u64>, modified_secs: Option<u64>, content: Content) -> FileRow {
    let (modified, modified_human) = spoken_modified(modified_secs);
    let extension = at.extension().map(|ext| ext.wire().to_lowercase());
    FileRow::Ok(Box::new(InspectedFile {
        path,
        name: at.file_name().map(|name| name.wire().into_owned()).unwrap_or_default(),
        extension: extension.clone(),
        size_bytes: size,
        size_human: size.map(format_size),
        modified,
        modified_human,
        mime: extension
            .and_then(|ext| mime_guess::from_ext(&ext).first())
            .map(|m| m.essence_str().to_string()),
        content,
    }))
}

/// A stat's mtime as Unix seconds, when the filesystem says.
fn modified_secs(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// A timestamp as the model reads it: RFC 3339 seconds in the user's zone with its
/// offset, and its `YYYY-MM-DD` twin on the same calendar (`cmdr_agent_tools::zone::format_local_datetime`
/// and `format_local_date`, never a second formatter).
fn spoken_modified(secs: Option<u64>) -> (Option<String>, Option<String>) {
    (secs.map(format_local_datetime), secs.map(format_local_date))
}

/// The typed status for a read that stopped short.
fn status_for(path: String, failure: ReadFailure) -> FileRow {
    match failure {
        ReadFailure::Protected(reason) => FileRow::protected(path, reason),
        ReadFailure::Io(e) => match e.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory => FileRow::Missing { path },
            ErrorKind::PermissionDenied => FileRow::Unreadable {
                path,
                reason: UnreadableReason::Permission,
            },
            _ => FileRow::Unreadable {
                path,
                reason: UnreadableReason::Io,
            },
        },
        ReadFailure::Viewer(ViewerError::NotFound { .. }) => FileRow::Missing { path },
        ReadFailure::Viewer(ViewerError::IsDirectory) => FileRow::Folder { path },
        ReadFailure::Viewer(ViewerError::TooLargeToPreview { .. }) => FileRow::Unreadable {
            path,
            reason: UnreadableReason::TooLargeToExtract,
        },
        ReadFailure::Viewer(ViewerError::Cancelled) => FileRow::Unreachable { path },
        ReadFailure::Viewer(ViewerError::Archive {
            failure: ArchiveFailureKind::Unsupported | ArchiveFailureKind::Link,
            ..
        }) => FileRow::Unreadable {
            path,
            reason: UnreadableReason::Unsupported,
        },
        ReadFailure::Viewer(ViewerError::Archive {
            failure: ArchiveFailureKind::TooLarge,
            ..
        }) => FileRow::Unreadable {
            path,
            reason: UnreadableReason::TooLargeToBrowse,
        },
        // An encrypted entry normally never gets here (`archive.rs` refuses it from the
        // index before extracting), but a pull that meets one says so.
        ReadFailure::Viewer(ViewerError::NeedsPassword { .. }) => FileRow::Unreadable {
            path,
            reason: UnreadableReason::Encrypted,
        },
        // Every other archive-specific extraction refusal keeps the corruption fallback.
        ReadFailure::Viewer(ViewerError::Archive { .. }) => FileRow::Unreadable {
            path,
            reason: UnreadableReason::Corrupt,
        },
        ReadFailure::Viewer(_) => FileRow::Unreadable {
            path,
            reason: UnreadableReason::Io,
        },
    }
}

/// Read the head once, classify with the viewer's classifier, and shape the content for
/// the kind. `ext = None` keeps SVG on the text path (its markup says more to a model
/// than "an image").
fn read_content(p: &Path, size: u64, ask: &Ask, cancel: &AtomicBool) -> Result<Content, ReadFailure> {
    if size == 0 {
        return Ok(Content::Empty {});
    }
    let mut head = Vec::with_capacity(HEAD_LEN.min(size as usize));
    let file = FileAt::of(p, ask.held.as_ref());
    file.open()?.take(HEAD_LEN as u64).read_to_end(&mut head)?;
    let classify_head = &head[..head.len().min(CLASSIFY_HEAD_LEN)];
    match classify_viewer_content(classify_head, None) {
        ViewerContentKind::Image => {
            let format = media_mime(classify_head, ViewerContentKind::Image).unwrap_or("application/octet-stream");
            Ok(Content::Image(image_content(file, format, ask.media.fields)))
        }
        ViewerContentKind::Pdf => Ok(Content::Pdf(pdf::read_pdf(file, size, &head, &ask.text, cancel)?)),
        // The classifier never answers `Markdown` (that's the viewer's own call, by
        // extension); either way the agent reads the file's text.
        ViewerContentKind::Text | ViewerContentKind::Markdown => {
            // A photo the viewer doesn't render (a camera RAW, AVIF, JPEG XL) is still a
            // photo: the EXIF reader's own sniff, by the bytes as above.
            if let Some(format) = cmdr_media_meta::photo_mime(&head[..head.len().min(PHOTO_HEAD_LEN)]) {
                return Ok(Content::Image(image_content(file, format, ask.media.fields)));
            }
            let encoding = detect_from_head(&head);
            let binary = looks_binary(&head, encoding);
            // The classifier takes a PDF by its first bytes; readers accept one a little further in.
            if let Some(content) = pdf::read_pdf_behind_preamble(file, size, &head, !binary, &ask.text, cancel)? {
                return Ok(Content::Pdf(content));
            }
            if binary {
                return Ok(match spreadsheet::read_plain(p, &head, ask, cancel)? {
                    Some(content) => Content::Spreadsheet(content),
                    None => Content::Binary {},
                });
            }
            Ok(Content::Text(text::read_text(file, encoding, &ask.text, cancel)?))
        }
    }
}

/// An image row of `format` (a MIME): its size, and its EXIF cut to `fields` when the
/// call named some. The size is the EXIF reader's when it has one (a RAW's frame, never
/// its IFD0 thumbnail), else the `image` crate's header read; a format the image-format
/// table marks as stating only a thumbnail's size (SR2, MEF) gets none.
fn image_content(file: FileAt<'_>, format: &str, fields: Option<ExifFields>) -> ImageContent {
    let photo = exif::container_carries_exif(format)
        .then(|| exif::read_photo_facts(file))
        .flatten();
    let states_size = file
        .path()
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(cmdr_image_formats::image_format)
        .is_none_or(|known| known.states_size);
    let stated = photo.as_ref().and_then(|facts| {
        let width = u32::try_from(facts.width?).ok()?;
        let height = u32::try_from(facts.height?).ok()?;
        Some((width, height))
    });
    let dims = states_size
        .then(|| stated.or_else(|| file.image_dimensions()))
        .flatten();
    let exif = photo.as_ref().and_then(exif::exif_facts);
    ImageContent {
        format: format.to_string(),
        width: dims.map(|d| d.0),
        height: dims.map(|d| d.1),
        exif: match fields {
            Some(fields) => exif.and_then(|facts| fields.keep(facts)),
            None => exif,
        },
        hint: IMAGE_HINT,
    }
}

// ── The call ──────────────────────────────────────────────────────────────────

/// The production timeout policy: the constants above, as the runner takes them.
const RUNNER: RunnerConfig = RunnerConfig {
    path_timeout: PATH_TIMEOUT,
    cancel_grace: CANCEL_GRACE,
    call_timeout: CALL_TIMEOUT,
    concurrency: PATH_CONCURRENCY,
};

/// Build the answer from the runner's placed slots: the rows that exist, cut to what one
/// tool result may carry, plus `unanswered` for every requested path that has no row in
/// the kept prefix (never launched, abandoned without a row, or cut by the ceiling). Pure.
pub(crate) fn shape_ok(paths: &[String], placed: PlacedRows) -> InspectResult {
    let fitted = fit_to_result_budget(placed.rows.into_iter().flatten().collect());
    let kept: HashSet<&str> = fitted.items.iter().map(InspectRow::path).collect();
    let unanswered: Vec<String> = paths.iter().filter(|p| !kept.contains(p.as_str())).cloned().collect();
    InspectResult::Ok {
        total: paths.len(),
        returned: fitted.items.len(),
        truncated: fitted.items.len() < paths.len(),
        unanswered,
        files: fitted.items,
        nearby: placed.nearby,
    }
}

/// The call, minus the wire: parse, inspect every path on the blocking pool (bounded per
/// path and per call; the members of one sequential archive share one decode,
/// `one_pass.rs`), shape.
///
/// Under a grant (`held`), every file is opened in the folder the grant holds it in ([`held`]), the members of an
/// archive included, so those don't share a decode.
pub(crate) async fn run_on(params: &Value, held: Option<Held>) -> Result<InspectResult, ToolError> {
    let params = parse_params(params)?;
    let paths = params.paths.clone();
    let under_a_grant = held.is_some();
    let ask = Ask {
        held,
        ..params.into_ask()
    };
    let mut passes = one_pass::passes(&paths, ask.clone());
    if under_a_grant {
        passes.groups.clear();
    }
    let inspect: InspectFn = Arc::new(move |path, cancel| inspect_path_asking(path, &ask, cancel));
    let rows = runner::run_paths(&paths, &RUNNER, inspect, passes).await;
    for row in rows.iter().flatten() {
        if let FileRow::Protected { reason, .. } = row {
            sensitive::note_refusal(ContentTool::InspectFile, *reason);
        }
    }
    // Facts only for a `missing` row to classify, so a call that found every file
    // pays nothing for placement.
    let facts = match needs_facts(&rows) {
        true => Some(crate::location::facts::now().await),
        false => None,
    };
    let mut placed = place_rows(rows, facts.as_ref(), &registry_owner);
    if under_a_grant {
        // It names other volumes.
        placed.nearby = None;
    }
    Ok(shape_ok(&paths, placed))
}

/// [`run_on`] for a caller without a grant.
#[cfg(test)]
async fn run(params: &Value) -> Result<InspectResult, ToolError> {
    run_on(params, None).await
}

/// Handler.
pub async fn execute_inspect_file<R: Runtime>(_app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    serde_json::to_value(run_on(params, ctx.scope().map(Held::of)).await?)
        .map_err(|e| ToolError::internal(e.to_string()))
}
