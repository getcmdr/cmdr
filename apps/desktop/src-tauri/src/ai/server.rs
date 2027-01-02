//! Starting, health-checking, and stopping the local llama-server.
//!
//! The stateful layer above the stateless [`super::process`] syscalls: it spawns the
//! server inside the `MANAGER` lock (so `child_pid` is tracked with no race window),
//! health-checks it asynchronously, and keeps the `child_pid` / `start_cancel` /
//! `server_starting` fields coherent across rapid provider switches. The
//! quiet-stop-vs-real-failure protocol ([`StartupOutcome`] + the cancel token) lives
//! here. See `ai/DETAILS.md` § Startup flow.

use super::extract::{PinnedState, RuntimeSource, ensure_pinned_runtime, ensure_runtime};
use super::process::{
    SERVER_LOG_FILENAME, find_available_port, is_child_running, kill_and_reap_in_background, kill_stale_llama_servers,
    log_diagnostics, read_log_tail, spawn_llama_server,
};
use super::runtime_fetch::{FetchError, refresh_in_background};
use super::state::{MANAGER, ManagerState, ServerEvent, ServerEvents, announce, is_fully_installed, save_state};
use super::{get_default_model, get_model_by_id, is_local_ai_supported};
use crate::ignore_poison::IgnorePoison;
use crate::managed_policy::ManagedAiRefusal;
use crate::pluralize::pluralize;
use std::path::Path;
use tauri::{AppHandle, Runtime};
use tokio_util::sync::CancellationToken;

/// Why `start_ai_server` or `start_ai_download` didn't do its job. Exported to `bindings.ts`
/// through `ipc.rs`'s `.typ` (both commands are generic, so specta doesn't collect them).
///
/// ❌ `detail` is for logs only, never a sentence a person reads.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum LocalAiError {
    /// The organization's policy refuses local AI. Not a failure: ❌ never log it at warn or error.
    Managed { refusal: ManagedAiRefusal },
    /// Local AI needs Apple Silicon.
    Unsupported,
    /// The download stopped on request: the person's, or a policy change's (`apply_policy_change`).
    Cancelled,
    /// Anything else: extraction, the download, the size check, the spawn.
    Failed { detail: String },
}

impl From<String> for LocalAiError {
    fn from(detail: String) -> Self {
        Self::Failed { detail }
    }
}

impl From<FetchError> for LocalAiError {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::Cancelled => Self::Cancelled,
            other => Self::Failed {
                detail: other.to_string(),
            },
        }
    }
}

/// Stops the local llama-server without uninstalling: the person's Stop button.
///
/// A Stop is sticky (`manually_stopped`): no AI request loads the model again until Start, so
/// the button never quietly undoes itself. `ai/DETAILS.md` § Idle unload and on-demand load.
#[tauri::command]
#[specta::specta]
pub fn stop_ai_server() {
    let events = {
        let mut manager = MANAGER.lock_ignore_poison();
        let Some(ref mut m) = *manager else { return };
        m.manually_stopped = true;
        stop_server(m);
        m.events.clone()
    };
    announce(events.as_ref(), ServerEvent::Down);
}

/// Stops the server (or its start in progress) and clears its tracking, for every stop: the
/// person's, an idle unload, a provider switch, the organization's policy, an uninstall. Sets no
/// sticky flag; the caller decides what the stop means.
pub(super) fn stop_server(m: &mut ManagerState) {
    // Cancel an in-flight startup first, so its waiter sees an intentional stop rather than a
    // crash.
    if let Some(token) = m.start_cancel.take() {
        token.cancel();
    }
    m.server_starting = false;
    if let Some(pid) = m.child_pid.take() {
        log::info!("AI: stopping server (PID {pid})");
        // A server that already exited was reaped by the liveness check; its pid may belong to
        // another process by now, so only a running child gets the signal.
        if is_child_running(pid) {
            kill_and_reap_in_background(pid);
        }
        m.state.port = None;
        m.state.pid = None;
        save_state(&m.ai_dir, &m.state);
    }
    m.changes.send_replace(());
}

/// Clears the tracking of a server that already exited on its own (and was reaped), without
/// signalling its pid, which the system may have reused.
pub(super) fn forget_exited_server(m: &mut ManagerState) {
    if let Some(token) = m.start_cancel.take() {
        token.cancel();
    }
    m.server_starting = false;
    m.child_pid = None;
    m.state.port = None;
    m.state.pid = None;
    save_state(&m.ai_dir, &m.state);
    m.changes.send_replace(());
}

/// Starts the local llama-server with the given context size: the person's Start, Load now,
/// Try again, and the context size's Apply. Clears a Stop and a failed start, and returns
/// immediately; the health check runs in the background.
///
/// `_app` keeps the command generic like `start_ai_download`, so both stay hand-typed (`ipc.rs`).
#[tauri::command]
#[specta::specta]
pub fn start_ai_server<R: Runtime>(_app: AppHandle<R>, ctx_size: u32) -> Result<(), LocalAiError> {
    if let Err(refusal) = super::managed::local_ai_allowed(&crate::managed_policy::current()) {
        log::info!("AI server: the organization's policy refuses local AI ({refusal:?}), not starting");
        return Err(LocalAiError::Managed { refusal });
    }
    if !is_local_ai_supported() {
        return Err(LocalAiError::Unsupported);
    }

    let mut manager = MANAGER.lock_ignore_poison();
    let Some(ref mut m) = *manager else {
        return Err(String::from("AI manager not initialized").into());
    };
    m.context_size = ctx_size;
    m.manually_stopped = false;
    m.start_failed = false;
    m.changes.send_replace(());

    if is_fully_installed(m) && m.child_pid.is_none() {
        begin_start(m)?;
    }
    Ok(())
}

/// Spawns the server inside the lock and health-checks it in the background, for every start
/// that isn't the installer's (which awaits its own): launch, Start, and a request's on-demand
/// load (`on_demand::acquire`). The health check announces `Starting`, then `Ready` or `Down`,
/// and bumps `changes` when it ends, which is what on-demand requests wait on.
pub(super) fn begin_start(m: &mut ManagerState) -> Result<(), LocalAiError> {
    if !is_local_ai_supported() {
        return Err(LocalAiError::Unsupported);
    }
    let (pid, port, cancel) = match spawn_and_track_server(m) {
        Ok(spawned) => spawned,
        Err(e) => {
            if !matches!(e, LocalAiError::Managed { .. }) {
                m.start_failed = true;
                m.changes.send_replace(());
            }
            return Err(e);
        }
    };
    m.server_starting = true;
    m.changes.send_replace(());
    let events = m.events.clone();
    let ai_dir = m.ai_dir.clone();
    tauri::async_runtime::spawn(async move {
        announce(events.as_ref(), ServerEvent::Starting);
        handle_startup_outcome(wait_for_server_health(&ai_dir, pid, port, cancel).await, pid);
    });
    Ok(())
}

/// Logs a startup outcome at the right severity, records it (`record_startup_outcome`), and
/// announces `Ready` or `Down`. A `Cancelled` outcome (provider switched away, server stopped,
/// or superseded) is deliberately quiet: no ERROR, no event. That's the normal case when
/// someone toggles local AI on and off.
pub(super) fn handle_startup_outcome(outcome: StartupOutcome, pid: u32) {
    match &outcome {
        StartupOutcome::Ready => log::info!("AI: server ready"),
        StartupOutcome::Cancelled => {
            log::debug!("AI server: startup cancelled (provider switched or server stopped)");
        }
        StartupOutcome::Failed(e) => crate::log_error!("AI manager: server didn't start: {e}"),
    }
    let events = record_startup_outcome(&outcome, pid);
    match outcome {
        StartupOutcome::Ready => announce(events.as_ref(), ServerEvent::Ready),
        StartupOutcome::Failed(_) => announce(events.as_ref(), ServerEvent::Down),
        StartupOutcome::Cancelled => {}
    }
}

/// The bookkeeping every startup ends with, the installer's included: clears `server_starting`
/// unless a newer startup has taken over the slot, marks a failure sticky, starts the idle clock
/// on success, and bumps `changes` so waiting requests and the idle watcher re-decide. Returns the
/// event sender for the caller to announce with, outside the lock.
pub(super) fn record_startup_outcome(outcome: &StartupOutcome, pid: u32) -> Option<ServerEvents> {
    let mut manager = MANAGER.lock_ignore_poison();
    let m = manager.as_mut()?;
    if startup_task_owns_slot(m.child_pid, pid) {
        m.server_starting = false;
        match outcome {
            StartupOutcome::Ready => {
                m.start_failed = false;
                m.last_used = tokio::time::Instant::now();
            }
            StartupOutcome::Failed(_) => m.start_failed = true,
            StartupOutcome::Cancelled => {}
        }
    }
    m.changes.send_replace(());
    m.events.clone()
}

/// Makes sure the runtime in `ai_dir` is one this app may run: its own release, copied out of the app
/// (`extract::ensure_runtime`), or the downloaded one, checked against its pin
/// (`extract::ensure_pinned_runtime`). Without the pinned one it also starts downloading it; an older
/// runtime of ours serves meanwhile. Takes the locked state, so no start can slip in between; the
/// caller makes sure no server runs.
pub(super) fn prepare_runtime(m: &ManagerState) -> Result<(), LocalAiError> {
    let prepared = match &m.runtime_source {
        Some(RuntimeSource::Pinned(pin)) => {
            let state = ensure_pinned_runtime(pin, &m.ai_dir, super::runtime_pin::is_from_an_earlier_cmdr);
            if !matches!(state, Ok(PinnedState::Current)) {
                refresh_in_background(pin);
            }
            state.map(|_state| ())
        }
        Some(RuntimeSource::Bundled(bundled)) => ensure_runtime(Some(bundled), &m.ai_dir).map(|_state| ()),
        None => ensure_runtime(None, &m.ai_dir).map(|_state| ()),
    };
    prepared.map_err(|e| LocalAiError::Failed { detail: e.to_string() })
}

/// Spawns llama-server and immediately tracks its PID in manager state.
/// Must be called while holding the MANAGER lock.
/// Returns (pid, port) for the caller to health-check asynchronously.
pub(super) fn spawn_and_track_server(m: &mut ManagerState) -> Result<(u32, u16, CancellationToken), LocalAiError> {
    // The lowest "start" function, so every caller shares this gate. The cache is current: a caller
    // on an async path read it fresh first (`for_egress`), and a change swaps the cache BEFORE
    // `apply_policy_change` takes this lock to stop the server, so a spawn either sees the new
    // policy here or gets stopped right after.
    if let Err(refusal) = super::managed::local_ai_allowed(&crate::managed_policy::current()) {
        return Err(LocalAiError::Managed { refusal });
    }
    let model = get_model_by_id(&m.state.installed_model_id).unwrap_or_else(get_default_model);
    let port = find_available_port().ok_or_else(|| String::from("No available port"))?;

    log::debug!(
        "AI server: starting llama-server on port {port} with context size {}",
        m.context_size
    );

    // Supersede any previous in-flight startup: its health-check waiter should exit
    // quietly rather than report the now-orphaned PID's death as a failure.
    if let Some(token) = m.start_cancel.take() {
        token.cancel();
    }

    // Belt-and-suspenders: stop any stale llama-servers before spawning a new one
    kill_stale_llama_servers(&m.ai_dir);

    // After the sweep and before the spawn: the one moment nothing runs from these files.
    prepare_runtime(m)?;

    let pid = spawn_llama_server(&m.ai_dir, model.filename, port, m.context_size)?;

    // Track PID immediately (no race window where a process exists untracked)
    let cancel = CancellationToken::new();
    m.start_cancel = Some(cancel.clone());
    m.child_pid = Some(pid);
    m.state.port = Some(port);
    m.state.pid = Some(pid);
    save_state(&m.ai_dir, &m.state);

    Ok((pid, port, cancel))
}

/// Outcome of waiting for a freshly-spawned llama-server to become healthy.
pub(super) enum StartupOutcome {
    /// The server passed its health check and is ready.
    Ready,
    /// Startup was intentionally cancelled: the provider was switched away, the server was
    /// stopped, or a newer spawn superseded this one. Not a failure: the caller logs it
    /// quietly and emits no "ready" event.
    Cancelled,
    /// The server genuinely failed to start (crashed, or never became healthy in time).
    Failed(String),
}

/// A finished startup task should clear `server_starting` only if it still owns the slot:
/// either it's the current child, or no child is tracked (the server was stopped or the
/// process failed and was cleaned up). If a newer startup has taken over (`child_pid` now
/// points at a different process), that task owns the flag and this one must leave it alone.
fn startup_task_owns_slot(current_child: Option<u32>, my_pid: u32) -> bool {
    current_child.is_none_or(|current| current == my_pid)
}

/// Waits for the server to become healthy (polls every 500ms, up to 60s). Returns early and
/// quietly if `cancel` fires (an intentional stop or supersede). On genuine failure or
/// timeout, kills the process and clears state.
pub(super) async fn wait_for_server_health(
    ai_dir: &Path,
    pid: u32,
    port: u16,
    cancel: CancellationToken,
) -> StartupOutcome {
    // Brief pause to let the process initialize. A `biased` select checks cancellation first,
    // so an intentional stop during this window never gets misread as a crash below.
    tokio::select! {
        biased;
        () = cancel.cancelled() => return StartupOutcome::Cancelled,
        () = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
    }
    if !is_child_running(pid) {
        cleanup_failed_server(pid, ServerProcess::Exited);
        let last_lines = read_log_tail(ai_dir, 20);
        crate::log_error!("AI server: process died immediately. Last log lines:\n{last_lines}");
        let log_path = ai_dir.join(SERVER_LOG_FILENAME);
        return StartupOutcome::Failed(format!("llama-server crashed on startup. Check log at: {log_path:?}"));
    }

    log::debug!("AI server: waiting for health check on port {port}...");
    for i in 0..120 {
        tokio::select! {
            biased;
            () = cancel.cancelled() => return StartupOutcome::Cancelled,
            () = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }

        if !is_child_running(pid) {
            // A genuine death: an intentional stop would have cancelled the token, and the
            // biased select above would have returned `Cancelled` before reaching here.
            cleanup_failed_server(pid, ServerProcess::Exited);
            let last_lines = read_log_tail(ai_dir, 20);
            crate::log_error!("AI server: process died during startup. Last log lines:\n{last_lines}");
            return StartupOutcome::Failed(format!("llama-server process (PID {pid}) died during startup"));
        }

        if health_check(port).await {
            log::debug!("AI server: healthy on port {port} after {}s", (i + 1) / 2);
            return StartupOutcome::Ready;
        }

        if i % 10 == 9 {
            log::debug!("AI server: still waiting for health check ({}s)...", (i + 1) / 2);
            if let Some((line_count, last_line)) = log_diagnostics(ai_dir) {
                log::debug!(
                    "AI server: log has {}, last: {last_line}",
                    pluralize(line_count as u64, "line")
                );
            }
        }
    }

    // Timed out; kill the process instead of leaving it orphaned
    cleanup_failed_server(pid, ServerProcess::Running);
    let last_lines = read_log_tail(ai_dir, 20);
    crate::log_error!("AI server: health check timed out. Last log lines:\n{last_lines}");
    StartupOutcome::Failed(String::from("llama-server failed to become healthy within 60s"))
}

/// Checks if the local llama-server is healthy. Pings `/health` directly; `genai`
/// doesn't expose this, and it's not a chat call anyway.
async fn health_check(port: u16) -> bool {
    let url = format!("http://127.0.0.1:{port}/health");

    let client = match cmdr_http::client_builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            log::debug!("AI health_check: failed to build client: {e}");
            return false;
        }
    };

    match client.get(&url).send().await {
        Ok(response) => {
            let status = response.status();
            if status.is_success() {
                true
            } else {
                let body = response.text().await.unwrap_or_default();
                log::debug!("AI health_check: HTTP {status}, body: {body}");
                false
            }
        }
        Err(e) => {
            log::trace!("AI health_check: connection error (expected during startup): {e}");
            false
        }
    }
}

/// Whether a failed server's process still runs (a timeout) or already exited and was reaped by
/// `is_child_running` (a crash), whose pid must not be signalled again.
enum ServerProcess {
    Running,
    Exited,
}

/// Stops a failed server's process (when it still runs) and clears its tracking state.
/// Only clears state if the tracked PID still matches (avoids clobbering a newer spawn).
fn cleanup_failed_server(pid: u32, process: ServerProcess) {
    if matches!(process, ServerProcess::Running) {
        kill_and_reap_in_background(pid);
    }
    let mut manager = MANAGER.lock_ignore_poison();
    if let Some(ref mut m) = *manager
        && m.child_pid == Some(pid)
    {
        m.child_pid = None;
        m.state.port = None;
        m.state.pid = None;
        // In the same critical section as the cleanup: between this and the outcome's own
        // bookkeeping, a request would otherwise read `Unloaded` and relaunch the broken model.
        m.server_starting = false;
        m.start_failed = true;
        m.changes.send_replace(());
        save_state(&m.ai_dir, &m.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PID above macOS's default `PID_MAX` (99999), so it's never a live process. Positive
    /// as an `i32`, so `kill(pid, 0)` reports "no such process" rather than the `-1` broadcast.
    const DEAD_PID: u32 = 999_999;
    const UNUSED_DIR: &str = "/nonexistent-cmdr-startup-test-dir";

    /// The lowest "start" function asks the policy itself, so no caller (the installer's
    /// post-download start, `configure_ai`, `start_ai_server`) can spawn `llama-server` under
    /// `DisableAI`, however late the policy arrived.
    #[test]
    fn under_ai_off_nothing_spawns_the_server() {
        use crate::managed_policy::ManagedAiRefusal;
        use crate::managed_policy::testing::{self, DISABLE_AI};
        let _policy = testing::override_for_test(testing::forcing(&[DISABLE_AI]));
        let mut m = super::super::state::new_manager_state(
            std::path::PathBuf::from(UNUSED_DIR),
            super::super::AiState::default(),
        );
        assert_eq!(
            spawn_and_track_server(&mut m).err(),
            Some(LocalAiError::Managed {
                refusal: ManagedAiRefusal::AiOff
            })
        );
        assert_eq!(m.child_pid, None);
    }

    /// A refusal is typed, so the frontend can log it at info: an error log can send an
    /// automatic report, and the organization's "no" isn't a failure.
    #[test]
    fn under_ai_off_the_server_start_refuses_typed() {
        use crate::managed_policy::ManagedAiRefusal;
        use crate::managed_policy::testing::{self, DISABLE_AI};
        let _policy = testing::override_for_test(testing::forcing(&[DISABLE_AI]));
        let app = tauri::test::mock_app();
        assert_eq!(
            start_ai_server(app.handle().clone(), 4096),
            Err(LocalAiError::Managed {
                refusal: ManagedAiRefusal::AiOff
            })
        );
    }

    #[tokio::test]
    async fn wait_for_server_health_reports_cancelled_not_failed_when_token_fired() {
        // The race this guards: switching the AI provider off mid-startup kills the server
        // process, so the waiter sees a dead PID. Because the startup was cancelled it must
        // report `Cancelled` (silent), NOT `Failed` (which logs an ERROR and auto-sends a
        // report). DEAD_PID is already gone, so without the cancel check the death branch
        // would fire and return `Failed`.
        let cancel = CancellationToken::new();
        cancel.cancel();
        let outcome = wait_for_server_health(Path::new(UNUSED_DIR), DEAD_PID, 1, cancel).await;
        assert!(
            matches!(outcome, StartupOutcome::Cancelled),
            "an intentional stop must be reported quietly, not as a failure"
        );
    }

    #[tokio::test]
    async fn wait_for_server_health_reports_failed_on_genuine_death() {
        // A real crash (process gone, startup NOT cancelled) must still surface as `Failed`,
        // so the cancel fix doesn't suppress genuine startup failures.
        let cancel = CancellationToken::new(); // never cancelled
        let outcome = wait_for_server_health(Path::new(UNUSED_DIR), DEAD_PID, 1, cancel).await;
        assert!(
            matches!(outcome, StartupOutcome::Failed(_)),
            "a genuine death must still be reported as a failure"
        );
    }

    #[test]
    fn startup_task_owns_slot_only_when_current_or_unset() {
        // No child tracked (server stopped, or failed and cleaned up): the finishing task
        // owns the slot and may clear `server_starting`.
        assert!(startup_task_owns_slot(None, 42));
        // Still the current child: we own it.
        assert!(startup_task_owns_slot(Some(42), 42));
        // A newer startup took over (different PID): that task owns the flag, not us.
        assert!(!startup_task_owns_slot(Some(43), 42));
    }

    /// The start itself brings an older runtime up to the app's, so every way in gets it: launch,
    /// Start, a request's on-demand load, and the end of a download.
    #[cfg(unix)]
    #[test]
    fn a_start_replaces_an_older_runtime_first() {
        use super::super::extract::{BundledRuntime, RuntimeSource};
        use super::super::runtime_files::{LLAMA_SERVER_BINARY, REQUIRED_DYLIB};
        use crate::test_support::TestDir;
        use std::os::unix::fs::PermissionsExt;
        let app = TestDir::new("ai_start_bundle");
        let ai_dir = TestDir::new("ai_start");
        let model = get_default_model();
        for (dir, script) in [(&app, "#!/bin/sh\n# new\n"), (&ai_dir, "#!/bin/sh\n# older\n")] {
            for name in [LLAMA_SERVER_BINARY, REQUIRED_DYLIB] {
                std::fs::write(dir.join(name), script).expect("write a runtime file");
                let executable = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(dir.join(name), executable).expect("make it executable");
            }
        }
        std::fs::write(app.join(".version"), "b2").expect("write the version");
        std::fs::write(ai_dir.join(model.filename), "model").expect("write the model");

        let mut m = super::super::state::new_manager_state(ai_dir.to_path_buf(), super::super::AiState::default());
        m.runtime_source = BundledRuntime::at(app.to_path_buf()).map(RuntimeSource::Bundled);
        let (pid, _port, _cancel) = spawn_and_track_server(&mut m).expect("start");
        kill_and_reap_in_background(pid);

        for name in [LLAMA_SERVER_BINARY, REQUIRED_DYLIB] {
            let content = std::fs::read_to_string(ai_dir.join(name)).expect("read a runtime file");
            assert_eq!(content, "#!/bin/sh\n# new\n", "{name}");
        }
        let kept = std::fs::read_to_string(ai_dir.join(model.filename)).expect("read the model");
        assert_eq!(kept, "model");
    }

    /// A release that renames a library would otherwise leave every install reading as "not
    /// installed", which no start gets past to fix.
    #[test]
    fn an_install_whose_runtime_only_the_app_holds_is_still_installed() {
        use super::super::extract::{BundledRuntime, RuntimeSource};
        use super::super::runtime_files::{LLAMA_SERVER_BINARY, REQUIRED_DYLIB};
        use crate::test_support::TestDir;
        let app = TestDir::new("ai_installed_bundle");
        let ai_dir = TestDir::new("ai_installed");
        for name in [LLAMA_SERVER_BINARY, REQUIRED_DYLIB, ".version"] {
            std::fs::write(app.join(name), "b2").expect("write a bundled file");
        }
        std::fs::write(ai_dir.join(get_default_model().filename), "model").expect("write the model");
        let state = super::super::AiState {
            installed: true,
            model_download_complete: true,
            ..super::super::AiState::default()
        };
        let mut m = super::super::state::new_manager_state(ai_dir.to_path_buf(), state);
        assert!(!is_fully_installed(&m));
        m.runtime_source = BundledRuntime::at(app.to_path_buf()).map(RuntimeSource::Bundled);
        assert!(is_fully_installed(&m));
    }
}
