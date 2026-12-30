//! The Tauri events a viewer window hears about its file's bytes on the way in: the app's
//! wire for the viewer's facts ([`MediaLoad`], [`PullProgress`]), plus the compare
//! window's ([`CompareProgress`]). Each goes `emit_to` the window that asked. Their JSON
//! equals the facts' own, which the wire pins hold (`wire_characterization_test.rs`).

use serde::{Deserialize, Serialize};

use super::ViewerError;
use super::compare::CompareProgress;
use super::media_volume::{MediaLoad, MediaLoadStage};
use super::pending_open::PullProgress;

/// `viewer-media-load`: how a volume-served picture's or PDF's request is going. Emitted
/// to the viewer window that asked, so it can show progress over an `<img>` that won't
/// say, and tell a dead server from a damaged file (an `<embed>` says neither).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewerMediaLoad {
    /// The token the request came in on, so a window ignores news of a closed session.
    pub token: String,
    pub stage: MediaLoadStage,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Why the bytes stopped, on `failed` only: the typed refusal an open of the same file
    /// answers, so the window shows the open's message and Retry rule.
    pub failure: Option<ViewerError>,
}

impl From<MediaLoad> for ViewerMediaLoad {
    fn from(load: MediaLoad) -> Self {
        Self {
            token: load.token,
            stage: load.stage,
            bytes_done: load.bytes_done,
            bytes_total: load.bytes_total,
            failure: load.failure,
        }
    }
}

/// `viewer-pull-progress`: how much of the file a viewer has pulled so far. Emitted to
/// the viewer window that asked for the file, while its open pulls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewerPullProgress {
    pub bytes_done: u64,
    /// `None` when the source didn't say how big the file is.
    pub bytes_total: Option<u64>,
    /// Not the file yet: how much of the disk image it's in was compared with the image's
    /// checksums, which comes before any file out of it.
    pub is_check: bool,
}

/// `viewer-cloud-download`: the file a viewer opens is only in the cloud (a File Provider
/// stub, a Windows online-only placeholder), or sits inside an archive whose file is, so the
/// open waits, with no deadline, while its provider downloads it. Emitted once, to the window
/// that asked, as the wait starts. The provider reports no bytes Cmdr could count, so there's
/// no progress beside it, only the file's size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewerCloudDownload {
    /// What downloads, from whom, and how big it is: the same facts a pane's
    /// `listing-stalled` carries, so both say it alike.
    pub download: cmdr_fs::cloud_files::CloudDownload,
}

impl From<PullProgress> for ViewerPullProgress {
    fn from(progress: PullProgress) -> Self {
        Self {
            bytes_done: progress.bytes_done,
            bytes_total: progress.bytes_total,
            is_check: progress.is_check,
        }
    }
}

/// `compare-open-progress`: how far a compare window's open has got (opening or pulling
/// a side, reading it, diffing, or scanning bytes). Emitted to the compare window that
/// asked.
///
/// ❗ Its `specta::Type` is hand-written to answer with [`CompareProgress`]'s own
/// definition, so `bindings.ts` reads `makeEvent<CompareProgress>` and gains no alias
/// (the `wire_event!` pattern in `operations_host/wire.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, tauri_specta::Event)]
#[serde(transparent)]
#[tauri_specta(event_name = "compare-open-progress")]
pub struct CompareOpenProgress(pub CompareProgress);

impl specta::Type for CompareOpenProgress {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <CompareProgress as specta::Type>::definition(types)
    }
}
