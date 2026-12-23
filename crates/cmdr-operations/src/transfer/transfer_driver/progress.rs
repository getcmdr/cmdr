//! Leaf-granular progress accounting shared by every volume transfer path.
//!
//! The progress bars are LEAF-granular: `bytes_total` and `files_total` are the
//! preflight leaf counts, so the emitted `bytes_done` / `files_done` have to
//! climb across leaves, across top-level sources, and across the many leaves a
//! single directory source streams AT ONCE. Three types split that job:
//!
//! - [`LeafProgressLedger`] is OPERATION-wide. It owns the two numbers every
//!   event carries: `finished` (bytes of leaves that have landed or been
//!   skipped) and `in_flight` (the sum of what each unfinished leaf has
//!   reported). One per operation, shared by every source.
//! - [`SourceProgress`] is one TOP-LEVEL source's view of that ledger, carrying
//!   the name its events are labeled with. Leaves are minted from it.
//! - [`LeafProgress`] is ONE leaf file's handle, held for that file's whole
//!   life. It owns the leaf's high-water mark and withdraws it from the ledger
//!   when the leaf settles, whichever way it settles. It is also the file's
//!   row in the transfer tree (`transfer_tree::TreeLeaf`): active while it
//!   lives, done on `complete`, back to waiting on `Drop`.
//!
//! ## Why a leaf needs a handle of its own
//!
//! A directory source's subtree streams many files at once through the
//! operation-wide `volume/merge_ctx.rs::FileWindow`, and they all report into the
//! same accounting. One shared high-water slot cannot hold that: the biggest
//! leaf's offset is what the bar shows, and the next leaf to finish — any leaf,
//! however small — resets the slot and drops the reported total by everything
//! the big one had streamed. On a 664 MB folder whose largest file was 259 MB
//! that read as the Size bar falling from ~300 MB back to ~80 MB, once per
//! completed file, while the bytes themselves were moving fine.
//!
//! So each leaf gets its own mark and the ledger sums them. A leaf that settles
//! withdraws exactly what it contributed and, when it LANDED, adds its exact
//! byte count to `finished` in the same breath, under one lock — which is what
//! keeps the total from dipping between the two halves of that swap.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::event_sinks::OperationEventSink;
use crate::state::WriteOperationState;
use crate::transfer_tree::{NodeId, TreeLeaf, TreeReporter};
use crate::types::{SizeEstimate, WriteOperationPhase, WriteOperationType, WriteProgressEvent};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::SkipReason;

use super::super::volume::label_of;
use super::SourceLeaves;
use super::estimate::{Estimates, FileProgress, LeafEstimate};

/// The operation's byte total, split into the part that is settled and the part
/// that is still moving.
///
/// Both live under ONE lock because every emit reads them together: reading
/// `finished` and `in_flight` from two separate atomics lets a leaf settle
/// between the two reads, and the reader then pairs an old `finished` with a
/// new `in_flight` and reports a number lower than the one before it.
// DEFAULT-OK: zero of everything is the operation before its first byte or leaf.
#[derive(Default)]
struct Totals {
    /// Bytes of leaves that have LANDED or been skipped, plus whatever the
    /// driver credited up front (bulk-skipped sources).
    finished: u64,
    /// The sum of every in-flight leaf's high-water mark, on the WORK's terms:
    /// its bytes for a file of known length, how far through its compressed
    /// bytes for one of unknown length (`estimate.rs`).
    in_flight: u64,
    /// The sum of every in-flight leaf's bytes-WRITTEN high-water mark. The
    /// same as `in_flight` while no file of unknown length is in flight.
    written_in_flight: u64,
    /// The files of unknown length, summed (`estimate.rs`).
    estimates: Estimates,
    /// What skipping whole sources credited `files_done`, and how many sources that was, for
    /// [`LeafProgressLedger::files_processed`].
    whole_skips: WholeSkips,
    /// Numbers every [`Snapshot`] taken, so the emit can tell an older one
    /// from a newer one however they race to the sink.
    seq: u64,
}

/// The sources skipped whole, and the leaves they credited.
// DEFAULT-OK: nothing skipped yet.
#[derive(Default)]
struct WholeSkips {
    sources: usize,
    leaves: SourceLeaves,
}

impl Totals {
    /// `bytes_done` on the work's terms: the bar's, the rate's, the ETA's.
    fn reported(&self) -> u64 {
        self.estimates.done_on_work(self.finished) + self.in_flight
    }

    /// The bytes written so far, exact.
    fn written(&self) -> u64 {
        self.finished + self.written_in_flight
    }
}

/// The counters an event carries, read together under the ledger's lock, and
/// which reading this was.
#[derive(Clone, Copy)]
pub(in crate::transfer) struct Snapshot {
    seq: u64,
    files_done: usize,
    bytes_done: u64,
    bytes_total: u64,
    size_estimate: Option<SizeEstimate>,
}

/// Operation-wide leaf accounting. See the module header for the split.
pub(in crate::transfer) struct LeafProgressLedger {
    /// `None` for a SILENT ledger, which still tracks bytes and still stops a
    /// cancelled transfer through [`LeafProgress::on_chunk`], but tells nobody.
    /// See [`LeafProgressLedger::silent`].
    events: Option<Arc<dyn OperationEventSink>>,
    state: Arc<WriteOperationState>,
    operation_id: String,
    operation_type: WriteOperationType,
    totals: Mutex<Totals>,
    /// The [`Snapshot::seq`] of the newest event sent. Held ACROSS the send,
    /// so events reach the sink in the order their totals were taken; see
    /// [`Self::emit`].
    sent: Mutex<u64>,
    /// Operation-wide completed-leaf counter, shared with the drivers (which
    /// seed it with the bulk-skipped leaves and read it for their own events).
    files_done: Arc<AtomicUsize>,
    total_files: usize,
    total_bytes: u64,
    progress_interval: Duration,
    /// The operation's transfer tree, which every leaf's handle is also the
    /// row of (`TreeLeaf`). Silent when the operation has none.
    tree: TreeReporter,
}

impl LeafProgressLedger {
    #[allow(
        clippy::too_many_arguments,
        reason = "matches WriteProgressEvent shape; bundling into a context struct adds ceremony without cleaning anything up"
    )]
    pub(in crate::transfer) fn new(
        events: Arc<dyn OperationEventSink>,
        state: Arc<WriteOperationState>,
        operation_id: String,
        operation_type: WriteOperationType,
        files_done: Arc<AtomicUsize>,
        total_files: usize,
        total_bytes: u64,
        progress_interval: Duration,
    ) -> Arc<Self> {
        // Built after the scan, so the tree it installed is there to report into.
        let tree = state.transfer_tree.reporter();
        Arc::new(Self {
            events: Some(events),
            state,
            operation_id,
            operation_type,
            totals: Mutex::new(Totals::default()),
            files_done,
            sent: Mutex::new(0),
            total_files,
            total_bytes,
            progress_interval,
            tree,
        })
    }

    /// A ledger for a transfer nobody is watching: the archive copy-into flow
    /// materializing a remote source in a scratch dir it will repackage and
    /// throw away. It has no operation of its own to report against, so it
    /// emits nothing; what it still owes its caller is the per-chunk cancel
    /// check, which rides `state` exactly as a reporting ledger's does.
    pub(in crate::transfer) fn silent(state: Arc<WriteOperationState>) -> Arc<Self> {
        Arc::new(Self {
            events: None,
            state,
            operation_id: String::new(),
            operation_type: WriteOperationType::Copy,
            totals: Mutex::new(Totals::default()),
            files_done: Arc::new(AtomicUsize::new(0)),
            sent: Mutex::new(0),
            total_files: 0,
            total_bytes: 0,
            progress_interval: Duration::ZERO,
            tree: TreeReporter::none(),
        })
    }

    /// A [`silent`](Self::silent) ledger's one source view, which is all a
    /// caller that reports to nobody ever needs.
    pub(in crate::transfer) fn silent_source(state: Arc<WriteOperationState>) -> Arc<SourceProgress> {
        Arc::new(SourceProgress {
            ledger: Self::silent(state),
            source: None,
            file_name: None,
            node: None,
            last_emit: Arc::new(Mutex::new(crate::rt::now())),
        })
    }

    /// One top-level source's view, labeled with the source's name and holding
    /// its row in the transfer tree. Every leaf of that source is minted from
    /// the returned handle.
    ///
    /// `last_emit` is the throttle clock, and whose it is belongs to the caller:
    /// a driver whose sources overlap shares ONE across them, so the event rate
    /// the user sees is the operation's rather than each task's. A driver that
    /// runs sources one at a time may hand each a fresh clock instead, since the
    /// previous source's last-emit instant says nothing about this one.
    pub(in crate::transfer) fn for_source(
        self: &Arc<Self>,
        source: &cmdr_fs::app_path::AppPath,
        last_emit: Arc<Mutex<crate::rt::Instant>>,
    ) -> Arc<SourceProgress> {
        Arc::new(SourceProgress {
            ledger: Arc::clone(self),
            source: Some(source.to_owned()),
            file_name: label_of(source),
            node: self.tree.source(source),
            last_emit,
        })
    }

    /// The scan found files whose length shows only at their end
    /// (`Volume::unknown_length_files`), counted per top-level source: the
    /// transfer's sizes are an estimate from its first event until each has
    /// settled, or its source ended without starting it
    /// ([`source_ended`](Self::source_ended)).
    pub(in crate::transfer) fn expect_unknown_length_files(
        &self,
        sources: impl IntoIterator<Item = (cmdr_fs::app_path::AppPathBuf, usize)>,
    ) {
        let estimates = &mut self.totals.lock_ignore_poison().estimates;
        for (source, files) in sources {
            estimates.expect(source, files);
        }
    }

    /// The top-level `source` ended, whichever way (landed, skipped, failed):
    /// a file of unknown length in it that never started won't, so it no
    /// longer keeps the transfer an estimate. A [`SourceProgress`] says so as
    /// it drops; a driver says so for a source it skips without one.
    pub(in crate::transfer) fn source_ended(&self, source: &cmdr_fs::app_path::AppPath) {
        self.totals.lock_ignore_poison().estimates.source_ended(source);
    }

    /// What an event sent outside the ledger (the copy's first) says about the
    /// sizes: `WriteProgressEvent::size_estimate`.
    pub(in crate::transfer) fn size_estimate_now(&self) -> Option<SizeEstimate> {
        let totals = self.totals.lock_ignore_poison();
        totals.estimates.size_estimate(self.total_bytes, totals.written())
    }

    /// Writes [`size_estimate_now`](Self::size_estimate_now) to the status
    /// cache, for a driver's own event sent outside the ledger (the copy's
    /// first), as [`emit`](Self::emit) does for the ledger's.
    pub(in crate::transfer) fn publish_size_estimate(&self) {
        let estimate = self.size_estimate_now();
        self.state
            .scope()
            .status()
            .set_size_estimate(&self.operation_id, estimate);
    }

    /// Credits bytes that landed (or were declined) OUTSIDE any leaf: the
    /// driver's bulk-skip prelude, and a source whose transfer reported a byte
    /// count no leaf accounted for.
    pub(in crate::transfer) fn credit_finished(&self, bytes: u64) {
        self.totals.lock_ignore_poison().finished += bytes;
    }

    /// Replaces the settled total with the driver's own running tally.
    ///
    /// The SERIAL driver keeps its own `bytes_done` across top-level sources
    /// (it counts skipped and bulk-skipped sources the leaves never see), and
    /// hands it down per iteration. One source is in flight at a time there, so
    /// overwriting is exact; the concurrent driver never calls this, because
    /// its sources overlap and the ledger IS its tally.
    pub(in crate::transfer) fn reseed_finished(&self, bytes: u64) {
        self.totals.lock_ignore_poison().finished = bytes;
    }

    /// What has actually landed, which is what a driver reports as the
    /// operation's outcome. Excludes in-flight leaves by construction.
    pub(in crate::transfer) fn finished_bytes(&self) -> u64 {
        self.totals.lock_ignore_poison().finished
    }

    /// Reads both counters as one [`Snapshot`]. ❗ Callers hold the totals lock,
    /// and bump `files_done` under it first, so a snapshot's two counters and
    /// its number always agree.
    fn snapshot(&self, totals: &mut Totals) -> Snapshot {
        totals.seq += 1;
        Snapshot {
            seq: totals.seq,
            files_done: self.files_done.load(Ordering::Relaxed),
            bytes_done: totals.reported(),
            bytes_total: self.total_bytes.saturating_add(totals.estimates.work()),
            size_estimate: totals.estimates.size_estimate(self.total_bytes, totals.written()),
        }
    }

    /// The counters as they stand right now, for a driver's own milestone event.
    pub(in crate::transfer) fn current(&self) -> Snapshot {
        self.snapshot(&mut self.totals.lock_ignore_poison())
    }

    /// Credits a whole top-level source the transfer declined: everything the scan counted
    /// for it, on both bars, so a skipped folder leaves neither one short.
    pub(in crate::transfer) fn credit_skipped_source(&self, leaves: SourceLeaves) -> Snapshot {
        let mut totals = self.totals.lock_ignore_poison();
        totals.finished += leaves.bytes;
        totals.whole_skips.sources += 1;
        totals.whole_skips.leaves = totals.whole_skips.leaves.and(leaves);
        self.files_done.fetch_add(leaves.files, Ordering::Relaxed);
        self.snapshot(&mut totals)
    }

    /// Notes the `sources` a driver skipped up front, whose `leaves` it already put on its
    /// counters.
    pub(in crate::transfer) fn note_skipped_up_front(&self, sources: usize, leaves: SourceLeaves) {
        let whole_skips = &mut self.totals.lock_ignore_poison().whole_skips;
        whole_skips.sources += sources;
        whole_skips.leaves = whole_skips.leaves.and(leaves);
    }

    /// What the completion says it went through (`WriteCompleteEvent::files_processed`): every
    /// file that landed or was declined, and ONE per source skipped whole, the way
    /// `files_skipped` counts it. ❌ Never the bar's counter: a reader takes the skipped from
    /// the processed to say how many it copied, and a skipped folder's files were not.
    pub(in crate::transfer) fn files_processed(&self) -> usize {
        let totals = self.totals.lock_ignore_poison();
        self.files_done.load(Ordering::Relaxed) + totals.whole_skips.sources - totals.whole_skips.leaves.files
    }

    /// What the completion says its bytes were (`WriteCompleteEvent::bytes_processed`), off the
    /// driver's `bytes_done`: a folder skipped whole adds none. The finished window reads it as
    /// the size and the speed of what was copied, and a skipped 5 GB folder is neither.
    pub(in crate::transfer) fn bytes_processed(&self, bytes_done: u64) -> u64 {
        bytes_done.saturating_sub(self.totals.lock_ignore_poison().whole_skips.leaves.folder_bytes)
    }

    /// [`files_processed`](Self::files_processed) and [`bytes_processed`](Self::bytes_processed)
    /// as one pair, for a driver that hands them on.
    pub(in crate::transfer) fn processed(&self, bytes_done: u64) -> (usize, u64) {
        (self.files_processed(), self.bytes_processed(bytes_done))
    }

    /// Whether the skip of `leaves` that made `snapshot` is what brought the files bar to its
    /// end. Its tick goes out past the throttle, or bars that end on a skip would stand short
    /// until the operation settles. Once per operation, so it can't flood.
    pub(in crate::transfer) fn fills_the_bars(&self, leaves: SourceLeaves, snapshot: &Snapshot) -> bool {
        snapshot.files_done >= self.total_files && snapshot.files_done.saturating_sub(leaves.files) < self.total_files
    }

    /// Sends one progress event, ❌ never one OLDER than an event already sent.
    ///
    /// The copy tasks report from several threads at once, and each takes its
    /// snapshot under the totals lock but sends after letting go of it, so an
    /// older total could reach the sink after a newer one: the bars would step
    /// back, the ETA estimator would read negative throughput, and the stall
    /// watchdog (which reads the newest SENT event, `state.last_progress`) would
    /// see bytes un-move. So the send runs under `sent`, and a snapshot that lost
    /// the race is dropped: the newer one already carries everything it had.
    /// Nothing is lost at the end, because the newest snapshot is never the one
    /// dropped. Terminal events don't come through here.
    ///
    /// Holding a lock across a sink call is the ONE other exception to
    /// `src/host/CLAUDE.md`'s rule, for the same reason as the busy set's: a
    /// stale event must never land last. `sent` guards nothing else and is
    /// taken nowhere else, so nothing can wait on it in a cycle.
    pub(in crate::transfer) fn emit(&self, file_name: Option<String>, snapshot: Snapshot) {
        let Some(events) = self.events.as_ref() else {
            return;
        };
        let mut sent = self.sent.lock_ignore_poison();
        if snapshot.seq < *sent {
            return;
        }
        *sent = snapshot.seq;
        self.state.emit_progress_via_sink(
            &**events,
            WriteProgressEvent::new(
                self.operation_id.clone(),
                self.operation_type,
                WriteOperationPhase::Copying,
                file_name.clone(),
                snapshot.files_done,
                self.total_files,
                snapshot.bytes_done,
                snapshot.bytes_total,
            )
            .with_size_estimate(snapshot.size_estimate),
        );
        let status = self.state.scope().status();
        status.update(
            &self.operation_id,
            WriteOperationPhase::Copying,
            file_name,
            snapshot.files_done,
            self.total_files,
            snapshot.bytes_done,
            snapshot.bytes_total,
        );
        // So the status read (the MCP state, a queue row's poll) shows the
        // bytes written beside the work, as the readout does.
        status.set_size_estimate(&self.operation_id, snapshot.size_estimate);
    }
}

/// Names the operation, for a `DriverConfig` that carries a ledger in a log
/// line; the totals are the ledger's own business.
impl std::fmt::Debug for LeafProgressLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeafProgressLedger")
            .field("operation_id", &self.operation_id)
            .finish_non_exhaustive()
    }
}

/// One top-level source's view of the operation's ledger.
pub(in crate::transfer) struct SourceProgress {
    ledger: Arc<LeafProgressLedger>,
    /// The top-level source, as the scan keyed it; `None` for a silent one.
    /// What its files of unknown length are counted under (`estimate.rs`).
    source: Option<cmdr_fs::app_path::AppPathBuf>,
    /// The name every event from this source carries. A directory source labels
    /// its events with the FOLDER's name, not each inner file's.
    file_name: Option<String>,
    /// This source's top-level row in the transfer tree, where a walk of it
    /// starts looking its children up.
    node: Option<NodeId>,
    /// This source's throttle clock. Shared with its siblings or private to it,
    /// as [`LeafProgressLedger::for_source`] describes.
    last_emit: Arc<Mutex<crate::rt::Instant>>,
}

impl SourceProgress {
    /// Opens accounting for ONE leaf file, held for that file's whole life,
    /// and makes `node` (its row in the transfer tree, if it has one) active.
    ///
    /// ❗ The returned handle must live until the leaf settles: its `Drop` is
    /// what takes a failed or cancelled leaf's bytes back out of the in-flight
    /// sum, and its row back to waiting. Dropping it early reports the rest of
    /// that file's stream as nothing, and leaking it reports bytes that never
    /// landed.
    pub(in crate::transfer) fn begin_leaf(self: &Arc<Self>, node: Option<NodeId>) -> LeafProgress {
        LeafProgress {
            source: Arc::clone(self),
            row: self.ledger.tree.leaf(node),
            work: AtomicU64::new(0),
            estimate: LeafEstimate::default(),
            settled: AtomicBool::new(false),
        }
    }

    /// This source's top-level row.
    pub(in crate::transfer) fn node(&self) -> Option<NodeId> {
        self.node
    }

    /// The operation's tree, for a walker resolving its children's rows.
    pub(in crate::transfer) fn tree(&self) -> &TreeReporter {
        &self.ledger.tree
    }

    /// Credits ONE leaf the conflict policy declined, and marks its row
    /// skipped: a file's, or a whole folder's (a folder that met a file and
    /// was answered Skip).
    ///
    /// A skipped leaf IS done, so both bars have to count it; `note_skipped` is
    /// what keeps its bytes out of the rate, since nothing moved for them.
    ///
    /// ❗ Throttled, unlike [`LeafProgress::complete`]. A merge into a folder
    /// the user already has can decline tens of thousands of children back to
    /// back, and an unthrottled emit apiece is a flood of IPC nobody reads. The
    /// operation's completion event carries the final tally regardless.
    pub(in crate::transfer) fn skip_leaf(&self, leaf_bytes: u64, node: Option<NodeId>) {
        self.skip_leaves(1, leaf_bytes, node, None);
    }

    /// [`skip_leaf`](Self::skip_leaf) for `files` leaves at once (a whole subtree, for a refused
    /// folder name) and for a typed `reason`, which the completion counts them under.
    pub(in crate::transfer) fn skip_leaves(
        &self,
        files: usize,
        bytes: u64,
        node: Option<NodeId>,
        reason: Option<SkipReason>,
    ) {
        let ledger = &self.ledger;
        ledger.tree.skip_whole(node);
        let snapshot = {
            let mut totals = ledger.totals.lock_ignore_poison();
            totals.finished += bytes;
            ledger.files_done.fetch_add(files, Ordering::Relaxed);
            ledger.snapshot(&mut totals)
        };
        ledger.state.note_skipped(files, bytes);
        ledger.state.skip_counts.note(reason, files);
        // The bool says whether the throttle let this tick through, and a skip
        // has nothing to do about either answer: the counters are credited
        // above, and the completion event carries the final tally whatever the
        // throttle ate.
        // allowed-discarded-outcome: whether this tick was throttled changes nothing here.
        try_emit_throttled(self, snapshot);
    }
}

impl Drop for SourceProgress {
    /// The source ended: every leaf of it (each holds this handle) has settled,
    /// so a file of unknown length in it that never started never will.
    fn drop(&mut self) {
        if let Some(source) = &self.source {
            self.ledger.source_ended(source);
        }
    }
}

/// One leaf file's slot in the operation's in-flight sum.
///
/// Held for the file's whole life, including across the per-file retries
/// `retry.rs` runs, and settled exactly once: by [`complete`](Self::complete)
/// when the bytes landed, or by `Drop` when they didn't.
pub(in crate::transfer) struct LeafProgress {
    source: Arc<SourceProgress>,
    /// The leaf's row in the transfer tree, settled with it. Its byte counter
    /// is the leaf's HIGH-WATER mark: the furthest this leaf has reported,
    /// which is exactly what it has contributed to the ledger's in-flight sum,
    /// and what the tree's view shows for the row.
    ///
    /// A file that hits a transport blip is run again from its first byte
    /// (`retry.rs`), so the raw per-chunk count legitimately drops to 0
    /// mid-leaf. The bar must not: dropping from 4 MiB back to 0 reads as data
    /// being lost, and the ETA estimator would take the reversal as negative
    /// throughput. Holding the high-water mark keeps the number monotonic AND
    /// keeps it honest at the end, because `complete` adds the leaf's exact size
    /// once, whatever the attempt count.
    row: TreeLeaf,
    /// The leaf's high-water mark on the WORK's terms, which is what it
    /// contributed to the ledger's `in_flight`: its bytes for a file of known
    /// length (then the same as `row`'s), how far through its compressed bytes
    /// for one of unknown length.
    work: AtomicU64,
    /// What a file of unknown length added to the ledger's estimate.
    estimate: LeafEstimate,
    /// Whether this leaf has already been taken out of the in-flight sum, so
    /// `Drop` after a `complete` doesn't withdraw a second time.
    settled: AtomicBool,
}

impl LeafProgress {
    /// Per-chunk progress: THIS leaf's running byte count (0 → leaf size), plus,
    /// for a file of unknown length, how far through its work it is
    /// ([`FileProgress`]). Throttled; returns `Break` to abort the write once the
    /// operation's work stops (a cancel, or a sibling's failure: `stop_work`),
    /// so the backend closes its own handle and deletes its own partial.
    pub(in crate::transfer) fn on_chunk(&self, progress: impl Into<FileProgress>) -> ControlFlow<()> {
        let progress = progress.into();
        let ledger = &self.source.ledger;
        if ledger.state.work_stopped() {
            return ControlFlow::Break(());
        }
        let snapshot = {
            let mut totals = ledger.totals.lock_ignore_poison();
            // Under the ledger's lock, so the sums and this leaf's shares of
            // them always agree. Only this leaf's own task writes the marks.
            totals.written_in_flight += raise(self.row.bytes(), progress.written);
            let work_done = match progress.estimate {
                Some(estimate) => {
                    totals
                        .estimates
                        .report(&self.estimate, estimate, self.source.source.as_deref());
                    estimate.done
                }
                None => progress.written,
            };
            totals.in_flight += raise(&self.work, work_done);
            ledger.snapshot(&mut totals)
        };
        // Whether the throttle let this tick through changes nothing: the
        // counters are credited above either way.
        try_emit_throttled(&self.source, snapshot);
        ControlFlow::Continue(())
    }

    /// The leaf LANDED: swap its in-flight share for its exact byte count and
    /// bump the operation-wide leaf counter.
    ///
    /// The swap happens under one lock so the total never dips between the two
    /// halves, and it can only ever raise the total: a leaf's high-water mark
    /// is bounded by the bytes it streamed.
    ///
    /// Emits UNTHROTTLED so the bumped `files_done` always reaches the frontend
    /// — chunked emits inside the file carry the pre-completion counter, so
    /// without this a single large leaf would never cross `N/N`.
    pub(in crate::transfer) fn complete(self, leaf_bytes: u64) {
        let ledger = &self.source.ledger;
        let snapshot = {
            let mut totals = ledger.totals.lock_ignore_poison();
            self.withdraw_shares(&mut totals, Some(leaf_bytes));
            totals.finished += leaf_bytes;
            ledger.files_done.fetch_add(1, Ordering::Relaxed);
            ledger.snapshot(&mut totals)
        };
        self.row.complete();
        *self.source.last_emit.lock_ignore_poison() = crate::rt::now();
        ledger.emit(self.source.file_name.clone(), snapshot);
    }

    /// Takes this leaf's contributions back out of the in-flight sums (and out
    /// of the estimate, `landed` saying whether and how many bytes it LANDED),
    /// exactly once: every call after the first does nothing, so the sums can't
    /// go negative when `Drop` runs behind a `complete`.
    ///
    /// ❗ Callers hold the ledger's lock. It isn't taken here because `complete`
    /// needs the withdrawal and the credit to land under ONE acquisition.
    fn withdraw_shares(&self, totals: &mut Totals, landed: Option<u64>) {
        if self.settled.swap(true, Ordering::Relaxed) {
            return;
        }
        totals.in_flight -= self.work.load(Ordering::Relaxed);
        totals.written_in_flight -= self.row.bytes().load(Ordering::Relaxed);
        totals.estimates.settle(&self.estimate, landed);
    }
}

/// Raises the high-water mark `mark` to `to`, answering by how much (`0` when
/// `to` isn't higher: a retried file starting over never moves a bar back).
fn raise(mark: &AtomicU64, to: u64) -> u64 {
    let previous = mark.load(Ordering::Relaxed);
    if to <= previous {
        return 0;
    }
    mark.store(to, Ordering::Relaxed);
    to - previous
}

impl Drop for LeafProgress {
    /// A leaf that never completed — a read failure, a transport give-up, a
    /// cancel between chunks — has to take its bytes back out: they aren't on
    /// the destination, and leaving them in the sum reports data that never
    /// landed. The reported total DOES fall here, which is the honest answer
    /// for a file that failed. Its row goes back to waiting as `row` drops.
    fn drop(&mut self) {
        if !self.settled.load(Ordering::Relaxed) {
            let mut totals = self.source.ledger.totals.lock_ignore_poison();
            self.withdraw_shares(&mut totals, None);
        }
    }
}

/// Throttle gate + paired emit. Returns `true` if it emitted, `false` if the
/// call was suppressed by the throttle.
///
/// Two callers racing on the gate can both succeed; over-emission is fine — the
/// throttle protects the *floor* event rate, not a strict ceiling. The gate's
/// Mutex is released before the emit; the emit orders itself
/// ([`LeafProgressLedger::emit`]).
fn try_emit_throttled(source: &SourceProgress, snapshot: Snapshot) -> bool {
    let mut last = source.last_emit.lock_ignore_poison();
    if crate::rt::since(*last) < source.ledger.progress_interval {
        return false;
    }
    *last = crate::rt::now();
    drop(last);
    source.ledger.emit(source.file_name.clone(), snapshot);
    true
}

/// A ledger wired to a collector, for an engine test that needs to watch the
/// bytes a copy reports as it runs.
///
/// It reads the emitted progress EVENTS, which is what the transfer dialog
/// reads, so a test asserting on it is asserting on the number the user sees.
/// That is also why the engine tests don't hand-roll the per-chunk closure any
/// more: the closure they used to pass was a copy of production's, so it could
/// agree with itself while disagreeing with the app.
#[cfg(test)]
pub(in crate::transfer) struct ObservedProgress {
    pub(in crate::transfer) source: Arc<SourceProgress>,
    /// The byte total the latest progress event carried. An `AtomicU64` rather
    /// than an accessor so the engine tests' existing waiters (`wait_for_bytes`,
    /// `park_holds_at`) read it the way they always have.
    pub(in crate::transfer) bytes: Arc<AtomicU64>,
    /// The leaf count the latest progress event carried.
    pub(in crate::transfer) files: Arc<AtomicUsize>,
    /// How many progress events the copy has emitted.
    pub(in crate::transfer) emits: Arc<AtomicUsize>,
}

/// Records what a progress event says and discards every other emit.
#[cfg(test)]
struct ByteWatchSink {
    bytes: Arc<AtomicU64>,
    files: Arc<AtomicUsize>,
    emits: Arc<AtomicUsize>,
}

#[cfg(test)]
#[allow(
    unused_variables,
    reason = "this sink exists to record ONE field of ONE event; every other emit is deliberately dropped"
)]
impl OperationEventSink for ByteWatchSink {
    fn emit_progress(&self, event: WriteProgressEvent) {
        self.bytes.store(event.bytes_done, Ordering::SeqCst);
        self.files.store(event.files_done, Ordering::SeqCst);
        self.emits.fetch_add(1, Ordering::SeqCst);
    }
    fn emit_complete(&self, event: crate::types::WriteCompleteEvent) {}
    fn emit_cancelled(&self, event: crate::types::WriteCancelledEvent) {}
    fn emit_error(&self, event: crate::types::WriteErrorEvent) {}
    fn emit_conflict(&self, event: crate::ArmedConflict) {}
    fn emit_conflict_resolved(&self, event: crate::types::WriteConflictResolvedEvent) {}
    fn emit_source_item_done(&self, event: crate::types::WriteSourceItemDoneEvent) {}
    fn emit_scan_progress(&self, event: crate::types::ScanProgressEvent) {}
    fn emit_scan_conflict(&self, conflict: crate::types::ConflictInfo) {}
    fn emit_dry_run_complete(&self, result: crate::types::DryRunResult) {}
    fn emit_settled(&self, event: crate::types::WriteSettledEvent) {}
}

#[cfg(test)]
impl ObservedProgress {
    pub(in crate::transfer) fn new(state: &Arc<WriteOperationState>, operation_id: &str) -> Arc<Self> {
        let bytes = Arc::new(AtomicU64::new(0));
        let files = Arc::new(AtomicUsize::new(0));
        let emits = Arc::new(AtomicUsize::new(0));
        let ledger = LeafProgressLedger::new(
            Arc::new(ByteWatchSink {
                bytes: Arc::clone(&bytes),
                files: Arc::clone(&files),
                emits: Arc::clone(&emits),
            }) as Arc<dyn OperationEventSink>,
            Arc::clone(state),
            operation_id.to_owned(),
            WriteOperationType::Copy,
            Arc::new(AtomicUsize::new(0)),
            1,
            u64::MAX,
            // No throttle: a test watching for one chunk must see it.
            Duration::ZERO,
        );
        Arc::new(Self {
            source: ledger.for_source(
                cmdr_fs::app_path!("/src/item"),
                Arc::new(Mutex::new(crate::rt::now() - Duration::from_secs(1))),
            ),
            bytes,
            files,
            emits,
        })
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
