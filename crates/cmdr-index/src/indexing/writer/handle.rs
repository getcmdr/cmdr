//! [`IndexWriter`], the sending side: spawning the writer thread, queueing work with the depth
//! accounted for, waiting for it to land, and shutting it down. Plus [`WriterTransaction`], the guard
//! a bulk run holds on it.

use super::flush_wait::{BusyOn, FlushTicket};
use super::message::{FlushReply, TransactionToken, WRITER_CHANNEL_CAPACITY};
use super::pending_rollups::RollupGauges;
use super::{MutationTracker, WriteMessage, flush_wait, maintenance, refusal_recheck, wait_probe, writer_loop};
use crate::indexing::IndexFailureSignal;
use crate::indexing::events::EventSink;
use crate::indexing::store::{IndexStore, IndexStoreError};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::{Notify, oneshot};

/// Handle for sending messages to the writer thread.
///
/// Cloneable; all clones share the same underlying channel.
#[derive(Clone)]
pub struct IndexWriter {
    sender: mpsc::SyncSender<WriteMessage>,
    /// Handle for the writer thread, shared so shutdown() can join it.
    thread_handle: Arc<std::sync::Mutex<Option<thread::JoinHandle<()>>>>,
    /// Path to the database file (needed by scanner for ScanContext init).
    db_path: PathBuf,
    /// Where this volume's reports go. Held here so the scan path — which already
    /// threads a writer everywhere — reaches the sink without a second parameter
    /// on every walk signature.
    events: Arc<dyn EventSink>,
    /// Expected total entries from the scan, set by the caller when the scan
    /// completes. The writer thread reads this to report flushing progress as
    /// it processes remaining `InsertEntriesV2` batches.
    expected_total_entries: Arc<AtomicU64>,
    /// How long the last successful `ComputeAllAggregates` took, in ms (0 = none
    /// since the last read). The completion handler takes it after its flush to
    /// split the post-walk wait into its save and compute steps, which are
    /// remembered separately for the overall "~X left".
    last_full_aggregate_ms: Arc<AtomicU64>,
    /// Shared ID counter for entry allocation. The scanner atomically increments
    /// this to get unique IDs, and the writer bumps it after `UpsertEntryV2` inserts
    /// (which let SQLite auto-assign). Reset to 2 on `TruncateData`.
    next_id: Arc<AtomicI64>,
    /// Per-writer mutation bookkeeping (`counter` + `feeds_search`). The counter
    /// ticks on every mutating message; tests use it instead of the global so an
    /// assertion of "did this writer mutate?" isn't disturbed by other concurrent
    /// writers (cargo test runs tests as threads in one process). `feeds_search`
    /// gates whether a mutation also bumps the global `WRITER_GENERATION` (only the
    /// root, search-feeding writer does). Production code reads `WRITER_GENERATION`;
    /// this handle is read only by the test-only `mutation_count`, but the writer
    /// thread holds its own `Arc` clone, so the bookkeeping is live either way.
    #[cfg_attr(not(test), allow(dead_code, reason = "test-only observable"))]
    mutation_tracker: Arc<MutationTracker>,
    /// Phase 1 instrumentation: best-effort estimate of channel depth.
    /// Incremented on each `send()`; the writer thread decrements it after each `recv()`.
    /// Used by the heartbeat (writer thread) to log queue pressure.
    queue_depth: Arc<AtomicUsize>,
    /// Monotonic count of the iterations that reached the writer's caught-up point:
    /// an empty queue, the pending-size hourglass cleared, and the deferred `dir_stats`
    /// repairs drained. A `Flush` replies from inside the message handler, one hook run
    /// BEFORE that point, so this counter is the only observable that means "the writer
    /// has nothing left to do". See DETAILS § "The caught-up point". The writer thread holds
    /// its own `Arc` clone and always ticks it; only the reader here is test-gated.
    #[cfg_attr(not(test), allow(dead_code, reason = "test-only observable"))]
    idle_epoch: Arc<AtomicU64>,
    /// The roll-up queue's numbers (`pending_rollups::RollupGauges`): recomputes,
    /// parent reads, yields, and what's owed. A test that covers `N` frontier roots
    /// reads the scaling straight off them. The writer thread holds its own `Arc`
    /// clone and always counts; only the reader here is test-gated.
    #[cfg_attr(not(test), allow(dead_code, reason = "test-only observable"))]
    rollup_gauges: Arc<RollupGauges>,
    /// The per-volume fatal-storage-failure signal. The writer thread trips this on
    /// the first fatal DB error (`SQLITE_IOERR` / corruption / full / read-only) and
    /// then exits, rather than logging and retrying forever. Shared with the live
    /// event loop (which polls it to stop) and the supervisor (which awaits it to
    /// fail the volume). See `indexing::failure`.
    failure_signal: Arc<IndexFailureSignal>,
    /// The message the writer thread is inside right now, read by a flush that has
    /// waited long enough to say what it's stuck behind (`flush_wait.rs`).
    busy_on: Arc<BusyOn>,
    /// The volume this writer belongs to, for that same line.
    volume_id: Arc<VolumeId>,
    /// Told at the caught-up point while rows wait for their Finder tags.
    tags_owed: Arc<Notify>,
}

impl IndexWriter {
    /// Spawn the writer thread with its own write connection.
    ///
    /// Opens a WAL-mode write connection to the DB at `db_path`, spawns a
    /// `std::thread` (blocking I/O, not tokio), and returns a handle.
    /// The writer reports aggregation progress through `events` during
    /// `ComputeAllAggregates`.
    ///
    /// `feeds_search` is `true` only for the volume whose DB backs the in-memory
    /// search index (root): its mutations bump the global `WRITER_GENERATION` so
    /// search reloads. A non-root (SMB/MTP) writer passes `false`, so its writes
    /// never invalidate the root search index it doesn't feed. Tests that don't
    /// care about search isolation use [`spawn`](Self::spawn) (defaults to
    /// search-feeding, preserving prior behavior).
    ///
    /// Test-only, and gated so it says so: every production writer names its
    /// volume and whether it feeds search, through `spawn_for`.
    #[cfg(any(test, feature = "testing"))]
    pub fn spawn(db_path: &Path, events: Arc<dyn EventSink>) -> Result<Self, IndexStoreError> {
        Self::spawn_for(db_path, events, true, cmdr_fs::volume::root_volume_id())
    }

    /// Spawn a writer, explicitly choosing whether it feeds the search index.
    /// See [`spawn`](Self::spawn) for the `feeds_search` contract.
    ///
    /// `volume_id` is stamped onto every aggregation-progress event this writer
    /// emits, so the frontend can attribute aggregation to the right drive.
    pub fn spawn_for(
        db_path: &Path,
        events: Arc<dyn EventSink>,
        feeds_search: bool,
        volume_id: VolumeId,
    ) -> Result<Self, IndexStoreError> {
        let mut conn = IndexStore::open_write_connection(db_path)?;
        // SQLite busy retry accounting. The handler only tallies the attempt; the ONE
        // summary line ("writer waited 340 ms over 27 attempts for the write lock") is
        // emitted when the episode closes, from `flush_busy_episode` in the writer loop.
        // A per-attempt line here is a log flood by construction, and the varying
        // `attempt=` payload defeats the log writer's identical-line coalescing.
        conn.busy_handler(Some(|attempt: i32| {
            maintenance::note_busy_attempt(attempt);
            // Same back-off behaviour as default busy timeout (sleep up to ~250ms).
            if attempt > maintenance::BUSY_GIVE_UP_ATTEMPT {
                false
            } else {
                thread::sleep(Duration::from_millis(5));
                true
            }
        }))?;

        let initial_next_id = IndexStore::get_next_id(&conn)?;
        // This read ran on the SPAWNING thread with the handler already installed, so
        // close any episode it opened here — the writer loop's flush only ever sees its
        // own thread's.
        maintenance::flush_busy_episode();
        let (sender, receiver) = mpsc::sync_channel::<WriteMessage>(WRITER_CHANNEL_CAPACITY);
        let expected_total_entries = Arc::new(AtomicU64::new(0));
        let expected_total_clone = Arc::clone(&expected_total_entries);
        let last_full_aggregate_ms = Arc::new(AtomicU64::new(0));
        let last_full_aggregate_clone = Arc::clone(&last_full_aggregate_ms);
        let next_id = Arc::new(AtomicI64::new(initial_next_id));
        let next_id_clone = Arc::clone(&next_id);
        let mutation_tracker = Arc::new(MutationTracker::new(feeds_search));
        let mutation_tracker_clone = Arc::clone(&mutation_tracker);
        let queue_depth = Arc::new(AtomicUsize::new(0));
        let queue_depth_clone = Arc::clone(&queue_depth);
        let idle_epoch = Arc::new(AtomicU64::new(0));
        let idle_epoch_clone = Arc::clone(&idle_epoch);
        let rollup_gauges = Arc::new(RollupGauges::default());
        let rollup_gauges_clone = Arc::clone(&rollup_gauges);
        let failure_signal = Arc::new(IndexFailureSignal::new(Arc::clone(&events)));
        let failure_signal_clone = Arc::clone(&failure_signal);
        let busy_on = Arc::new(BusyOn::default());
        let busy_on_clone = Arc::clone(&busy_on);
        let volume_id_shared = Arc::new(volume_id.clone());
        let tags_owed = Arc::new(Notify::new());
        let tags_owed_clone = Arc::clone(&tags_owed);

        let handle = thread::Builder::new()
            .name("index-writer".into())
            .spawn({
                let events = Arc::clone(&events);
                move || {
                    // Yield CPU to the UI: this thread writes the index DB in the background.
                    cmdr_fs::thread_qos::set_current_thread_qos(cmdr_fs::thread_qos::QosClass::Utility);
                    refusal_recheck::run(&conn, &volume_id, &failure_signal_clone);
                    writer_loop(
                        conn,
                        receiver,
                        events,
                        volume_id,
                        expected_total_clone,
                        last_full_aggregate_clone,
                        next_id_clone,
                        mutation_tracker_clone,
                        queue_depth_clone,
                        idle_epoch_clone,
                        rollup_gauges_clone,
                        failure_signal_clone,
                        busy_on_clone,
                        tags_owed_clone,
                    )
                }
            })
            .map_err(IndexStoreError::Io)?;

        Ok(Self {
            sender,
            thread_handle: Arc::new(std::sync::Mutex::new(Some(handle))),
            db_path: db_path.to_path_buf(),
            events,
            expected_total_entries,
            last_full_aggregate_ms,
            next_id,
            mutation_tracker,
            queue_depth,
            idle_epoch,
            rollup_gauges,
            failure_signal,
            busy_on,
            volume_id: volume_id_shared,
            tags_owed,
        })
    }

    /// The per-volume fatal-storage-failure signal. The manager clones this to hand
    /// to the live event loop (which polls it to stop) and to the supervisor task
    /// (which awaits it to fail the volume). Trips exactly once on the first fatal
    /// DB error; see `indexing::failure`.
    pub(crate) fn failure_signal(&self) -> Arc<IndexFailureSignal> {
        Arc::clone(&self.failure_signal)
    }

    /// Told while rows wait for their Finder tags, once the writer has nothing queued. What the
    /// tag pass sleeps on (`lifecycle/tag_pass.rs`).
    pub(crate) fn tags_owed(&self) -> &Arc<Notify> {
        &self.tags_owed
    }

    /// Where this volume's reports go. The scan path reads it off the writer it
    /// already holds, so a denial or a worker-spawn failure reaches the host
    /// without threading a sink through every walk signature.
    pub(crate) fn events(&self) -> &Arc<dyn EventSink> {
        &self.events
    }

    /// Return the path to the DB file. Used by the scanner to open a
    /// temporary connection for `ScanContext` initialization.
    pub fn db_path(&self) -> PathBuf {
        self.db_path.clone()
    }

    /// Shared ID counter for entry allocation. The scanner uses this to
    /// allocate unique IDs without reading from the DB (which can be stale).
    pub fn next_id(&self) -> &Arc<AtomicI64> {
        &self.next_id
    }

    /// Set the expected total entries from a completed scan. The writer thread
    /// reads this to report flushing progress as it drains `InsertEntriesV2`.
    pub fn set_expected_total_entries(&self, total: u64) {
        self.expected_total_entries.store(total, Ordering::Relaxed);
    }

    /// How long the most recent successful `ComputeAllAggregates` took, and clear
    /// it, so a second read can't hand the same timing to another run. `None`
    /// when none ran (or the last one failed) since the previous take.
    ///
    /// Read it AFTER a flush that follows the aggregate you mean: the writer is
    /// one ordered thread, so by then that aggregate is the last one finished.
    pub(crate) fn take_last_full_aggregate_ms(&self) -> Option<u64> {
        match self.last_full_aggregate_ms.swap(0, Ordering::Relaxed) {
            0 => None,
            ms => Some(ms),
        }
    }

    /// Per-writer mutation counter. Bumped alongside the global `WRITER_GENERATION`
    /// every time the writer thread processes a mutating message. Tests rely on
    /// this to assert "did THIS writer mutate?" without flaking under concurrent
    /// other-writer activity in the same test binary.
    #[cfg(test)]
    pub(crate) fn mutation_count(&self) -> u64 {
        self.mutation_tracker.count()
    }

    /// How many times THIS writer bumped the global `WRITER_GENERATION` (search-feeding
    /// mutations). Per-writer, so it's immune to concurrent other-writer bumps — see
    /// the `MutationTracker::global_generation_bumps` field.
    #[cfg(test)]
    pub(crate) fn global_generation_bumps(&self) -> u64 {
        self.mutation_tracker.global_generation_bumps()
    }

    /// Per-writer `(DeleteEntryById, DeleteSubtreeById)` message counts. The
    /// removal-storm coalescing tests assert the MESSAGE shape (one coalesced
    /// rescan vs N per-file deletes) because the DB END state is identical either
    /// way. Per-writer, so it's immune to concurrent writers in the same binary.
    #[cfg(test)]
    pub(crate) fn delete_counts(&self) -> (u64, u64) {
        self.mutation_tracker.delete_counts()
    }

    /// Every `EmitDirUpdated` message's paths, in send order. The rescan
    /// completion-emit test asserts the rescan-completion refresh rides the
    /// writer after the reconcile's writes with the root + its ancestor chain.
    #[cfg(test)]
    pub(crate) fn emitted_paths(&self) -> Vec<Vec<String>> {
        self.mutation_tracker.emitted_paths()
    }

    /// Send a message to the writer thread. Blocks if the channel is full
    /// (backpressure), which slows down event processing rather than
    /// consuming unlimited memory. Any time spent parked is recorded in
    /// [`wait_probe`], so a caller timing its own work can attribute it.
    pub fn send(&self, msg: WriteMessage) -> Result<(), IndexStoreError> {
        send_blocking_with_depth(&self.sender, &self.queue_depth, msg)
    }

    /// Best-effort estimate of the writer channel depth: messages sent but not
    /// yet processed. Read by the scan progress loop to skip partial-aggregation
    /// passes while the writer is catching up on an insert backlog.
    pub fn queue_depth(&self) -> usize {
        self.queue_depth.load(Ordering::Relaxed)
    }

    /// How many times the writer has reached its caught-up point (see the `idle_epoch`
    /// field). Monotonic, so a waiter can read it, send work, and wait for it to move
    /// past the value it read without any chance of missing the transition.
    ///
    /// `flush_blocking` alone does NOT imply a tick: the flush replies from inside the
    /// message handler, and the hourglass clear plus the repair drain run afterwards.
    /// Read this before the flush and wait for it to advance to observe those.
    #[cfg(test)]
    pub(crate) fn idle_epoch(&self) -> u64 {
        self.idle_epoch.load(Ordering::SeqCst)
    }

    /// How many single-directory roll-up recomputes the writer has run. Against the
    /// number of frontier roots covered, this is the scaling guards' number
    /// (`aggregation/rollup_tests.rs`).
    #[cfg(test)]
    pub(crate) fn rollup_recomputes(&self) -> u64 {
        self.rollup_gauges.recomputes.load(Ordering::SeqCst)
    }

    /// The roll-up queue's numbers, for a test.
    #[cfg(test)]
    pub(crate) fn rollup_gauges(&self) -> &RollupGauges {
        &self.rollup_gauges
    }

    /// Non-blocking send. Unlike `send`, never parks the caller when the channel
    /// is full — the message is dropped and `Ok(false)` is returned. This is what
    /// lets the partial-aggregation sender live on a tokio task without risking a
    /// parked worker: a full channel means the writer is busy with the real scan
    /// work, and a dropped partial pass is harmless (the next tick retries).
    ///
    /// Returns:
    /// - `Ok(true)`  — message enqueued.
    /// - `Ok(false)` — channel full, message dropped (not an error).
    /// - `Err(..)`   — writer thread gone (channel disconnected).
    pub fn try_send(&self, msg: WriteMessage) -> Result<bool, IndexStoreError> {
        try_send_with_depth(&self.sender, &self.queue_depth, msg)
    }

    /// Send a `Flush` and await the response, confirming all prior messages have been committed.
    ///
    /// Every `STALL_REPORT_INTERVAL` without an answer it logs how many messages are
    /// still ahead of it and what the writer is on (WARN for a wedge, INFO for a
    /// queue that keeps draining), and keeps waiting (`flush_wait.rs` says why).
    pub async fn flush(&self) -> Result<(), IndexStoreError> {
        let (tx, rx) = oneshot::channel();
        self.send(WriteMessage::Flush(FlushReply::Async(tx)))?;
        let ticket = FlushTicket::now(&self.queue_depth, &self.busy_on);
        flush_wait::wait_async(rx, &self.busy_on, &self.volume_id, ticket).await
    }

    /// Send a `Flush` and block until all prior messages have been committed.
    /// Safe to call from synchronous code (no async runtime needed). The wait for
    /// the writer to catch up is recorded in [`wait_probe`], same as a parked send:
    /// from the caller's side both are time spent waiting on the writer queue.
    ///
    /// Reports a stall the way [`flush`](Self::flush) does. This is the wait a scan
    /// start makes with its manager out of the registry, so it's the line that
    /// names a wedged volume.
    pub fn flush_blocking(&self) -> Result<(), IndexStoreError> {
        self.flush_blocking_reporting_every(flush_wait::STALL_REPORT_INTERVAL)
    }

    fn flush_blocking_reporting_every(&self, interval: Duration) -> Result<(), IndexStoreError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(WriteMessage::Flush(FlushReply::Blocking(tx)))?;
        let ticket = FlushTicket::now(&self.queue_depth, &self.busy_on);
        let parked = Instant::now();
        let result = flush_wait::wait_blocking(&rx, interval, &self.busy_on, &self.volume_id, ticket);
        wait_probe::note(parked.elapsed());
        result
    }

    /// [`flush_blocking`](Self::flush_blocking) with a short report interval, so a
    /// test can watch a stalled flush name its stall.
    #[cfg(test)]
    pub(crate) fn flush_blocking_reporting_every_for_test(&self, interval: Duration) -> Result<(), IndexStoreError> {
        self.flush_blocking_reporting_every(interval)
    }

    /// A `Flush` nobody waits for: the receiver answers once everything sent so far is
    /// committed, for a caller that polls it. `None` when the writer is gone.
    pub(in crate::indexing) fn when_landed(&self) -> Option<mpsc::Receiver<()>> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(WriteMessage::Flush(FlushReply::Blocking(tx))).ok()?;
        Some(rx)
    }

    /// Open an explicit transaction that lasts until the returned guard commits or
    /// drops.
    pub(crate) fn begin_transaction(&self) -> Result<WriterTransaction, IndexStoreError> {
        self.send(WriteMessage::BeginTransaction(TransactionToken(())))?;
        Ok(WriterTransaction {
            writer: self.clone(),
            open: true,
        })
    }

    /// What the writer thread is inside right now (`flush_wait.rs`).
    #[cfg(test)]
    pub(crate) fn busy_on(&self) -> Option<(&'static str, Duration)> {
        self.busy_on.snapshot()
    }

    /// Send a `Shutdown` message and wait for the writer thread to finish.
    ///
    /// Joins the thread to ensure all buffered writes are flushed.
    /// After this call further sends will fail.
    pub fn shutdown(&self) {
        let _ = self.sender.send(WriteMessage::Shutdown);
        if let Some(handle) = self.thread_handle.lock_ignore_poison().take()
            && let Err(e) = handle.join()
        {
            log::warn!(target: "cmdr_index::indexing::writer", "Index writer thread panicked on shutdown: {e:?}");
        }
    }
}

/// One explicit transaction on a volume's writer. Commits when dropped, so every
/// exit path (an early return, a `?`, a dropped future) closes it.
///
/// Drop COMMITS rather than rolls back: every write a bulk run sends is a fact read
/// off the disk, so keeping what landed is right even when the run gives up early,
/// and whatever runs next (a fallback rescan, the live loop) builds on it.
///
/// An explicit `BEGIN IMMEDIATE` makes a bulk run (a journal replay, a network
/// walk) one fsync instead of thousands. Its cost is that every write behind it is
/// invisible to every read connection until the `COMMIT`. A sender that returns
/// without committing leaves the writer inside that transaction for the rest of the
/// process: every later write lands in it, no reader ever sees one, the WAL grows
/// without a checkpoint, and the stored replay position never advances, so the next
/// launch replays the same span and leaks again. That's why nothing outside `writer`
/// can send the raw messages: the [`TransactionToken`] they carry is minted only by
/// this guard.
#[must_use = "an explicit transaction commits when dropped; bind it for the span it should cover"]
pub(crate) struct WriterTransaction {
    writer: IndexWriter,
    open: bool,
}

impl WriterTransaction {
    /// Commit now, reporting a writer that's gone.
    pub(crate) fn commit(mut self) -> Result<(), IndexStoreError> {
        self.finish()
    }

    /// Commit now if still open, keeping the guard: for a run that has to commit
    /// before what it sends next (marks and aggregates run in autocommit), at a
    /// point where it still holds the guard. Idempotent.
    pub(crate) fn finish(&mut self) -> Result<(), IndexStoreError> {
        if !self.open {
            return Ok(());
        }
        self.open = false;
        self.writer.send(WriteMessage::CommitTransaction(TransactionToken(())))
    }

    /// Commit what's landed so far and keep going in a fresh transaction, so a long
    /// walk's rows become visible in steps.
    pub(crate) fn commit_and_continue(&mut self) -> Result<(), IndexStoreError> {
        self.finish()?;
        self.writer.send(WriteMessage::BeginTransaction(TransactionToken(())))?;
        self.open = true;
        Ok(())
    }

    /// Whether this guard still holds an open transaction.
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
}

impl Drop for WriterTransaction {
    fn drop(&mut self) {
        if self.open
            && let Err(e) = self.writer.send(WriteMessage::CommitTransaction(TransactionToken(())))
        {
            // The writer is gone, and its connection with it: nothing is left open.
            log::debug!(
                target: "cmdr_index::indexing::writer::transaction",
                "Writer transaction: commit on drop found the writer gone: {e}"
            );
        }
    }
}

/// Blocking send with depth accounting and writer-wait attribution. A free
/// function over the raw channel + atomic (same reason as `try_send_with_depth`):
/// the parking behaviour is testable against a bare `sync_channel`, without a
/// draining writer thread.
///
/// The non-blocking attempt comes first so the common case costs nothing to
/// measure: only a FULL channel parks the caller, and only that wait is timed and
/// recorded. On `Full` the message comes back to us, so nothing is lost and the
/// thread's own send order is preserved.
pub(super) fn send_blocking_with_depth(
    sender: &mpsc::SyncSender<WriteMessage>,
    queue_depth: &AtomicUsize,
    msg: WriteMessage,
) -> Result<(), IndexStoreError> {
    fn gone() -> IndexStoreError {
        IndexStoreError::Io(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "Writer thread has shut down",
        ))
    }

    // Phase 1 instrumentation: track best-effort channel depth.
    queue_depth.fetch_add(1, Ordering::Relaxed);
    let msg = match sender.try_send(msg) {
        Ok(()) => return Ok(()),
        Err(mpsc::TrySendError::Full(msg)) => msg,
        Err(mpsc::TrySendError::Disconnected(_)) => {
            // Send failed. Undo the depth bump so the heartbeat doesn't drift.
            queue_depth.fetch_sub(1, Ordering::Relaxed);
            return Err(gone());
        }
    };

    let parked = Instant::now();
    let result = sender.send(msg);
    wait_probe::note(parked.elapsed());
    result.map_err(|_| {
        queue_depth.fetch_sub(1, Ordering::Relaxed);
        gone()
    })
}

/// Bump the depth counter, attempt a non-blocking `try_send`, and undo the bump
/// on any failure. Extracted as a free function (taking the raw channel + atomic)
/// so the bump/undo accounting can be tested against a bare `sync_channel`
/// without standing up a draining writer thread.
///
/// The undo on **both** `Full` and `Disconnected` is load-bearing: `queue_depth`
/// is only ever incremented on a successful enqueue, so a failed `try_send` that
/// left the bump in place would drift the depth upward forever — breaking both
/// the `PARTIAL_AGG_MAX_QUEUE_DEPTH` backpressure skip and the `queue_depth == 0`
/// pending-sizes wholesale clear in `writer_loop`. This mirrors `send`'s
/// undo-on-error pattern.
pub(super) fn try_send_with_depth(
    sender: &mpsc::SyncSender<WriteMessage>,
    queue_depth: &AtomicUsize,
    msg: WriteMessage,
) -> Result<bool, IndexStoreError> {
    queue_depth.fetch_add(1, Ordering::Relaxed);
    match sender.try_send(msg) {
        Ok(()) => Ok(true),
        Err(mpsc::TrySendError::Full(_)) => {
            queue_depth.fetch_sub(1, Ordering::Relaxed);
            Ok(false)
        }
        Err(mpsc::TrySendError::Disconnected(_)) => {
            queue_depth.fetch_sub(1, Ordering::Relaxed);
            Err(IndexStoreError::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "Writer thread has shut down",
            )))
        }
    }
}
