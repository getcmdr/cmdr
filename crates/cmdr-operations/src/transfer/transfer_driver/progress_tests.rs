//! The leaf ledger's own cells: what the bars do across leaves, retries, and
//! settles (`progress.rs`).

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{RegisteredOperation, TestOperations};

/// The bytes the FE was told about, in order.
fn totals(sink: &CollectorEventSink) -> Vec<u64> {
    sink.progress
        .lock_ignore_poison()
        .iter()
        .map(|e| e.bytes_done)
        .collect()
}

fn source_progress(guard: &RegisteredOperation, sink: &Arc<CollectorEventSink>, seed: u64) -> Arc<SourceProgress> {
    let ledger = LeafProgressLedger::new(
        Arc::clone(sink) as Arc<dyn OperationEventSink>,
        Arc::clone(guard.state()),
        guard.id().to_string().to_owned(),
        WriteOperationType::Copy,
        Arc::new(AtomicUsize::new(0)),
        10,
        1_000_000,
        // No throttle: every call must be observable.
        Duration::ZERO,
    );
    ledger.reseed_finished(seed);
    ledger.for_source(
        cmdr_fs::app_path!("/src/item"),
        Arc::new(Mutex::new(crate::rt::now() - Duration::from_secs(1))),
    )
}

/// A file that is run again after a transport blip restarts at byte zero
/// (`retry.rs`), so the leaf's own counter goes backwards. What the user sees
/// must not: the Size bar dropping from 4 MiB back to 0 and climbing again
/// reads as data being lost, and the ETA estimator would take the reversal as
/// negative throughput.
#[test]
fn a_retried_leaf_never_walks_the_size_bar_backwards() {
    let engine = TestOperations::new();
    let guard = engine.register("leaf-retry-progress");
    let sink = Arc::new(CollectorEventSink::new());
    let progress = source_progress(&guard, &sink, 1_000);

    let leaf = progress.begin_leaf(None);
    // First attempt gets a third of the way in, then the blip.
    let _ = leaf.on_chunk(2_000);
    let _ = leaf.on_chunk(4_000);
    // The retry starts over from zero.
    let _ = leaf.on_chunk(1_000);
    let _ = leaf.on_chunk(4_000);
    let _ = leaf.on_chunk(6_000);
    leaf.complete(6_000);

    let seen = totals(&sink);
    assert!(
        seen.windows(2).all(|w| w[1] >= w[0]),
        "the reported byte total must never go backwards across a retry: {seen:?}"
    );
    assert_eq!(
        *seen.last().expect("the leaf milestone emits"),
        7_000,
        "the finished leaf must be counted exactly once: base 1000 + 6000 bytes"
    );
}

/// A DIRECTORY source streams many leaves at once through the
/// operation-wide `volume/merge_ctx.rs::FileWindow`, all reporting into this
/// accounting. A single shared high-water slot could not hold that: the big
/// leaf's mark was what the bar showed, and the next small leaf to finish
/// wiped it, dropping the reported total by everything the big one had
/// streamed.
#[test]
fn a_small_leaf_finishing_does_not_wipe_a_big_leaf_still_in_flight() {
    let engine = TestOperations::new();
    let guard = engine.register("leaf-interleaved-progress");
    let sink = Arc::new(CollectorEventSink::new());
    let progress = source_progress(&guard, &sink, 0);

    // A big leaf climbs while a small one runs alongside it.
    let big = progress.begin_leaf(None);
    let small = progress.begin_leaf(None);
    let _ = big.on_chunk(200_000);
    let _ = small.on_chunk(1_000);
    // The small one lands first. The big one is still streaming.
    small.complete(1_000);
    let _ = big.on_chunk(210_000);

    let seen = totals(&sink);
    assert!(
        seen.windows(2).all(|w| w[1] >= w[0]),
        "a leaf completing must not drop the total while another is still in flight: {seen:?}"
    );
    assert_eq!(
        *seen.last().expect("the in-flight chunk emits"),
        211_000,
        "the finished leaf's 1,000 bytes plus the in-flight leaf's 210,000"
    );
}

/// Several leaves in flight add up, rather than the largest one standing in
/// for all of them. The old single-slot accounting reported `max`, so a
/// subtree streaming ten files at once showed roughly a tenth of its real
/// progress between completions.
#[test]
fn leaves_in_flight_sum_instead_of_reporting_the_largest() {
    let engine = TestOperations::new();
    let guard = engine.register("leaf-in-flight-sum");
    let sink = Arc::new(CollectorEventSink::new());
    let progress = source_progress(&guard, &sink, 0);

    let first = progress.begin_leaf(None);
    let second = progress.begin_leaf(None);
    let third = progress.begin_leaf(None);
    let _ = first.on_chunk(5_000);
    let _ = second.on_chunk(3_000);
    let _ = third.on_chunk(2_000);

    assert_eq!(
        totals(&sink).last().copied(),
        Some(10_000),
        "three leaves at 5,000 + 3,000 + 2,000 are 10,000 bytes of progress, not 5,000"
    );
}

/// A leaf that never landed — a read failure, a give-up, a cancel between
/// chunks — takes its bytes back out. They aren't on the destination, and
/// leaving them in would report data that never arrived, which is the one
/// direction this accounting must never lie in.
#[test]
fn a_leaf_that_never_landed_withdraws_its_bytes() {
    let engine = TestOperations::new();
    let guard = engine.register("leaf-failed-withdraws");
    let sink = Arc::new(CollectorEventSink::new());
    let progress = source_progress(&guard, &sink, 0);

    let landed = progress.begin_leaf(None);
    let _ = landed.on_chunk(4_000);
    landed.complete(4_000);

    {
        let doomed = progress.begin_leaf(None);
        let _ = doomed.on_chunk(7_000);
        assert_eq!(
            totals(&sink).last().copied(),
            Some(11_000),
            "while it is streaming, its bytes count"
        );
    }

    let survivor = progress.begin_leaf(None);
    let _ = survivor.on_chunk(500);
    assert_eq!(
        totals(&sink).last().copied(),
        Some(4_500),
        "the failed leaf's 7,000 bytes are gone again: only the landed 4,000 plus the new leaf's 500"
    );
}

/// And a leaf's `Drop` after a `complete` must not withdraw a second time,
/// which would silently erase bytes that really did land.
#[test]
fn a_completed_leaf_is_not_withdrawn_again_when_it_drops() {
    let engine = TestOperations::new();
    let guard = engine.register("leaf-complete-then-drop");
    let sink = Arc::new(CollectorEventSink::new());
    let progress = source_progress(&guard, &sink, 0);

    {
        let leaf = progress.begin_leaf(None);
        let _ = leaf.on_chunk(9_000);
        leaf.complete(9_000);
    }

    let next = progress.begin_leaf(None);
    let _ = next.on_chunk(100);
    assert_eq!(
        totals(&sink).last().copied(),
        Some(9_100),
        "the completed leaf's bytes stay counted after its handle drops"
    );
}

/// A skipped leaf is done: both bars count it, and its bytes stay out of the
/// rate.
#[test]
fn a_skipped_leaf_credits_both_bars() {
    let engine = TestOperations::new();
    let guard = engine.register("leaf-skipped-credits");
    let sink = Arc::new(CollectorEventSink::new());
    let progress = source_progress(&guard, &sink, 0);

    progress.skip_leaf(2_500, None, NotLanded::ALREADY_THERE);

    assert_eq!(
        totals(&sink).last().copied(),
        Some(2_500),
        "a declined child still moves the Size bar to its total"
    );
    assert_eq!(
        sink.progress
            .lock_ignore_poison()
            .last()
            .expect("the skip emits")
            .files_done,
        1,
        "and the File bar, or a merge that declines everything reaches neither total"
    );
}

/// A file of unknown length beside one of known length: the bar runs on the
/// work (the known file's bytes, then the other's compressed bytes), the bytes
/// written ride beside it, and a serial driver's reseed with its own tally of
/// bytes written leaves the bar where it was.
#[test]
fn a_file_of_unknown_length_fills_the_bar_on_its_work_and_reports_its_bytes_beside_it() {
    use super::super::estimate::FileEstimate;
    use crate::types::SizeEstimate;

    let engine = TestOperations::new();
    let guard = engine.register("leaf-unknown-length");
    let sink = Arc::new(CollectorEventSink::new());
    let ledger = LeafProgressLedger::new(
        Arc::clone(&sink) as Arc<dyn OperationEventSink>,
        Arc::clone(guard.state()),
        guard.id().to_string(),
        WriteOperationType::Copy,
        Arc::new(AtomicUsize::new(0)),
        2,
        1_000,
        Duration::ZERO,
    );
    ledger.expect_unknown_length_files([(cmdr_fs::app_path!("/src/item").to_owned(), 1)]);
    let progress = ledger.for_source(
        cmdr_fs::app_path!("/src/item"),
        Arc::new(Mutex::new(crate::rt::now() - Duration::from_secs(1))),
    );
    let last = || sink.progress.lock_ignore_poison().last().cloned().expect("an event");

    progress.begin_leaf(None).complete(1_000);
    let event = last();
    assert_eq!((event.bytes_done, event.bytes_total), (1_000, 1_000));
    assert_eq!(
        event.size_estimate,
        Some(SizeEstimate {
            bytes_written: 1_000,
            bytes_total: None,
            exact: false,
        }),
        "one file's size is still unknown, and it hasn't started"
    );

    let gz = progress.begin_leaf(None);
    let _ = gz.on_chunk(FileProgress {
        written: 500,
        estimate: Some(FileEstimate {
            done: 50,
            total: 100,
            size: Some(1_000),
        }),
    });
    let event = last();
    assert_eq!((event.bytes_done, event.bytes_total), (1_050, 1_100));
    assert_eq!(
        event.size_estimate,
        Some(SizeEstimate {
            bytes_written: 1_500,
            bytes_total: Some(2_000),
            exact: false,
        })
    );

    gz.complete(990);
    let event = last();
    assert_eq!((event.bytes_done, event.bytes_total), (1_100, 1_100), "full");
    assert_eq!(
        event.size_estimate,
        Some(SizeEstimate {
            bytes_written: 1_990,
            bytes_total: Some(1_990),
            exact: true,
        })
    );

    // The serial driver hands down its own tally, which is bytes written.
    ledger.reseed_finished(1_990);
    let snapshot = ledger.current();
    ledger.emit(None, snapshot);
    assert_eq!(last().bytes_done, 1_100, "a reseed keeps the bar on the work's terms");
}
