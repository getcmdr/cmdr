//! When one FILE inside a transfer is worth running again, and how long to wait
//! before doing it.
//!
//! **Why the file, not the operation.** Before this, a single failed write ended
//! the whole transfer: 12 files into a 764-file copy, one write that never came
//! back took the other 752 with it
//! (`docs/notes/incidents/2026-07-31-transfer-wedge/README.md`). Now that a dead
//! SMB session surfaces as a typed error instead of hanging (`smb2`'s send and
//! response deadlines, plus `Error::ServerUnresponsive`), the file that hit the
//! blip can simply be run again and the batch carries on.
//!
//! **Why it lives at `stream_pipe_file` and nowhere higher.** That function is the
//! one place a file's bytes are streamed, for a top-level file source and for a
//! deep-merge child alike, and everything a retry must not redo has already
//! happened above it:
//!
//! - Conflict resolution ran on the driver, so a retry re-prompts nobody and
//!   re-decides nothing; it re-runs the write the user already approved.
//! - The rollback ledger (`CreatedPaths`), the journal, and the per-file progress
//!   milestone are all recorded from the CALLER's `Ok` arm, so a retried file is
//!   recorded exactly once no matter how many attempts it took.
//! - Staging is re-derived per attempt, so each attempt writes a fresh
//!   `.cmdr-tmp-*` and the previous one is dropped before the next begins.
//!
//! **Patient, and bounded, always.** A server that stops answering for ten
//! minutes is waited out, whatever its session reads meanwhile
//! (`volume_outage.rs` runs the wait). What bounds it is the item's own
//! [`WaitBudget`]: the time it may stand still, started over only by a byte it
//! never had before, and a cap on the runs that gain nothing. A loop that could
//! spin forever would bring back the endless hang this module exists to end.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::outage_slot::{FileInFlight, OutagePolicy, OutageSlotGuard};
use super::super::state::WriteOperationState;
use crate::rt::time::Instant;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{TransportFault, VolumeError};

/// How many times one item may run again without gaining a byte before the
/// server counts as lost.
///
/// The time budget alone can't end every loop: a server that comes back at once
/// each time costs hardly any time, and bytes sent again cost none at all, so a
/// file that itself breaks the connection could be sent over and over. Twenty,
/// because the waits between them add up to eight minutes: a server that
/// reconnects at once and drops everything it's asked still gets that long to
/// recover, and one that doesn't answer at all (each run hangs for half a minute)
/// runs out of time first, not of runs.
pub(crate) const MAX_FRUITLESS_RUNS: u32 = 20;

/// How many times one item runs again after an answer that was cut off
/// ([`TransportFault::CutOff`]), without gaining a byte, before it counts as all
/// there is.
///
/// A file whose body always ends at the same byte comes from a server that
/// answers every time, so the patience for a silent one ([`MAX_FRUITLESS_RUNS`])
/// would spend eight minutes on it, per file. Five, whose waits add up to half a
/// minute: enough for a proxy that restarts. A server that goes away in between
/// refuses the next request, which is an outage and waited for as one.
pub(crate) const MAX_CUT_OFF_RUNS: u32 = 5;

/// The most one run that moved no byte is charged as standing still.
///
/// Not everything reports its bytes: a compress makes its whole archive again, a
/// move's sweep removes ten thousand originals, a landing compares a whole file.
/// Such a run may work for an hour before the server drops it, and only the end of
/// that hour was a hang. Every backend gives up on an answer within three minutes,
/// so a run that took longer spent the rest of it working. [`MAX_FRUITLESS_RUNS`]
/// still bounds how often that can happen.
const LONGEST_HANG: Duration = Duration::from_secs(3 * 60);

/// How often a write runs again on a volume with no server behind it: a phone,
/// a local disk, a share the OS mounted. A folder whose sync app is busy gets a
/// server's patience instead (`volume_outage_synced.rs`).
///
/// Nothing brings an unplugged phone back while a copy waits, and a stale MTP
/// handle is mended by the first run after it, so these keep two quick tries
/// rather than a server's patience.
const QUICK_RUNS: u32 = 2;

/// How long to wait before the first run again.
///
/// Long enough that an SMB reconnect or an MTP session reset has somewhere to
/// happen, short enough to be invisible on a healthy transfer that hits one
/// stale MTP folder handle.
const FIRST_BACKOFF: Duration = Duration::from_millis(250);

/// The wait before a quick run again: 250 ms, then 1 s.
fn quick_backoff(run: u32) -> Duration {
    FIRST_BACKOFF * 4u32.pow(run.saturating_sub(1).min(1))
}

/// The wait before the `run`th run again (1-based) that gained nothing so far:
/// [`FIRST_BACKOFF`], then the reconnect cadence (2, 4, 8, 15, and every 30 s),
/// so a server that struggles isn't asked more often than one that's gone.
fn server_backoff(policy: &OutagePolicy, run: u32) -> Duration {
    match run {
        0 => Duration::ZERO,
        1 => FIRST_BACKOFF.min(policy.delay_after(1)),
        run => policy.delay_after(run as usize - 1),
    }
}

/// How much longer one item (a file, a listing, a landing) keeps trying a
/// server that went away or stopped answering.
///
/// **Per item, in time.** It holds how long the item has stood still: the waits,
/// and the runs that hung (at most [`LONGEST_HANG`] apiece when no byte moved).
/// [`OutagePolicy::budget`] is the most it may. Only a byte this file never had
/// before starts it over: sending bytes again costs nothing and proves nothing, and
/// ❌ a sibling's progress never counts, or a file that breaks the connection by
/// itself would hold its place forever.
///
/// **Capped in runs.** [`MAX_FRUITLESS_RUNS`].
///
/// A pause that ended starts it over as well: somebody looked, and said go on.
pub(crate) struct WaitBudget {
    stood_still: Mutex<StoodStill>,
}

struct StoodStill {
    /// The most bytes of this file the destination has ever had.
    reached: u64,
    /// The stretches of standing still that are over, added up.
    so_far: Duration,
    /// When the running stretch began.
    since: Option<Instant>,
    /// The last time any byte moved, a new one or one sent again.
    moved_at: Option<Instant>,
    /// When the current run again began, or begins once its wait is over.
    ran_at: Option<Instant>,
    /// Runs again since the last new byte.
    fruitless_runs: u32,
    /// Answers cut off since the last new byte ([`MAX_CUT_OFF_RUNS`]).
    cut_offs: u32,
    /// Quick runs since the volume was last back ([`QUICK_RUNS`]).
    quick_runs: u32,
    /// Runs again in all, for the log and for a caller whose second look differs
    /// from its first.
    runs_again: u32,
    /// `HumanWaitClock::pauses_ended` when last asked.
    pauses_ended: u64,
    /// Held from a failure on a server until the item moves.
    ///
    /// ❗ Declared before `file`, so it drops first (`FileInFlight`).
    waiting: Option<OutageSlotGuard>,
    /// This item is a file being copied.
    file: Option<FileInFlight>,
    /// This item is one short call ([`WaitBudget::for_one_call`]).
    one_call: bool,
}

impl WaitBudget {
    /// For a listing, a landing, a sweep: work that's told apart from its wait
    /// once it runs again, since it may take long and move.
    pub(crate) fn new() -> Self {
        Self::holding(None, false)
    }

    /// For one short call (a rename, a new folder) and the looks that settle it.
    /// It keeps saying it waits while it's asked again of a server that didn't
    /// answer: the hung ask is most of that wait, and its Cancel is offered only
    /// while the wait is said (`create-wait.svelte.ts`).
    pub(super) fn for_one_call() -> Self {
        Self::holding(None, true)
    }

    /// For one file's whole copy, which counts as moving from here until this
    /// drops, except while it waits.
    pub(super) fn for_a_file(state: &WriteOperationState) -> Self {
        Self::holding(Some(state.outage.file_in_flight()), false)
    }

    fn holding(file: Option<FileInFlight>, one_call: bool) -> Self {
        Self {
            stood_still: Mutex::new(StoodStill {
                reached: 0,
                so_far: Duration::ZERO,
                since: None,
                moved_at: None,
                ran_at: None,
                fruitless_runs: 0,
                cut_offs: 0,
                quick_runs: 0,
                runs_again: 0,
                pauses_ended: 0,
                waiting: None,
                file,
                one_call,
            }),
        }
    }

    /// The destination has `written` bytes of the file, counted from its start.
    pub(super) fn moved(&self, written: u64) {
        if written == 0 {
            return;
        }
        let now = crate::rt::time::now();
        let mut it = self.stood_still.lock_ignore_poison();
        if written > it.reached {
            it.reached = written;
            it.start_over(None);
        } else if let Some(since) = it.since.take() {
            it.so_far += now.saturating_duration_since(since);
        }
        it.moved_at = Some(now);
        it.waiting = None;
    }

    /// The item failed on the transport: it stands still from here, or since the
    /// last byte it sent again.
    pub(super) fn failed(&self, state: &WriteOperationState) {
        let pauses_ended = state.human_wait.pauses_ended();
        let now = crate::rt::time::now();
        let mut it = self.stood_still.lock_ignore_poison();
        // Still running since before the run: no byte moved in it. What it took
        // past the longest hang was work.
        if let (Some(since), Some(ran_at)) = (it.since, it.ran_at.take()) {
            let worked = now.saturating_duration_since(ran_at).saturating_sub(LONGEST_HANG);
            it.since = Some(since + worked);
        }
        if it.pauses_ended != pauses_ended {
            it.pauses_ended = pauses_ended;
            it.start_over(Some(now));
        }
        if it.since.is_none() {
            // The first failure starts the clock at itself, ❌ not at the last
            // byte: a Mac that slept through the night would wake to a spent
            // budget without one try.
            let first = it.fruitless_runs == 0;
            it.since = it.moved_at.filter(|_| !first).or(Some(now));
        }
    }

    /// A Resume is a person's go-ahead: the budget starts over.
    pub(super) fn resumed(&self, state: &WriteOperationState) {
        let mut it = self.stood_still.lock_ignore_poison();
        it.pauses_ended = state.human_wait.pauses_ended();
        it.start_over(Some(crate::rt::time::now()));
    }

    /// Whether a pause ended since this budget last looked ([`Self::failed`], [`Self::resumed`]).
    pub(super) fn is_resumed_since(&self, state: &WriteOperationState) -> bool {
        self.stood_still.lock_ignore_poison().pauses_ended != state.human_wait.pauses_ended()
    }

    /// How long the item has stood still.
    pub(super) fn stood_still_for(&self) -> Duration {
        self.stood_still.lock_ignore_poison().total()
    }

    /// Whether there's nothing left: the server is lost.
    pub(super) fn is_spent(&self, policy: &OutagePolicy) -> bool {
        let it = self.stood_still.lock_ignore_poison();
        it.fruitless_runs >= MAX_FRUITLESS_RUNS || it.total() >= policy.budget
    }

    /// The server's answer was cut off once more: whether that's one time too many, and
    /// what came is all there is.
    pub(super) fn cut_off_for_good(&self, policy: &OutagePolicy) -> bool {
        self.stood_still.lock_ignore_poison().cut_offs += 1;
        self.is_spent(policy) || self.stood_still.lock_ignore_poison().cut_offs > MAX_CUT_OFF_RUNS
    }

    /// When the time runs out, if nothing moves until then.
    pub(super) fn deadline(&self, policy: &OutagePolicy) -> Instant {
        crate::rt::time::now() + policy.budget.saturating_sub(self.stood_still_for())
    }

    /// The item runs again on a server: how long to wait first. A server that
    /// `came_back` gets the first run at once.
    pub(super) fn run_again(&self, policy: &OutagePolicy, came_back: bool) -> Duration {
        let mut it = self.stood_still.lock_ignore_poison();
        it.fruitless_runs += 1;
        it.runs_again += 1;
        if came_back {
            it.quick_runs = 0;
        }
        let delay = server_backoff(policy, it.fruitless_runs - u32::from(came_back));
        it.ran_at = Some(crate::rt::time::now() + delay);
        delay
    }

    /// The item runs again on a volume with no server behind it: how long to wait
    /// first, or `None` when its [`QUICK_RUNS`] are used up.
    pub(super) fn run_again_quickly(&self) -> Option<Duration> {
        let mut it = self.stood_still.lock_ignore_poison();
        if it.quick_runs >= QUICK_RUNS {
            return None;
        }
        it.quick_runs += 1;
        it.runs_again += 1;
        let delay = quick_backoff(it.quick_runs);
        it.ran_at = Some(crate::rt::time::now() + delay);
        Some(delay)
    }

    /// How often the item has run again.
    pub(crate) fn runs_again(&self) -> u32 {
        self.stood_still.lock_ignore_poison().runs_again
    }

    /// The operation says it waits for `volume_name` until this item moves a
    /// byte, runs through, or [`Self::stop_waiting_if_it_moves`].
    pub(super) fn say_waiting(&self, state: &WriteOperationState, volume_name: &str) {
        let mut it = self.stood_still.lock_ignore_poison();
        if it.waiting.is_none() {
            it.waiting = Some(state.outage.begin_retry(volume_name, it.file.is_some()));
        }
    }

    /// The item runs again: its wait is over, unless the run may hang like the
    /// last one and nothing else would say so. A file keeps saying it waits until a
    /// byte moves, one short call until its server `came_back` or answered it.
    pub(super) fn stop_waiting_if_it_moves(&self, came_back: bool) {
        let mut it = self.stood_still.lock_ignore_poison();
        if it.file.is_none() && (came_back || !it.one_call) {
            it.waiting = None;
        }
    }

    /// Whether a server let this file down and hasn't taken a byte since.
    pub(super) fn is_waiting(&self) -> bool {
        self.stood_still.lock_ignore_poison().waiting.is_some()
    }
}

impl StoodStill {
    fn total(&self) -> Duration {
        let running = self
            .since
            .map(|since| crate::rt::time::now().saturating_duration_since(since));
        self.so_far + running.unwrap_or_default()
    }

    /// A fresh budget; `since` when the item still stands still.
    fn start_over(&mut self, since: Option<Instant>) {
        self.so_far = Duration::ZERO;
        self.since = since;
        self.fruitless_runs = 0;
        self.cut_offs = 0;
    }
}

/// Should the file run again at once, spending none of its patience, after `err`? Only
/// for a request the server dropped during the operation's own pause
/// ([`TransportFault::PauseOutlasted`]), which the volume answers once the pause
/// has lifted (GitHub #621).
///
/// - **Why free**: the person paused; nothing failed. Counting it let a few long
///   pauses on one big upload fail the file.
/// - **Why no backoff**: the volume already waited out the pause, and the server
///   it dropped is healthy.
/// - **Still bounded**: each one takes a pause the server outlasted, so the
///   person drives the count, and a stop ends it like any retry.
pub(super) fn resends_for_free(err: &VolumeError, state: &Arc<WriteOperationState>) -> bool {
    !state.work_stopped() && err.transport_fault() == Some(TransportFault::PauseOutlasted)
}

/// Should the file run again at once, MEASURED first and at no cost,
/// after `err`? Only for a destination that was handed a stream of unknown
/// length and turned out to need the length ([`VolumeError::LengthRequired`]: a
/// WebDAV server that refuses such an upload, or stores less than it was sent).
///
/// - **Why free**: nothing failed on the way; the file was sent in a shape this
///   server doesn't take, and the next run sends it in the one it does.
/// - **Bounded by the file, ❌ never by the volume**: `measures_already` is the
///   run's own memory that it has done this, so a volume that keeps answering
///   "yes, any length" (a reconnect asks its server afresh) can't loop it.
pub(super) fn resends_measured(err: &VolumeError, measures_already: bool, state: &Arc<WriteOperationState>) -> bool {
    !state.work_stopped() && !measures_already && matches!(err, VolumeError::LengthRequired(_))
}

#[cfg(test)]
#[path = "retry_tests.rs"]
mod tests;
