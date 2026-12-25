//! Comparing a clash's two files: when the engine does it by itself, how the
//! comparison ends with its clash, and both engines' prompts end to end. A
//! `#[path]` child of `conflict_compare.rs`, so `super::` is `conflict_compare`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::OperationId;
use tokio::sync::oneshot;

use super::*;
use crate::conflict::{ApplyToAll, IncomingItem, resolve_conflict};
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::host::testing::pane_order_host;
use crate::state::ConflictResolutionResponse;
use crate::test_support::placeholder_conflict;
use crate::testing::{RegisteredOperation, TestOperations, app_path_of, app_paths_of};
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteConflictEvent, WriteOperationConfig};

const PATIENCE: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// When the engine compares by itself
// ---------------------------------------------------------------------------

const ON_DISK: SideFacts = SideFacts {
    plain_file: true,
    size: Some(370),
    on_own_disk: true,
    online_only: false,
};

#[test]
fn two_plain_files_of_one_size_on_local_disks_are_compared_unasked() {
    assert_eq!(compare_offer(ON_DISK, ON_DISK), CompareOffer::ByItself { size: 370 });
    let empty = SideFacts {
        size: Some(0),
        ..ON_DISK
    };
    assert_eq!(
        compare_offer(empty, empty),
        CompareOffer::ByItself { size: 0 },
        "two empty files are read, not assumed the same"
    );
}

/// Each reason not to read by itself, on either side: the window stays on offer.
#[test]
fn any_doubt_about_one_side_leaves_the_reading_to_the_person() {
    let doubts = [
        (
            "another size",
            SideFacts {
                size: Some(371),
                ..ON_DISK
            },
        ),
        ("an unknown size", SideFacts { size: None, ..ON_DISK }),
        (
            "a share, FUSE, a cloud mount, a phone, or a mount nobody can tell",
            SideFacts {
                on_own_disk: false,
                ..ON_DISK
            },
        ),
        (
            "a cloud stub",
            SideFacts {
                online_only: true,
                ..ON_DISK
            },
        ),
    ];
    for (why, side) in doubts {
        assert_eq!(compare_offer(side, ON_DISK), CompareOffer::Window, "source: {why}");
        assert_eq!(compare_offer(ON_DISK, side), CompareOffer::Window, "destination: {why}");
    }
    let unknown = SideFacts { size: None, ..ON_DISK };
    assert_eq!(
        compare_offer(unknown, unknown),
        CompareOffer::Window,
        "two unknowns aren't equal"
    );
}

#[test]
fn a_side_that_isnt_a_plain_file_offers_nothing() {
    let other = SideFacts {
        plain_file: false,
        ..ON_DISK
    };
    assert_eq!(compare_offer(other, ON_DISK), CompareOffer::Nothing);
    assert_eq!(compare_offer(ON_DISK, other), CompareOffer::Nothing);
}

/// Asked of the entry itself: a link to a file isn't one, and a named pipe would
/// block its reader forever.
#[cfg(unix)]
#[test]
fn a_link_a_folder_and_a_pipe_are_not_plain_files() {
    let dir = TestDir::new("compare_facts");
    let (file, link, pipe) = (dir.join("a.txt"), dir.join("link"), dir.join("pipe"));
    std::fs::write(&file, b"four").expect("a file");
    std::os::unix::fs::symlink(&file, &link).expect("a link");
    let name = std::ffi::CString::new(pipe.to_str().expect("a UTF-8 scratch path")).expect("no NUL");
    // SAFETY: `name` is a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);

    let (facts, _) = native_facts(&file, &file).expect("stats");
    assert!(facts.plain_file && facts.on_own_disk && !facts.online_only);
    assert_eq!(facts.size, Some(4));
    for path in [&link, &pipe, &dir.to_path_buf()] {
        let (_, facts) = native_facts(&file, path).expect("stats");
        assert!(!facts.plain_file, "{path:?}");
    }
    assert!(native_facts(&file, &dir.join("gone")).is_none());
}

/// Two sizes settle it, so the prompt doesn't wait for a mount lookup.
#[test]
fn files_of_two_sizes_are_not_asked_about_their_disk() {
    let dir = TestDir::new("compare_sizes_first");
    let (four, five) = (dir.join("four"), dir.join("five"));
    std::fs::write(&four, b"four").expect("a file");
    std::fs::write(&five, b"fives").expect("a file");

    let (ours, theirs) = native_facts(&four, &five).expect("stats");
    assert!(ours.plain_file && theirs.plain_file);
    assert!(!ours.on_own_disk && !theirs.on_own_disk, "never asked");
}

// ---------------------------------------------------------------------------
// A comparison lives and dies with its clash
// ---------------------------------------------------------------------------

async fn volume_with(name: &str, bytes: &[u8]) -> Arc<InMemoryVolume> {
    filled(InMemoryVolume::new(name), bytes).await
}

/// A volume whose reads take far longer than any test: a comparison on it is
/// still running when the test ends its clash.
async fn slow_volume(bytes: &[u8]) -> Arc<InMemoryVolume> {
    filled(
        InMemoryVolume::new("slow").with_read_chunk_delay(Duration::from_secs(60)),
        bytes,
    )
    .await
}

async fn filled(volume: InMemoryVolume, bytes: &[u8]) -> Arc<InMemoryVolume> {
    volume
        .create_file(app_path!("/a.txt"), bytes)
        .await
        .expect("a test file");
    Arc::new(volume)
}

/// Parks `op` on a clash between `/a.txt` on two volumes, the engine's to compare.
fn park(
    op: &RegisteredOperation,
    source: &Arc<InMemoryVolume>,
    destination: &Arc<InMemoryVolume>,
    size: u64,
) -> (ConflictId, oneshot::Receiver<ConflictResolutionResponse>) {
    let file = |volume: &Arc<InMemoryVolume>| ClashFile {
        volume: Arc::clone(volume) as Arc<dyn Volume>,
        path: app_path!("/a.txt").to_owned(),
    };
    let files = ClashFiles {
        source: file(source),
        destination: file(destination),
        size,
    };
    let (tx, rx) = oneshot::channel();
    let armed = op
        .state()
        .conflict_slot
        .arm_comparing(tx, Some(files), placeholder_conflict);
    assert!(armed.comparing, "the prompt says it's being compared");
    (armed.conflict_id, rx)
}

fn skip() -> ConflictResolutionResponse {
    ConflictResolutionResponse {
        resolution: ConflictResolution::Skip,
        apply_to_all: false,
    }
}

/// Waits for `count` verdicts, and hands them all out.
async fn verdicts(engine: &TestOperations, count: usize) -> Vec<WriteConflictComparedEvent> {
    wait_until_async(PATIENCE, "the comparison's verdict", || {
        engine.events().conflicts_compared.lock_ignore_poison().len() >= count
    })
    .await;
    engine.events().conflicts_compared.lock_ignore_poison().clone()
}

/// Waits until no comparison holds `volume` any more, so one that was stopped has
/// said everything it was ever going to.
async fn let_go(volume: &Arc<InMemoryVolume>) {
    wait_until_async(PATIENCE, "the comparison to end", || Arc::strong_count(volume) == 1).await;
}

fn assert_said_nothing(engine: &TestOperations) {
    assert_eq!(*engine.events().conflicts_compared.lock_ignore_poison(), []);
    assert_eq!(*engine.events().conflict_compare_progress.lock_ignore_poison(), []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comparison_says_once_what_it_found_naming_its_clash() {
    for (theirs, verdict) in [
        (&b"same bytes"[..], ConflictCompareVerdict::Same),
        (&b"SAME bytes"[..], ConflictCompareVerdict::Differs),
    ] {
        let engine = TestOperations::new();
        let op = engine.register("op-found");
        let (src, dst) = (
            volume_with("src", b"same bytes").await,
            volume_with("dst", theirs).await,
        );
        let (clash, _rx) = park(&op, &src, &dst, 10);

        assert!(start(op.state(), "op-found", clash));
        assert!(!start(op.state(), "op-found", clash), "one comparison at a time");

        let expected = WriteConflictComparedEvent {
            operation_id: "op-found".to_owned(),
            conflict_id: clash,
            verdict,
        };
        assert_eq!(verdicts(&engine, 1).await, [expected]);
        assert!(!engine.retry_conflict_compare(op.id(), clash), "{verdict:?} is final");
        assert!(
            op.state().conflict_slot.is_awaiting(),
            "the question is still the person's"
        );
        let_go(&src).await;
        assert_eq!(verdicts(&engine, 1).await.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_side_that_cant_be_read_is_named_and_can_be_tried_again() {
    let engine = TestOperations::new();
    let op = engine.register("op-retry");
    let src = volume_with("src", b"same bytes").await;
    let dst = Arc::new(InMemoryVolume::new("dst"));
    let (clash, _rx) = park(&op, &src, &dst, 10);

    assert!(start(op.state(), "op-retry", clash));
    assert_eq!(
        verdicts(&engine, 1).await[0].verdict,
        ConflictCompareVerdict::Unreadable {
            side: TransferRole::Destination
        }
    );

    dst.create_file(app_path!("/a.txt"), b"same bytes")
        .await
        .expect("it's back");
    assert!(engine.retry_conflict_compare(op.id(), clash));
    assert_eq!(verdicts(&engine, 2).await[1].verdict, ConflictCompareVerdict::Same);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn there_is_nothing_to_try_again_without_a_comparable_clash() {
    let engine = TestOperations::new();
    assert!(!engine.retry_conflict_compare(&OperationId::from_wire("nobody"), ConflictId(1)));

    let op = engine.register("op-nothing");
    assert!(!engine.retry_conflict_compare(op.id(), ConflictId(1)), "no clash");

    let (tx, _rx) = oneshot::channel();
    let plain = op.state().conflict_slot.arm(tx, placeholder_conflict);
    assert!(!plain.comparing);
    assert!(
        !engine.retry_conflict_compare(op.id(), plain.conflict_id),
        "not the engine's to compare"
    );
    assert_said_nothing(&engine);
}

/// What ends a clash's comparison, each while it's still reading.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whatever_ends_the_clash_stops_its_comparison_without_a_word() {
    type End = fn(&TestOperations, &RegisteredOperation, ConflictId);
    let ends: [(&str, End); 4] = [
        ("an answer", |engine, op, clash| {
            engine.resolve_write_conflict(op.id(), clash, ConflictResolution::Skip, false);
        }),
        ("a cancel", |engine, op, _| {
            engine.cancel_write_operation(op.id(), false)
        }),
        ("a rollback", |engine, op, _| {
            engine.cancel_write_operation(op.id(), true)
        }),
        ("a sibling's failure", |_, op, _| op.state().stop_work_after_failure()),
    ];
    for (what, end) in ends {
        let engine = TestOperations::new();
        let op = engine.register("op-ends");
        let (slow, dst) = (
            slow_volume(b"same bytes").await,
            volume_with("dst", b"same bytes").await,
        );
        let (clash, _rx) = park(&op, &slow, &dst, 10);
        assert!(start(op.state(), "op-ends", clash), "{what}");

        end(&engine, &op, clash);

        let_go(&dst).await;
        assert_said_nothing(&engine);
        assert!(!engine.retry_conflict_compare(op.id(), clash), "{what}");
    }
}

/// The verdict and the answer take one lock, so a verdict that comes second is
/// dropped there: whoever answered is done with the clash.
#[tokio::test]
async fn a_verdict_that_loses_the_race_to_the_answer_settles_nothing() {
    let engine = TestOperations::new();
    let op = engine.register("op-race");
    let volume = volume_with("both", b"same bytes").await;
    let slot = &op.state().conflict_slot;
    let (clash, _rx) = park(&op, &volume, &volume, 10);
    let (_files, stop) = slot.begin_compare(clash, &op.state().stop_work).expect("ready");

    let _ = slot.answer(clash, skip());

    assert!(stop.is_cancelled());
    assert!(!slot.settle_compare(clash, ConflictCompareVerdict::Same));

    // The other way round: the verdict settles, and the answer still lands.
    let (clash, rx) = park(&op, &volume, &volume, 10);
    let (_files, stop) = slot.begin_compare(clash, &op.state().stop_work).expect("ready");
    assert!(slot.settle_compare(clash, ConflictCompareVerdict::Same));
    assert!(
        !slot.settle_compare(clash, ConflictCompareVerdict::Same),
        "one verdict per comparison"
    );
    assert!(stop.is_cancelled(), "a settled comparison holds nothing open");
    let _ = slot.answer(clash, skip());
    assert_eq!(rx.await.expect("the answer").resolution, ConflictResolution::Skip);
}

/// The next clash re-arms the slot while the last one's comparison winds down: only
/// the one on screen is heard from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_clash_hears_only_its_own_verdict() {
    let engine = TestOperations::new();
    let op = engine.register("op-next");
    let (slow, dst) = (
        slow_volume(b"same bytes").await,
        volume_with("dst", b"same bytes").await,
    );
    let (first, _rx) = park(&op, &slow, &dst, 10);
    assert!(start(op.state(), "op-next", first));
    let _ = op.state().conflict_slot.answer(first, skip());

    let (src, other) = (volume_with("src", b"one").await, volume_with("other", b"two").await);
    let (second, _rx) = park(&op, &src, &other, 3);
    assert!(!start(op.state(), "op-next", first), "the first clash is over");
    assert!(start(op.state(), "op-next", second));

    let_go(&dst).await;
    let heard = verdicts(&engine, 1).await;
    assert_eq!(heard.len(), 1);
    assert_eq!(
        (heard[0].conflict_id, heard[0].verdict),
        (second, ConflictCompareVerdict::Differs)
    );
}

/// A pause stops the operation's own reading and writing. The person is still
/// looking at the question, so the comparison answers it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_operation_still_gets_its_verdict() {
    let engine = TestOperations::new();
    let op = engine.register("op-paused");
    let (src, dst) = (
        volume_with("src", b"same bytes").await,
        volume_with("dst", b"same bytes").await,
    );
    let (clash, _rx) = park(&op, &src, &dst, 10);
    op.state().pause_gate.pause();

    assert!(start(op.state(), "op-paused", clash));

    assert_eq!(verdicts(&engine, 1).await[0].verdict, ConflictCompareVerdict::Same);
}

/// A resolver dropped mid-wait leaves the slot armed with nobody listening.
#[tokio::test]
async fn a_clash_nobody_waits_on_any_more_is_not_compared() {
    let engine = TestOperations::new();
    let op = engine.register("op-dropped");
    let volume = volume_with("both", b"same bytes").await;
    let (clash, rx) = park(&op, &volume, &volume, 10);
    drop(rx);
    assert!(!start(op.state(), "op-dropped", clash));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn progress_is_throttled_and_counts_up_to_the_size() {
    let engine = TestOperations::new();
    let op = engine.register("op-progress");
    let bytes = vec![7u8; 2 * 1024 * 1024];
    let src = filled(
        InMemoryVolume::new("src").with_read_chunk_delay(Duration::from_millis(20)),
        &bytes,
    )
    .await;
    let dst = volume_with("dst", &bytes).await;
    let (clash, _rx) = park(&op, &src, &dst, bytes.len() as u64);

    let started = std::time::Instant::now();
    assert!(start(op.state(), "op-progress", clash));
    assert_eq!(verdicts(&engine, 1).await[0].verdict, ConflictCompareVerdict::Same);

    let ticks = engine.events().conflict_compare_progress.lock_ignore_poison().clone();
    assert!(!ticks.is_empty(), "a comparison this long says how far it has got");
    assert!(
        ticks.len() as u128 <= started.elapsed().as_millis() / PROGRESS_INTERVAL.as_millis(),
        "at most one per interval: {}",
        ticks.len()
    );
    assert!(ticks.is_sorted_by(|a, b| a.bytes_compared < b.bytes_compared));
    assert!(ticks.iter().all(|tick| tick.total_bytes == bytes.len() as u64
        && tick.bytes_compared <= tick.total_bytes
        && tick.conflict_id == clash
        && tick.operation_id == "op-progress"));
}

// ---------------------------------------------------------------------------
// The metadata of two files of equal bytes
// ---------------------------------------------------------------------------

/// A disk gone silent under the metadata read costs the prompt nothing but the claim.
#[tokio::test(start_paused = true)]
async fn metadata_that_never_answers_is_unknown_and_waited_for_briefly() {
    let started = tokio::time::Instant::now();
    let heard = tokio::time::timeout(
        METADATA_PATIENCE * 10,
        metadata_within_patience(std::future::pending(), &CancellationToken::new()),
    )
    .await;
    assert_eq!(heard, Ok(Some(MetadataComparison::Unknown)));
    assert_eq!(started.elapsed(), METADATA_PATIENCE);
}

#[tokio::test(start_paused = true)]
async fn a_clash_that_ends_while_the_metadata_is_read_is_told_nothing() {
    let stop = CancellationToken::new();
    stop.cancel();
    let heard = tokio::time::timeout(
        METADATA_PATIENCE * 10,
        metadata_within_patience(std::future::pending(), &stop),
    )
    .await;
    assert_eq!(heard, Ok(None));
}

#[test]
fn only_a_difference_somebody_found_changes_the_verdict() {
    for (found, verdict) in [
        (MetadataComparison::Same, ConflictCompareVerdict::Same),
        (MetadataComparison::Unknown, ConflictCompareVerdict::Same),
        (MetadataComparison::TagsDiffer, ConflictCompareVerdict::SameExceptTags),
        (
            MetadataComparison::OthersDiffer,
            ConflictCompareVerdict::SameExceptMetadata,
        ),
    ] {
        assert_eq!(same_bytes_verdict(found), verdict, "{found:?}");
    }
}

/// A volume that isn't a folder on this machine's disk can't say, so nothing is claimed,
/// though one side plainly carries an attribute the other lacks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sides_that_cant_report_their_metadata_read_as_the_same() {
    let engine = TestOperations::new();
    let op = engine.register("op-server");
    let (src, dst) = (
        volume_with("src", b"same bytes").await,
        volume_with("dst", b"same bytes").await,
    );
    src.write_xattr(app_path!("/a.txt"), "user.cmdr-test", b"one")
        .await
        .expect("an attribute");
    let (clash, _rx) = park(&op, &src, &dst, 10);

    assert!(start(op.state(), "op-server", clash));

    assert_eq!(verdicts(&engine, 1).await[0].verdict, ConflictCompareVerdict::Same);
}

// ---------------------------------------------------------------------------
// Both engines' prompts
// ---------------------------------------------------------------------------

/// A source and a destination folder on this disk, holding one name each.
struct TwoFolders {
    dir: TestDir,
}

impl TwoFolders {
    fn holding(source: &[u8], destination: &[u8]) -> Self {
        let dir = TestDir::new("compare_clash");
        for (folder, bytes) in [("src", source), ("dst", destination)] {
            std::fs::create_dir(dir.join(folder)).expect("a folder");
            std::fs::write(dir.join(folder).join("a.txt"), bytes).expect("a file");
        }
        Self { dir }
    }

    fn source(&self) -> PathBuf {
        self.dir.join("src").join("a.txt")
    }

    fn destination(&self) -> PathBuf {
        self.dir.join("dst").join("a.txt")
    }

    /// Runs the local engine's resolver over the clash, on a thread of its own as in
    /// production, and answers Skip once `ready`. The prompt it raised.
    fn local_prompt(&self, engine: &TestOperations, ready: impl Fn() -> bool) -> WriteConflictEvent {
        engine.register_local_root();
        let state = engine.new_state();
        let sink = Arc::new(CollectorEventSink::new());
        let (parked, events) = (Arc::clone(&state), Arc::clone(&sink));
        let (source, destination) = (self.source(), self.destination());
        let resolver = std::thread::spawn(move || {
            resolve_conflict(
                &source,
                &destination,
                IncomingItem::Leaf,
                &WriteOperationConfig::default(),
                &*events,
                "op-local",
                &parked,
                &mut ApplyToAll::default(),
            )
        });
        wait_until(PATIENCE, "the prompt", || {
            !sink.conflicts.lock_ignore_poison().is_empty()
        });
        let prompt = sink.conflicts.lock_ignore_poison()[0].clone();
        wait_until(PATIENCE, "the comparison", ready);
        let _ = state.conflict_slot.answer(prompt.conflict_id, skip());
        let resolved = resolver
            .join()
            .expect("the resolver returns")
            .expect("the clash resolves");
        assert!(matches!(resolved, crate::conflict::ClashOutcome::Leave(_)), "skipped");
        prompt
    }
}

fn has_verdict(engine: &TestOperations) -> bool {
    !engine.events().conflicts_compared.lock_ignore_poison().is_empty()
}

fn volumes_named(source: &str, destination: &str) -> Option<CompareVolumes> {
    Some(CompareVolumes {
        source: source.to_owned(),
        destination: destination.to_owned(),
    })
}

#[test]
fn a_local_clash_of_one_size_is_compared_while_the_resolver_waits() {
    for (theirs, verdict) in [
        (&b"same"[..], ConflictCompareVerdict::Same),
        (&b"SAME"[..], ConflictCompareVerdict::Differs),
    ] {
        let engine = TestOperations::new();
        let prompt = TwoFolders::holding(b"same", theirs).local_prompt(&engine, || has_verdict(&engine));

        assert!(prompt.comparing);
        assert_eq!(prompt.compare_volumes, volumes_named("root", "root"));
        let compared = engine.events().conflicts_compared.lock_ignore_poison().clone();
        assert_eq!(compared.len(), 1);
        assert_eq!(compared[0].operation_id, "op-local");
        assert_eq!(
            (compared[0].conflict_id, compared[0].verdict),
            (prompt.conflict_id, verdict)
        );
    }
}

/// An app's attribute, standing in for what Linux has no names for: `cmdr-fs`'s
/// `metadata/compared_tests.rs` holds macOS's.
#[cfg(unix)]
#[test]
fn a_local_clash_of_equal_bytes_says_when_the_metadata_differs() {
    for (name, verdict) in [
        ("user.cmdr-test", ConflictCompareVerdict::SameExceptMetadata),
        ("user.xdg.origin.url", ConflictCompareVerdict::Same),
    ] {
        let folders = TwoFolders::holding(b"same", b"same");
        if xattr::set(folders.source(), name, b"one").is_err() {
            return; // A scratch disk that keeps no attributes.
        }
        let engine = TestOperations::new();
        folders.local_prompt(&engine, || has_verdict(&engine));
        let compared = engine.events().conflicts_compared.lock_ignore_poison().clone();
        assert_eq!(compared.len(), 1);
        assert_eq!(compared[0].verdict, verdict, "{name}");
    }
}

/// Two files of different bytes are different, whatever they wear.
#[cfg(unix)]
#[test]
fn metadata_is_no_answer_to_different_bytes() {
    let folders = TwoFolders::holding(b"same", b"SAME");
    if xattr::set(folders.source(), "user.cmdr-test", b"one").is_err() {
        return;
    }
    let engine = TestOperations::new();
    folders.local_prompt(&engine, || has_verdict(&engine));
    assert_eq!(
        engine.events().conflicts_compared.lock_ignore_poison()[0].verdict,
        ConflictCompareVerdict::Differs
    );
}

#[test]
fn local_files_of_two_sizes_offer_the_window_only() {
    let engine = TestOperations::new();
    let prompt = TwoFolders::holding(b"short", b"longer").local_prompt(&engine, || true);
    assert!(!prompt.comparing);
    assert_eq!(prompt.compare_volumes, volumes_named("root", "root"));
    assert_said_nothing(&engine);
}

#[cfg(unix)]
#[test]
fn a_local_link_offers_nothing_even_to_the_same_bytes() {
    for linked in [TwoFolders::source, TwoFolders::destination] {
        let folders = TwoFolders::holding(b"same", b"same");
        let (link, target) = (linked(&folders), folders.dir.join("target.txt"));
        std::fs::rename(&link, &target).expect("the target");
        std::os::unix::fs::symlink(&target, &link).expect("the link");
        let engine = TestOperations::new();
        let prompt = folders.local_prompt(&engine, || true);
        assert!(!prompt.comparing);
        assert_eq!(prompt.compare_volumes, None);
        assert_said_nothing(&engine);
    }
}

/// Answers Skip from inside the emit, as a surface may.
struct AnsweringAtOnce {
    inner: CollectorEventSink,
    state: Arc<WriteOperationState>,
}

impl OperationEventSink for AnsweringAtOnce {
    fn emit_conflict(&self, event: crate::ArmedConflict) {
        let clash = event.conflict_id;
        self.inner.emit_conflict(event);
        let _ = self.state.conflict_slot.answer(clash, skip());
    }
    fn emit_settled(&self, e: crate::types::WriteSettledEvent) {
        self.inner.emit_settled(e);
    }
    fn emit_conflict_resolved(&self, e: crate::types::WriteConflictResolvedEvent) {
        self.inner.emit_conflict_resolved(e);
    }
    fn emit_progress(&self, e: crate::types::WriteProgressEvent) {
        self.inner.emit_progress(e);
    }
    fn emit_complete(&self, e: crate::types::WriteCompleteEvent) {
        self.inner.emit_complete(e);
    }
    fn emit_cancelled(&self, e: crate::types::WriteCancelledEvent) {
        self.inner.emit_cancelled(e);
    }
    fn emit_error(&self, e: crate::types::WriteErrorEvent) {
        self.inner.emit_error(e);
    }
    fn emit_source_item_done(&self, _e: crate::types::WriteSourceItemDoneEvent) {}
    fn emit_scan_progress(&self, _e: crate::types::ScanProgressEvent) {}
    fn emit_scan_conflict(&self, _c: crate::types::ConflictInfo) {}
    fn emit_dry_run_complete(&self, _r: crate::types::DryRunResult) {}
}

/// Copies `/…/a.txt` between two volumes registered as `src` and `dst` through the
/// volume engine, answering Skip at once or, with `wait`, after the verdict. The
/// prompt it raised.
async fn volume_prompt(
    engine: &TestOperations,
    (source, from): (Arc<dyn Volume>, &Path),
    (destination, into): (Arc<dyn Volume>, &Path),
    wait: bool,
) -> WriteConflictEvent {
    engine.volumes().register("src", Arc::clone(&source));
    engine.volumes().register("dst", Arc::clone(&destination));
    let state = Arc::new(
        engine
            .new_operation_state(Duration::ZERO)
            .with_journal_volumes("src".to_owned(), "dst".to_owned()),
    );
    let collector = Arc::new(CollectorEventSink::new());
    let at_once = Arc::new(AnsweringAtOnce {
        inner: CollectorEventSink::new(),
        state: Arc::clone(&state),
    });
    let events: Arc<dyn OperationEventSink> = if wait { collector.clone() } else { at_once.clone() };
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };
    let sources = app_paths_of([from]);
    let into = app_path_of(into);
    let copy = crate::copy_volumes_with_progress(
        events,
        "op-volumes",
        &state,
        source,
        &sources,
        destination,
        &into,
        &config,
    );
    let answer = async {
        if wait {
            let heard = verdicts(engine, 1).await;
            let _ = state.conflict_slot.answer(heard[0].conflict_id, skip());
        }
    };
    let (copied, ()) = tokio::join!(copy, answer);
    copied.expect("the copy completes");
    let prompts = if wait {
        &collector.conflicts
    } else {
        &at_once.inner.conflicts
    };
    let prompts = prompts.lock_ignore_poison();
    assert_eq!(prompts.len(), 1);
    prompts[0].clone()
}

fn on_disk(root: &Path) -> Arc<dyn Volume> {
    crate::local_disk::folder_volume("Folder", root, pane_order_host())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_engine_clash_between_two_local_disks_is_compared_too() {
    let folders = TwoFolders::holding(b"same", b"same");
    let engine = TestOperations::new();
    let prompt = volume_prompt(
        &engine,
        (on_disk(&folders.dir.join("src")), &folders.source()),
        (on_disk(&folders.dir.join("dst")), &folders.dir.join("dst")),
        true,
    )
    .await;

    assert!(prompt.comparing);
    assert_eq!(prompt.compare_volumes, volumes_named("src", "dst"));
    let compared = verdicts(&engine, 1).await;
    assert_eq!(compared.len(), 1);
    assert_eq!(compared[0].verdict, ConflictCompareVerdict::Same);
}

/// A surface answering inside the emit is done before the comparison would start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clash_answered_inside_the_emit_is_never_compared() {
    let folders = TwoFolders::holding(b"same", b"same");
    let engine = TestOperations::new();
    let prompt = volume_prompt(
        &engine,
        (on_disk(&folders.dir.join("src")), &folders.source()),
        (on_disk(&folders.dir.join("dst")), &folders.dir.join("dst")),
        false,
    )
    .await;

    assert!(prompt.comparing, "it was about to");
    assert_said_nothing(&engine);
}

/// A server or a phone: the window reads it when the person asks, the engine never
/// by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clash_on_a_volume_with_no_local_disk_behind_it_offers_the_window_only() {
    let folders = TwoFolders::holding(b"same", b"same");
    let server = volume_with("server", b"same").await;
    let engine = TestOperations::new();
    let prompt = volume_prompt(
        &engine,
        (on_disk(&folders.dir.join("src")), &folders.source()),
        (server, Path::new("/")),
        false,
    )
    .await;

    assert!(!prompt.comparing);
    assert_eq!(prompt.compare_volumes, volumes_named("src", "dst"));
    assert_said_nothing(&engine);
}

/// The browser demo's host, which opens no compare window.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_with_no_local_disk_offers_nothing() {
    let (source, destination) = (volume_with("a", b"same").await, volume_with("b", b"same").await);
    let engine = TestOperations::new();
    engine.volumes().without_local_disk();
    destination
        .create_directory(app_path!("/into"))
        .await
        .expect("a folder");
    destination
        .create_file(app_path!("/into/a.txt"), b"same")
        .await
        .expect("a file");
    let prompt = volume_prompt(
        &engine,
        (source, Path::new("/a.txt")),
        (destination, Path::new("/into")),
        false,
    )
    .await;

    assert!(!prompt.comparing);
    assert_eq!(prompt.compare_volumes, None);
}
