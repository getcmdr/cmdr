//! Tests for the local model's idle unload and on-demand load (`on_demand.rs`).
//!
//! Each test runs against its own leaked `Mutex<Option<ManagerState>>`, never the app's
//! `MANAGER`, so they run in parallel with everything else. Time is tokio's paused clock, moved
//! only by `advance`, so "five minutes" costs nothing and nothing fires early.

use super::*;
use crate::test_support::TestDir;
#[cfg(unix)]
use crate::test_support::wait_until;
#[cfg(unix)]
use std::process::{Child, Command};
#[cfg(unix)]
use std::sync::atomic::AtomicU32;
use std::sync::atomic::{AtomicUsize, Ordering};

const PORT: u16 = 4242;
/// A PID above macOS's default `PID_MAX` (99999), so it's never a live process.
const DEAD_PID: u32 = 999_999;

/// A live stand-in for llama-server (`/bin/sleep`), stopped by the end of the test whatever it
/// asserted. The unload under test stops it too.
#[cfg(unix)]
struct FakeServer(Child);

#[cfg(unix)]
impl FakeServer {
    fn start() -> Self {
        Self(
            Command::new("/bin/sleep")
                .arg("60")
                .spawn()
                .expect("start the fake server"),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

#[cfg(unix)]
impl Drop for FakeServer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A manager whose model is fully installed in `dir` (the three files `is_fully_installed`
/// looks for), with the local provider and idle unload on, as a default install runs.
fn installed_manager(dir: &TestDir) -> ManagerState {
    use super::super::runtime_files::{LLAMA_SERVER_BINARY, REQUIRED_DYLIB};
    let model = super::super::get_default_model();
    for file in [LLAMA_SERVER_BINARY, REQUIRED_DYLIB, model.filename] {
        std::fs::write(dir.join(file), b"").expect("write an install file");
    }
    let state = super::super::AiState {
        installed: true,
        model_download_complete: true,
        ..super::super::AiState::default()
    };
    super::super::state::new_manager_state(dir.to_path_buf(), state)
}

/// `m` with the server `pid` loaded and answering on [`PORT`].
fn running(mut m: ManagerState, pid: u32) -> ManagerState {
    m.child_pid = Some(pid);
    m.state.port = Some(PORT);
    m.last_used = Instant::now();
    m
}

fn private(m: ManagerState) -> ManagerLock {
    Box::leak(Box::new(Mutex::new(Some(m))))
}

fn with<T>(manager: ManagerLock, read: impl FnOnce(&mut ManagerState) -> T) -> T {
    read(manager.lock_ignore_poison().as_mut().expect("the manager is set"))
}

fn state_of(manager: ManagerLock) -> LocalServerState {
    current_server_state(manager.lock_ignore_poison().as_ref().expect("the manager is set"))
}

/// Lets spawned tasks run what the last change or `advance` woke.
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

/// Moves the paused clock, then lets the woken tasks run.
#[cfg(unix)]
async fn advance(by: Duration) {
    tokio::time::advance(by).await;
    settle().await;
}

fn never_starts(_: &mut ManagerState) -> Result<(), LocalAiError> {
    panic!("this request must not start the server")
}

// --- the idle decision ---

#[tokio::test(start_paused = true)]
async fn an_idle_server_unloads_once_five_minutes_pass_and_not_before() {
    let dir = TestDir::new("ai_idle_step");
    let m = running(installed_manager(&dir), DEAD_PID);
    let start = m.last_used;
    assert_eq!(idle_step(&m, start), IdleStep::WaitUntil(start + IDLE_UNLOAD_AFTER));
    assert_eq!(
        idle_step(&m, start + IDLE_UNLOAD_AFTER - Duration::from_secs(1)),
        IdleStep::WaitUntil(start + IDLE_UNLOAD_AFTER)
    );
    assert_eq!(idle_step(&m, start + IDLE_UNLOAD_AFTER), IdleStep::Unload);
}

#[tokio::test(start_paused = true)]
async fn a_request_in_flight_holds_off_the_unload_however_long_it_runs() {
    let dir = TestDir::new("ai_idle_in_flight");
    let mut m = running(installed_manager(&dir), DEAD_PID);
    m.leases = 1;
    let much_later = m.last_used + IDLE_UNLOAD_AFTER * 10;
    assert_eq!(idle_step(&m, much_later), IdleStep::Hold);
}

#[tokio::test(start_paused = true)]
async fn with_the_setting_off_the_server_stays_loaded() {
    let dir = TestDir::new("ai_idle_setting_off");
    let mut m = running(installed_manager(&dir), DEAD_PID);
    m.unload_when_idle = false;
    let much_later = m.last_used + IDLE_UNLOAD_AFTER * 10;
    assert_eq!(idle_step(&m, much_later), IdleStep::Hold);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_timed_while_no_server_is_loaded_or_one_is_still_loading() {
    let dir = TestDir::new("ai_idle_nothing_loaded");
    let unloaded = installed_manager(&dir);
    let much_later = unloaded.last_used + IDLE_UNLOAD_AFTER * 10;
    assert_eq!(idle_step(&unloaded, much_later), IdleStep::Hold, "unloaded");
    let mut loading = running(installed_manager(&dir), DEAD_PID);
    loading.server_starting = true;
    assert_eq!(idle_step(&loading, much_later), IdleStep::Hold, "still loading");
}

// --- the idle watcher, end to end on a live process ---

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn the_watcher_unloads_after_five_idle_minutes_and_the_process_is_gone() {
    let dir = TestDir::new("ai_watch_unload");
    let server = FakeServer::start();
    let pid = server.pid();
    let manager = private(running(installed_manager(&dir), pid));
    tokio::spawn(watch_idle(manager));
    settle().await;

    advance(IDLE_UNLOAD_AFTER - Duration::from_secs(1)).await;
    assert_eq!(with(manager, |m| m.child_pid), Some(pid), "not before five minutes");

    advance(Duration::from_secs(1)).await;
    assert_eq!(with(manager, |m| m.child_pid), None);
    assert_eq!(with(manager, |m| m.state.port), None);
    assert_eq!(state_of(manager), LocalServerState::Unloaded);
    wait_until(Duration::from_secs(5), "the unloaded server's process to end", || {
        !is_child_running(pid)
    });
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_request_resets_the_idle_clock() {
    let dir = TestDir::new("ai_watch_reset");
    let server = FakeServer::start();
    let pid = server.pid();
    let manager = private(running(installed_manager(&dir), pid));
    tokio::spawn(watch_idle(manager));
    settle().await;

    advance(Duration::from_secs(4 * 60)).await;
    let (lease, port) = acquire_in(manager, never_starts)
        .await
        .expect("the loaded server is leased");
    assert_eq!(port, PORT);
    drop(lease);
    settle().await;

    // Eight minutes after the load, but four after the request: still loaded.
    advance(Duration::from_secs(4 * 60)).await;
    assert_eq!(with(manager, |m| m.child_pid), Some(pid));
    assert_eq!(
        with(manager, |m| unloads_in(m, LocalServerState::Running, Instant::now())),
        Some(Duration::from_secs(60))
    );

    advance(Duration::from_secs(60)).await;
    assert_eq!(with(manager, |m| m.child_pid), None, "five minutes after the request");
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_streaming_reply_holds_the_model_until_its_stream_drops() {
    use futures_util::StreamExt;
    let dir = TestDir::new("ai_watch_stream");
    let server = FakeServer::start();
    let pid = server.pid();
    let manager = private(running(installed_manager(&dir), pid));
    tokio::spawn(watch_idle(manager));
    settle().await;

    let (lease, _) = acquire_in(manager, never_starts).await.expect("leased");
    let mut stream = super::super::client::held_while_streaming(futures_util::stream::pending::<()>(), Some(lease));
    assert!(
        futures_util::poll!(stream.next()).is_pending(),
        "the reply is still streaming"
    );

    advance(IDLE_UNLOAD_AFTER * 3).await;
    assert_eq!(
        with(manager, |m| m.child_pid),
        Some(pid),
        "❗ never unloaded mid-stream"
    );
    assert_eq!(
        with(manager, |m| unloads_in(m, LocalServerState::Running, Instant::now())),
        None
    );

    drop(stream);
    settle().await;
    assert_eq!(with(manager, |m| m.leases), 0);
    advance(IDLE_UNLOAD_AFTER).await;
    assert_eq!(
        with(manager, |m| m.child_pid),
        None,
        "five minutes after the stream ended"
    );
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn turning_the_setting_on_applies_at_once_and_off_keeps_it_loaded() {
    let dir = TestDir::new("ai_watch_toggle");
    let server = FakeServer::start();
    let pid = server.pid();
    let mut m = running(installed_manager(&dir), pid);
    m.unload_when_idle = false;
    let manager = private(m);
    tokio::spawn(watch_idle(manager));
    settle().await;

    advance(IDLE_UNLOAD_AFTER * 2).await;
    assert_eq!(with(manager, |m| m.child_pid), Some(pid), "off keeps it loaded");

    // What `configure_ai` does with a flipped setting: no restart, no wait for a deadline.
    with(manager, |m| {
        m.unload_when_idle = true;
        m.changes.send_replace(());
    });
    settle().await;
    assert_eq!(with(manager, |m| m.child_pid), None, "idle for ten minutes already");
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn turning_the_setting_off_mid_countdown_cancels_the_unload() {
    let dir = TestDir::new("ai_watch_toggle_off");
    let server = FakeServer::start();
    let pid = server.pid();
    let manager = private(running(installed_manager(&dir), pid));
    tokio::spawn(watch_idle(manager));
    settle().await;

    advance(Duration::from_secs(60)).await;
    with(manager, |m| {
        m.unload_when_idle = false;
        m.changes.send_replace(());
    });
    settle().await;
    advance(IDLE_UNLOAD_AFTER * 2).await;
    assert_eq!(with(manager, |m| m.child_pid), Some(pid));
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn the_watcher_times_a_server_loaded_after_it_started() {
    let dir = TestDir::new("ai_watch_later_load");
    let server = FakeServer::start();
    let pid = server.pid();
    let manager = private(installed_manager(&dir));
    tokio::spawn(watch_idle(manager));
    settle().await;

    // What a start's end does (`server::record_startup_outcome`): tracked, ready, clock started.
    with(manager, |m| {
        m.child_pid = Some(pid);
        m.state.port = Some(PORT);
        m.last_used = Instant::now();
        m.changes.send_replace(());
    });
    settle().await;
    advance(IDLE_UNLOAD_AFTER).await;
    assert_eq!(with(manager, |m| m.child_pid), None);
}

#[tokio::test(start_paused = true)]
async fn the_watcher_leaves_once_its_manager_is_gone() {
    let dir = TestDir::new("ai_watch_exit");
    let manager = private(installed_manager(&dir));
    let watcher = tokio::spawn(watch_idle(manager));
    settle().await;
    assert!(!watcher.is_finished());

    *manager.lock_ignore_poison() = None;
    settle().await;
    assert!(watcher.is_finished());
}

// --- the on-demand load ---

#[cfg(unix)]
static STARTS: AtomicUsize = AtomicUsize::new(0);
#[cfg(unix)]
static STARTED_PID: AtomicU32 = AtomicU32::new(0);

/// What `server::begin_start` leaves behind, minus the process: tracked and loading. Counts
/// itself, so a test can see how many starts the requests made.
#[cfg(unix)]
fn fake_start(m: &mut ManagerState) -> Result<(), LocalAiError> {
    STARTS.fetch_add(1, Ordering::SeqCst);
    m.child_pid = Some(STARTED_PID.load(Ordering::SeqCst));
    m.state.port = Some(PORT);
    m.server_starting = true;
    m.changes.send_replace(());
    Ok(())
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn concurrent_requests_on_an_unloaded_model_share_one_start() {
    let dir = TestDir::new("ai_on_demand_shared");
    let server = FakeServer::start();
    STARTED_PID.store(server.pid(), Ordering::SeqCst);
    let manager = private(installed_manager(&dir));
    assert_eq!(state_of(manager), LocalServerState::Unloaded);

    let requests: Vec<_> = (0..5).map(|_| tokio::spawn(acquire_in(manager, fake_start))).collect();
    settle().await;
    assert_eq!(STARTS.load(Ordering::SeqCst), 1, "❗ one load for every request");
    assert_eq!(state_of(manager), LocalServerState::Loading);
    assert!(requests.iter().all(|r| !r.is_finished()), "they wait for the load");

    // The health check passes (`server::record_startup_outcome`).
    with(manager, |m| {
        m.server_starting = false;
        m.changes.send_replace(());
    });
    for request in requests {
        let (lease, port) = request.await.expect("the task").expect("served after the load");
        assert_eq!(port, PORT);
        std::mem::forget(lease); // keep the count readable below
    }
    assert_eq!(STARTS.load(Ordering::SeqCst), 1);
    assert_eq!(with(manager, |m| m.leases), 5);
}

#[tokio::test(start_paused = true)]
async fn requests_waiting_on_a_load_that_fails_are_told_so() {
    let dir = TestDir::new("ai_on_demand_failed");
    let mut m = installed_manager(&dir);
    m.child_pid = Some(DEAD_PID);
    m.server_starting = true;
    let manager = private(m);

    let request = tokio::spawn(acquire_in(manager, never_starts));
    settle().await;
    assert!(!request.is_finished(), "waiting on the load in progress");

    // `wait_for_server_health` cleaned up the process, then the outcome marked it sticky.
    with(manager, |m| {
        m.child_pid = None;
        m.server_starting = false;
        m.start_failed = true;
        m.changes.send_replace(());
    });
    let outcome = request.await.expect("the task");
    assert!(matches!(outcome, Err(LeaseRefusal::Unavailable)));
    assert_eq!(state_of(manager), LocalServerState::Failed);
}

#[tokio::test(start_paused = true)]
async fn after_a_stop_no_request_loads_the_model() {
    let dir = TestDir::new("ai_on_demand_stopped");
    let mut m = installed_manager(&dir);
    m.manually_stopped = true;
    let manager = private(m);
    assert_eq!(state_of(manager), LocalServerState::Stopped);
    let outcome = acquire_in(manager, never_starts).await;
    assert!(matches!(outcome, Err(LeaseRefusal::Unavailable)));
}

#[tokio::test(start_paused = true)]
async fn a_server_that_died_after_loading_is_loaded_again_on_the_next_request() {
    let dir = TestDir::new("ai_on_demand_died");
    static RESTARTS: AtomicUsize = AtomicUsize::new(0);
    fn restart(m: &mut ManagerState) -> Result<(), LocalAiError> {
        RESTARTS.fetch_add(1, Ordering::SeqCst);
        m.child_pid = Some(DEAD_PID);
        m.server_starting = true;
        Ok(())
    }
    let manager = private(running(installed_manager(&dir), DEAD_PID));
    assert_eq!(state_of(manager), LocalServerState::Unloaded);
    let request = tokio::spawn(acquire_in(manager, restart));
    settle().await;
    assert_eq!(RESTARTS.load(Ordering::SeqCst), 1, "the dead server was started again");
    assert_eq!(state_of(manager), LocalServerState::Loading);
    request.abort();
}

// --- the Server row ---

#[tokio::test(start_paused = true)]
async fn the_server_row_tells_every_state_apart() {
    let dir = TestDir::new("ai_server_row");
    let base = installed_manager(&dir);
    assert_eq!(local_server_state(&base, true, false), LocalServerState::Unloaded);
    assert_eq!(local_server_state(&base, false, false), LocalServerState::NotInstalled);

    let mut m = installed_manager(&dir);
    m.download_in_progress = true;
    assert_eq!(local_server_state(&m, false, false), LocalServerState::NotInstalled);

    let mut m = installed_manager(&dir);
    m.manually_stopped = true;
    assert_eq!(local_server_state(&m, true, false), LocalServerState::Stopped);

    let mut m = installed_manager(&dir);
    m.provider = String::from("cloud");
    assert_eq!(local_server_state(&m, true, false), LocalServerState::Stopped);

    let mut m = installed_manager(&dir);
    m.start_failed = true;
    assert_eq!(local_server_state(&m, true, false), LocalServerState::Failed);

    let mut m = running(installed_manager(&dir), DEAD_PID);
    assert_eq!(local_server_state(&m, true, true), LocalServerState::Running);
    m.server_starting = true;
    assert_eq!(local_server_state(&m, true, true), LocalServerState::Loading);
}

/// Every reader that asks "can local AI answer" (backend resolution, Ask Cmdr's readiness) reads
/// this one answer, so an unloaded model never reads as a setup gap that blocks the request that
/// would load it.
#[test]
fn an_unloaded_model_serves_requests_and_only_a_stop_failure_or_missing_model_refuse() {
    use LocalServerState as S;
    for state in [S::Running, S::Loading, S::Unloaded] {
        assert!(state.serves_requests(), "{state:?}");
    }
    for state in [S::Stopped, S::Failed, S::NotInstalled] {
        assert!(!state.serves_requests(), "{state:?}");
    }
}
