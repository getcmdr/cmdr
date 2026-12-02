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
use std::sync::Mutex;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::deadline::BlockingBudget;
use tauri::{AppHandle, Manager};

use crate::file_viewer::host::pulls::PreviewTemp;
use crate::ignore_poison::IgnorePoison;
use crate::quick_look::{QuickLookController, QuickLookOutcome};
use preview_target::{PULLS, PullTicket, resolve_preview_target};

pub(crate) use size_limit::{apply_saved_limit, set_size_limit_mb};

/// The controller, behind the mutex `tauri::State` holds.
pub(crate) type QuickLookState = Mutex<QuickLookController>;

/// The empty controller.
pub(crate) fn init_state() -> QuickLookState {
    Mutex::new(QuickLookController::new())
}

/// Opens the panel on `path`, or answers why it didn't.
pub(crate) async fn open(app: AppHandle, path: String, volume_id: String) -> Result<QuickLookOutcome, String> {
    show(app, path, volume_id, |controller, app, shown| {
        controller.open_on_main(app, shown)
    })
    .await
}

/// Re-targets the open panel, or answers why it didn't.
pub(crate) async fn set_path(app: AppHandle, path: String, volume_id: String) -> Result<QuickLookOutcome, String> {
    show(app, path, volume_id, |controller, _app, shown| {
        controller.set_path_on_main(shown)
    })
    .await
}

/// Resolves what to show for `path`, then hops to the main thread to `apply` it, but only
/// while no newer request has started. The panel keeps the copy it shows.
async fn show(
    app: AppHandle,
    path: String,
    volume_id: String,
    apply: fn(&mut QuickLookController, &AppHandle, PathBuf) -> bool,
) -> Result<QuickLookOutcome, String> {
    use cmdr_fs::deadline::blocking_with_timeout;
    use std::sync::mpsc::channel;
    use tokio::time::Duration;

    let Resolved { shown, copy, ticket } = match resolve(path, volume_id, PULLS.begin()).await? {
        Ok(resolved) => resolved,
        Err(outcome) => return Ok(outcome),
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
                    if apply(&mut controller, &app_for_closure, shown) {
                        controller.hold_copy(copy);
                        QuickLookOutcome::Shown
                    } else {
                        QuickLookOutcome::NotPreviewable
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

/// A request ready for the panel: the file to show, the copy to keep while it shows, and
/// the ticket it shows under.
struct Resolved {
    shown: PathBuf,
    copy: Option<PreviewTemp>,
    ticket: PullTicket,
}

/// What the panel shows for `path`, or the refusal.
async fn resolve(
    path: String,
    volume_id: String,
    ticket: PullTicket,
) -> Result<Result<Resolved, QuickLookOutcome>, String> {
    let limit = size_limit::size_limit_bytes();
    RESOLVES
        .run(move || {
            // A request that waited its turn behind a slow pull may be stale by now: skip
            // the route confirm and the pull it would start.
            if !PULLS.is_current(&ticket) {
                return Err(QuickLookOutcome::Superseded);
            }
            // A pane path crosses to the OS here, once: the panel needs its NSURL, and the
            // copy-out reads it back through the viewer's bridge.
            let Some(requested) = AppPathBuf::from_wire(&path).ok().and_then(|p| p.to_native().ok()) else {
                log::debug!(target: "quick_look", "not a path the OS can name: {}", cmdr_fs::log_private::LogPrivate::path(&path));
                return Err(QuickLookOutcome::NotPreviewable);
            };
            let target = resolve_preview_target(&requested, &volume_id, limit, &ticket);
            target.into_shown().map(|(shown, copy)| Resolved { shown, copy, ticket })
        })
        .await
        .map_err(|e| format!("preview target task failed: {e}"))
}

/// Cursor-follow re-issues `set_path` faster than a slow archive (a zip on a busy share)
/// answers, so two resolves run at a time and the rest wait; a waiting one that a newer
/// request overtook returns at once.
static RESOLVES: BlockingBudget = BlockingBudget::new(2);

/// Closes the panel, stopping any pull still on its way to it.
pub(crate) async fn close(app: AppHandle) -> Result<(), String> {
    use cmdr_fs::deadline::blocking_with_timeout;
    use std::sync::mpsc::channel;
    use tokio::time::Duration;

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
