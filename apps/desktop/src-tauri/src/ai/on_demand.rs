//! Loading the local model when an AI request needs it, and unloading it when nobody does.
//!
//! Every request to the on-device server holds a [`LocalLease`] for as long as it runs (a
//! streaming reply until its stream drops). [`acquire`] hands one out once the server answers,
//! starting it first when it's down, and every request that arrives during a load waits on that
//! ONE start. After the last lease ends, [`watch_idle`] unloads the server once
//! [`IDLE_UNLOAD_AFTER`] passes without a new one, when `ai.localUnloadWhenIdle` is on.
//!
//! This layer sits above `server.rs`: it calls the server's start and stop, and the server never
//! calls back up. It learns about a start's end the way every waiter does, from `changes`.
//!
//! The state lives in `ManagerState` (`state.rs`), under the one `MANAGER` lock, so a lease and
//! an unload can never interleave: the watcher decides and stops in a single critical section.
//! The functions here take that lock as a parameter (production passes `&MANAGER`), so tests run
//! against a private copy. See `ai/DETAILS.md` § Idle unload and on-demand load.

use super::process::is_child_running;
use super::server::{LocalAiError, forget_exited_server, stop_server};
use super::state::{ManagerState, ServerEvent, announce, is_fully_installed};
use crate::ignore_poison::IgnorePoison;
use crate::managed_policy::ManagedAiRefusal;
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;

/// How long the local model stays loaded without an AI request before it's unloaded.
pub(super) const IDLE_UNLOAD_AFTER: Duration = Duration::from_secs(5 * 60);

/// The lock the lifecycle runs under: `&MANAGER` in production, a private one in tests.
pub(super) type ManagerLock = &'static Mutex<Option<ManagerState>>;

/// What the local server is doing, as Settings > AI shows it on its Server row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LocalServerState {
    /// The model isn't on disk (yet): never downloaded, mid-download, or deleted.
    NotInstalled,
    /// The person pressed Stop, or another provider is picked. Nothing loads it until Start.
    Stopped,
    /// The last start didn't work. Nothing loads it until Start, so a broken model isn't
    /// relaunched on every request.
    Failed,
    /// Not in memory, and the next AI request loads it.
    Unloaded,
    /// Starting up: the process runs, its health check hasn't passed yet.
    Loading,
    /// Loaded and answering.
    Running,
}

impl LocalServerState {
    /// Whether an AI request can be served: right away, after the load in progress, or after
    /// loading it on demand.
    pub fn serves_requests(self) -> bool {
        matches!(self, Self::Unloaded | Self::Loading | Self::Running)
    }
}

/// Pure: the Server row's state. `installed` and `alive` are the disk and process facts the
/// caller read (`is_fully_installed`, `is_child_running`), so this stays testable.
pub(super) fn local_server_state(m: &ManagerState, installed: bool, alive: bool) -> LocalServerState {
    match m.child_pid {
        Some(_) if m.server_starting => LocalServerState::Loading,
        Some(_) if alive => LocalServerState::Running,
        // Died on its own after it was ready: the next request loads it again (`acquire`).
        _ if !installed || m.download_in_progress => LocalServerState::NotInstalled,
        _ if m.start_failed => LocalServerState::Failed,
        _ if m.manually_stopped || m.provider != "local" => LocalServerState::Stopped,
        _ => LocalServerState::Unloaded,
    }
}

/// [`local_server_state`] over the live facts. Takes the state already locked.
pub(super) fn current_server_state(m: &ManagerState) -> LocalServerState {
    let alive = m.child_pid.is_some_and(is_child_running);
    local_server_state(m, is_fully_installed(m), alive)
}

/// Seconds until the idle unload, or `None` when none is coming: the setting is off, a request
/// is in flight, or the server isn't loaded.
pub(super) fn unloads_in(m: &ManagerState, state: LocalServerState, now: Instant) -> Option<Duration> {
    (state == LocalServerState::Running && m.unload_when_idle && m.leases == 0)
        .then(|| (m.last_used + IDLE_UNLOAD_AFTER).saturating_duration_since(now))
}

/// Held by one AI request for as long as it uses the local server. Dropping it ends the use
/// and restarts the idle clock.
pub(super) struct LocalLease {
    manager: ManagerLock,
}

impl Drop for LocalLease {
    fn drop(&mut self) {
        let mut guard = self.manager.lock_ignore_poison();
        if let Some(m) = guard.as_mut() {
            m.leases = m.leases.saturating_sub(1);
            m.last_used = Instant::now();
            m.changes.send_replace(());
        }
    }
}

/// Why a request can't have the local server. The client maps it onto its own `AiError`
/// (`client/local.rs`), so this layer never names the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LeaseRefusal {
    /// Not loadable right now: stopped, failed, not installed, or the load didn't work.
    Unavailable,
    /// The organization's policy refuses local AI.
    Managed(ManagedAiRefusal),
}

/// Starts the server inside the lock (`server::begin_start` in production). On `Ok` the server is
/// tracked and `server_starting` is set; its health check ends by bumping `changes`.
pub(super) type StartFn = fn(&mut ManagerState) -> Result<(), LocalAiError>;

/// What a request does next, decided under the lock.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Use(u16),
    Wait,
    Start,
    Refuse(LocalServerState),
}

fn next_step(m: &ManagerState, state: LocalServerState) -> Step {
    match state {
        LocalServerState::Running => m.state.port.map_or(Step::Wait, Step::Use),
        LocalServerState::Loading => Step::Wait,
        LocalServerState::Unloaded => Step::Start,
        other => Step::Refuse(other),
    }
}

/// [`acquire_in`] on the app's `MANAGER`, starting the real server.
pub(super) async fn acquire() -> Result<(LocalLease, u16), LeaseRefusal> {
    acquire_in(&super::state::MANAGER, super::server::begin_start).await
}

/// Waits until the local server answers and leases it, loading it first when it's unloaded.
/// Returns the lease and the port to send to.
///
/// Concurrent callers share one start: the first one to find it unloaded starts it, and every
/// other caller (and that one) waits on `changes` until the start ends. Dropping the future
/// cancels only the wait; the start runs on for whoever comes next. The wait is bounded by the
/// health check's own 60 s limit, after which the state reads `Failed`.
pub(super) async fn acquire_in(manager: ManagerLock, start: StartFn) -> Result<(LocalLease, u16), LeaseRefusal> {
    loop {
        let mut changes = {
            let mut guard = manager.lock_ignore_poison();
            let Some(m) = guard.as_mut() else {
                return Err(LeaseRefusal::Unavailable);
            };
            let state = current_server_state(m);
            match next_step(m, state) {
                Step::Use(port) => {
                    m.leases += 1;
                    m.changes.send_replace(());
                    return Ok((LocalLease { manager }, port));
                }
                Step::Refuse(state) => {
                    log::debug!("AI: the local model isn't available to load ({state:?})");
                    return Err(LeaseRefusal::Unavailable);
                }
                Step::Start => {
                    if m.child_pid.is_some() {
                        // Already exited and reaped (`is_child_running`): forget it, never signal a
                        // pid the system may have handed to another process since.
                        log::info!("AI: the local model's server stopped on its own, loading it again");
                        forget_exited_server(m);
                    }
                    log::info!("AI: loading the local model for a request");
                    if let Err(e) = start(m) {
                        return Err(match e {
                            LocalAiError::Managed { refusal } => LeaseRefusal::Managed(refusal),
                            LocalAiError::Unsupported => LeaseRefusal::Unavailable,
                            other => {
                                // The request only hears "unavailable", so the why is said here.
                                crate::log_error!("AI: couldn't load the local model for a request: {other:?}");
                                LeaseRefusal::Unavailable
                            }
                        });
                    }
                }
                Step::Wait => {}
            }
            m.changes.subscribe()
        };
        // A start ends ready, failed, or stopped, and each bumps `changes`; so does any lease, which
        // only costs another look. A closed channel means the manager was replaced.
        if changes.changed().await.is_err() {
            return Err(LeaseRefusal::Unavailable);
        }
    }
}

/// What the idle watcher does next.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum IdleStep {
    /// Nothing to time: no server is loaded, one is still loading, the setting is off, or a
    /// request holds a lease. Wait for a change.
    Hold,
    /// Unload at this moment unless something changes first.
    WaitUntil(Instant),
    /// Idle long enough: unload now.
    Unload,
}

/// Pure: the idle decision for whatever server `m` tracks, at `now`.
pub(super) fn idle_step(m: &ManagerState, now: Instant) -> IdleStep {
    if m.child_pid.is_none() || m.server_starting || !m.unload_when_idle || m.leases > 0 {
        return IdleStep::Hold;
    }
    let deadline = m.last_used + IDLE_UNLOAD_AFTER;
    if now >= deadline {
        IdleStep::Unload
    } else {
        IdleStep::WaitUntil(deadline)
    }
}

/// Unloads the local server once it's been idle for [`IDLE_UNLOAD_AFTER`], for the manager's
/// whole life: one watcher per `ManagerState`, spawned by `manager::init`. A start's end bumps
/// `changes` (and sets `last_used` when it's ready), so every server, however it was started,
/// gets timed. Wakes only on its deadline or a change (no polling). Exits when the manager it was
/// spawned for is gone or replaced, since that closes the `changes` channel it subscribed to.
pub(super) async fn watch_idle(manager: ManagerLock) {
    let mut changes = {
        let guard = manager.lock_ignore_poison();
        let Some(m) = guard.as_ref() else { return };
        m.changes.subscribe()
    };
    loop {
        let deadline = {
            let mut guard = manager.lock_ignore_poison();
            let Some(m) = guard.as_mut() else { return };
            match idle_step(m, Instant::now()) {
                IdleStep::Unload => {
                    log::info!("AI: unloading the local model after five minutes without use");
                    stop_server(m);
                    let events = m.events.clone();
                    drop(guard);
                    announce(events.as_ref(), ServerEvent::Down);
                    None
                }
                IdleStep::Hold => None,
                IdleStep::WaitUntil(deadline) => Some(deadline),
            }
        };
        let changed = match deadline {
            None => changes.changed().await,
            Some(deadline) => tokio::select! {
                () = tokio::time::sleep_until(deadline) => Ok(()),
                changed = changes.changed() => changed,
            },
        };
        if changed.is_err() {
            return;
        }
    }
}

#[cfg(test)]
#[path = "on_demand_test.rs"]
mod tests;
