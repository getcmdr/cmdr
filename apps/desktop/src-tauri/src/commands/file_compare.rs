//! Tauri commands for the compare window (Compare by content, #1135), thin over the
//! viewer core's compare (`crates/cmdr-viewer/src/compare/`).
//!
//! The open mirrors `viewer_open`'s pulling path: either side may be pulled into a temp
//! first (an archive entry, a phone), so it has no total deadline, only the pull's stall
//! rule, and it reports `compare-open-progress` to the window. The rest are reads of an
//! open compare under the viewer's read tier; a view change re-diffs, so it gets 30 s.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri_specta::Event as _;
use tokio::time::Duration;

use super::file_viewer::VIEWER_TIMEOUT;
use crate::file_viewer::compare::{
    CompareAxis, CompareBytePair, CompareChangeTarget, CompareError, CompareLayout, CompareLinesChunk, CompareMode,
    CompareOpenResult, CompareOpenWatch, CompareProgress, CompareRequest, CompareRowOfLine, CompareSegmentsChunk,
    CompareSide, CompareView,
};
use crate::file_viewer::pull_watch::PULL_STALL_LIMIT;
use crate::file_viewer::{self, AbandonReason, CompareOpenProgress, PendingOpen, ViewerError};
use cmdr_fs::deadline::{StallWatch, blocking_typed_result_until_stalled, blocking_typed_result_with_timeout};

/// How long a view change may take: a re-diff (bounded by the core's 5 s diff deadline)
/// and a re-layout of up to a million lines a side.
const SET_VIEW_TIMEOUT: Duration = Duration::from_secs(30);

/// A blocking task that died (a panic) is a bug in the compare, not a fault of either
/// file, so it answers its own typed `Internal`.
fn join_failed(message: String) -> CompareError {
    CompareError::Internal { message }
}

/// Opens both files for a compare window and diffs them (or scans them byte for
/// byte). Progress arrives as `compare-open-progress` events to that window.
#[tauri::command]
#[specta::specta]
#[allow(
    clippy::too_many_arguments,
    reason = "a command's parameters are its wire: each is one named IPC argument"
)]
pub async fn compare_open(
    app_handle: tauri::AppHandle,
    window_label: String,
    left_path: String,
    left_volume_id: String,
    right_path: String,
    right_volume_id: String,
    mode: CompareMode,
    view: CompareView,
) -> Result<CompareOpenResult, CompareError> {
    let side_path = |side: CompareSide, text: &str| {
        crate::commands::file_viewer::sent_path(text).map_err(|error| CompareError::Side { side, error })
    };
    let request = CompareRequest {
        window_label: window_label.clone(),
        left_path: side_path(CompareSide::Left, &left_path)?,
        left_volume_id,
        right_path: side_path(CompareSide::Right, &right_path)?,
        right_volume_id,
        mode,
        view,
    };
    let emit = move |progress: CompareProgress| {
        if !window_label.is_empty() {
            // Best-effort: a window that closed mid-open has no one left to tell.
            let _ = CompareOpenProgress(progress).emit_to(&app_handle, window_label.as_str());
        }
    };
    open_compare(request, PULL_STALL_LIMIT, emit).await
}

/// Runs one compare open, registered as its window's pending open for the whole run (so
/// a window closed mid-open abandons it), watched for stalls, handing each change in
/// progress to `emit`. No `AppHandle`, so tests drive it directly.
async fn open_compare(
    request: CompareRequest,
    stall_limit: Duration,
    emit: impl FnMut(CompareProgress) + Send,
) -> Result<CompareOpenResult, CompareError> {
    let viewer = file_viewer::app_viewer();
    let open = viewer.begin_pending_open(&request.window_label);
    let watch = Arc::new(CompareOpenWatch::new());
    let mut stall = CompareStallWatch {
        open: Arc::clone(&open),
        watch: Arc::clone(&watch),
        emit,
        last_emitted: None,
    };
    let (work_open, label) = (Arc::clone(&open), request.window_label.clone());
    let result = blocking_typed_result_until_stalled(stall_limit, &mut stall, join_failed, move || {
        file_viewer::app_viewer().open_compare_for_window(&request, &work_open, &watch)
    })
    .await;
    viewer.end_pending_open(&label, &open);
    result
}

/// Watches one compare open for [`blocking_typed_result_until_stalled`]: a pull's bytes,
/// a side's reads, and each stage count as life.
struct CompareStallWatch<F> {
    open: Arc<PendingOpen>,
    watch: Arc<CompareOpenWatch>,
    emit: F,
    /// What the window last heard, so a poll with no news sends nothing.
    last_emitted: Option<CompareProgress>,
}

impl<F: FnMut(CompareProgress)> StallWatch<CompareError> for CompareStallWatch<F> {
    fn idle_for(&self) -> Duration {
        self.watch.idle_for(&self.open)
    }

    fn on_poll(&mut self) {
        if let Some(progress) = self.watch.progress(&self.open)
            && self.last_emitted != Some(progress)
        {
            (self.emit)(progress);
            self.last_emitted = Some(progress);
        }
    }

    fn give_up(&mut self) -> Option<CompareError> {
        // An open already abandoned (its window closed) keeps that first reason.
        if !self.open.abandon(AbandonReason::StoppedResponding) {
            return None;
        }
        Some(match self.open.abandoned_error() {
            Some(ViewerError::Cancelled) => CompareError::Cancelled,
            _ => CompareError::StoppedResponding,
        })
    }
}

/// A window of one side's display rows.
// At most 1,000 rows or 4 MiB of text; a short answer is normal and the window walks on.
#[tauri::command]
#[specta::specta]
pub async fn compare_get_lines(
    session_id: String,
    side: CompareSide,
    from_row: u32,
    count: u32,
) -> Result<CompareLinesChunk, CompareError> {
    blocking_typed_result_with_timeout(
        VIEWER_TIMEOUT,
        || CompareError::TimedOut,
        join_failed,
        move || file_viewer::app_viewer().compare_lines(&session_id, side, from_row, count),
    )
    .await
}

/// The segments overlapping a window of rows on `axis`.
// Binary searches over the layout; the window is capped at 10,000 rows.
#[tauri::command]
#[specta::specta]
pub async fn compare_get_segments(
    session_id: String,
    axis: CompareAxis,
    from_row: u32,
    to_row: u32,
) -> Result<CompareSegmentsChunk, CompareError> {
    blocking_typed_result_with_timeout(
        VIEWER_TIMEOUT,
        || CompareError::TimedOut,
        join_failed,
        move || file_viewer::app_viewer().compare_segments(&session_id, axis, from_row, to_row),
    )
    .await
}

/// Re-lays out (and re-diffs when the `ignore_*` options change) with `view`.
// A change past its deadline is told to stop (`set_view_within`).
#[tauri::command]
#[specta::specta]
pub async fn compare_set_view(session_id: String, view: CompareView) -> Result<CompareLayout, CompareError> {
    set_view_within(SET_VIEW_TIMEOUT, move |cancel| {
        file_viewer::app_viewer().set_compare_view(&session_id, view, cancel)
    })
    .await
}

/// Runs one view change under `deadline`, flipping its cancel flag when the deadline
/// fires so the re-layout stops instead of finishing for nobody.
async fn set_view_within(
    deadline: Duration,
    work: impl FnOnce(&AtomicBool) -> Result<CompareLayout, CompareError> + Send + 'static,
) -> Result<CompareLayout, CompareError> {
    let cancel = Arc::new(AtomicBool::new(false));
    let work_cancel = Arc::clone(&cancel);
    let result = blocking_typed_result_with_timeout(
        deadline,
        || CompareError::TimedOut,
        join_failed,
        move || work(&work_cancel),
    )
    .await;
    if matches!(result, Err(CompareError::TimedOut)) {
        cancel.store(true, Ordering::Relaxed);
    }
    result
}

/// The row of `side` showing 1-based `line` (the row starting it, or the fold row hiding it),
/// for keeping the reading position across a re-layout in one call. `None` past the last line.
// Two binary searches over the layout.
#[tauri::command]
#[specta::specta]
pub async fn compare_row_of_line(
    session_id: String,
    side: CompareSide,
    line: u32,
) -> Result<Option<CompareRowOfLine>, CompareError> {
    blocking_typed_result_with_timeout(
        VIEWER_TIMEOUT,
        || CompareError::TimedOut,
        join_failed,
        move || file_viewer::app_viewer().compare_row_of_line(&session_id, side, line),
    )
    .await
}

/// Both sides' bytes from `offset` (up to 64 KiB each) plus a bitmask of the bytes that differ,
/// for the binary view: one call per scroll step serves both panes.
#[tauri::command]
#[specta::specta]
pub async fn compare_get_byte_pair(
    session_id: String,
    offset: u64,
    count: usize,
) -> Result<CompareBytePair, CompareError> {
    blocking_typed_result_with_timeout(
        VIEWER_TIMEOUT,
        || CompareError::TimedOut,
        join_failed,
        move || file_viewer::app_viewer().compare_byte_pair(&session_id, offset, count),
    )
    .await
}

/// The next (or previous) change block whose start on `axis` is after (or before) `fromRow`;
/// `inclusive` also takes a block starting AT `fromRow` (so the first block can be found from row 0).
// A binary search over the layout, but async like every compare read: a sync command runs on the
// main thread, and the layout lock may be held by a re-layout swap.
#[tauri::command]
#[specta::specta]
pub async fn compare_find_change(
    session_id: String,
    axis: CompareAxis,
    from_row: u32,
    forward: bool,
    inclusive: bool,
) -> Result<Option<CompareChangeTarget>, CompareError> {
    blocking_typed_result_with_timeout(
        VIEWER_TIMEOUT,
        || CompareError::TimedOut,
        join_failed,
        move || file_viewer::app_viewer().find_compare_change(&session_id, axis, from_row, forward, inclusive),
    )
    .await
}

// Closes a compare and frees both sides (their temps included). The window's
// `Destroyed` handler does the same for a titlebar close.
#[tauri::command]
#[specta::specta]
pub fn compare_close(session_id: String) -> Result<(), CompareError> {
    // `close_session` never refuses: an id it doesn't hold is already closed.
    let _ = file_viewer::app_viewer().close_session(&session_id);
    Ok(())
}

#[cfg(test)]
#[path = "file_compare_test.rs"]
mod tests;
