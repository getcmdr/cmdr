//! Single-writer thread for all SQLite index writes.
//!
//! All writes go through a dedicated `std::thread` that owns the write connection.
//! This eliminates contention between the full scan, subtree scans, and watcher updates.
//! Reads happen on separate connections (WAL mode allows concurrent reads).

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cmdr_fs::volume::VolumeId;
use tokio::sync::Notify;

use crate::indexing::IndexFailureSignal;
use crate::indexing::events::EventSink;

mod abandoned_retry;
/// Whether this volume has a window open to retry the ground its walks gave up on
/// (`abandoned_retry.rs`).
///
/// Exposed for the walks that have to prove their marks reach the backoff and not
/// merely the column: a walk that wrote the cause some other way would condemn its
/// ground once and never come back for it, which is invisible until a user notices
/// a folder missing from search.
#[cfg(test)]
pub(in crate::indexing) fn retry_window_is_open(conn: &rusqlite::Connection) -> bool {
    abandoned_retry::is_armed(conn)
}
mod accumulator;
mod aggregation;
mod batch;
mod delta;
mod entries;
mod flush_wait;
mod handle;
mod maintenance;
mod message;
mod mutation_tracker;
mod pending_rollups;
mod probe_stats;
mod process;
mod refusal_recheck;
mod repair;
mod space_guard;
mod stats;
mod tag_ledger;
mod transaction;
mod vacuum;
use accumulator::AccumulatorMaps;
pub use handle::IndexWriter;
pub(crate) use handle::WriterTransaction;
pub use message::{AggSource, WriteMessage};
use mutation_tracker::MutationTracker;
pub(crate) use mutation_tracker::WRITER_GENERATION;
use process::{explicit_transaction_open, process_message};
use stats::WriterStats;
pub use tag_ledger::TagBatch;
use tag_ledger::TagLedger;
use transaction::LongTransactionWatch;
pub(crate) mod wait_probe;

#[cfg(test)]
use probe_stats::IDLE_HEARTBEAT;
use probe_stats::ProbeStats;

use crate::indexing::events::emit_dir_updated;
use crate::indexing::read::pending_sizes;
use batch::{BatchRole, ImplicitBatch};
use flush_wait::BusyOn;
use pending_rollups::{PendingRollups, RollupGauges, emit_full_refresh, settle_the_ledger};
use repair::DeferredRepairs;
use vacuum::VacuumWork;

/// How long one message may hold the writer before it's worth a warning. Generous on
/// purpose: a full aggregate over a big drive legitimately takes seconds, while a
/// handler stuck in a loop holds everything queued behind it and the open batch's lock.
const SLOW_MESSAGE: Duration = Duration::from_secs(10);

/// What `BusyOn` and the slow-work warning call the caught-up point's ledger settle
/// (`pending_rollups::settle_the_ledger`): writer work that belongs to no message.
const LEDGER_SETTLE: &str = "ledger settle";

// ── Writer thread loop ───────────────────────────────────────────────

/// Main loop for the writer thread.
///
/// Processes messages sequentially from the mpsc channel. Each message is
/// handled in order, ensuring all writes are serialized. Maintains in-memory
/// accumulator maps during InsertEntriesV2 to skip expensive SQL queries
/// when ComputeAllAggregates arrives.
#[allow(clippy::too_many_arguments, reason = "writer-loop ambient state")]
fn writer_loop(
    conn: rusqlite::Connection,
    receiver: mpsc::Receiver<WriteMessage>,
    events: Arc<dyn EventSink>,
    volume_id: VolumeId,
    expected_total_entries: Arc<AtomicU64>,
    last_full_aggregate_ms: Arc<AtomicU64>,
    next_id: Arc<AtomicI64>,
    mutation_tracker: Arc<MutationTracker>,
    queue_depth: Arc<AtomicUsize>,
    idle_epoch: Arc<AtomicU64>,
    rollup_gauges: Arc<RollupGauges>,
    failure_signal: Arc<IndexFailureSignal>,
    busy_on: Arc<BusyOn>,
    tags_owed: Arc<Notify>,
) {
    log::debug!("Writer: thread started");
    let tag_ledger = TagLedger::load(&conn);
    let mut stats = WriterStats::new();
    let mut accumulator = AccumulatorMaps::new();
    // Whether per-entry mutations propagate size/count/coverage deltas up the
    // ancestor `dir_stats` chain. Default `true` (the live path needs it); the
    // FULL reconcile flips it off around its bulk walk via `SetDeltaPropagation`.
    let mut propagate_deltas = true;
    // One-shot ledger-heal latch. Armed by `ArmLedgerHealLatch` (once at launch
    // when this DB has never healed), consumed by the first SUCCESSFUL
    // `ComputeAllAggregates` — which then persists `LEDGER_HEAL_KEY`. Default
    // `false`: a DB that already healed never re-arms, so routine aggregates
    // don't rewrite the key.
    let mut heal_latch = false;
    // A maintenance tick that landed inside an open batch transaction, waiting for
    // the commit to run its checkpoint. See `maintenance::request_wal_checkpoint`.
    let mut deferred_checkpoint = false;
    // What the 30 s vacuum tick still owes, paid in bounded slices at the idle
    // point below. See `vacuum::VacuumWork`.
    let mut vacuum = VacuumWork::new();
    // Chains a failed `dir_stats` read/write left drifted, drained below once the
    // writer is idle again. See `repair/deferred.rs`.
    let repairs = DeferredRepairs::new();
    // Ancestors a finished subtree aggregate owes a roll-up, coalesced per burst and
    // drained at the same caught-up point. See `pending_rollups.rs`.
    let rollups = PendingRollups::new(&volume_id, Arc::clone(&rollup_gauges));
    // Coalesces mutations that are ALREADY QUEUED into one transaction, so the live
    // path stops paying a COMMIT + WAL frame write per message. See `batch.rs`.
    let mut batch = ImplicitBatch::new();
    // Says so when an explicit transaction stays open past anything legitimate.
    // See `transaction.rs`.
    let mut long_transaction = LongTransactionWatch::new();
    // Stops the writer while the index's disk is below the low-disk-space threshold.
    // See `space_guard.rs`.
    let mut space_guard = space_guard::SpaceGuard::new();

    // Phase 1 instrumentation: time split between recv() (idle waiting),
    // processing (handlers), and commit (txn commits, tracked via wrapper).
    let mut probe = ProbeStats::new(&volume_id);
    // Heartbeat cadence
    const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
    let between = Between {
        conn: &conn,
        rollups: &rollups,
        repairs: &repairs,
        signal: &failure_signal,
        events: events.as_ref(),
        busy_on: &busy_on,
        volume_id: &volume_id,
        queue_depth: &queue_depth,
    };

    loop {
        // Take whatever is already queued without parking. An open batch must never
        // survive into a blocking wait: what bounds it is "work that was already
        // queued", so an empty channel closes it before we park. The end-of-iteration
        // close below normally gets there first; this is the backstop for the window
        // where `queue_depth` still counts a send that hasn't reached the channel yet.
        let msg = match receiver.try_recv() {
            Ok(m) => {
                // Decrement queue depth: the message has left the channel.
                queue_depth.fetch_sub(1, Ordering::Relaxed);
                Some(m)
            }
            Err(mpsc::TryRecvError::Empty) => {
                batch.close(&conn, &mut probe, &failure_signal, &mut deferred_checkpoint);
                // Nothing queued: pay one bounded slice of the vacuum debt, then look
                // at the channel again, so housekeeping yields to real work and a
                // message that arrives meanwhile waits one slice at most. Outside an
                // explicit transaction only: inside one, `incremental_vacuum` frees nothing.
                if vacuum.owes_more() && conn.is_autocommit() {
                    busy_on.start(WriteMessage::IncrementalVacuum.kind());
                    let slice_start = Instant::now();
                    vacuum.run_slice(&conn, &failure_signal);
                    probe.time_in_processing += slice_start.elapsed();
                    busy_on.end();
                    continue;
                }
                let recv_start = Instant::now();
                // Use recv_timeout so we can emit heartbeats even when the channel
                // is idle (the 163s smoking gun should make this visible).
                let recv_result = receiver.recv_timeout(HEARTBEAT_INTERVAL);
                probe.time_in_recv += recv_start.elapsed();
                match recv_result {
                    Ok(m) => {
                        queue_depth.fetch_sub(1, Ordering::Relaxed);
                        Some(m)
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        // No message in this window. A roll-up still owed (a drain
                        // whose transaction didn't commit) gets another go: an idle
                        // writer is the caught-up point. Then the heartbeat.
                        if !rollups.is_empty() && conn.is_autocommit() && !between.settle(&mut probe).owes_more {
                            idle_epoch.fetch_add(1, Ordering::SeqCst);
                        }
                        probe.rollups_owed = rollup_gauges.owed.load(Ordering::Relaxed);
                        probe.maybe_emit_heartbeat(queue_depth.load(Ordering::Relaxed));
                        long_transaction.observe(&volume_id, explicit_transaction_open(&conn, &batch), false);
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => None,
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        // Every sender is gone. Commit what the batch holds rather than roll a clean
        // quit's last writes back, then exit.
        let Some(msg) = msg else {
            batch.close(&conn, &mut probe, &failure_signal, &mut deferred_checkpoint);
            settle_the_ledger(&conn, &rollups, &repairs, &failure_signal, &|| false);
            break;
        };

        if !matches!(msg, WriteMessage::IncrementalVacuum | WriteMessage::WalCheckpoint) {
            stats.record(&msg);
        }

        // Place the message against the implicit batch BEFORE handling it: a barrier
        // has to find its predecessors committed, and a mutation opens the batch the
        // messages behind it will join.
        match batch::role(&msg) {
            BatchRole::Barrier => batch.close(&conn, &mut probe, &failure_signal, &mut deferred_checkpoint),
            BatchRole::Mutation => batch.begin(&conn),
            BatchRole::Neutral => {}
        }
        if batch.is_open(&conn) {
            batch.note_message();
        }

        let kind = msg.kind();
        busy_on.begin_message(kind);
        let proc_start = Instant::now();
        // macOS: drain autoreleased ObjC objects each iteration.
        #[cfg(target_os = "macos")]
        let should_exit = objc2::rc::autoreleasepool(|_| {
            process_message(
                &conn,
                msg,
                &mut accumulator,
                events.as_ref(),
                &volume_id,
                &expected_total_entries,
                &last_full_aggregate_ms,
                &next_id,
                &mutation_tracker,
                &mut probe,
                &mut propagate_deltas,
                &mut heal_latch,
                &mut deferred_checkpoint,
                &mut vacuum,
                &repairs,
                &rollups,
                &tag_ledger,
                &failure_signal,
            )
        });
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let should_exit = process_message(
            &conn,
            msg,
            &mut accumulator,
            events.as_ref(),
            &volume_id,
            &expected_total_entries,
            &last_full_aggregate_ms,
            &next_id,
            &mutation_tracker,
            &mut probe,
            &mut propagate_deltas,
            &mut heal_latch,
            &mut deferred_checkpoint,
            &mut vacuum,
            &repairs,
            &rollups,
            &tag_ledger,
            &failure_signal,
        );
        let took = proc_start.elapsed();
        busy_on.end();
        probe.time_in_processing += took;
        probe.messages_processed += 1;
        // Only a message that ENDS gets this line; one that never does is named by the
        // scan start stuck waiting on its flush (`lifecycle/state/scan_control.rs`).
        if took >= SLOW_MESSAGE {
            log::warn!(
                "Writer: one {kind} held '{volume_id}' for {:.1} s; everything queued behind it waited",
                took.as_secs_f64()
            );
        }
        // The busy handler has no "you got the lock" callback, so a contention
        // episode is closed here, once the message that contended is done. One
        // summary line per episode instead of one per retry.
        maintenance::flush_busy_episode();

        if should_exit {
            // `Shutdown` is a batch barrier, so the last batch already committed above.
            // Settle before going, or a quit inside a burst leaves the ancestors that
            // burst coalesced permanently short of it.
            settle_the_ledger(&conn, &rollups, &repairs, &failure_signal, &|| false);
            log::debug!("Writer: shutdown after processing {} messages", stats.current.total);
            return;
        }

        // The disk the index lives on dropped below the user's low-disk-space
        // threshold: stop here, before the index takes what's left, and let the
        // supervisor pause the volume until space returns. Same exit as a fatal
        // error below; whatever explicit chunk is open rolls back with the
        // connection, which a chunked replay resumes from.
        if space_guard.storage_low(Instant::now()) {
            failure_signal.note_low_disk_space(&format!("Writer for '{volume_id}'"));
        }

        // A fatal storage error (dead disk, corruption, read-only volume) or a full
        // disk means every later write fails identically. Stop the writer thread
        // instead of logging-and-retrying forever (the 12,700-warning livelock). The
        // supervisor, woken by the same signal, fails the volume (or, for a full
        // disk, pauses it) and tears the rest down. See `indexing::failure`.
        if failure_signal.is_tripped() {
            // Best effort: a fatal error has usually rolled the batch back already
            // (then this is a no-op), but whatever DID land shouldn't be thrown away
            // just because a later message killed the DB.
            batch.close(&conn, &mut probe, &failure_signal, &mut deferred_checkpoint);
            log::warn!(
                "Writer: stopping for '{volume_id}' ({:?}, {} messages processed)",
                failure_signal.stop(),
                stats.current.total,
            );
            return;
        }
        stats.maybe_log_summary();
        probe.rollups_owed = rollup_gauges.owed.load(Ordering::Relaxed);
        probe.maybe_emit_heartbeat(queue_depth.load(Ordering::Relaxed));
        long_transaction.observe(&volume_id, explicit_transaction_open(&conn, &batch), true);

        // ONE `queue_depth` sample decides the batch close, both caught-up hooks below,
        // and the `idle_epoch` tick that closes the iteration, so a tick proves BOTH
        // hooks ran, on committed rows. Sampled per step, a send landing between two
        // samples ran the hourglass clear, skipped the ledger, and still ticked, and a
        // test waiting on the tick read a stale ancestor.
        let settled = queue_depth.load(Ordering::Relaxed) == 0;

        // Close the implicit batch here, ahead of the caught-up hooks below, so a
        // cleared hourglass and a drained repair queue always sit on top of COMMITTED
        // rows. An empty queue closes it, which is the overwhelmingly common case and
        // why batching costs no latency; the caps in `batch.rs` bound a flood that
        // never lets the queue drain.
        if batch.is_open(&conn) && batch.should_close(settled) {
            batch.close(&conn, &mut probe, &failure_signal, &mut deferred_checkpoint);
        }

        // Pending-size hourglass: once the writer has fully caught up (no more
        // queued work), every directory's `dir_stats` reflects all known
        // changes, so the transient "size updating" marks are correct to clear
        // wholesale (held rescan roots survive — see `pending_sizes::clear`).
        // Done here (end of iteration, after the message's DB effect is applied)
        // rather than at recv time — at recv the depth hits 0 *before* the
        // delete/propagate runs, which would briefly show a settled flag against
        // a not-yet-updated size. Route to THIS volume's tracker: a root-only
        // `get_pending_sizes()` from a non-root writer would wipe root's hourglass
        // and never clear its own. See `indexing/read/pending_sizes.rs`.
        //
        // Clearing is silent for the blips that never showed the hourglass (nearly
        // every drain). A folder that WAS showing it gets a `DirsUpdated`, since no
        // write is coming to tell the panes it settled.
        if settled && let Some(tracker) = pending_sizes::get_pending_sizes_for(&volume_id) {
            let ended = tracker.clear();
            if !ended.is_empty() {
                emit_dir_updated(events.as_ref(), ended);
            }
        }

        // Settle the `dir_stats` ledger at the same caught-up point, and for the same
        // reason: with nothing queued behind us every committed row is final, so a
        // recompute-from-children sees the whole truth, and whatever contention
        // failed an original write (a checkpoint, a long reader) has had its chance
        // to clear. This is also where a burst of subtree aggregates pays for its
        // ancestors exactly once, which is what keeps a wide directory linear.
        //
        // The settle is work the writer does BETWEEN messages, so it's bracketed like
        // one: a flush stuck behind it names it, and a long one says so when it ends.
        // It gives the writer back to a waiting message after a slice
        // (`pending_rollups.rs`), so a live change never queues behind it for long.
        let owes_more = settled && between.settle(&mut probe).owes_more;

        // The writer is now genuinely caught up for this iteration, so publish it. This
        // is the moment `flush_blocking` does NOT give a caller: the flush reply goes
        // out from inside `process_message`, before the two hooks above. `SeqCst` (not
        // `Relaxed`, unlike the heuristic `queue_depth`) so a reader that sees the tick
        // is guaranteed to see the hooks' effects too — a `Relaxed` tick would buy a
        // rarer race than the fixed sleep it replaces. A settle that gave the writer
        // back with roll-ups still owed hasn't settled, so it doesn't tick.
        if settled && !owes_more {
            idle_epoch.fetch_add(1, Ordering::SeqCst);
            if tag_ledger.owes() {
                tags_owed.notify_one();
            }
        }
    }

    log::debug!(
        "Writer: channel closed, thread exiting after processing {} messages",
        stats.current.total,
    );
}

/// What the ledger settle between messages needs from the writer loop.
struct Between<'a> {
    conn: &'a rusqlite::Connection,
    rollups: &'a PendingRollups,
    repairs: &'a DeferredRepairs,
    signal: &'a IndexFailureSignal,
    events: &'a dyn EventSink,
    busy_on: &'a BusyOn,
    volume_id: &'a VolumeId,
    queue_depth: &'a AtomicUsize,
}

impl Between<'_> {
    /// Settle the ledger, bracketed like a message: `BusyOn` names it, so a flush
    /// stuck behind it says so, a long one warns when it ends, and its time counts
    /// apart from message processing. It gives the writer back to a waiting message
    /// after a slice (`pending_rollups.rs`), so a live change never queues behind it
    /// for long.
    fn settle(&self, probe: &mut ProbeStats) -> pending_rollups::Drained {
        self.busy_on.start(LEDGER_SETTLE);
        let started = Instant::now();
        let queue_depth = self.queue_depth;
        let drained = settle_the_ledger(self.conn, self.rollups, self.repairs, self.signal, &|| {
            queue_depth.load(Ordering::Relaxed) > 0
        });
        let took = started.elapsed();
        self.busy_on.end();
        probe.time_in_settle += took;
        if took >= SLOW_MESSAGE {
            log::warn!(
                "Writer: the {LEDGER_SETTLE} held '{}' for {:.1} s; everything queued behind it waited",
                self.volume_id,
                took.as_secs_f64()
            );
        }
        if drained.moved {
            // A roll-up moved ancestor sizes no message handler emitted for, so the
            // panes would otherwise keep showing the pre-burst number until
            // something else refreshed them.
            emit_full_refresh(self.events);
        }
        drained
    }
}

// ── Tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod entry_fixtures;
#[cfg(test)]
mod maps_footprint_bench;
#[cfg(test)]
pub(super) mod tests;
