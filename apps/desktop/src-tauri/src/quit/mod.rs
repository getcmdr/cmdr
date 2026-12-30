//! The quit gate: the backend owns the decision to exit.
//!
//! Quitting with work in flight asks the user, counts down on a timer this
//! module owns, then stops everything and exits inside a hard budget. Every way
//! out of the app comes here: `RunEvent::ExitRequested` (every `AppHandle::exit`),
//! the main window's `CloseRequested`, and on macOS AppKit's own question
//! ([`platform`]: ⌘Q, the app menu, the Dock, an Apple event, a logout).
//!
//! **The countdown is Rust's, and the dialog only displays it.** A frontend
//! `setInterval` would never fire in a wedged webview, and a wedged UI is a
//! likely reason someone is quitting in the first place. The frontend renders,
//! counts down for show, and answers with `quit_confirm` / `quit_cancel`; the
//! gate quits on whichever lands first, its own deadline or the answer.
//!
//! Architecture, the budget's arithmetic, and the teardown's ordering:
//! `DETAILS.md`.

pub(crate) mod commands;
mod platform;
pub(crate) mod relaunch;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::ignore_poison::IgnorePoison;
use cmdr_operations::{OperationSnapshot, Operations, WriteOperationType};
pub(crate) use cmdr_operations::{QuitAnswer, QuitOutcome};

use crate::remote_edit::RemoteEditing;
use crate::remote_edit::wire::UnsentEdit;

/// How long the dialog counts down before the gate quits on its own.
///
/// macOS gives an app a limited window to answer a logout or restart before the
/// system complains or cancels the restart. One countdown serves every quit, so
/// it has to fit that strictest case: 15 s plus [`DRAIN`] plus the rest of the
/// teardown leaves margin where 20 s did not.
pub(crate) const COUNTDOWN: Duration = Duration::from_secs(15);

/// How long the teardown waits for the cooperative cancel to be obeyed before
/// firing the hard abort. The whole decision-to-process-gone budget is 2 s.
pub(crate) const DRAIN: Duration = Duration::from_millis(1_500);

/// How long "Upload and quit" uploads at most. Past it, what isn't up is kept for the next launch, which
/// loses nothing, and the prompt offers quitting at once all along.
pub(crate) const UPLOADS: Duration = Duration::from_secs(5 * 60);

/// How often "Upload and quit" looks whether the uploads are over.
const UPLOADS_POLL: Duration = Duration::from_millis(100);

/// How often the drain re-checks whether the operations answered. Small enough
/// that a prompt cancel isn't waited out, large enough to cost nothing.
const DRAIN_POLL: Duration = Duration::from_millis(20);

/// Emitted when a quit is held: what's still running, and how long the user has.
///
/// Kebab-cases to `quit-requested`. The `countdownMs` is what the dialog counts
/// down for display; it is NOT the authority, [`QuitGate`]'s thread is.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct QuitRequested {
    /// The non-instant operations holding the quit, in registration order.
    pub operations: Vec<OperationSnapshot>,
    /// The servers' files whose newest saves aren't on their server yet. Quitting loses none of
    /// them: they stay on this computer, and the next launch says so. A running upload of one is
    /// here, ❌ never among `operations`.
    pub unsent_edits: Vec<UnsentEdit>,
    /// Milliseconds from this event to the automatic quit.
    pub countdown_ms: u32,
}

/// Emitted when the person chose "Upload and quit": the prompt stays up, the uploads run
/// (`remote-edits-changed` has their progress), and Cmdr quits once they're done, or after
/// `countdown_ms` with the rest kept for later. `quit_confirm` still quits at once, and
/// `quit_cancel` still calls it off. Kebab-cases to `quit-waits-for-uploads`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct QuitWaitsForUploads {
    /// Milliseconds from this event to the quit, however far the uploads got.
    pub countdown_ms: u32,
}

/// Emitted when a held quit is called off, so every window takes its prompt down.
///
/// The dialog closes itself when the person clicks "Keep working". The gate can
/// also be released from somewhere that isn't holding a prompt (the MCP `quit`
/// surface), and a dialog left counting toward a quit that will never come is a
/// lie. Kebab-cases to `quit-called-off`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
pub struct QuitCalledOff;

/// The durations, injectable so a test doesn't sit through the real ones.
pub(crate) struct QuitTimings {
    pub countdown: Duration,
    pub drain: Duration,
    pub uploads: Duration,
}

impl Default for QuitTimings {
    fn default() -> Self {
        Self {
            countdown: COUNTDOWN,
            drain: DRAIN,
            uploads: UPLOADS,
        }
    }
}

/// Everything the gate needs from the outside world. [`TauriQuitHost`] is the
/// real one; tests substitute a recorder, which is how the deadline can be
/// exercised without ending the test process.
pub(crate) trait QuitHost: Send + Sync + 'static {
    /// Every operation the manager currently knows about. The gate applies
    /// [`blocks_quit`] itself, so the policy stays in one testable place.
    fn operations(&self) -> Vec<OperationSnapshot>;
    /// Tell the windows a quit is pending.
    fn announce(&self, event: QuitRequested);
    /// Tell the windows the pending quit is off, so no prompt is left counting.
    fn announce_called_off(&self);
    /// The servers' files whose newest saves aren't there yet.
    fn unsent_edits(&self) -> Vec<UnsentEdit>;
    /// Starts uploading them. On return, [`Self::is_uploading`] knows.
    fn upload_edits(&self);
    /// Whether an unsent edit is on its way.
    fn is_uploading(&self) -> bool;
    /// Tell the windows that the quit waits for uploads now.
    fn announce_uploads(&self, event: QuitWaitsForUploads);
    /// Stops uploading, and keeps every unsent edit for the next launch.
    fn keep_edits(&self);
    /// Tier 1: cooperative cancel of every live operation, keep-partials.
    fn cancel_all(&self);
    /// Tier 2: stop waiting on whatever didn't answer.
    fn abort_all(&self);
    /// Fence the in-flight temp ledger so the next launch sweeps the leftovers.
    fn flush_temp_ledger(&self);
    /// The person keeps working, so the logout, restart, or shutdown that waits for Cmdr is off.
    fn refuse_session_end(&self);
    /// End the process.
    fn exit(&self);
}

/// What the OS hears when it asks Cmdr to quit ([`QuitGate::answer_os`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OsQuitAnswer {
    /// Nothing holds it.
    Now,
    /// Not on the OS's word: the gate asks the person, and ends the process itself if that's the answer.
    /// Also while the teardown runs, which a second ⌘Q must not cut short.
    NotNow,
    /// The computer is logging out, restarting, or shutting down, and waits. It hears "go on" from
    /// [`let_session_end`] or "no" from [`QuitHost::refuse_session_end`].
    Later,
}

/// What [`QuitGate::ask`] found.
enum Asked {
    Proceed,
    /// The decision was made before, and the exit is on its way.
    Underway,
    Held(QuitOutcome),
}

/// Whether this operation is worth interrupting a quit for.
///
/// Both matches are exhaustive on purpose: a new operation type or lifecycle
/// status has to come here and say which side it's on, rather than defaulting
/// into "silently killable at quit".
///
/// A save on its way to a server doesn't: cut off, it leaves the server's file as it was and the edit
/// on this computer. Its file is among the unsent edits, which the gate asks about in their own words.
/// Undoing an edit is another matter: nothing else says that one is still going.
pub(crate) fn blocks_quit(snapshot: &OperationSnapshot) -> bool {
    let is_save = snapshot.operation_type == WriteOperationType::Edit && snapshot.reverses.is_none();
    !is_save && is_moving_bytes(snapshot)
}

/// Whether this operation is still going and moves bytes: what the teardown waits for.
fn is_moving_bytes(snapshot: &OperationSnapshot) -> bool {
    // A conflict prompt leaves the operation Running, so one waiting on an answer counts too.
    let still_going = snapshot.status.is_live();
    let moves_bytes = match snapshot.operation_type {
        WriteOperationType::Copy
        | WriteOperationType::Move
        | WriteOperationType::Delete
        | WriteOperationType::Trash
        | WriteOperationType::ArchiveEdit
        | WriteOperationType::Compress
        | WriteOperationType::Sync
        // It moves no bytes, but a quit mid-walk leaves a tree half changed: a recursive
        // change can run for minutes, unlike a tag reversal's one write per file.
        | WriteOperationType::Attributes
        // A save on its way to a server. Cut off, it leaves the server's file as it was.
        | WriteOperationType::Edit => true,
        // Instant metadata ops (`manager::run_instant`) finish faster than a
        // human could read a dialog about them.
        WriteOperationType::Rename | WriteOperationType::CreateFolder | WriteOperationType::CreateFile => false,
        // A tag reversal rewrites one small attribute per file and moves no bytes.
        WriteOperationType::Tag => false,
    };
    still_going && moves_bytes
}

/// The decision, on its way from an IPC command to the deadline thread.
enum Decision {
    Quit,
    Cancel,
    UploadFirst,
}

/// Where the gate is. Exactly one deadline thread exists per [`Phase::Waiting`].
enum Phase {
    /// No quit pending.
    Idle,
    /// The dialog is up and the deadline thread is counting.
    Waiting {
        /// How an answer reaches the deadline thread; dropping it stands the
        /// thread down.
        decisions: mpsc::Sender<Decision>,
        /// When the gate quits on its own, so a second request is told what's
        /// left of the clock rather than a fresh countdown.
        deadline: Instant,
        /// "Upload and quit" runs, so whoever sees the question again must hear that too.
        is_uploading: bool,
        /// Kept because [`QuitGate::cancel`] has to reach the windows and
        /// `request_quit` is the only place a host is handed in.
        host: Arc<dyn QuitHost>,
    },
    /// The decision is made and the teardown is running (or done). Every
    /// further quit request sails through: the teardown ends in
    /// `AppHandle::exit(0)`, which comes straight back as `ExitRequested`, and
    /// a second prompt there would trap the app forever.
    Quitting,
}

pub(crate) struct QuitGate {
    phase: Mutex<Phase>,
    timings: QuitTimings,
    /// Deadline threads started, ever. Nothing in production reads it; it names
    /// each thread so a log or a sample tells two apart.
    countdowns: AtomicU64,
    /// A logout, restart, or shutdown waits for the answer. Written only under `phase`'s lock, so an
    /// answer can't slip between the decision and the wait and leave the computer hanging.
    session_waits: AtomicBool,
}

impl QuitGate {
    pub(crate) fn with_timings(timings: QuitTimings) -> Self {
        Self {
            phase: Mutex::new(Phase::Idle),
            timings,
            countdowns: AtomicU64::new(0),
            session_waits: AtomicBool::new(false),
        }
    }

    /// Quits unless the gate holds it: asks [`Self::request_quit`], and only when it may proceed
    /// runs `before_exit` and ends the process through the host. While the gate holds, it does
    /// nothing more: the gate asks, and ends the process itself on the answer or its deadline.
    ///
    /// Closing the main window and Cmdr's own Quit command (off macOS) both come through here
    /// (`app_lifecycle::quit_through_gate`), so neither can skip the gate or tear down early.
    pub(crate) fn quit_unless_held(
        self: &Arc<Self>,
        host: Arc<impl QuitHost>,
        before_exit: impl FnOnce(),
    ) -> QuitOutcome {
        let outcome = self.request_quit(Arc::clone(&host));
        if !outcome.is_held() {
            before_exit();
            host.exit();
        }
        outcome
    }

    /// Answers a quit request: [`QuitOutcome::Proceed`] to let it through,
    /// [`QuitOutcome::Held`] once the gate has taken the decision over.
    ///
    /// Cheap and synchronous — it runs on the event loop thread.
    pub(crate) fn request_quit(self: &Arc<Self>, host: Arc<impl QuitHost>) -> QuitOutcome {
        match self.ask(host, false) {
            Asked::Proceed | Asked::Underway => QuitOutcome::Proceed,
            Asked::Held(held) => held,
        }
    }

    /// Answers the OS asking Cmdr to quit. `ends_session`: the computer logs out, restarts, or shuts
    /// down, and waits for a late answer.
    pub(crate) fn answer_os(self: &Arc<Self>, host: Arc<impl QuitHost>, ends_session: bool) -> OsQuitAnswer {
        match self.ask(host, ends_session) {
            Asked::Proceed => OsQuitAnswer::Now,
            Asked::Underway | Asked::Held(_) if ends_session => OsQuitAnswer::Later,
            Asked::Underway | Asked::Held(_) => OsQuitAnswer::NotNow,
        }
    }

    /// The session's end waits, and there's no window yet to ask in: the asking comes later.
    pub(crate) fn hold_session_end(&self) {
        let _phase = self.phase.lock_ignore_poison();
        self.session_waits.store(true, Ordering::SeqCst);
    }

    /// Whether the person is being asked right now, with the countdown running.
    pub(crate) fn is_asking(&self) -> bool {
        matches!(*self.phase.lock_ignore_poison(), Phase::Waiting { .. })
    }

    /// Whether the teardown runs (or ran): the exit is on its way.
    pub(crate) fn is_quitting(&self) -> bool {
        matches!(*self.phase.lock_ignore_poison(), Phase::Quitting)
    }

    /// Shows a pending question again, for a window that came up after it or is about to go. `false`:
    /// no question is pending. ❗ The clock runs on: the windows hear what's left of it.
    pub(crate) fn ask_again(&self) -> bool {
        let (host, deadline) = match &*self.phase.lock_ignore_poison() {
            Phase::Waiting { host, deadline, .. } => (Arc::clone(host), *deadline),
            Phase::Idle | Phase::Quitting => return false,
        };
        self.announce_again(&*host, deadline);
        true
    }

    /// Announces the pending question with the time left until `deadline`. ❌ Not under `phase`'s lock.
    fn announce_again(&self, host: &dyn QuitHost, deadline: Instant) -> QuitOutcome {
        let operations: Vec<OperationSnapshot> = host.operations().into_iter().filter(blocks_quit).collect();
        let unsent_edits = host.unsent_edits();
        let unsent_count = count(&unsent_edits);
        // All of it finished meanwhile: a prompt already up still names it, and a new one would be empty.
        if !operations.is_empty() || unsent_count > 0 {
            host.announce(QuitRequested {
                operations: operations.clone(),
                unsent_edits,
                countdown_ms: remaining_ms(deadline),
            });
            let (is_off, uploads_until) = match &*self.phase.lock_ignore_poison() {
                Phase::Idle => (true, None),
                Phase::Waiting {
                    is_uploading: true,
                    deadline,
                    ..
                } => (false, Some(*deadline)),
                Phase::Waiting { .. } | Phase::Quitting => (false, None),
            };
            if is_off {
                // Called off while we announced, so the prompt we put up counts toward nothing.
                host.announce_called_off();
            }
            if let Some(until) = uploads_until {
                host.announce_uploads(QuitWaitsForUploads {
                    countdown_ms: remaining_ms(until),
                });
            }
        }
        QuitOutcome::Held {
            operations,
            unsent_edits: unsent_count,
            countdown_ms: remaining_ms(deadline),
        }
    }

    /// Whether the session's end waited until now. Whoever takes it owes the OS the answer.
    fn take_session_wait(&self) -> bool {
        let _phase = self.phase.lock_ignore_poison();
        self.session_waits.swap(false, Ordering::SeqCst)
    }

    fn ask(self: &Arc<Self>, host: Arc<impl QuitHost>, ends_session: bool) -> Asked {
        let host: Arc<dyn QuitHost> = host;
        let mut phase = self.phase.lock_ignore_poison();
        let wait_if_session_ends = || {
            if ends_session {
                self.session_waits.store(true, Ordering::SeqCst);
            }
        };
        match &*phase {
            Phase::Quitting => {
                wait_if_session_ends();
                return Asked::Underway;
            }
            // Asking again must not restart the clock the user is watching, so
            // this answers with what's left of the one already running. It does show the
            // question again: whoever asks again may not have seen it.
            Phase::Waiting { deadline, .. } => {
                let deadline = *deadline;
                wait_if_session_ends();
                drop(phase);
                return Asked::Held(self.announce_again(&*host, deadline));
            }
            Phase::Idle => {}
        }

        let operations: Vec<OperationSnapshot> = host.operations().into_iter().filter(blocks_quit).collect();
        let unsent_edits = host.unsent_edits();
        if operations.is_empty() && unsent_edits.is_empty() {
            *phase = Phase::Quitting;
            return Asked::Proceed;
        }

        let countdown = self.timings.countdown;
        let drain = self.timings.drain;
        let uploads = self.timings.uploads;
        let unsent_count = count(&unsent_edits);
        let countdown_ms = u32::try_from(countdown.as_millis()).unwrap_or(u32::MAX);

        let (decisions, answers) = mpsc::channel();
        *phase = Phase::Waiting {
            decisions,
            deadline: Instant::now() + countdown,
            is_uploading: false,
            host: Arc::clone(&host),
        };
        wait_if_session_ends();
        drop(phase);

        log::info!(
            target: "quit",
            "holding the quit: {} operation(s) still running, {} unsent edit(s), {}s on the clock",
            operations.len(),
            unsent_edits.len(),
            countdown.as_secs()
        );
        host.announce(QuitRequested {
            operations: operations.clone(),
            unsent_edits,
            countdown_ms,
        });

        // A dedicated OS thread, not a tokio task: the deadline must not be
        // schedulable behind whatever the runtime is already busy with, and the
        // point of the whole design is that it fires when other things are stuck.
        let name = format!("cmdr-quit-deadline-{}", self.countdowns.fetch_add(1, Ordering::SeqCst));
        let gate = Arc::clone(self);
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            let mut answer = answers.recv_timeout(countdown);
            if let Ok(Decision::UploadFirst) = answer {
                answer = gate.upload_first(&*host, &answers, uploads);
            }
            match answer {
                Ok(Decision::Cancel) | Err(RecvTimeoutError::Disconnected) => {
                    log::info!(target: "quit", "the quit was called off; the countdown is gone");
                    return;
                }
                // `upload_first` keeps going through any more of these.
                Ok(Decision::Quit | Decision::UploadFirst) => {
                    log::info!(target: "quit", "quit confirmed; stopping everything")
                }
                Err(RecvTimeoutError::Timeout) => {
                    // The frontend never answered — a wedged webview, or a user
                    // who walked away. Claim the decision, unless a cancel beat
                    // us to the lock by a hair.
                    if !gate.claim_deadline() {
                        return;
                    }
                    log::info!(target: "quit", "the time is up; stopping everything");
                }
            }
            tear_down_and_exit(&*host, drain);
        });
        if let Err(e) = spawned {
            // No timer means no way back out of a held quit, so don't hold it.
            crate::log_error!(target: "quit", "couldn't start the quit countdown ({e}); quitting straight away");
            let mut phase = self.phase.lock_ignore_poison();
            *phase = Phase::Quitting;
            if ends_session {
                // Answered with a plain "now", so nobody waits.
                self.session_waits.store(false, Ordering::SeqCst);
            }
            return Asked::Proceed;
        }
        Asked::Held(QuitOutcome::Held {
            operations,
            unsent_edits: unsent_count,
            countdown_ms,
        })
    }

    /// Uploads the unsent edits, for `limit` at most, and answers like the wait it replaces: with what
    /// the person says meanwhile, or `Timeout` once the uploads are over or their time is up. Runs on
    /// the deadline thread, so a stuck runtime can't hold the quit.
    fn upload_first(
        &self,
        host: &dyn QuitHost,
        answers: &mpsc::Receiver<Decision>,
        limit: Duration,
    ) -> Result<Decision, RecvTimeoutError> {
        let until = Instant::now() + limit;
        if let Phase::Waiting {
            deadline, is_uploading, ..
        } = &mut *self.phase.lock_ignore_poison()
        {
            *deadline = until;
            *is_uploading = true;
        }
        log::info!(target: "quit", "uploading the unsent edits first, for {}s at most", limit.as_secs());
        host.announce_uploads(QuitWaitsForUploads {
            countdown_ms: remaining_ms(until),
        });
        host.upload_edits();
        loop {
            match answers.recv_timeout(UPLOADS_POLL) {
                // Asked again: they're on their way.
                Ok(Decision::UploadFirst) => {}
                Err(RecvTimeoutError::Timeout) if host.is_uploading() && Instant::now() < until => {}
                answer => return answer,
            }
        }
    }

    /// Quit now, skipping the rest of the countdown. Idempotent, and
    /// [`QuitAnswer::NoQuitPending`] once the deadline already claimed the
    /// decision.
    pub(crate) fn confirm(&self) -> QuitAnswer {
        let mut phase = self.phase.lock_ignore_poison();
        match std::mem::replace(&mut *phase, Phase::Quitting) {
            Phase::Waiting { decisions, .. } => {
                let _ = decisions.send(Decision::Quit);
                QuitAnswer::Answered
            }
            other => {
                *phase = other;
                log::debug!(target: "quit", "quit_confirm with no quit pending; ignoring");
                QuitAnswer::NoQuitPending
            }
        }
    }

    /// Upload the unsent edits, then quit. The gate keeps holding: "quit now" and "keep working" still
    /// work, and so does the deadline, a later one.
    pub(crate) fn upload_and_quit(&self) -> QuitAnswer {
        match &*self.phase.lock_ignore_poison() {
            Phase::Waiting { decisions, .. } => {
                let _ = decisions.send(Decision::UploadFirst);
                QuitAnswer::Answered
            }
            Phase::Idle | Phase::Quitting => QuitAnswer::NoQuitPending,
        }
    }

    /// Keep working. The countdown is **gone**, not deferred: a snooze would
    /// still kill the transfer seconds later, which is worse than not having
    /// asked.
    pub(crate) fn cancel(&self) -> QuitAnswer {
        let mut phase = self.phase.lock_ignore_poison();
        match std::mem::replace(&mut *phase, Phase::Idle) {
            Phase::Waiting { decisions, host, .. } => {
                let _ = decisions.send(Decision::Cancel);
                let session_waited = self.session_waits.swap(false, Ordering::SeqCst);
                // Off the lock before touching the outside world, and only on
                // the arm that actually took a prompt down.
                drop(phase);
                // A Restart that hit this prompt is called off with it, or the
                // next plain ⌘Q would reopen the app.
                relaunch::disarm();
                host.announce_called_off();
                if session_waited {
                    log::info!(target: "quit", "the logout or restart is off, because the person keeps working");
                    host.refuse_session_end();
                }
                QuitAnswer::Answered
            }
            other => {
                *phase = other;
                log::debug!(target: "quit", "quit_cancel with no quit pending; ignoring");
                QuitAnswer::NoQuitPending
            }
        }
    }

    /// Moves `Waiting` → `Quitting` for the deadline thread. `false` means an
    /// answer landed first and the thread should stand down.
    fn claim_deadline(&self) -> bool {
        let mut phase = self.phase.lock_ignore_poison();
        match std::mem::replace(&mut *phase, Phase::Quitting) {
            Phase::Waiting { .. } => true,
            other => {
                *phase = other;
                false
            }
        }
    }
}

fn count(edits: &[UnsentEdit]) -> u32 {
    u32::try_from(edits.len()).unwrap_or(u32::MAX)
}

/// How much of the countdown is left, clamped at zero.
fn remaining_ms(deadline: Instant) -> u32 {
    let left = deadline.saturating_duration_since(Instant::now());
    u32::try_from(left.as_millis()).unwrap_or(u32::MAX)
}

/// Stop everything, leave the disk safe, and end the process — inside 2 s from
/// here, whatever the operations are doing.
///
/// The order is the contract:
///
/// 0. **The unsent edits stay for the next launch**, before their uploads are cancelled with the rest:
///    each session then knows its upload was stopped on purpose, and says so in its record.
/// 1. **Cooperative cancel, no rollback.** Every fully-copied file is kept; only
///    the file in flight loses its partial. This is `OperationIntent::Stopped`.
/// 2. **Wait, but only up to `drain`.** Operations that answer let us skip the
///    rest of it.
/// 3. **Hard abort** whatever didn't answer: stop *waiting*, and let the staging
///    layer own the leftovers rather than a backend that stopped talking.
/// 4. **Fence the in-flight temp ledger**, so the next launch's sweep finds
///    every partial an abandoned worker is still writing.
/// 5. **Exit.**
fn tear_down_and_exit(host: &dyn QuitHost, drain: Duration) {
    let started = Instant::now();
    host.keep_edits();
    host.cancel_all();

    let deadline = started + drain;
    while Instant::now() < deadline {
        if !host.operations().iter().any(is_moving_bytes) && !host.is_uploading() {
            break;
        }
        std::thread::sleep(DRAIN_POLL);
    }

    host.abort_all();
    host.flush_temp_ledger();
    log::info!(
        target: "quit",
        "everything stopped in {:?}; exiting",
        started.elapsed()
    );
    host.exit();
}

/// The process-wide gate. One per app, so ⌘Q and a window close share one
/// countdown instead of racing two.
static GATE: LazyLock<Arc<QuitGate>> = LazyLock::new(|| Arc::new(QuitGate::with_timings(QuitTimings::default())));

pub(crate) fn gate() -> &'static Arc<QuitGate> {
    &GATE
}

/// The real outside world: the operation manager, the main window, and the app.
///
/// Generic over the runtime because the MCP executor is: its handlers take an
/// `AppHandle<R>`, and the `quit` tool has to reach the same gate ⌘Q does.
pub(crate) struct TauriQuitHost<R: tauri::Runtime> {
    app: tauri::AppHandle<R>,
    /// Whose unsent edits the quit asks about. `None` before launch made it: then there are none.
    editing: Option<Arc<RemoteEditing>>,
}

impl<R: tauri::Runtime> TauriQuitHost<R> {
    pub(crate) fn new(app: tauri::AppHandle<R>) -> Arc<Self> {
        let editing = RemoteEditing::of(&app);
        Arc::new(Self { app, editing })
    }
}

impl<R: tauri::Runtime> QuitHost for TauriQuitHost<R> {
    fn operations(&self) -> Vec<OperationSnapshot> {
        crate::operations_host::operations()
            .map(Operations::list_operations)
            .unwrap_or_default()
    }

    fn announce(&self, event: QuitRequested) {
        use tauri_specta::Event as _;
        if let Err(e) = event.emit(&self.app) {
            // The dialog is the only thing lost; the deadline still fires, so the
            // app still quits. That's the whole point of owning the timer here.
            log::warn!(target: "quit", "couldn't tell the windows about the pending quit: {e}");
        }
    }

    fn announce_called_off(&self) {
        use tauri_specta::Event as _;
        if let Err(e) = QuitCalledOff.emit(&self.app) {
            log::warn!(target: "quit", "couldn't tell the windows the quit is off: {e}");
        }
    }

    fn unsent_edits(&self) -> Vec<UnsentEdit> {
        self.editing
            .as_ref()
            .map(|editing| editing.unsent())
            .unwrap_or_default()
    }

    fn upload_edits(&self) {
        if let Some(editing) = &self.editing {
            editing.upload_before_quitting();
        }
    }

    fn is_uploading(&self) -> bool {
        self.editing.as_ref().is_some_and(|editing| editing.is_uploading())
    }

    fn announce_uploads(&self, event: QuitWaitsForUploads) {
        use tauri_specta::Event as _;
        if let Err(e) = event.emit(&self.app) {
            log::warn!(target: "quit", "couldn't tell the windows that the quit waits for uploads: {e}");
        }
    }

    fn keep_edits(&self) {
        if let Some(editing) = &self.editing {
            editing.keep_for_later();
        }
    }

    // Before `install` nothing runs and nothing is recorded, so each of these
    // three has nothing to do.
    fn cancel_all(&self) {
        if let Ok(engine) = crate::operations_host::operations() {
            engine.cancel_all_write_operations();
        }
    }

    fn abort_all(&self) {
        if let Ok(engine) = crate::operations_host::operations() {
            engine.abort_all_write_operations();
        }
    }

    fn flush_temp_ledger(&self) {
        if let Ok(engine) = crate::operations_host::operations() {
            engine.flush_in_flight_temps();
        }
    }

    fn refuse_session_end(&self) {
        platform::answer_session_end(false);
    }

    fn exit(&self) {
        // Comes back around as `RunEvent::ExitRequested`, where the gate is now
        // `Quitting` and waves it through to `RunEvent::Exit`.
        self.app.exit(0);
    }
}

/// Answers a quit request from an app-level entry point or the `quit` tool. See
/// [`QuitGate::request_quit`].
pub(crate) fn request_quit<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> QuitOutcome {
    gate().request_quit(TauriQuitHost::new(app.clone()))
}

/// Has the OS ask `answer` before it quits Cmdr (⌘Q, the app menu, the Dock, an Apple event, a logout),
/// where it would end the process without `RunEvent::ExitRequested`. From `RunEvent::Ready`.
pub(crate) fn answer_the_os_with(app: &tauri::AppHandle, answer: platform::AnswerOs) {
    platform::install(app, answer);
}

/// Ends the process the way the OS waits for, when a logout, restart, or shutdown does: `true`, and the
/// caller must not exit by itself. `RunEvent::Exit` follows either way.
///
/// ❗ While it waits, AppKit sits in a loop of its own inside `terminate:`, which Tauri's exit doesn't end.
pub(crate) fn let_session_end() -> bool {
    let waited = gate().take_session_wait();
    if waited {
        log::info!(target: "quit", "the logout or restart may go on");
        platform::answer_session_end(true);
    }
    waited
}

/// Whether a quit asked now would be held: some operation the gate asks about is running, or an edit of
/// a server's file isn't up yet. The
/// menu bar item asks before quitting with no window, so the question has somewhere to show.
pub(crate) fn would_hold<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> bool {
    crate::operations_host::operations()
        .map(Operations::list_operations)
        .unwrap_or_default()
        .iter()
        .any(blocks_quit)
        || RemoteEditing::of(app).is_some_and(|editing| !editing.unsent().is_empty())
}

/// Quits the app unless the gate holds it, running `before_exit` first. See
/// [`QuitGate::quit_unless_held`]; the one caller is `app_lifecycle::quit_through_gate`.
pub(crate) fn quit_unless_held<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    before_exit: impl FnOnce(),
) -> QuitOutcome {
    gate().quit_unless_held(TauriQuitHost::new(app.clone()), before_exit)
}

#[cfg(test)]
mod tests;
