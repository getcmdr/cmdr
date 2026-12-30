//! What the journal holds of each open operation between its `open` and its `finalize`, and the
//! timer that hands the writer the rows nothing else is about to (`DETAILS.md` § "When a waiting
//! row reaches the writer").
//!
//! Everything sits behind ONE lock, [`OpenOps::ops`], and the timer takes an operation's rows and
//! queues them without letting go of it. So a finalize, a retraction, and a full batch, which take
//! rows out under the same lock, each find a row either still here or already queued ahead of them.

use std::collections::HashMap;
#[cfg(not(target_family = "wasm"))]
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
#[cfg(not(target_family = "wasm"))]
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;

use super::OwnRollback;
use crate::rt::Instant;
use crate::store::FileLook;
use crate::types::{
    LoggedNotTransferred, NotRollbackableReason, OperationId, RollbackState, RowRole, SearchCoverage,
    SearchCoverageReason,
};
use crate::writer::{JournalItem, OperationLogWriter, OriginalsLeft, SourceItems};

/// Hand an op's waiting rows to the writer once there are this many, so a huge op coalesces its
/// inserts into batched transactions instead of one writer message per leaf.
pub(super) const RECORD_BATCH: usize = 512;

/// How long a row waits for its batch to fill before the timer hands over what there is: what a
/// crash can cost the history. Long enough that a fast copy still writes in batches (at most four
/// small ones a second), short enough that a person has barely seen the file land.
#[cfg(not(target_family = "wasm"))]
pub(super) const FLUSH_INTERVAL: Duration = Duration::from_millis(250);

/// How many rows an op may hold ([`WaitingRows::hold`]) before they go to the writer all the same,
/// so moving millions of files to another disk doesn't keep a row in memory for each.
pub(super) const HELD_BATCH: usize = 64 * 1024;

/// Per-`row_role` count of `record_item` calls the op ISSUED (items reached).
/// The completeness yardstick — compared against the durably-written rows,
/// NOT the planned `item_count`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IssuedCounts {
    /// `rollback_unit` rows issued.
    pub(crate) rollback_unit: u64,
    /// `search_only` rows issued.
    pub(crate) search_only: u64,
}

impl IssuedCounts {
    pub(super) fn sub(&mut self, role: RowRole, n: u64) {
        match role {
            RowRole::RollbackUnit => self.rollback_unit = self.rollback_unit.saturating_sub(n),
            RowRole::SearchOnly => self.search_only = self.search_only.saturating_sub(n),
        }
    }

    pub(super) fn add(&mut self, role: RowRole, n: u64) {
        match role {
            RowRole::RollbackUnit => self.rollback_unit += n,
            RowRole::SearchOnly => self.search_only += n,
        }
    }
}

/// The rows an op recorded that no writer message carries yet, in recording order.
#[derive(Debug, Default)]
pub(super) struct WaitingRows {
    rows: Vec<JournalItem>,
    /// When the oldest of `rows` started waiting; `None` exactly when there are none.
    since: Option<Instant>,
    /// They say where files will be, and none is there yet: the timer passes them by.
    held: bool,
}

impl WaitingRows {
    /// Add a row; `now` is read only when it's the first one waiting.
    pub(super) fn push(&mut self, item: JournalItem, now: impl FnOnce() -> Instant) {
        self.since.get_or_insert_with(now);
        self.rows.push(item);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Every row, once they make a full batch.
    pub(super) fn take_full_batch(&mut self) -> Option<Vec<JournalItem>> {
        let full = if self.held { HELD_BATCH } else { RECORD_BATCH };
        (self.rows.len() >= full).then(|| self.take())
    }

    /// Keep the rows from here on back until [`Self::release`].
    pub(super) fn hold(&mut self) {
        self.held = true;
    }

    /// Stop holding, and take every row there is.
    pub(super) fn release(&mut self) -> Vec<JournalItem> {
        self.held = false;
        self.take()
    }

    /// Every row, however few.
    pub(super) fn take(&mut self) -> Vec<JournalItem> {
        self.since = None;
        std::mem::take(&mut self.rows)
    }

    /// Take out the rows `sources` cover, each with its source's place in the list; the others
    /// keep waiting from when they did.
    pub(super) fn take_back(&mut self, sources: &SourceItems) -> Vec<(usize, JournalItem)> {
        let mut gone = Vec::new();
        for item in std::mem::take(&mut self.rows) {
            match sources.covering(&item) {
                Some(at) => gone.push((at, item)),
                None => self.rows.push(item),
            }
        }
        if self.rows.is_empty() {
            self.since = None;
        }
        gone
    }

    /// When the timer hands these over; never while they're held.
    #[cfg(not(target_family = "wasm"))]
    fn due_at(&self) -> Option<Instant> {
        self.since.filter(|_| !self.held).map(|since| since + FLUSH_INTERVAL)
    }

    /// Queue every row on `writer` if it has room for them now; without room they keep waiting.
    #[cfg(not(target_family = "wasm"))]
    fn offer_to(&mut self, writer: &OperationLogWriter, op_id: &OperationId) {
        if writer.offer_items(op_id, &mut self.rows) {
            self.since = None;
        }
    }
}

/// The per-op state the journal accumulates between `open` and `finalize`: the
/// issued counts (the completeness yardstick), whether any item overwrote, the reason a
/// driver ruled the op unreversible, the worst search-coverage the driver noted
/// and the rows waiting to cross to the writer thread.
#[derive(Debug)]
pub(super) struct OpAccum {
    /// Held across taking a full batch out of `waiting` and sending it, and across a retraction's
    /// sweep and send, so the writer hears them in the order the journal decided. The timer needs
    /// it for neither: it queues what it takes before letting go of the ops lock, and no row joins
    /// `waiting` while this is held.
    pub(super) send_order: Arc<Mutex<()>>,
    pub(super) issued: IssuedCounts,
    pub(super) any_overwrote: bool,
    /// Set by `note_not_rollbackable`; overrides the computed eligibility.
    pub(super) noted_not_rollbackable: Option<NotRollbackableReason>,
    /// What the op's own rollback did ([`super::OperationJournal::record_own_rollback`]).
    pub(super) own_rollback: Option<OwnRollback>,
    /// The originals a move left standing ([`super::OperationJournal::record_original_left`]).
    originals_left: OriginalsLeft,
    /// What it couldn't transfer ([`super::OperationJournal::record_not_transferred`]).
    pub(super) not_transferred: Option<LoggedNotTransferred>,
    pub(super) coverage: SearchCoverage,
    pub(super) coverage_reason: Option<SearchCoverageReason>,
    pub(super) waiting: WaitingRows,
    /// A chunk's rows couldn't be committed ahead of its writes, so the op waits on the database no
    /// more: each row follows its write from here on.
    pub(super) records_after: bool,
    /// Monotonic per-op sequence, assigned in recording order so callers never
    /// track it. Files recorded during the op precede dirs recorded from the
    /// transaction at the end, so the dir rows land AFTER their contents and a
    /// `seq DESC` rollback removes files before their dirs.
    pub(super) next_seq: i64,
}

impl Default for OpAccum {
    fn default() -> Self {
        Self {
            send_order: Arc::default(),
            issued: IssuedCounts::default(),
            any_overwrote: false,
            noted_not_rollbackable: None,
            own_rollback: None,
            originals_left: OriginalsLeft::new(),
            not_transferred: None,
            coverage: SearchCoverage::Full,
            coverage_reason: None,
            waiting: WaitingRows::default(),
            records_after: false,
            next_seq: 0,
        }
    }
}

impl OpAccum {
    /// Notes the originals left on their rows, which are all on their way to `writer` by now. An
    /// operation nobody can undo has no use for them.
    pub(super) fn write_originals_left(
        &mut self,
        writer: &OperationLogWriter,
        op_id: &OperationId,
        state: RollbackState,
    ) {
        let left = std::mem::take(&mut self.originals_left);
        if state == RollbackState::Rollbackable
            && !left.is_empty()
            && let Err(e) = writer.record_originals_left(op_id, left, crate::now_secs())
        {
            log::warn!(target: "operation_log", "journal originals left({op_id}) failed, so an undo keeps both files: {e}");
        }
    }
}

/// The open operations, by id: in from `open`, out at `finalize`.
pub(super) type Ops = HashMap<OperationId, OpAccum>;

/// The open operations, shared by the journal and its flush timer.
pub(super) struct OpenOps {
    pub(super) writer: OperationLogWriter,
    ops: Mutex<Ops>,
    /// Wakes the timer: a first row started waiting somewhere, or the journal is going.
    wake: Condvar,
    /// The journal is gone. Set and read under the ops lock.
    stopped: AtomicBool,
    /// A test's clock, in place of the real one.
    #[cfg(test)]
    stepped: Option<Mutex<Instant>>,
    /// How often the timer went to sleep, counted under the ops lock, which it lets go of only
    /// by falling asleep: whoever reads a new count under that lock finds it sleeping.
    #[cfg(test)]
    sleeps: std::sync::atomic::AtomicU64,
}

impl OpenOps {
    pub(super) fn new(writer: OperationLogWriter) -> Self {
        Self {
            writer,
            ops: Mutex::default(),
            wake: Condvar::new(),
            stopped: AtomicBool::new(false),
            #[cfg(test)]
            stepped: None,
            #[cfg(test)]
            sleeps: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Open operations whose clock stands still until [`Self::step_clock`].
    #[cfg(test)]
    pub(super) fn stepped(writer: OperationLogWriter) -> Self {
        Self {
            stepped: Some(Mutex::new(crate::rt::now())),
            ..Self::new(writer)
        }
    }

    #[cfg(test)]
    pub(super) fn step_clock(&self, by: Duration) {
        // Under the ops lock, so a timer between reading the clock and falling asleep can't miss it.
        let _ops = self.ops();
        let clock = self.stepped.as_ref().expect("a stepped journal");
        *clock.lock_ignore_poison() += by;
        self.wake.notify_one();
    }

    #[cfg(test)]
    pub(super) fn timer_sleeps(&self) -> u64 {
        let _ops = self.ops();
        self.sleeps.load(Ordering::Relaxed)
    }

    pub(super) fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(clock) = &self.stepped {
            return *clock.lock_ignore_poison();
        }
        crate::rt::now()
    }

    pub(super) fn ops(&self) -> MutexGuard<'_, Ops> {
        self.ops.lock_ignore_poison()
    }

    /// Keeps `read_as` for the original at `source` until its operation ends.
    pub(super) fn note_original_left(
        &self,
        op_id: &OperationId,
        (volume_id, folder, name): (&VolumeId, String, String),
        read_as: FileLook,
    ) {
        if let Some(accum) = self.ops().get_mut(op_id) {
            let folders = accum.originals_left.entry(volume_id.clone()).or_default();
            folders.entry(folder).or_default().insert(name, read_as);
        }
    }

    /// The op's send-order lock ([`OpAccum::send_order`]), while it's open.
    pub(super) fn send_order(&self, op_id: &OperationId) -> Option<Arc<Mutex<()>>> {
        Some(Arc::clone(&self.ops().get(op_id)?.send_order))
    }

    /// Queue `rows` in order, a [`RECORD_BATCH`] to a transaction, so a crash keeps every batch
    /// written before it however many were handed over at once. Blocks while the writer has no
    /// room: ❌ never call it with the ops lock held.
    pub(super) fn send(&self, op_id: &OperationId, rows: Vec<JournalItem>) {
        let mut rows = rows.into_iter();
        loop {
            let batch: Vec<_> = rows.by_ref().take(RECORD_BATCH).collect();
            if batch.is_empty() {
                return;
            }
            if let Err(e) = self.writer.record_items(op_id, batch) {
                log::warn!(target: "operation_log", "handing over rows of {op_id} failed: {e}");
                return;
            }
        }
    }

    /// Tell the timer a row started waiting.
    pub(super) fn wake_timer(&self) {
        self.wake.notify_one();
    }

    /// End the timer's thread, handing over nothing more.
    pub(super) fn stop_timer(&self) {
        let _ops = self.ops();
        self.stopped.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }

    /// Offer the writer every op's rows whose time is up, answering whether any were. ❌ Never
    /// blocks on the writer: the ops lock is held, and every operation records under it.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn offer_due(&self, ops: &mut Ops) -> bool {
        let now = self.now();
        let mut any = false;
        for (op_id, accum) in ops.iter_mut() {
            if accum.waiting.due_at().is_some_and(|due| due <= now) {
                accum.waiting.offer_to(&self.writer, op_id);
                any = true;
            }
        }
        any
    }

    /// Sleep until the next row is due, or until one starts waiting when none is.
    #[cfg(not(target_family = "wasm"))]
    fn sleep<'a>(&'a self, ops: MutexGuard<'a, Ops>) -> MutexGuard<'a, Ops> {
        let due = ops.values().filter_map(|accum| accum.waiting.due_at()).min();
        // Only a step moves a test's clock, and it wakes the timer itself.
        #[cfg(test)]
        let due = due.filter(|_| self.stepped.is_none());
        #[cfg(test)]
        self.sleeps.fetch_add(1, Ordering::Relaxed);
        let Some(due) = due else {
            return self.wake.wait(ops).unwrap_or_else(PoisonError::into_inner);
        };
        let left = due.saturating_duration_since(self.now());
        let (ops, _) = self
            .wake
            .wait_timeout(ops, left)
            .unwrap_or_else(PoisonError::into_inner);
        ops
    }

    /// The timer's thread: hand over what's due, wait until the writer has it, sleep.
    #[cfg(not(target_family = "wasm"))]
    fn run_timer(&self) {
        let mut ops = self.ops();
        while !self.stopped.load(Ordering::Relaxed) {
            if self.offer_due(&mut ops) {
                drop(ops);
                // A writer that stands still (a long prune, an index build) so holds one batch of
                // the timer's per op, ❌ never one per tick: a queue the timer filled would make
                // the operations wait on the database. Nothing is held here, so only the timer
                // waits, and rows that found no room are offered again after.
                if self.writer.flush_blocking().is_err() {
                    return;
                }
                ops = self.ops();
            } else {
                ops = self.sleep(ops);
            }
        }
    }
}

/// Run the flush timer for as long as `open`'s journal lives. A thread of its own, as the
/// writer has: a runtime's workers can all be busy with the very operations it covers.
///
/// Without the thread a row waits for its batch or its operation's end, so a crash can cost more
/// of the history; the operations themselves are fine.
#[cfg(not(target_family = "wasm"))]
pub(super) fn start_timer(open: &Arc<OpenOps>) {
    let open = Arc::clone(open);
    let started = std::thread::Builder::new()
        .name("operation-log-flush".into())
        .spawn(move || open.run_timer());
    if let Err(e) = started {
        log::warn!(target: "operation_log", "the flush timer didn't start, so rows reach the log in full batches only: {e}");
    }
}

/// The browser build has no thread to wait on, and nothing to protect: its database lives in the
/// page's memory and goes with it.
#[cfg(target_family = "wasm")]
pub(super) fn start_timer(_open: &Arc<OpenOps>) {}
