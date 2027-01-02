//! Acquiring and removing the on-disk AI model + binary.
//!
//! Drives the download → verify → first-launch install sequence (`start_ai_download` /
//! `do_download`), its cancellation, the stale-partial cleanup, and `uninstall_ai`.
//! The llama-server *process* lifecycle lives in [`super::server`]; this module only
//! puts the files in place (or removes them) and then hands off to the server module
//! for the initial health-checked launch.

use super::download::download_file;
use super::extract::{RuntimeSource, is_runtime_installed, remove_runtime};
use super::server::{
    LocalAiError, StartupOutcome, prepare_runtime, record_startup_outcome, spawn_and_track_server, stop_server,
    wait_for_server_health,
};
use super::state::{MANAGER, ManagerState, get_ai_dir, get_current_model, save_state};
use super::{
    AiExtracting, AiInstallComplete, AiInstalling, AiVerifying, DownloadProgress, get_default_model, get_model_by_id,
    is_local_ai_supported,
};
use crate::ignore_poison::IgnorePoison;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;
use tokio::sync::Notify;

/// Stale partial downloads older than this are cleaned up at app start.
const STALE_PARTIAL_SECONDS: u64 = 24 * 60 * 60; // 24 hours

/// Wakes every start waiting for a cancelled download to wind down (see [`StartDecision`]).
static DOWNLOAD_WOUND_DOWN: LazyLock<Notify> = LazyLock::new(Notify::new);

/// What a start request does, given the manager's download bookkeeping.
///
/// ⚠️ **The latest choice wins.** Picking Local, then Off, then Local again quickly used to end
/// with NO download: the re-pick arrived while the cancelled download was still winding down,
/// answered "already in progress", and the cancelled one then stopped. Now the re-pick waits for
/// the wind-down and runs its own download, unless a newer cancel lands while it waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartDecision {
    /// Nothing is running: this call runs the download (and has claimed it).
    Run,
    /// A download is running and nobody cancelled it: this call has nothing to add.
    AlreadyRunning,
    /// A cancelled download is still winding down: wait for it, then decide again.
    WaitForWindDown,
    /// A cancel arrived after this call did: the latest choice is no download.
    CancelledWhileWaiting,
}

/// Decides a start request against the manager, claiming the download when it runs.
/// `cancels_seen` is [`ManagerState::download_cancels`] as it was when the request arrived.
fn decide_start(m: &mut ManagerState, cancels_seen: u64) -> StartDecision {
    if m.download_cancels != cancels_seen {
        return StartDecision::CancelledWhileWaiting;
    }
    if !m.download_in_progress {
        // Claimed and un-cancelled under one lock, so a cancel landing right after this is honored
        // by the download it's aimed at rather than wiped by a later reset.
        m.download_in_progress = true;
        m.cancel_requested = false;
        return StartDecision::Run;
    }
    if m.cancel_requested {
        StartDecision::WaitForWindDown
    } else {
        StartDecision::AlreadyRunning
    }
}

/// Records a cancel. Counted, so a start waiting on a wind-down can tell a newer cancel from the
/// one it's waiting out.
fn request_download_cancel(m: &mut ManagerState) {
    m.cancel_requested = true;
    m.download_cancels += 1;
}

/// Records that a download ended (finished, failed, or cancelled), so the next start may run.
fn finish_download(m: &mut ManagerState) {
    m.download_in_progress = false;
}

/// Starts the AI download (binary + model).
#[tauri::command]
#[specta::specta]
pub async fn start_ai_download<R: Runtime>(app: AppHandle<R>) -> Result<(), LocalAiError> {
    // The model download is egress, so it reads the policy fresh.
    if let Err(refusal) = super::managed::local_ai_allowed(&*crate::managed_policy::for_egress().await) {
        log::info!("AI download: the organization's policy refuses local AI ({refusal:?}), not downloading");
        return Err(LocalAiError::Managed { refusal });
    }
    if !is_local_ai_supported() {
        return Err(LocalAiError::Unsupported);
    }

    let cancels_seen = MANAGER.lock_ignore_poison().as_ref().map_or(0, |m| m.download_cancels);
    loop {
        // Registered before the state is read, so a wind-down between the two can't be missed.
        let wound_down = DOWNLOAD_WOUND_DOWN.notified();
        tokio::pin!(wound_down);
        wound_down.as_mut().enable();

        let decision = match *MANAGER.lock_ignore_poison() {
            Some(ref mut m) => decide_start(m, cancels_seen),
            None => StartDecision::Run,
        };
        match decision {
            StartDecision::Run => break,
            StartDecision::AlreadyRunning => {
                log::warn!("AI download: already in progress, ignoring duplicate request");
                return Ok(());
            }
            StartDecision::WaitForWindDown => {
                log::info!(
                    "AI download: Local was picked again while a cancelled download winds down; starting once it stops"
                );
                wound_down.await;
            }
            StartDecision::CancelledWhileWaiting => return Err(LocalAiError::Cancelled),
        }
    }

    let result = do_download(&app).await;

    // Clear in-progress flag, then let a start waiting on this wind-down decide again.
    {
        let mut manager = MANAGER.lock_ignore_poison();
        if let Some(ref mut m) = *manager {
            finish_download(m);
        }
    }
    DOWNLOAD_WOUND_DOWN.notify_waiters();

    result
}

/// Cancels an in-progress download.
#[tauri::command]
#[specta::specta]
pub fn cancel_ai_download() {
    let mut manager = MANAGER.lock_ignore_poison();
    if let Some(ref mut m) = *manager {
        request_download_cancel(m);
    }
}

/// Uninstalls the AI model and binary, resets state.
/// Async because file deletion may block briefly.
#[tauri::command]
#[specta::specta]
pub async fn uninstall_ai() {
    tauri::async_runtime::spawn_blocking(uninstall_ai_sync).await.ok();
}

fn uninstall_ai_sync() {
    let mut manager = MANAGER.lock_ignore_poison();
    if let Some(ref mut m) = *manager {
        // Stop server if running. A failed start was about these files, so it goes with them.
        stop_server(m);
        // A Stop or a failed start was about the deleted model; a re-download starts fresh.
        m.start_failed = false;
        m.manually_stopped = false;

        // Delete files
        let model = get_model_by_id(&m.state.installed_model_id).unwrap_or_else(get_default_model);
        remove_runtime(&m.ai_dir);
        let _ = fs::remove_file(m.ai_dir.join(model.filename));

        // Reset state
        m.state.installed = false;
        m.state.port = None;
        m.state.pid = None;
        m.state.model_download_complete = false;
        save_state(&m.ai_dir, &m.state);
    }
}

/// Cleans up stale partial downloads older than 24 hours.
pub(super) fn cleanup_stale_partial_download(m: &mut ManagerState) {
    // Only cleanup if there's a partial download (not complete) with a start timestamp
    if m.state.model_download_complete {
        return;
    }

    let Some(started) = m.state.partial_download_started else {
        return;
    };

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    if now.saturating_sub(started) >= STALE_PARTIAL_SECONDS {
        let model = get_model_by_id(&m.state.installed_model_id).unwrap_or_else(get_default_model);
        let model_path = m.ai_dir.join(model.filename);
        if model_path.exists() {
            log::debug!(
                "AI: cleaning up stale partial download (started {} hours ago)",
                (now - started) / 3600
            );
            let _ = fs::remove_file(&model_path);
            m.state.partial_download_started = None;
            save_state(&m.ai_dir, &m.state);
        }
    }
}

async fn do_download<R: Runtime>(app: &AppHandle<R>) -> Result<(), LocalAiError> {
    let ai_dir = get_ai_dir(app);
    fs::create_dir_all(&ai_dir).map_err(|e| format!("Failed to create AI directory: {e}"))?;

    // Get the model to download (use default for new installs)
    let model = get_current_model();
    // allowed-log-private: a bundled AI model's display name, not a user value
    log::debug!("AI download: using model {} ({})", model.id, model.display_name);

    // Set the model ID we're installing. The cancel flag was already reset by `decide_start`, under
    // the same lock that claimed this download: resetting it here would wipe a cancel that landed
    // in between.
    {
        let mut manager = MANAGER.lock_ignore_poison();
        if let Some(ref mut m) = *manager {
            m.state.installed_model_id = model.id.to_string();
        }
    }

    // Step 1: Put llama-server in place. The start at the end checks it again; doing it first means a
    // problem shows before the big download.
    if !is_runtime_installed(&ai_dir) {
        let _ = AiExtracting.emit(app);
    }
    let model_path = ai_dir.join(model.filename);
    // A cancel here deletes nothing: the model may be whole, and an older runtime still works.
    let runtime_bytes = put_runtime_in_place(app, &model_path, model.size_bytes).await?;
    if is_cancel_requested() {
        return Err(LocalAiError::Cancelled);
    }

    // Step 2: Download the GGUF model

    // Track when this partial download started (for stale cleanup)
    {
        let mut manager = MANAGER.lock_ignore_poison();
        if let Some(ref mut m) = *manager {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            m.state.partial_download_started = Some(now);
            save_state(&m.ai_dir, &m.state);
        }
    }

    // A cancel ends the transfer with an error too; the flag, not the error's wording, says which.
    if let Err(detail) = download_file(
        model.url,
        &model_path,
        model.size_bytes,
        is_cancel_requested,
        |progress| {
            let _ = after_runtime(progress, runtime_bytes).emit(app);
        },
    )
    .await
    {
        return Err(if is_cancel_requested() {
            LocalAiError::Cancelled
        } else {
            LocalAiError::Failed { detail }
        });
    }

    // Step 3: Verify download integrity by checking file size
    let _ = AiVerifying.emit(app);
    let actual_size = fs::metadata(&model_path)
        .map(|m| m.len())
        .map_err(|e| format!("Failed to read downloaded model file: {e}"))?;

    if actual_size < model.size_bytes {
        crate::log_error!(
            "AI download: model file size mismatch. Expected {} bytes, got {} bytes",
            model.size_bytes,
            actual_size
        );
        return Err(format!(
            "Download incomplete: expected {} bytes, got {} bytes",
            model.size_bytes, actual_size
        )
        .into());
    }

    log::debug!("AI download: model verified, {} bytes", actual_size);

    // Mark download as complete and update state
    {
        let mut manager = MANAGER.lock_ignore_poison();
        if let Some(ref mut m) = *manager {
            m.state.installed = true;
            m.state.model_download_complete = true;
            m.state.partial_download_started = None; // Clear partial marker
            save_state(&m.ai_dir, &m.state);
        }
    }

    // Emit installing event so UI shows "Setting up AI…" while server starts
    let _ = AiInstalling.emit(app);

    // Start the server FIRST, then emit install complete.
    // Spawn synchronously so PID is tracked immediately, then health-check async. The transfer took
    // minutes, so ask the policy fresh first; `spawn_and_track_server` asks again under the lock, on
    // the cache this read just refreshed. The model stays installed either way.
    if let Err(refusal) = super::managed::local_ai_allowed(&*crate::managed_policy::for_egress().await) {
        log::info!(
            "AI download: the organization's policy now refuses local AI ({refusal:?}), not starting the server"
        );
        return Err(LocalAiError::Managed { refusal });
    }
    let (pid, port, cancel) = {
        let mut manager = MANAGER.lock_ignore_poison();
        let Some(ref mut m) = *manager else {
            return Err(String::from("AI manager not initialized").into());
        };
        // Downloading the model is a request to run it, so it clears an earlier Stop.
        m.manually_stopped = false;
        m.start_failed = false;
        let spawned = spawn_and_track_server(m)?;
        // Loading, as the Server row and on-demand requests read it; the outcome clears it.
        m.server_starting = true;
        m.changes.send_replace(());
        spawned
    };
    let outcome = wait_for_server_health(&ai_dir, pid, port, cancel).await;
    // The same bookkeeping as every start (idle clock, watcher, a sticky failure), with the
    // installer's own events instead of `ai-server-ready`.
    let _ = record_startup_outcome(&outcome, pid);
    match outcome {
        StartupOutcome::Ready => {}
        // The user switched away mid-install. The model is installed and state saved;
        // the server start was deliberately abandoned, so this isn't an install failure.
        StartupOutcome::Cancelled => return Ok(()),
        StartupOutcome::Failed(e) => return Err(e.into()),
    }

    // Emit install complete only after server is healthy
    let _ = AiInstallComplete.emit(app);

    Ok(())
}

/// Puts the runtime in place: a copy from the app, or the pinned download. Answers how many bytes it
/// downloaded. The download shows as the first part of the whole setup's progress.
async fn put_runtime_in_place<R: Runtime>(
    app: &AppHandle<R>,
    model_path: &Path,
    model_size: u64,
) -> Result<u64, LocalAiError> {
    let pin = {
        let manager = MANAGER.lock_ignore_poison();
        let Some(ref m) = *manager else {
            return Err(String::from("AI manager not initialized").into());
        };
        match m.runtime_source {
            Some(RuntimeSource::Pinned(pin)) => pin,
            _ if m.child_pid.is_some() => return Ok(0),
            _ => return prepare_runtime(m).map(|()| 0),
        }
    };
    let model_there = fs::metadata(model_path).map_or(0, |m| m.len().min(model_size));
    let started = Instant::now();
    let mut last_emit = started;
    let downloaded = super::runtime_fetch::install(
        pin,
        |m| m.cancel_requested,
        move |bytes| {
            if last_emit.elapsed() >= Duration::from_millis(200) {
                last_emit = Instant::now();
                let speed = (bytes as f64 / started.elapsed().as_secs_f64()) as u64;
                let _ = runtime_progress(bytes, pin.size_bytes, model_there, model_size, speed).emit(app);
            }
        },
    )
    .await?;
    Ok(downloaded)
}

/// The setup's progress while the runtime downloads: the model is still to come, apart from what an
/// earlier try left of it.
fn runtime_progress(bytes: u64, runtime_size: u64, model_there: u64, model_size: u64, speed: u64) -> DownloadProgress {
    let bytes_downloaded = model_there + bytes;
    let total_bytes = model_size + runtime_size;
    DownloadProgress {
        bytes_downloaded,
        total_bytes,
        speed,
        eta_seconds: total_bytes
            .saturating_sub(bytes_downloaded)
            .checked_div(speed)
            .unwrap_or(0),
    }
}

/// The model's progress, counted on from the `runtime_bytes` downloaded before it.
fn after_runtime(progress: DownloadProgress, runtime_bytes: u64) -> DownloadProgress {
    DownloadProgress {
        bytes_downloaded: progress.bytes_downloaded + runtime_bytes,
        // Zero means the server didn't say.
        total_bytes: if progress.total_bytes == 0 {
            0
        } else {
            progress.total_bytes + runtime_bytes
        },
        ..progress
    }
}

fn is_cancel_requested() -> bool {
    let manager = MANAGER.lock_ignore_poison();
    manager.as_ref().is_some_and(|m| m.cancel_requested)
}

#[cfg(test)]
mod tests {
    use super::super::AiState;
    use super::super::state::new_manager_state;
    use super::*;
    use std::path::PathBuf;

    fn manager() -> ManagerState {
        new_manager_state(PathBuf::from("/nonexistent/ai"), AiState::default())
    }

    /// The organization's "no" is typed, never a sentence: the frontend logs it at info.
    #[tokio::test]
    async fn under_ai_off_the_download_refuses_typed() {
        use crate::managed_policy::ManagedAiRefusal;
        use crate::managed_policy::testing::{self, DISABLE_AI};
        let _policy = testing::override_for_test(testing::forcing(&[DISABLE_AI]));
        let app = tauri::test::mock_app();
        assert_eq!(
            start_ai_download(app.handle().clone()).await,
            Err(LocalAiError::Managed {
                refusal: ManagedAiRefusal::AiOff
            })
        );
    }

    /// The bar never jumps back or changes its total when the model's download takes over.
    #[test]
    fn the_runtimes_progress_runs_on_into_the_models() {
        let during_runtime = runtime_progress(6, 6, 0, 2000, 2);
        assert_eq!((during_runtime.bytes_downloaded, during_runtime.total_bytes), (6, 2006));
        assert_eq!(during_runtime.eta_seconds, 1000);
        let model = DownloadProgress {
            bytes_downloaded: 1,
            total_bytes: 2000,
            speed: 2,
            eta_seconds: 999,
        };
        let during_model = after_runtime(model, 6);
        assert_eq!((during_model.bytes_downloaded, during_model.total_bytes), (7, 2006));

        // A model an earlier try half downloaded already counts.
        assert_eq!(runtime_progress(1, 6, 1000, 2000, 0).bytes_downloaded, 1001);
    }

    #[test]
    fn a_start_with_nothing_running_claims_the_download() {
        let mut m = manager();
        let seen = m.download_cancels;
        assert_eq!(decide_start(&mut m, seen), StartDecision::Run);
        assert!(m.download_in_progress);
    }

    #[test]
    fn a_duplicate_start_while_a_download_runs_has_nothing_to_add() {
        let mut m = manager();
        let seen = m.download_cancels;
        assert_eq!(decide_start(&mut m, seen), StartDecision::Run);
        assert_eq!(decide_start(&mut m, seen), StartDecision::AlreadyRunning);
    }

    /// Local, then Off, then Local again: the re-pick arrives while the cancelled download still
    /// winds down. Pre-fix it answered "already running" and returned, the cancelled download then
    /// stopped, and nothing ran at all.
    #[test]
    fn local_off_local_waits_out_the_cancelled_download_then_runs_its_own() {
        let mut m = manager();
        let first = m.download_cancels;
        assert_eq!(decide_start(&mut m, first), StartDecision::Run);
        request_download_cancel(&mut m);

        let repick = m.download_cancels;
        assert_eq!(decide_start(&mut m, repick), StartDecision::WaitForWindDown);

        finish_download(&mut m);
        assert_eq!(decide_start(&mut m, repick), StartDecision::Run);
        assert!(
            !m.cancel_requested,
            "the old cancel must not stop the download the re-pick just started"
        );
    }

    /// Local, Off, Local, Off: the second Off lands while the re-pick waits, and it's the newest
    /// choice, so the waiting start gives up without claiming anything.
    #[test]
    fn a_cancel_while_waiting_is_the_newer_choice() {
        let mut m = manager();
        let first = m.download_cancels;
        assert_eq!(decide_start(&mut m, first), StartDecision::Run);
        request_download_cancel(&mut m);

        let repick = m.download_cancels;
        assert_eq!(decide_start(&mut m, repick), StartDecision::WaitForWindDown);
        request_download_cancel(&mut m);

        finish_download(&mut m);
        assert_eq!(decide_start(&mut m, repick), StartDecision::CancelledWhileWaiting);
        assert!(!m.download_in_progress, "a start that gives up claims nothing");
    }
}
