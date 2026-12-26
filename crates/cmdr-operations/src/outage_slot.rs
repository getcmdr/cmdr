//! Which volume an operation is waiting on to come back, if any, and how patient
//! it may be.
//!
//! A leaf the operation state owns, so the one activity classifier
//! (`WriteOperationState::activity`, and the transfer probe it consults) can say
//! "waiting for the NAS to come back" without reaching into the transfer layer
//! that runs the wait (`transfer/volume_outage.rs`).
//!
//! Several tasks of one operation can wait at once (the concurrent window streams
//! up to eight files, and a dropped share fails them all within a second), so the
//! slot counts its waiters: the activity names the volume while ANY of them
//! waits, and the ETA's working-time clock (`human_wait.rs`) is held open from
//! the first one in to the last one out.
//!
//! A server can also stop answering while its session still reads connected. One
//! file waiting to run again then says nothing about the seven beside it that
//! move, so such a wait names the volume (and holds the clock) only while no
//! file moves.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::human_wait::{HumanWaitClock, HumanWaitSource};
use cmdr_fs::ignore_poison::IgnorePoison;

/// How long a transfer waits for a volume that went away mid-copy, or stopped
/// answering, before it counts it as lost and stops. Per file, and only a byte
/// the file never had before starts it over (`transfer/retry.rs`).
///
/// Fifteen minutes: long enough to ride out a router restart, a NAS waking its
/// disks, a Synology reboot or DSM update, or a laptop roaming between access
/// points (the outages users report, `#398`), and short enough that a person who walked away comes back to an
/// honest failure rather than a dialog that waits forever. Nobody has to wait it
/// out: Cancel works throughout.
pub(crate) const OUTAGE_WAIT_BUDGET: Duration = Duration::from_secs(15 * 60);

/// How long to wait between two reconnect attempts, in order; the last value
/// repeats until the budget runs out. The first attempt goes out at once.
///
/// Growing, so a server that's rebooting isn't dialed every second, and capped
/// at 30 s, so a volume that comes back is noticed within half a minute even
/// when nothing else (a pane, the backend's own watcher loop) is dialing it.
const RECONNECT_CADENCE: [Duration; 5] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

/// How long one reconnect attempt may take before the wait abandons it and
/// counts it as "still down", to try again on the next tick.
///
/// A backend's attempt is expected to return promptly (connected, refused, or
/// unreachable), but one that never returns would otherwise hold the whole wait
/// until its budget runs out, long after the volume came back (`#406`: an SMB
/// handshake that a server accepted and never answered). 15 s covers a TCP
/// connect timeout plus a handshake on a slow link, and stays well under the
/// cadence's 30 s step. Dropping the attempt is safe: every backend's reconnect
/// is single-flight and rebuilds from scratch on the next call.
///
/// It's the safety net, not the usual end of an attempt: SMB's own handshake
/// deadline is shorter (10 s, `cmdr-smb`'s `HANDSHAKE_RESPONSE_TIMEOUT`, which a
/// test there pins under this 15 s), so a silent server comes back as a typed
/// error from the backend first. Lowering this below 10 s turns that around.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(15);

/// How often a wait looks up between attempts: for a reconnect someone else made
/// (a pane's own backoff, the watcher's loop) and for a pause.
const POLL_EVERY: Duration = Duration::from_secs(1);

/// The patience of one operation's outage waits. Production always runs
/// [`OutagePolicy::default`]; it lives on the state so a test can shrink it
/// without a process-wide override racing other tests.
#[derive(Debug, Clone, Copy)]
pub struct OutagePolicy {
    /// See [`OUTAGE_WAIT_BUDGET`].
    pub budget: Duration,
    /// See [`RECONNECT_CADENCE`].
    pub cadence: &'static [Duration],
    /// See [`POLL_EVERY`].
    pub poll_every: Duration,
    /// See [`ATTEMPT_TIMEOUT`].
    pub attempt_timeout: Duration,
}

impl Default for OutagePolicy {
    fn default() -> Self {
        Self {
            budget: OUTAGE_WAIT_BUDGET,
            cadence: &RECONNECT_CADENCE,
            poll_every: POLL_EVERY,
            attempt_timeout: ATTEMPT_TIMEOUT,
        }
    }
}

impl OutagePolicy {
    /// The wait before reconnect attempt `n + 1`, given `n` attempts have failed.
    pub fn delay_after(&self, failed_attempts: usize) -> Duration {
        let last = self.cadence.last().copied().unwrap_or(POLL_EVERY);
        self.cadence
            .get(failed_attempts.saturating_sub(1))
            .copied()
            .unwrap_or(last)
    }
}

/// How long a stopped operation's cleanup gives its destination
/// (`transfer/leftover_cleanup.rs`). ❗ None of it delays the terminal event: the
/// inline deletes are capped by [`inline_budget`](Self::inline_budget), and the
/// rest happens in the background after the operation has ended.
#[derive(Debug, Clone, Copy)]
pub struct CleanupPolicy {
    /// The most the inline deletes may take in all, on a destination that
    /// reads live but may be dying under them. What's left when it runs out
    /// goes to the background pass.
    pub inline_budget: Duration,
    /// How long the background pass waits for a destination that's out, after
    /// its one reconnect attempt, before it hands what's left to the ledger's
    /// reconnect sweep.
    pub wait: Duration,
    /// How long the background pass waits before it asks a destination that
    /// REFUSED a delete again, doubling for each later ask: long enough for a
    /// dropped write's handle close, or a dropped session's teardown, to reach
    /// the server.
    pub retry_after: Duration,
    /// How long the background pass waits before it asks a temp's name again
    /// on a destination where a cut-off upload may land after its delete
    /// (`Volume::cut_off_write_may_land_late`): long enough for the server to
    /// finish reading the dropped request.
    pub late_landing_recheck: Duration,
}

impl Default for CleanupPolicy {
    fn default() -> Self {
        Self {
            inline_budget: Duration::from_secs(5),
            wait: Duration::from_secs(20),
            retry_after: Duration::from_secs(3),
            late_landing_recheck: Duration::from_secs(2),
        }
    }
}

/// One wait the slot holds.
#[derive(Debug)]
struct Waiter {
    id: u64,
    volume_name: String,
    kind: WaiterKind,
    /// Its share has to be opened again by the person ([`OutageSlotGuard::set_by_hand`]).
    by_hand: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaiterKind {
    /// Its volume's session is gone, so nothing in the operation can move.
    VolumeGone,
    /// A call to a server that still reads connected went unanswered, and waits
    /// to run again. Another file may be moving meanwhile.
    Retry {
        /// Whether it's one of the files [`OutageSlot::file_in_flight`] counts.
        file: bool,
    },
}

// DEFAULT-OK: no waiters, no files, and a first id of 0 is exactly an operation
// that has waited for nothing yet; it claims nothing about any volume.
#[derive(Debug, Default)]
struct Waiting {
    next_id: u64,
    /// One entry per waiter, in the order they began.
    waiters: Vec<Waiter>,
    /// Files being copied right now that aren't waiting to run again.
    files_moving: usize,
}

impl Waiting {
    /// The wait that holds the whole operation up, if one does: a volume that's
    /// gone always, a file or a listing waiting to run again only while no other
    /// file moves.
    fn holding_up(&self) -> Option<&Waiter> {
        let gone = self.waiters.iter().find(|waiter| waiter.kind == WaiterKind::VolumeGone);
        gone.or_else(|| self.waiters.first().filter(|_| self.files_moving == 0))
    }
}

/// The operation's view of its outage waits. See the module docs.
#[derive(Debug)]
pub struct OutageSlot {
    waiting: Mutex<Waiting>,
    clock: Arc<HumanWaitClock>,
}

impl OutageSlot {
    pub(crate) fn new(clock: Arc<HumanWaitClock>) -> Self {
        Self {
            waiting: Mutex::new(Waiting::default()),
            clock,
        }
    }

    /// Runs `change` on the waiters and moves the clock with what it left, under
    /// one lock, so the two can't disagree.
    fn change<T>(&self, change: impl FnOnce(&mut Waiting) -> T) -> T {
        let mut waiting = self.waiting.lock_ignore_poison();
        let answer = change(&mut waiting);
        self.clock
            .set(HumanWaitSource::VolumeOutage, waiting.holding_up().is_some());
        answer
    }

    /// A waiter starts waiting for `volume_name`, whose session is gone. It
    /// stops when the guard drops, whichever way the wait ended.
    pub(crate) fn begin(self: &Arc<Self>, volume_name: &str) -> OutageSlotGuard {
        self.enter(volume_name, WaiterKind::VolumeGone)
    }

    /// A call to `volume_name`, which reads connected and didn't answer, waits to
    /// run again. `file`: it's one of the files [`Self::file_in_flight`] counts,
    /// so it no longer counts as moving.
    pub(crate) fn begin_retry(self: &Arc<Self>, volume_name: &str, file: bool) -> OutageSlotGuard {
        self.enter(volume_name, WaiterKind::Retry { file })
    }

    fn enter(self: &Arc<Self>, volume_name: &str, kind: WaiterKind) -> OutageSlotGuard {
        let id = self.change(|waiting| {
            let id = waiting.next_id;
            waiting.next_id += 1;
            waiting.waiters.push(Waiter {
                id,
                volume_name: volume_name.to_owned(),
                kind,
                by_hand: false,
            });
            if kind == (WaiterKind::Retry { file: true }) {
                waiting.files_moving = waiting.files_moving.saturating_sub(1);
            }
            id
        });
        OutageSlotGuard {
            slot: Arc::clone(self),
            id,
        }
    }

    /// A file's copy starts; it's over when the guard drops. What tells one
    /// file's wait beside others that move from a wait of the whole operation.
    pub(crate) fn file_in_flight(self: &Arc<Self>) -> FileInFlight {
        self.change(|waiting| waiting.files_moving += 1);
        FileInFlight { slot: Arc::clone(self) }
    }

    /// The volume the operation is waiting on to come back, or `None` while
    /// nothing is. With several waiters, the one that has waited longest.
    pub fn waiting_for(&self) -> Option<String> {
        self.waiting
            .lock_ignore_poison()
            .holding_up()
            .map(|waiter| waiter.volume_name.clone())
    }

    /// Whether the volume [`Self::waiting_for`] names comes back only once the person opens its
    /// share again.
    pub(crate) fn needs_opening_by_hand(&self) -> bool {
        self.waiting
            .lock_ignore_poison()
            .holding_up()
            .is_some_and(|waiter| waiter.by_hand)
    }

    /// Whether the operation waits on a server that still reads connected: a file
    /// that runs again under it may meet a dead connection, so the stall watchdog
    /// keeps watching (`transfer/transfer_probe_watchdog.rs`).
    pub(crate) fn only_retries_wait(&self) -> bool {
        self.waiting
            .lock_ignore_poison()
            .holding_up()
            .is_some_and(|waiter| waiter.kind != WaiterKind::VolumeGone)
    }

    fn end(&self, id: u64) {
        self.change(|waiting| {
            let Some(at) = waiting.waiters.iter().position(|waiter| waiter.id == id) else {
                return;
            };
            if waiting.waiters.remove(at).kind == (WaiterKind::Retry { file: true }) {
                waiting.files_moving += 1;
            }
        });
    }
}

/// One waiter's place in the [`OutageSlot`]; dropping it ends the wait.
#[derive(Debug)]
pub(crate) struct OutageSlotGuard {
    slot: Arc<OutageSlot>,
    id: u64,
}

impl OutageSlotGuard {
    /// Whether this waiter's share has to be opened again by the person. Answers whether that's
    /// news.
    pub(crate) fn set_by_hand(&self, by_hand: bool) -> bool {
        self.slot.change(|waiting| {
            waiting
                .waiters
                .iter_mut()
                .find(|waiter| waiter.id == self.id)
                .is_some_and(|waiter| std::mem::replace(&mut waiter.by_hand, by_hand) != by_hand)
        })
    }
}

impl Drop for OutageSlotGuard {
    fn drop(&mut self) {
        self.slot.end(self.id);
    }
}

/// One file's copy, as [`OutageSlot::file_in_flight`] counts it.
///
/// ❗ Drop its retry's [`OutageSlotGuard`] first: that one hands the file back to
/// the moving count this takes it out of.
#[derive(Debug)]
pub(crate) struct FileInFlight {
    slot: Arc<OutageSlot>,
}

impl Drop for FileInFlight {
    fn drop(&mut self) {
        self.slot
            .change(|waiting| waiting.files_moving = waiting.files_moving.saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt::Instant;

    fn slot() -> (Arc<OutageSlot>, Arc<HumanWaitClock>) {
        let clock = HumanWaitClock::shared();
        (Arc::new(OutageSlot::new(Arc::clone(&clock))), clock)
    }

    #[test]
    fn an_idle_slot_waits_for_nothing() {
        let (slot, _) = slot();
        assert_eq!(slot.waiting_for(), None);
    }

    #[test]
    fn the_slot_names_the_volume_while_anyone_waits() {
        let (slot, _) = slot();
        let first = slot.begin("Testnas");
        let second = slot.begin("Testnas");
        assert_eq!(slot.waiting_for().as_deref(), Some("Testnas"));
        drop(first);
        assert_eq!(
            slot.waiting_for().as_deref(),
            Some("Testnas"),
            "one task still waits, so the operation still does"
        );
        drop(second);
        assert_eq!(slot.waiting_for(), None);
    }

    /// The ETA must not divide the next file's bytes by the minutes the share
    /// was gone, so the outage runs on the same working-time clock a pause does,
    /// once however many tasks share it.
    #[test]
    fn the_outage_is_charged_to_the_clock_once() {
        let (slot, clock) = slot();
        let start = Instant::now();
        let first = slot.begin("Testnas");
        let second = slot.begin("Testnas");
        drop(first);
        drop(second);
        let waited = clock.total_at(Instant::now());
        assert!(
            waited <= start.elapsed(),
            "two waiters must not count the same seconds twice"
        );
    }

    /// One file waiting to run again beside others that move is not the
    /// operation's wait: "Waiting for Testnas" over a moving bar would be a lie,
    /// and the clock would drop working seconds from the speed.
    #[test]
    fn a_retry_names_the_server_only_while_no_file_moves() {
        let (slot, _) = slot();
        let first = slot.file_in_flight();
        let second = slot.file_in_flight();
        let retry = slot.begin_retry("Testnas", true);
        assert_eq!(slot.waiting_for(), None, "the second file still moves");
        drop(second);
        assert_eq!(slot.waiting_for().as_deref(), Some("Testnas"));
        assert!(slot.only_retries_wait());
        let gone = slot.begin("Testnas");
        assert!(!slot.only_retries_wait(), "a session that's gone outranks a retry");
        drop(gone);
        drop(retry);
        assert_eq!(slot.waiting_for(), None, "it runs again");
        drop(first);
        let listing = slot.begin_retry("Testnas", false);
        assert_eq!(slot.waiting_for().as_deref(), Some("Testnas"));
        drop(listing);
        assert_eq!(slot.waiting_for(), None);
    }

    #[test]
    fn the_cadence_grows_and_then_holds() {
        let policy = OutagePolicy::default();
        assert_eq!(policy.delay_after(1), Duration::from_secs(2));
        assert_eq!(policy.delay_after(2), Duration::from_secs(4));
        assert_eq!(policy.delay_after(5), Duration::from_secs(30));
        assert_eq!(policy.delay_after(50), Duration::from_secs(30), "the last step repeats");
    }
}
