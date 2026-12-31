//! Tauri commands for the operation manager: the queue's membership and
//! lifecycle (list, cancel, pause, resume, reorder, dismiss, retry) and the live
//! transfer tree. They mirror the frontend's `tauri-commands/operations.ts`.

use crate::operations_host::operations;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{
    OperationSnapshot, Operations, PauseAllOutcome, PauseOutcome, QueueMoveDirection, QueueMoveOutcome, RetryOutcome,
    StartNowOutcome, TransferTreeView, TransferTreeViewError, TransferTreeViewRequest, WriteOperationError,
    WriteProgressEvent,
};

/// Returns the thin operation registry snapshot (membership + lifecycle
/// status) for the queue window. Live per-row progress comes from the separate
/// `write-progress` stream; this snapshot stays thin.
#[tauri::command]
#[specta::specta]
pub fn list_operations() -> Vec<OperationSnapshot> {
    operations().map(Operations::list_operations).unwrap_or_default()
}

/// The newest `write-progress` tick of every live operation that has emitted
/// one, for a queue window that opens late. A paused operation emits nothing,
/// so this is the only way that window can draw its bars and tree before the
/// next Resume. Read once at mount; the event stream takes over from there.
/// `async` so it never answers on the main thread: it takes each operation's
/// progress lock, which an emitting driver holds for a moment at a time.
#[tauri::command]
#[specta::specta]
pub async fn latest_operation_progress() -> Vec<WriteProgressEvent> {
    operations()
        .map(Operations::latest_operation_progress)
        .unwrap_or_default()
}

/// One window of an operation's live transfer tree, for the progress dialog and
/// the queue. A view calls it on mount and again on each `write-progress` tick
/// of its operation, with its own hand toggles and scroll position; the
/// backend keeps no per-view state. `ready: false` while the operation scans.
///
/// `async` so it never answers on the main thread: a window costs microseconds,
/// but it takes the tree's lock, which a driver settling a whole subtree at once
/// (a folder renamed in one call) holds for as long as that subtree is big.
#[tauri::command]
#[specta::specta]
pub async fn get_transfer_tree_view(
    operation_id: String,
    request: TransferTreeViewRequest,
) -> Result<TransferTreeView, TransferTreeViewError> {
    operations()
        .map_err(|_| TransferTreeViewError::UnknownOperation)?
        .transfer_trees()
        .view(&OperationId::from_wire(operation_id), &request)
}

/// The progress dialog showing this operation's tree closed. A settled
/// operation keeps its tree for that dialog's last pulls; this lets it go
/// before its safety TTL does. A no-op for a running operation.
#[tauri::command]
#[specta::specta]
pub fn release_transfer_tree(operation_id: String) {
    if let Ok(engine) = operations() {
        engine.transfer_trees().release(&OperationId::from_wire(operation_id));
    }
}

/// Cancels one operation, keeping already-copied files. A Queued op is dropped
/// without ever spawning; a Running/Paused op routes through the existing
/// keep-partials cancel path.
// Off the main thread, where a sync command runs: cancelling an undo that still waits
// its turn writes to the journal, whose writer can be behind on a big copy's rows.
#[tauri::command]
#[specta::specta]
pub async fn cancel_operation(operation_id: String) {
    cancel_off_the_main_thread(vec![OperationId::from_wire(operation_id)]).await;
}

/// Cancels several operations (keep-partials each). Backs the queue window's
/// "Cancel selected".
#[tauri::command]
#[specta::specta]
pub async fn cancel_operations(operation_ids: Vec<String>) {
    cancel_off_the_main_thread(operation_ids.into_iter().map(OperationId::from_wire).collect()).await;
}

async fn cancel_off_the_main_thread(operation_ids: Vec<OperationId>) {
    let Ok(engine) = operations() else { return };
    let cancel = tauri::async_runtime::spawn_blocking(move || {
        for id in &operation_ids {
            engine.cancel_operation(id);
        }
    });
    if let Err(e) = cancel.await {
        log::warn!("cancelling operations didn't finish: {e}");
    }
}

/// Pauses one Running operation. It parks at the next between-files boundary and
/// its lifecycle status flips to `paused` in `operations-changed`. A paused op
/// keeps holding its lane slots. Pausing a Queued/Done op is a no-op.
///
/// Returns what actually happened, so a caller never has to assume it worked.
#[tauri::command]
#[specta::specta]
pub fn pause_operation(operation_id: String) -> PauseOutcome {
    operations().map_or(PauseOutcome::NotApplicable, |engine| {
        engine.pause_operation(&OperationId::from_wire(operation_id))
    })
}

/// Resumes one paused operation: it continues from where it parked and its
/// status flips back to `running`. Resuming a non-paused op is a no-op.
///
/// Returns what actually happened, like [`pause_operation`].
#[tauri::command]
#[specta::specta]
pub fn resume_operation(operation_id: String) -> PauseOutcome {
    operations().map_or(PauseOutcome::NotApplicable, |engine| {
        engine.resume_operation(&OperationId::from_wire(operation_id))
    })
}

/// Pauses every currently-running operation. Backs the queue window's global
/// "Pause all".
///
/// Returns the per-outcome counts for the whole sweep, so a caller never has to
/// assume it worked. An empty running set and three parked copies are different
/// answers.
#[tauri::command]
#[specta::specta]
pub fn pause_all() -> PauseAllOutcome {
    operations().map(Operations::pause_all).unwrap_or_default()
}

/// Resumes every currently-paused operation. Backs "Resume all".
///
/// Returns the sweep's counts, like [`pause_all`].
#[tauri::command]
#[specta::specta]
pub fn resume_all() -> PauseAllOutcome {
    operations().map(Operations::resume_all).unwrap_or_default()
}

/// Moves a waiting operation one place earlier or later in line (the queue
/// window's ⌥↑ / ⌥↓). Only waiting operations move; running and paused ones
/// keep their place.
///
/// Returns where the operation ended up, so the window announces its real
/// place in line.
#[tauri::command]
#[specta::specta]
pub fn move_queued_operation(operation_id: String, direction: QueueMoveDirection) -> QueueMoveOutcome {
    operations().map_or(QueueMoveOutcome::NotQueued, |engine| {
        engine.move_queued_operation(&OperationId::from_wire(operation_id), direction)
    })
}

/// Puts a waiting operation at `position` in line (1-based, counting waiting
/// operations only): the drop of a drag in the queue window. Only waiting
/// operations move; running and paused ones keep their place.
///
/// Returns where the operation ended up, so the window announces its real
/// place in line.
#[tauri::command]
#[specta::specta]
pub fn place_queued_operation(operation_id: String, position: u32) -> QueueMoveOutcome {
    operations().map_or(QueueMoveOutcome::NotQueued, |engine| {
        engine.place_queued_operation(&OperationId::from_wire(operation_id), position)
    })
}

/// Starts a waiting operation at once, beside whatever runs or is paused on its
/// drives (the queue window's "Start now").
///
/// Without `confirmed`, one that works with the same files as an unfinished
/// operation ahead of it stays put and answers `shares_files` (`may_share_files` when
/// that can't be told): ask, then send it again confirmed. One that rewrites a file
/// another operation is at work on answers `rewrites_same_file`, confirmed or not.
// Off the main thread, where a sync command runs: it compares every path of both.
#[tauri::command]
#[specta::specta]
pub async fn start_queued_operation_now(operation_id: String, confirmed: bool) -> StartNowOutcome {
    let Ok(engine) = operations() else {
        return StartNowOutcome::NotQueued;
    };
    let id = OperationId::from_wire(operation_id);
    let start = tauri::async_runtime::spawn_blocking(move || engine.start_queued_operation_now(&id, confirmed));
    start.await.unwrap_or_else(|e| {
        log::warn!("starting a waiting operation now didn't finish: {e}");
        StartNowOutcome::NotQueued
    })
}

/// Drops one retained failure from the snapshot (the queue row's Dismiss, and
/// the foreground error dialog's close path). Dismissal is always explicit: a
/// failure never expires on its own.
#[tauri::command]
#[specta::specta]
pub fn dismiss_failed_operation(operation_id: String) {
    if let Ok(engine) = operations() {
        engine.dismiss_failed_operations(Some(&OperationId::from_wire(operation_id)));
    }
}

/// Starts a retained failure again as a new operation (the queue row's Retry).
/// The failed row is dropped once the new operation starts; a refused start
/// comes back as the typed error and leaves the row. `NothingToRetry` for an id
/// with no failure, no way to start again, or a Retry already starting.
#[tauri::command]
#[specta::specta]
pub async fn retry_failed_operation(operation_id: String) -> Result<RetryOutcome, WriteOperationError> {
    // Before `install` no failure is retained, so there's nothing to retry.
    match operations() {
        Ok(engine) => {
            engine
                .retry_failed_operation(&OperationId::from_wire(operation_id))
                .await
        }
        Err(_) => Ok(RetryOutcome::NothingToRetry),
    }
}

/// One kept operation with everything it left behind, or `None` once it's dismissed. Queue updates say only
/// how many files stayed, so whoever opens the list asks here. So does the dialog of a canceled copy or move,
/// which has no row: its `canRetry` says whether the rest can still start.
#[tauri::command]
#[specta::specta]
pub async fn get_kept_operation(operation_id: String) -> Option<OperationSnapshot> {
    operations().ok()?.kept_operation(&OperationId::from_wire(operation_id))
}

/// Drops every retained failure. Backs the queue window's "Dismiss all".
#[tauri::command]
#[specta::specta]
pub fn dismiss_all_failed_operations() {
    if let Ok(engine) = operations() {
        engine.dismiss_failed_operations(None);
    }
}
