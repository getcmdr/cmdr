//! The gate's contract, driven against a recording host instead of Tauri.
//!
//! Everything here runs on the real deadline thread with the real channel; only
//! the durations shrink and the outside world is a recorder. The one test that
//! matters most is [`the_deadline_fires_when_the_frontend_never_answers`]: it is
//! the wedged-webview case the whole design exists for.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::ignore_poison::IgnorePoison;
use crate::test_support::wait_until;
use cmdr_operations::{LifecycleStatus, OperationSnapshot, WriteOperationType};

/// One teardown step, recorded in the order the gate asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    KeepEdits,
    CancelAll,
    AbortAll,
    FlushLedger,
    Exit,
}

/// A [`QuitHost`] that records instead of acting.
struct RecordingHost {
    /// What `operations` answers. `cancel_all` clears it when
    /// `settles_on_cancel`, which is a cooperative cancel being obeyed.
    blocking: Mutex<Vec<OperationSnapshot>>,
    settles_on_cancel: bool,
    calls: Mutex<Vec<Call>>,
    announced: Mutex<Vec<QuitRequested>>,
    /// Bumped by `operations` so a test can prove the gate asked once.
    asked: AtomicUsize,
    /// How many times the gate told the windows to take the prompt down.
    called_off: AtomicUsize,
    /// How many times the gate refused a logout that waited.
    session_ends_refused: AtomicUsize,
    /// The unsent edits, and whether uploads of them are running.
    edits: Mutex<Vec<UnsentEdit>>,
    is_uploading: AtomicBool,
    uploads_announced: AtomicUsize,
}

impl RecordingHost {
    fn with(operations: Vec<OperationSnapshot>) -> Arc<Self> {
        Arc::new(Self {
            blocking: Mutex::new(operations),
            settles_on_cancel: true,
            calls: Mutex::new(Vec::new()),
            announced: Mutex::new(Vec::new()),
            asked: AtomicUsize::new(0),
            called_off: AtomicUsize::new(0),
            session_ends_refused: AtomicUsize::new(0),
            edits: Mutex::default(),
            is_uploading: false.into(),
            uploads_announced: AtomicUsize::new(0),
        })
    }

    /// A host whose operations never answer the cooperative cancel, so the drain
    /// deadline is what ends the wait.
    fn wedged(operations: Vec<OperationSnapshot>) -> Arc<Self> {
        Arc::new(Self {
            blocking: Mutex::new(operations),
            settles_on_cancel: false,
            calls: Mutex::new(Vec::new()),
            announced: Mutex::new(Vec::new()),
            asked: AtomicUsize::new(0),
            called_off: AtomicUsize::new(0),
            session_ends_refused: AtomicUsize::new(0),
            edits: Mutex::default(),
            is_uploading: false.into(),
            uploads_announced: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock_ignore_poison().clone()
    }

    fn has_exited(&self) -> bool {
        self.calls.lock_ignore_poison().contains(&Call::Exit)
    }

    fn announcements(&self) -> Vec<QuitRequested> {
        self.announced.lock_ignore_poison().clone()
    }

    fn call_offs(&self) -> usize {
        self.called_off.load(Ordering::SeqCst)
    }
}

impl QuitHost for RecordingHost {
    fn operations(&self) -> Vec<OperationSnapshot> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.blocking.lock_ignore_poison().clone()
    }

    fn announce(&self, event: QuitRequested) {
        self.announced.lock_ignore_poison().push(event);
    }

    fn announce_called_off(&self) {
        self.called_off.fetch_add(1, Ordering::SeqCst);
    }

    fn unsent_edits(&self) -> Vec<UnsentEdit> {
        self.edits.lock_ignore_poison().clone()
    }

    fn upload_edits(&self) {
        self.is_uploading.store(true, Ordering::SeqCst);
    }

    fn is_uploading(&self) -> bool {
        self.is_uploading.load(Ordering::SeqCst)
    }

    fn announce_uploads(&self, _event: QuitWaitsForUploads) {
        self.uploads_announced.fetch_add(1, Ordering::SeqCst);
    }

    fn keep_edits(&self) {
        self.is_uploading.store(false, Ordering::SeqCst);
        self.calls.lock_ignore_poison().push(Call::KeepEdits);
    }

    fn cancel_all(&self) {
        self.calls.lock_ignore_poison().push(Call::CancelAll);
        if self.settles_on_cancel {
            self.blocking.lock_ignore_poison().clear();
        }
    }

    fn abort_all(&self) {
        self.calls.lock_ignore_poison().push(Call::AbortAll);
    }

    fn flush_temp_ledger(&self) {
        self.calls.lock_ignore_poison().push(Call::FlushLedger);
    }

    fn refuse_session_end(&self) {
        self.session_ends_refused.fetch_add(1, Ordering::SeqCst);
    }

    fn exit(&self) {
        self.calls.lock_ignore_poison().push(Call::Exit);
    }
}

/// A gate whose countdown and drain are short enough for a test to sit through.
fn gate(countdown: Duration, drain: Duration) -> Arc<QuitGate> {
    Arc::new(QuitGate::with_timings(QuitTimings {
        countdown,
        drain,
        uploads: Duration::from_secs(600),
    }))
}

fn operation(operation_type: WriteOperationType, status: LifecycleStatus) -> OperationSnapshot {
    OperationSnapshot {
        operation_id: format!("{operation_type:?}-{status:?}"),
        operation_type,
        status,
        source: Some("Holiday.mov".to_string()),
        destination: Some("Backup".to_string()),
        rollback_support: cmdr_operations::testing::RollbackSupport::Supported,
        reverses: None,
        error: None,
        not_transferred: None,
        can_retry: false,
        items: None,
        conflict_policy: None,
        started_at: None,
    }
}

/// ⌘Q, the Dock, and an Apple event: macOS hears "no" at once, and the gate ends the process itself.
#[test]
fn the_os_hears_no_while_the_gate_asks() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    assert_eq!(gate.answer_os(Arc::clone(&host), false), OsQuitAnswer::NotNow);
    assert_eq!(host.announcements().len(), 1);
    assert_eq!(gate.answer_os(Arc::clone(&host), false), OsQuitAnswer::NotNow);
    assert_eq!(host.announcements().len(), 2, "a second ⌘Q shows the question again");

    gate.confirm();
    // The teardown is on its way: a third ⌘Q must not cut it short.
    assert_eq!(gate.answer_os(Arc::clone(&host), false), OsQuitAnswer::NotNow);
    wait_until(Duration::from_secs(5), "the app exits", || host.has_exited());
    assert!(!gate.take_session_wait(), "nobody waits for an answer");
}

#[test]
fn the_os_may_quit_at_once_when_nothing_runs() {
    for ends_session in [false, true] {
        let host = RecordingHost::with(vec![]);
        let gate = gate(Duration::from_secs(600), Duration::from_millis(50));
        assert_eq!(gate.answer_os(Arc::clone(&host), ends_session), OsQuitAnswer::Now);
        assert!(host.announcements().is_empty());
        assert!(!gate.take_session_wait());
    }
}

/// A logout waits for the person's answer, or for the countdown when nobody gives one.
#[test]
fn a_logout_waits_and_goes_on_once_the_time_is_up() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_millis(50), Duration::from_millis(50));

    assert_eq!(gate.answer_os(Arc::clone(&host), true), OsQuitAnswer::Later);
    wait_until(Duration::from_secs(5), "the app exits", || host.has_exited());

    assert!(gate.take_session_wait(), "the exit owes the logout its answer");
    assert!(!gate.take_session_wait(), "once");
    assert_eq!(host.session_ends_refused.load(Ordering::SeqCst), 0);
}

#[test]
fn keep_working_calls_a_logout_off() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    // A plain ⌘Q first, whose question the logout finds up.
    assert_eq!(gate.answer_os(Arc::clone(&host), false), OsQuitAnswer::NotNow);
    assert_eq!(gate.answer_os(Arc::clone(&host), true), OsQuitAnswer::Later);
    assert_eq!(gate.cancel(), QuitAnswer::Answered);
    assert_eq!(host.session_ends_refused.load(Ordering::SeqCst), 1);
    assert!(!gate.take_session_wait());

    // A later plain quit has no logout to answer.
    assert_eq!(gate.answer_os(Arc::clone(&host), false), OsQuitAnswer::NotNow);
    gate.cancel();
    assert_eq!(host.session_ends_refused.load(Ordering::SeqCst), 1);
}

/// A logout that arrives while Cmdr is already on its way out waits for that, too.
#[test]
fn a_logout_during_the_teardown_waits_for_it() {
    let host = RecordingHost::wedged(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(100));
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    gate.confirm();
    assert_eq!(gate.answer_os(Arc::clone(&host), true), OsQuitAnswer::Later);
    wait_until(Duration::from_secs(5), "the app exits", || host.has_exited());
    assert!(gate.take_session_wait());
}

#[test]
fn nothing_running_means_no_prompt() {
    let host = RecordingHost::with(vec![]);
    let gate = gate(Duration::from_secs(15), Duration::from_millis(50));

    assert!(!gate.request_quit(Arc::clone(&host)).is_held());
    assert!(
        host.announcements().is_empty(),
        "nothing to ask about, so nothing announced"
    );
    // The caller exits on `Proceed`; the gate itself never touches the process
    // on this path.
    assert!(host.calls().is_empty());
}

#[test]
fn a_running_copy_holds_the_quit_and_announces_it() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(15), Duration::from_millis(50));

    assert!(gate.request_quit(Arc::clone(&host)).is_held());

    let announcements = host.announcements();
    assert_eq!(announcements.len(), 1);
    assert_eq!(announcements[0].operations.len(), 1);
    assert_eq!(announcements[0].operations[0].operation_type, WriteOperationType::Copy);
    assert_eq!(announcements[0].countdown_ms, COUNTDOWN.as_millis() as u32);
    assert!(
        host.calls().is_empty(),
        "the gate holds; it doesn't tear anything down yet"
    );
}

#[test]
fn a_queued_or_paused_operation_holds_the_quit_too() {
    for status in [LifecycleStatus::Queued, LifecycleStatus::Paused] {
        let host = RecordingHost::with(vec![operation(WriteOperationType::Move, status)]);
        let gate = gate(Duration::from_secs(15), Duration::from_millis(50));
        assert!(
            gate.request_quit(Arc::clone(&host)).is_held(),
            "a {status:?} move still has work to lose"
        );
    }
}

/// It moves no bytes, but a recursive change runs for minutes, and quitting mid-walk
/// leaves a tree half changed.
#[test]
fn a_running_attributes_change_holds_the_quit() {
    let host = RecordingHost::with(vec![operation(
        WriteOperationType::Attributes,
        LifecycleStatus::Running,
    )]);
    let gate = gate(Duration::from_secs(15), Duration::from_millis(50));
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
}

fn unsent_edit() -> UnsentEdit {
    UnsentEdit {
        session_id: "session-1".to_string(),
        file_name: "site.conf".to_string(),
        place: crate::remote_edit::wire::RemoteEditPlace::Server,
        server_name: Some("testnas".to_string()),
    }
}

fn with_an_unsent_edit() -> Arc<RecordingHost> {
    let host = RecordingHost::with(vec![]);
    host.edits.lock_ignore_poison().push(unsent_edit());
    host
}

/// Cut off, a save leaves both sides whole, so it's no reason to say work would be lost. What the server
/// lacks is asked about as an unsent edit.
#[test]
fn a_running_save_holds_the_quit_only_as_an_unsent_edit() {
    let save = operation(WriteOperationType::Edit, LifecycleStatus::Running);
    let alone = RecordingHost::with(vec![save.clone()]);
    let first = gate(Duration::from_secs(15), Duration::from_millis(50));
    assert!(!first.request_quit(Arc::clone(&alone)).is_held());

    let host = RecordingHost::with(vec![save]);
    host.edits.lock_ignore_poison().push(unsent_edit());
    let gate = gate(Duration::from_secs(15), Duration::from_millis(50));
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    let asked = &host.announcements()[0];
    assert!(asked.operations.is_empty(), "{asked:?}");
    assert_eq!(asked.unsent_edits, [unsent_edit()]);
}

#[test]
fn nobody_answering_keeps_the_edits_before_anything_is_cancelled() {
    let host = with_an_unsent_edit();
    let gate = gate(Duration::from_millis(50), Duration::from_millis(50));
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    wait_until(Duration::from_secs(5), "the app exits", || host.has_exited());
    let calls = host.calls();
    assert_eq!(calls[..2], [Call::KeepEdits, Call::CancelAll], "{calls:?}");
}

#[test]
fn upload_and_quit_quits_once_the_uploads_are_over() {
    let host = with_an_unsent_edit();
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    assert_eq!(gate.upload_and_quit(), QuitAnswer::Answered);
    wait_until(Duration::from_secs(5), "the uploads start", || host.is_uploading());
    assert!(!host.has_exited());
    assert_eq!(host.uploads_announced.load(Ordering::SeqCst), 1);
    host.is_uploading.store(false, Ordering::SeqCst);
    wait_until(Duration::from_secs(5), "the app exits", || host.has_exited());
}

#[test]
fn uploads_that_take_too_long_are_kept_for_later() {
    let host = with_an_unsent_edit();
    let gate = Arc::new(QuitGate::with_timings(QuitTimings {
        countdown: Duration::from_secs(600),
        drain: Duration::from_millis(50),
        uploads: Duration::from_millis(50),
    }));
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    let _ = gate.upload_and_quit();
    wait_until(Duration::from_secs(5), "the app exits", || host.has_exited());
    assert_eq!(host.calls()[0], Call::KeepEdits);
}

#[test]
fn a_quit_that_uploads_can_still_be_called_off() {
    let host = with_an_unsent_edit();
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    let _ = gate.upload_and_quit();
    wait_until(Duration::from_secs(5), "the uploads start", || host.is_uploading());
    assert_eq!(gate.cancel(), QuitAnswer::Answered);
    assert_eq!(host.call_offs(), 1);
    assert_eq!(gate.upload_and_quit(), QuitAnswer::NoQuitPending);
    assert!(!host.has_exited());
}

#[test]
fn an_instant_metadata_operation_never_holds_the_quit() {
    for operation_type in [
        WriteOperationType::Rename,
        WriteOperationType::CreateFolder,
        WriteOperationType::CreateFile,
    ] {
        let host = RecordingHost::with(vec![operation(operation_type, LifecycleStatus::Running)]);
        let gate = gate(Duration::from_secs(15), Duration::from_millis(50));
        assert!(
            !gate.request_quit(Arc::clone(&host)).is_held(),
            "a {operation_type:?} finishes before a human could read a dialog"
        );
    }
}

#[test]
fn a_settled_operation_never_holds_the_quit() {
    for status in [
        LifecycleStatus::Done,
        LifecycleStatus::Cancelled,
        LifecycleStatus::Failed,
    ] {
        let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, status)]);
        let gate = gate(Duration::from_secs(15), Duration::from_millis(50));
        assert!(!gate.request_quit(Arc::clone(&host)).is_held());
    }
}

/// Closing the main window and Cmdr's own Quit command share one path
/// (`app_lifecycle::quit_through_gate`). While the gate holds, nothing is torn
/// down and nothing exits: the window must stay open for the prompt, and a
/// "Keep working" has to find AI, MCP, and mDNS still running.
#[test]
fn quitting_unless_held_does_nothing_more_while_the_gate_holds() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));
    let stopped = AtomicUsize::new(0);

    let outcome = gate.quit_unless_held(Arc::clone(&host), || {
        stopped.fetch_add(1, Ordering::SeqCst);
    });

    assert!(outcome.is_held());
    assert_eq!(host.announcements().len(), 1, "the gate asks the user");
    assert_eq!(stopped.load(Ordering::SeqCst), 0, "nothing stops before the answer");
    assert!(host.calls().is_empty(), "the app stays while the gate asks");
}

#[test]
fn quitting_unless_held_stops_the_services_then_exits_when_nothing_holds_it() {
    let host = RecordingHost::with(vec![]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));
    let exited_when_stopping = Mutex::new(None);

    let outcome = gate.quit_unless_held(Arc::clone(&host), || {
        *exited_when_stopping.lock_ignore_poison() = Some(host.has_exited());
    });

    assert!(!outcome.is_held());
    assert_eq!(
        *exited_when_stopping.lock_ignore_poison(),
        Some(false),
        "the services stop, once, before the exit"
    );
    assert_eq!(host.calls(), vec![Call::Exit]);
}

#[test]
fn the_deadline_fires_when_the_frontend_never_answers() {
    // The wedged-webview case: nobody calls `quit_confirm` or `quit_cancel`, and
    // the app still goes away. This is why the timer is Rust's.
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_millis(80), Duration::from_millis(50));

    assert!(gate.request_quit(Arc::clone(&host)).is_held());

    wait_until(Duration::from_secs(5), "the countdown to quit on its own", || {
        host.has_exited()
    });
    assert_eq!(
        host.calls(),
        vec![
            Call::KeepEdits,
            Call::CancelAll,
            Call::AbortAll,
            Call::FlushLedger,
            Call::Exit
        ]
    );
}

#[test]
fn confirming_quits_without_waiting_out_the_countdown() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    // A countdown no test would sit through, so an exit proves the confirm drove it.
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    gate.confirm();

    wait_until(
        Duration::from_secs(5),
        "the confirmed quit to tear down and exit",
        || host.has_exited(),
    );
    assert_eq!(
        host.calls(),
        vec![
            Call::KeepEdits,
            Call::CancelAll,
            Call::AbortAll,
            Call::FlushLedger,
            Call::Exit
        ]
    );
}

#[test]
fn cancelling_releases_the_gate_and_the_timer_is_gone() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let countdown = Duration::from_millis(80);
    let gate = gate(countdown, Duration::from_millis(50));

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    gate.cancel();

    // Well past the countdown: a snooze would have fired by now.
    // allowed-test-sleep: a negative assertion over a window — the deadline must
    // NOT fire, and the only way to know is to outlive it.
    std::thread::sleep(countdown * 4);
    assert!(
        !host.has_exited(),
        "\"Don't quit\" cancels the countdown, it doesn't defer it"
    );
    assert!(host.calls().is_empty());

    // And the gate is armed again: the next ⌘Q asks afresh.
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    assert_eq!(host.announcements().len(), 2);
}

/// A Restart that hit the prompt goes with it: "Keep working" and a later plain ⌘Q must not
/// reopen the app (#1037).
#[cfg(target_os = "macos")]
#[test]
fn keep_working_calls_a_pending_relaunch_off() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));
    relaunch::arm_for_test(relaunch::WaiterPlan {
        pid: 1,
        ticks: 1,
        interval: "0.1".to_string(),
        opener: "/usr/bin/open".into(),
        bundle: "/Applications/Cmdr.app".into(),
        args: Vec::new(),
    });

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    assert!(relaunch::is_armed(), "holding the quit must not drop the relaunch");
    gate.cancel();
    assert!(!relaunch::is_armed());
}

#[test]
fn a_second_quit_request_rides_the_countdown_already_running() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    assert!(gate.request_quit(Arc::clone(&host)).is_held());

    let announcements = host.announcements();
    assert_eq!(
        announcements.len(),
        2,
        "the question shows again, where it may have been missed"
    );
    assert!(
        announcements[1].countdown_ms < 600_000,
        "pressing ⌘Q again must not restart the clock the user is watching: {announcements:?}"
    );
    assert_eq!(gate.countdowns.load(Ordering::SeqCst), 1, "and there's one countdown");
}

/// A window that came up after the question was asked, or that the person is about to close, gets the
/// question with the time that's left. With no quit pending there's nothing to show.
#[test]
fn a_pending_question_shows_again_with_the_time_left() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let countdown = Duration::from_millis(600);
    let gate = gate(countdown, Duration::from_millis(50));
    assert!(!gate.ask_again(), "no quit pending");
    assert!(host.announcements().is_empty());

    let started = Instant::now();
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    assert!(gate.is_asking());
    assert!(gate.ask_again());
    let again = &host.announcements()[1];
    assert_eq!(again.operations.len(), 1);
    assert!(again.countdown_ms < 600, "{again:?}");

    wait_until(Duration::from_secs(5), "the first countdown to end", || {
        host.has_exited()
    });
    assert!(started.elapsed() >= countdown);
    assert!(!gate.is_asking());
    assert!(!gate.ask_again(), "the decision is made");
    assert_eq!(host.announcements().len(), 2);
}

/// Asked again while "Upload and quit" runs, the question says that it uploads, ❌ not the first one anew.
#[test]
fn asking_again_during_the_uploads_says_that_they_run() {
    let host = with_an_unsent_edit();
    let gate = gate(Duration::from_secs(15), Duration::from_millis(50));
    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    let _ = gate.upload_and_quit();
    wait_until(Duration::from_secs(5), "the uploads start", || host.is_uploading());
    assert!(gate.ask_again());
    assert_eq!(host.announcements().len(), 2);
    assert_eq!(host.uploads_announced.load(Ordering::SeqCst), 2);
}

#[test]
fn once_the_decision_is_made_every_later_request_sails_through() {
    // The real shape of this: the teardown ends in `AppHandle::exit(0)`, which
    // comes back around as `RunEvent::ExitRequested`. If the gate asked again
    // there, a still-registered operation would re-prompt and the app would
    // never leave.
    let host = RecordingHost::wedged(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    gate.confirm();

    assert!(!gate.request_quit(Arc::clone(&host)).is_held());
}

#[test]
fn the_teardown_stops_waiting_at_the_drain_deadline() {
    // Nothing answers the cooperative cancel, so only the deadline can end it.
    let host = RecordingHost::wedged(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let drain = Duration::from_millis(150);
    let gate = gate(Duration::from_secs(600), drain);

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    let started = Instant::now();
    gate.confirm();

    wait_until(
        Duration::from_secs(5),
        "the wedged teardown to hit its deadline",
        || host.has_exited(),
    );
    let elapsed = started.elapsed();

    assert!(
        elapsed >= drain,
        "the cooperative tier must get its full window, took {elapsed:?}"
    );
    assert!(
        elapsed < drain * 4,
        "a wedged operation must not stretch the budget, took {elapsed:?}"
    );
    assert_eq!(
        host.calls(),
        vec![
            Call::KeepEdits,
            Call::CancelAll,
            Call::AbortAll,
            Call::FlushLedger,
            Call::Exit
        ]
    );
}

#[test]
fn a_cooperative_cancel_that_lands_skips_the_rest_of_the_drain() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let drain = Duration::from_secs(30);
    let gate = gate(Duration::from_secs(600), drain);

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    let started = Instant::now();
    gate.confirm();

    wait_until(Duration::from_secs(5), "the settled teardown to exit", || {
        host.has_exited()
    });
    assert!(
        started.elapsed() < drain,
        "operations that answered must not be waited out"
    );
}

#[test]
fn the_shipped_budget_leaves_room_for_the_teardown() {
    // 15 s + the drain has to fit inside what macOS gives an app to answer a
    // logout or restart. The numbers are the contract; pin them.
    assert_eq!(COUNTDOWN, Duration::from_secs(15));
    assert_eq!(DRAIN, Duration::from_millis(1_500));
    assert!(DRAIN < Duration::from_secs(2), "the whole teardown budget is 2 s");
}

// ── Answering from somewhere other than the dialog ──────────────────────────
//
// An MCP agent reaches the gate through the same two answers the dialog sends.
// So the gate has to say what an answer DID (nothing else can tell a caller that
// the deadline beat it), and a call-off has to reach the windows (the caller
// isn't the one holding the prompt).

#[test]
fn a_held_quit_names_the_operations_holding_it() {
    // A caller that isn't a window (the `quit` tool) has no other way to learn
    // what it would be interrupting.
    let host = RecordingHost::with(vec![
        operation(WriteOperationType::Copy, LifecycleStatus::Running),
        operation(WriteOperationType::Move, LifecycleStatus::Queued),
    ]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    let QuitOutcome::Held {
        operations,
        unsent_edits: 0,
        countdown_ms,
    } = gate.request_quit(Arc::clone(&host))
    else {
        panic!("a running copy holds the quit");
    };
    assert_eq!(operations.len(), 2);
    assert_eq!(operations[0].operation_type, WriteOperationType::Copy);
    assert_eq!(countdown_ms, 600_000);
}

#[test]
fn asking_again_reports_the_time_left_not_a_fresh_countdown() {
    // Two surfaces can ask (⌘Q and the tool). The second must not be told it has
    // the whole clock while the user watches the first one run out.
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    let left = || match gate.request_quit(Arc::clone(&host)) {
        QuitOutcome::Held { countdown_ms, .. } => countdown_ms,
        QuitOutcome::Proceed => panic!("the quit is still held"),
    };
    wait_until(Duration::from_secs(5), "the clock the user is watching to move", || {
        left() < 600_000
    });
    assert!(left() > 590_000, "it's the same countdown, not a new one");
    let announcements = host.announcements();
    assert!(
        announcements
            .windows(2)
            .all(|pair| pair[1].countdown_ms <= pair[0].countdown_ms),
        "and the dialog hears the same clock"
    );
}

#[test]
fn each_answer_says_whether_it_found_a_quit_to_answer() {
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    // Nothing pending yet: an answer decides nothing and has to say so, or a
    // caller that can't see the dialog believes it stopped a quit it never saw.
    assert_eq!(gate.confirm(), QuitAnswer::NoQuitPending);
    assert_eq!(gate.cancel(), QuitAnswer::NoQuitPending);

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    assert_eq!(gate.cancel(), QuitAnswer::Answered);
    // The countdown is gone, so the next answer has nothing to land on.
    assert_eq!(gate.cancel(), QuitAnswer::NoQuitPending);

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    assert_eq!(gate.confirm(), QuitAnswer::Answered);
    // Once the decision is made, a second confirm changes nothing.
    assert_eq!(gate.confirm(), QuitAnswer::NoQuitPending);
}

#[test]
fn calling_a_quit_off_tells_the_windows_so_no_prompt_is_left_counting() {
    // The dialog closes itself when the person clicks "Keep working". When the
    // answer comes from anywhere else, nothing else takes the prompt down, and a
    // prompt counting toward a quit that will never come is a lie.
    let host = RecordingHost::with(vec![operation(WriteOperationType::Copy, LifecycleStatus::Running)]);
    let gate = gate(Duration::from_secs(600), Duration::from_millis(50));

    assert!(gate.request_quit(Arc::clone(&host)).is_held());
    assert_eq!(host.call_offs(), 0);

    assert_eq!(gate.cancel(), QuitAnswer::Answered);
    assert_eq!(host.call_offs(), 1);

    // An answer that found nothing announces nothing: there's no prompt up.
    assert_eq!(gate.cancel(), QuitAnswer::NoQuitPending);
    assert_eq!(host.call_offs(), 1);
}
