//! macOS: the shared `QLPreviewPanel`, driven on the AppKit main thread through
//! `QuickLookController`, each hop under `blocking_with_timeout` (2 s) so a wedged AppKit pump
//! never freezes the IPC pool.
//!
//! Before the hop, `preview_target` decides what the panel shows: the path itself, or a temp
//! copy of an archive entry or a file on a phone or server, pulled on a blocking thread with
//! no deadline (the next request's ticket stops it instead, so cursoring never queues pulls).

// What the panel shows for a pane's path, and the tickets that let a newer request stop a pull.
mod preview_target;
// The biggest file Quick Look copies out (`advanced.quickLookSizeLimitMb`).
mod size_limit;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::deadline::BlockingBudget;
use tauri::{AppHandle, Manager};

use crate::file_viewer::host::pulls::PreviewTemp;
use crate::file_viewer::pull_watch::{PULL_STALL_LIMIT, PullWatch};
use crate::file_viewer::{PendingOpen, ViewerError};
use crate::ignore_poison::IgnorePoison;
use crate::quick_look::{QuickLookController, QuickLookOutcome};
use preview_target::{PULLS, PullTicket, no_preview_stand_in, resolve_preview_target};

pub(crate) use size_limit::{apply_saved_limit, set_size_limit_mb};

/// The controller, behind the mutex `tauri::State` holds.
pub(crate) type QuickLookState = Mutex<QuickLookController>;

/// The empty controller.
pub(crate) fn init_state() -> QuickLookState {
    Mutex::new(QuickLookController::new())
}

/// Opens the panel on `path`, or answers why it didn't.
pub(crate) async fn open(app: AppHandle, path: String, volume_id: String) -> Result<QuickLookOutcome, String> {
    show(
        app,
        path,
        volume_id,
        OnRefusal::OpenNothing,
        |controller, app, shown| controller.open_on_main(app, shown),
    )
    .await
}

/// Re-targets the open panel, or answers why it didn't.
pub(crate) async fn set_path(app: AppHandle, path: String, volume_id: String) -> Result<QuickLookOutcome, String> {
    show(
        app,
        path,
        volume_id,
        OnRefusal::ShowNoPreview,
        |controller, _app, shown| controller.set_path_on_main(shown),
    )
    .await
}

/// What a request does with the panel when its file previews nothing (over the size limit,
/// not readable, a stalled pull). A newer request taking over is never a refusal.
#[derive(Clone, Copy)]
enum OnRefusal {
    /// A first open: no panel at all, as before the press.
    OpenNothing,
    /// A re-target of the open panel: it shows the row's generic icon and name, the way
    /// Finder shows a file it can't preview, so it never keeps showing the previous file
    /// (`preview_target::no_preview_stand_in`).
    ShowNoPreview,
}

/// Resolves what to show for `path`, then hops to the main thread to `apply` it, but only
/// while no newer request has started. The panel keeps the copy it shows.
async fn show(
    app: AppHandle,
    path: String,
    volume_id: String,
    on_refusal: OnRefusal,
    apply: fn(&mut QuickLookController, &AppHandle, PathBuf) -> bool,
) -> Result<QuickLookOutcome, String> {
    use cmdr_fs::deadline::blocking_with_timeout;
    use std::sync::mpsc::channel;

    let ticket = PULLS.begin();
    // `refusal` is what to answer once a refused row's stand-in shows.
    let (shown, copy, refusal) = match resolve(path.clone(), volume_id, ticket.clone()).await? {
        Ok(Resolved { shown, copy }) => (shown, copy, None),
        Err(QuickLookOutcome::Superseded) => return Ok(QuickLookOutcome::Superseded),
        Err(outcome) => match on_refusal {
            OnRefusal::OpenNothing => return Ok(outcome),
            OnRefusal::ShowNoPreview => (no_preview_stand_in(&path), None, Some(outcome)),
        },
    };

    let app_inner = app.clone();
    blocking_with_timeout(Duration::from_secs(2), Err("timed out".to_string()), move || {
        let (tx, rx) = channel();
        let app_for_closure = app_inner.clone();
        app_inner
            .run_on_main_thread(move || {
                // The main thread runs these one at a time, so this check and the show
                // below can't interleave with a newer request's.
                let outcome = if PULLS.is_current(&ticket) {
                    let state = app_for_closure.state::<QuickLookState>();
                    let mut controller = state.lock_ignore_poison();
                    let applied = apply(&mut controller, &app_for_closure, shown);
                    if applied {
                        controller.hold_copy(copy);
                    }
                    match refusal {
                        Some(refusal) => refusal,
                        None if applied => QuickLookOutcome::Shown,
                        None => QuickLookOutcome::NotPreviewable,
                    }
                } else {
                    QuickLookOutcome::Superseded
                };
                let _ = tx.send(outcome);
            })
            .map_err(|e| format!("run_on_main_thread failed: {e}"))?;
        rx.recv().map_err(|_| "main-thread reply lost".to_string())
    })
    .await
}

/// A request ready for the panel: the file to show, and the copy to keep while it shows.
struct Resolved {
    shown: PathBuf,
    copy: Option<PreviewTemp>,
}

/// What the panel shows for `path`, or the refusal.
async fn resolve(
    path: String,
    volume_id: String,
    ticket: PullTicket,
) -> Result<Result<Resolved, QuickLookOutcome>, String> {
    resolve_within(path, volume_id, ticket, PULL_STALL_LIMIT).await
}

/// [`resolve`], giving up on a pull that gets no bytes for `stall_limit` (the viewer's
/// stall rule, `file_viewer/pull_watch.rs`): it answers `NotPreviewable` and frees its
/// `RESOLVES` slot, and the pull, detached rather than dropped, stops at its next chunk.
async fn resolve_within(
    path: String,
    volume_id: String,
    ticket: PullTicket,
    stall_limit: Duration,
) -> Result<Result<Resolved, QuickLookOutcome>, String> {
    let limit = size_limit::size_limit_bytes();
    let open = Arc::new(PendingOpen::new());
    let mut watch = PullWatch::new(Arc::clone(&open), |_| {});
    let resolved = RESOLVES
        .run_until_stalled(
            stall_limit,
            &mut watch,
            |message| ViewerError::Io {
                message: message.into(),
            },
            move || Ok(resolve_now(&path, &volume_id, limit, &open, ticket)),
        )
        .await;
    match resolved {
        Ok(resolved) => Ok(resolved),
        Err(ViewerError::StoppedResponding) => {
            log::debug!(target: "quick_look", "a copy-out got no bytes for {stall_limit:?}; previewing nothing");
            Ok(Err(QuickLookOutcome::NotPreviewable))
        }
        Err(e) => Err(format!("preview target task failed: {e}")),
    }
}

/// [`resolve`]'s blocking half: what to show for `path`, pulling it if it must.
fn resolve_now(
    path: &str,
    volume_id: &str,
    limit: u64,
    open: &PendingOpen,
    ticket: PullTicket,
) -> Result<Resolved, QuickLookOutcome> {
    // A request that waited its turn behind a slow pull may be stale by now: skip the
    // route confirm and the pull it would start.
    if !PULLS.is_current(&ticket) {
        return Err(QuickLookOutcome::Superseded);
    }
    // The stall clock starts now, not when the request began waiting for its slot.
    open.record_pull(0, None);
    let Ok(app_path) = AppPathBuf::from_wire(path) else {
        log::debug!(target: "quick_look", "not an app path: {}", cmdr_fs::log_private::LogPrivate::path(path));
        return Err(QuickLookOutcome::NotPreviewable);
    };
    // The copy-out reads the app path through its volume, as F3 does; only a file the OS
    // opens where it is crosses to its native form, once, for the panel's NSURL.
    let target = resolve_preview_target(&app_path, volume_id, limit, open, &ticket);
    target.into_shown().map(|(shown, copy)| Resolved { shown, copy })
}

/// Cursor-follow re-issues `set_path` faster than a slow archive (a zip on a busy share) or
/// phone answers, so two resolves run at a time and the rest wait; a waiting one that a
/// newer request overtook returns at once, and a stalled one gives its slot back.
static RESOLVES: BlockingBudget = BlockingBudget::new(2);

#[cfg(test)]
#[path = "resolve_test.rs"]
mod resolve_tests;

/// Closes the panel, stopping any pull still on its way to it.
pub(crate) async fn close(app: AppHandle) -> Result<(), String> {
    use cmdr_fs::deadline::blocking_with_timeout;
    use std::sync::mpsc::channel;

    drop(PULLS.begin());
    let app_inner = app.clone();
    blocking_with_timeout(Duration::from_secs(2), Err("timed out".to_string()), move || {
        let (tx, rx) = channel();
        let app_for_closure = app_inner.clone();
        app_inner
            .run_on_main_thread(move || {
                let state = app_for_closure.state::<QuickLookState>();
                QuickLookController::close_on_main(&state);
                let _ = tx.send(());
            })
            .map_err(|e| format!("run_on_main_thread failed: {e}"))?;
        rx.recv().map_err(|_| "main-thread reply lost".to_string())?;
        Ok::<(), String>(())
    })
    .await
}
