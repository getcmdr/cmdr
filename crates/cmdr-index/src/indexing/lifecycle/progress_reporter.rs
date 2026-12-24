//! `ScanProgressReporter`: the 500 ms progress + mid-scan partial-aggregation
//! tick loop, shared by EVERY scan path (local guarded-walker fresh/reconcile, SMB/MTP
//! trait fresh/reconcile).
//!
//! Each scan path spawns one of these alongside its scan thread so the
//! coordinator reads as "dispatch scanner → await completion → spawn live loop"
//! without an inlined polling loop. Each 500 ms tick emits an
//! `index-scan-progress` event and, on every `PARTIAL_AGG_TICK_INTERVAL`-th tick
//! (and only while the writer isn't backed up), asks the writer to compute a
//! bounded subset of partial directory sizes so visible listings show growing
//! numbers during the scan. The partial-aggregation `source` is chosen by the
//! caller per scan kind (`Maps` for a fresh scan whose accumulator maps are
//! populated, `Sql` for a reconcile rescan where they're empty). The
//! send-decision and hot-path math live in [`super::partial_agg`]; this is the
//! dumb caller. The loop ends when the completion handler sets `scan_done`, so
//! partial passes are structurally scoped to the full-scan window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cmdr_fs::volume::VolumeId;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::partial_agg;
use super::scan_pulse::{PulseSample, PulseWalk, ScanPulse};
use crate::indexing::events::{EventSink, IndexEvent};
use crate::indexing::paths::routing;
use crate::indexing::scanner::ScanProgress;
use crate::indexing::writer::{AggSource, IndexWriter, WriteMessage};

/// Drives the periodic scan-progress events and mid-scan partial aggregation for
/// one full scan, on any scan path. Construct with [`ScanProgressReporter::new`],
/// then [`spawn`](ScanProgressReporter::spawn) the background loop.
///
/// The handles are kept by value (cloned in by the caller) so the spawned loop is
/// fully self-contained. The genuinely pure decision logic lives — and is
/// unit-tested — in `partial_agg`.
pub(crate) struct ScanProgressReporter {
    /// The scan's live progress counters, snapshotted each tick.
    progress: Arc<ScanProgress>,
    /// Writer handle: the queue-depth gate plus the `ComputePartialAggregates` sink.
    writer: IndexWriter,
    /// Where scan progress goes (and, indirectly, the partial-aggregation
    /// directory refresh the writer fires).
    events: Arc<dyn EventSink>,
    /// The scanned volume's id: rides every event payload and filters hot paths.
    volume_id: VolumeId,
    /// Which source mid-scan partial aggregation computes from, chosen by the
    /// caller per scan kind: `Maps` for a fresh scan (accumulator maps populated
    /// by `InsertEntriesV2`), `Sql` for a reconcile rescan (maps empty, recompute
    /// from committed rows).
    partial_agg_source: AggSource,
    /// Where the phase machine hears about folders the user opened, when one is
    /// running. This tick is the ONLY legal home for that poll: `open_listings`
    /// allocates and its contract says "asked on the scan-progress reporter's 500 ms
    /// tick, ❌ not from anything faster", and frontier-root boundaries are far
    /// faster than that — many finish in milliseconds.
    visits: Option<Arc<super::phases::VisitLog>>,
    /// The once-a-minute log line, for a whole-volume local walk only: the other
    /// paths don't feed `ScanProgress::walk`, so their line would name nothing.
    pulse: Option<ScanPulse>,
    /// The volume's stop signal, for a scan: its walk only NOTICES a stop, and until it does
    /// a tick would put back the live row the stop just cleared. `None` for the phase
    /// machine, whose own stop ends the loop.
    stopped: Option<CancellationToken>,
    /// Tick counter; gates partial-aggregation passes via `partial_agg`.
    tick: u64,
}

impl ScanProgressReporter {
    /// Create a reporter for a scan of `volume_id`. The writer handle and sink are
    /// cloned in by the caller so the spawned loop owns everything it needs.
    /// `partial_agg_source` picks the mid-scan partial-aggregation source by scan
    /// kind (`Maps` fresh / `Sql` reconcile).
    pub(crate) fn new(
        progress: Arc<ScanProgress>,
        writer: IndexWriter,
        events: Arc<dyn EventSink>,
        volume_id: VolumeId,
        partial_agg_source: AggSource,
    ) -> Self {
        Self {
            progress,
            writer,
            events,
            volume_id,
            partial_agg_source,
            visits: None,
            pulse: None,
            stopped: None,
            tick: 0,
        }
    }

    /// Also poll where the user is looking, for the phase machine's queue.
    pub(crate) fn noting_visits(mut self, visits: Arc<super::phases::VisitLog>) -> Self {
        self.visits = Some(visits);
        self
    }

    /// Also log a [`scan_pulse`](super::scan_pulse) line every minute.
    pub(crate) fn logging_pulse(mut self, walk: PulseWalk) -> Self {
        self.pulse = Some(ScanPulse::new(walk, Instant::now()));
        self
    }

    /// Also end with the volume, ahead of the walk that is still noticing the stop.
    pub(crate) fn ending_with(mut self, stopped: CancellationToken) -> Self {
        self.stopped = Some(stopped);
        self
    }

    /// Do one tick's work: report progress, then (on an interval tick with a
    /// shallow writer queue) fire a partial-aggregation pass. The gating and
    /// hot-path collection live in the tested `partial_agg` helpers; this body
    /// just snapshots and sends.
    fn tick(&mut self) {
        let snap = self.progress.snapshot();
        let progress = &self.progress;
        if let Some(line) = self
            .pulse
            .as_mut()
            .and_then(|pulse| pulse.observe(Instant::now(), || PulseSample::of(progress)))
        {
            line.log(&self.volume_id);
        }
        self.events.emit(IndexEvent::ScanProgress {
            volume_id: self.volume_id.clone(),
            entries_scanned: snap.entries_scanned,
            dirs_found: snap.dirs_found,
            bytes_scanned: snap.bytes_scanned,
        });

        // Mid-scan partial aggregation: on the interval-th tick (and only when the
        // writer isn't backed up), ask the writer to compute and write a bounded
        // subset of partial dir sizes so visible listings show growing numbers
        // during the scan. The whole block sits behind the gate so skipped ticks
        // do zero extra work — which also makes disabling the feature a single
        // call-site toggle.
        self.tick += 1;
        // One ask serves both consumers, and the tick rate IS the seam's contract.
        let aggregating = partial_agg::should_send_partial_agg(self.tick, self.writer.queue_depth());
        let listings = if aggregating || self.visits.is_some() {
            // Take the cheap, owned listing snapshot first and let its read lock
            // drop before any path work; don't hold a cross-subsystem lock through
            // normalization.
            crate::indexing::host::policy::current().open_listings()
        } else {
            Vec::new()
        };
        if let Some(visits) = self.visits.as_ref() {
            visits.note(&listings, &self.volume_id);
        }
        if aggregating {
            let hot_paths = partial_agg::collect_hot_paths(&listings, &self.volume_id);
            // Map the firmlink-normalized absolute hot paths into the volume's
            // index-relative space so the writer's `resolve_path_under(ROOT_ID, ..)`
            // resolves them: a pass-through for the local `root` (its index is
            // rooted at `/`), a mount-relative strip for SMB, and a scheme strip
            // for MTP. Reuses `routing::index_read_path` — the SAME transform
            // enrichment and the dir-stats queries use (single-source), so a
            // network hot path resolves identically here and on the read side. A
            // path that doesn't map (unknown volume, outside the mount) is dropped,
            // exactly like an unindexed listing.
            let hot_paths: Vec<String> = hot_paths
                .iter()
                .filter_map(|abs| routing::index_read_path(&self.volume_id, abs))
                .collect();
            match self.writer.try_send(WriteMessage::ComputePartialAggregates {
                hot_paths,
                source: self.partial_agg_source,
            }) {
                Ok(true) => {}
                Ok(false) => log::debug!("Partial aggregation pass dropped: writer channel full"),
                Err(e) => log::debug!("Partial aggregation send failed (writer gone): {e}"),
            }
        }
    }

    /// Spawn the 500 ms reporter loop. It ticks until `scan_done` is set by the
    /// scan-completion handler (or the task is aborted at shutdown). Uses
    /// the host runtime seam (which resolves a handle rather than
    /// inheriting one) because a scan can start from the synchronous
    /// Tauri `setup()` hook where no Tokio runtime context exists.
    pub(crate) fn spawn(mut self, scan_done: Arc<AtomicBool>) -> JoinHandle<()> {
        let period = tick_period();
        crate::indexing::host::runtime::spawn(async move {
            loop {
                tokio::time::sleep(period).await;
                let stopped = self.stopped.as_ref().is_some_and(CancellationToken::is_cancelled);
                if stopped || scan_done.load(Ordering::Relaxed) {
                    break;
                }
                self.tick();
            }
        })
    }
}

/// How often a reporter ticks. The `open_listings` contract is pinned to this
/// rate, so ❌ don't shorten it for production.
const TICK_PERIOD: Duration = Duration::from_millis(500);

fn tick_period() -> Duration {
    #[cfg(test)]
    {
        use cmdr_fs::ignore_poison::IgnorePoison;
        if let Some(period) = *tick_override::PERIOD.lock_ignore_poison() {
            return period;
        }
    }
    TICK_PERIOD
}

/// A faster tick for a test that waits ON ticks, so it pays tens of milliseconds
/// per tick where the real rate costs half a second each.
///
/// Process-global, so take it only while holding the handle test lock (every
/// `Drive` fixture does), and only to wait for a tick sooner: ❌ never to assert a
/// tick RATE, which is production's to set.
#[cfg(test)]
pub(crate) mod tick_override {
    use std::time::Duration;

    pub(super) static PERIOD: std::sync::Mutex<Option<Duration>> = std::sync::Mutex::new(None);

    /// Every reporter spawned while the guard lives ticks every `period`.
    pub(crate) fn tick_every(period: Duration) -> Guard {
        use cmdr_fs::ignore_poison::IgnorePoison;
        *PERIOD.lock_ignore_poison() = Some(period);
        Guard
    }

    pub(crate) struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            use cmdr_fs::ignore_poison::IgnorePoison;
            *PERIOD.lock_ignore_poison() = None;
        }
    }
}
