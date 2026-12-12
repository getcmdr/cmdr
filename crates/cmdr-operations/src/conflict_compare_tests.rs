//! Comparing a clash's two files: on request (`Operations::compare_conflict`)
//! and as skip identical, in both engines. A `#[path]` child of
//! `conflict_compare.rs`, so `super::` is `conflict_compare`.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use tokio::sync::oneshot;

use super::*;
use crate::conflict::{ApplyToAll, IncomingItem, resolve_conflict};
use crate::event_sinks::{CollectorEventSink, OperationEventSink, SinkDecorator};
use crate::state::{ConflictResolutionResponse, WriteOperationState};
use crate::test_support::placeholder_conflict;
use crate::testing::{TestOperations, app_paths_of};
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteConflictEvent, WriteOperationConfig};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A volume holding `files`, with every folder above them made: an
/// in-memory folder nobody made lists empty, which hides a clash.
async fn volume_with(name: &str, files: &[(&str, &[u8])]) -> Arc<InMemoryVolume> {
    let volume = Arc::new(InMemoryVolume::new(name));
    for (path, bytes) in files {
        let mut folder = String::new();
        let parents: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        for part in &parents[..parents.len() - 1] {
            folder.push('/');
            folder.push_str(part);
            let _ = volume
                .create_directory(&AppPathBuf::from_text(&folder).expect("a test path"))
                .await;
        }
        volume
            .create_file(&AppPathBuf::from_text(path).expect("a test path"), bytes)
            .await
            .expect("a test file");
    }
    volume
}

fn file(volume: &Arc<InMemoryVolume>, path: &str, size: usize) -> ClashFile {
    ClashFile {
        volume: Arc::clone(volume) as Arc<dyn Volume>,
        path: AppPathBuf::from_text(path).expect("a test path"),
        size: Some(size as u64),
    }
}

/// An operation registered on `engine` and parked on a clash between
/// `source` and `destination`, armed comparable. The clash's id.
fn park_comparable(
    op: &crate::testing::RegisteredOperation,
    source: ClashFile,
    destination: ClashFile,
) -> (ConflictId, oneshot::Receiver<ConflictResolutionResponse>) {
    let (tx, rx) = oneshot::channel();
    let armed =
        op.state()
            .conflict_slot
            .arm_with(tx, Some(ClashReadSides { source, destination }), placeholder_conflict);
    assert!(armed.comparable, "the prompt says it can be compared");
    (armed.conflict_id, rx)
}

async fn verdict_of(events: &CollectorEventSink) -> ConflictCompareVerdict {
    cmdr_fs::testing::wait_until_async(Duration::from_secs(10), "the comparison's verdict", || {
        !events.compared.lock_ignore_poison().is_empty()
    })
    .await;
    let compared = events.compared.lock_ignore_poison();
    assert_eq!(compared.len(), 1, "one verdict per comparison");
    compared[0].verdict
}

fn answer(resolution: ConflictResolution, skip_identical_from_now: bool) -> ConflictResolutionResponse {
    ConflictResolutionResponse {
        resolution,
        apply_to_all: false,
        skip_identical_from_now,
    }
}

/// Answers every prompt with one response, from inside the emit, as a surface
/// may (the slot is armed before the prompt goes out).
struct Answering {
    inner: CollectorEventSink,
    state: Arc<WriteOperationState>,
    response: ConflictResolutionResponse,
}

impl Answering {
    fn new(state: &Arc<WriteOperationState>, response: ConflictResolutionResponse) -> Arc<Self> {
        Arc::new(Self {
            inner: CollectorEventSink::new(),
            state: Arc::clone(state),
            response,
        })
    }

    fn prompts(&self) -> Vec<WriteConflictEvent> {
        self.inner.conflicts.lock_ignore_poison().clone()
    }

    fn skipped_identical(&self) -> usize {
        let complete = self.inner.complete.lock_ignore_poison();
        assert_eq!(complete.len(), 1, "the operation completed");
        complete[0].files_skipped_identical
    }
}

impl SinkDecorator for Answering {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.inner
    }
    fn emit_conflict(&self, event: crate::ArmedConflict) {
        let clash = event.conflict_id;
        self.inner.emit_conflict(event);
        let _ = self.state.conflict_slot.answer(clash, self.response.clone());
    }
}

async fn read(volume: &Arc<InMemoryVolume>, path: &str) -> Option<Vec<u8>> {
    let mut stream = volume
        .open_read_stream(&AppPathBuf::from_text(path).expect("a test path"))
        .await
        .ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.expect("a chunk"));
    }
    Some(bytes)
}

fn volume_config(skip_identical: bool) -> VolumeCopyConfig {
    VolumeCopyConfig {
        progress_interval_ms: 0,
        skip_identical,
        ..VolumeCopyConfig::default()
    }
}

// ---------------------------------------------------------------------------
// A requested comparison
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn comparing_a_pending_clash_says_same_and_keeps_the_verdict_with_it() {
    let engine = TestOperations::new();
    let op = engine.register("op-compare-same");
    let src = volume_with("src", &[("/a.txt", b"same bytes")]).await;
    let dst = volume_with("dst", &[("/a.txt", b"same bytes")]).await;
    let (clash, _rx) = park_comparable(&op, file(&src, "/a.txt", 10), file(&dst, "/a.txt", 10));
    let events = Arc::new(CollectorEventSink::new());

    let started = engine
        .compare_conflict(events.clone(), op.id(), clash)
        .expect("a comparable clash compares");

    assert_eq!(started.total_bytes, Some(10));
    assert_eq!(verdict_of(&events).await, ConflictCompareVerdict::Same);
    let status = engine
        .pending_conflict_compare(op.id())
        .expect("the verdict stays with the clash");
    assert_eq!(status.conflict_id, clash);
    assert_eq!(status.verdict, Some(ConflictCompareVerdict::Same));
    assert_eq!(status.total_bytes, Some(10));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn comparing_a_pending_clash_says_differs() {
    let engine = TestOperations::new();
    let op = engine.register("op-compare-differs");
    let src = volume_with("src", &[("/a.txt", b"same bytes")]).await;
    let dst = volume_with("dst", &[("/a.txt", b"SAME bytes")]).await;
    let (clash, _rx) = park_comparable(&op, file(&src, "/a.txt", 10), file(&dst, "/a.txt", 10));
    let events = Arc::new(CollectorEventSink::new());

    engine
        .compare_conflict(events.clone(), op.id(), clash)
        .expect("a comparable clash compares");

    assert_eq!(verdict_of(&events).await, ConflictCompareVerdict::Differs);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_sizes_that_differ_are_different_without_a_read_and_a_missing_side_is_unreadable() {
    let engine = TestOperations::new();
    let op = engine.register("op-compare-sizes");
    let src = volume_with("src", &[("/a.txt", b"short")]).await;
    let dst = volume_with("dst", &[]).await;
    let (clash, _rx) = park_comparable(&op, file(&src, "/a.txt", 5), file(&dst, "/a.txt", 9));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compare_conflict(events.clone(), op.id(), clash)
        .expect("compares");
    assert_eq!(verdict_of(&events).await, ConflictCompareVerdict::Differs);

    let op = engine.register("op-compare-gone");
    let (clash, _rx) = park_comparable(&op, file(&src, "/a.txt", 5), file(&dst, "/a.txt", 5));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compare_conflict(events.clone(), op.id(), clash)
        .expect("compares");
    assert_eq!(
        verdict_of(&events).await,
        ConflictCompareVerdict::Unreadable {
            side: TransferRole::Destination
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comparison_is_refused_with_the_reason() {
    let engine = TestOperations::new();
    let events: Arc<dyn OperationEventSink> = Arc::new(CollectorEventSink::new());

    assert_eq!(
        engine.compare_conflict(Arc::clone(&events), &OperationId::from("nobody"), ConflictId(1)),
        Err(CompareRefusal::UnknownOperation)
    );

    let op = engine.register("op-refusals");
    assert_eq!(
        engine.compare_conflict(Arc::clone(&events), op.id(), ConflictId(1)),
        Err(CompareRefusal::NoPendingConflict)
    );

    // A cross-type clash, an archive edit's, or a refused name arms without
    // sides: nothing to compare.
    let (tx, _rx) = oneshot::channel();
    let plain = op.state().conflict_slot.arm(tx, placeholder_conflict);
    assert!(!plain.comparable);
    assert_eq!(
        engine.compare_conflict(Arc::clone(&events), op.id(), plain.conflict_id),
        Err(CompareRefusal::NotComparable)
    );
    assert_eq!(
        engine.compare_conflict(Arc::clone(&events), op.id(), ConflictId(plain.conflict_id.0 + 7)),
        Err(CompareRefusal::StaleConflict)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answering_the_clash_cancels_a_running_comparison() {
    let engine = TestOperations::new();
    let op = engine.register("op-compare-answered");
    let slow = Arc::new(InMemoryVolume::new("slow").with_read_chunk_delay(Duration::from_secs(30)));
    slow.create_file(app_path!("/a.txt"), b"same bytes")
        .await
        .expect("a file");
    let dst = volume_with("dst", &[("/a.txt", b"same bytes")]).await;
    let (clash, rx) = park_comparable(&op, file(&slow, "/a.txt", 10), file(&dst, "/a.txt", 10));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compare_conflict(events.clone(), op.id(), clash)
        .expect("compares");
    assert_eq!(
        engine.compare_conflict(events.clone(), op.id(), clash),
        Err(CompareRefusal::AlreadyRunning)
    );
    let running = engine.pending_conflict_compare(op.id()).expect("a running comparison");
    assert_eq!(running.verdict, None);

    assert_eq!(
        engine.resolve_write_conflict(op.id(), clash, ConflictResolution::Skip, false, false),
        crate::types::ConflictResolutionOutcome::Resolved
    );
    rx.await.expect("the answer lands");

    assert_eq!(verdict_of(&events).await, ConflictCompareVerdict::Cancelled);
    assert!(engine.pending_conflict_compare(op.id()).is_none(), "the clash is over");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_the_comparison_or_the_operation_ends_it_with_no_verdict() {
    let engine = TestOperations::new();
    let slow = Arc::new(InMemoryVolume::new("slow").with_read_chunk_delay(Duration::from_secs(30)));
    slow.create_file(app_path!("/a.txt"), b"same bytes")
        .await
        .expect("a file");
    let dst = volume_with("dst", &[("/a.txt", b"same bytes")]).await;

    let op = engine.register("op-compare-cancelled");
    let (clash, _rx) = park_comparable(&op, file(&slow, "/a.txt", 10), file(&dst, "/a.txt", 10));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compare_conflict(events.clone(), op.id(), clash)
        .expect("compares");
    assert!(engine.cancel_conflict_compare(op.id(), clash));
    assert_eq!(verdict_of(&events).await, ConflictCompareVerdict::Cancelled);
    assert_eq!(
        engine
            .pending_conflict_compare(op.id())
            .and_then(|status| status.verdict),
        Some(ConflictCompareVerdict::Cancelled)
    );
    assert!(!engine.cancel_conflict_compare(op.id(), clash), "nothing left running");

    let op = engine.register("op-compare-op-cancelled");
    let (clash, _rx) = park_comparable(&op, file(&slow, "/a.txt", 10), file(&dst, "/a.txt", 10));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compare_conflict(events.clone(), op.id(), clash)
        .expect("compares");
    engine.cancel_write_operation(op.id(), false);
    assert_eq!(verdict_of(&events).await, ConflictCompareVerdict::Cancelled);
}

// ---------------------------------------------------------------------------
// The volume engine
// ---------------------------------------------------------------------------

fn state_between(engine: &TestOperations, source_id: &str, dest_id: &str) -> Arc<WriteOperationState> {
    Arc::new(
        engine
            .new_operation_state(Duration::from_millis(0))
            .with_journal_volumes(source_id.to_owned(), dest_id.to_owned()),
    )
}

async fn copy(
    state: &Arc<WriteOperationState>,
    events: Arc<dyn OperationEventSink>,
    (source, sources): (&Arc<InMemoryVolume>, &[&str]),
    (dest, into): (&Arc<InMemoryVolume>, &str),
    config: &VolumeCopyConfig,
) {
    crate::copy_volumes_with_progress(
        events,
        "op-copy",
        state,
        Arc::clone(source) as Arc<dyn Volume>,
        &app_paths_of(sources.iter().map(std::path::Path::new)),
        Arc::clone(dest) as Arc<dyn Volume>,
        &AppPathBuf::from_text(into).expect("a test path"),
        config,
    )
    .await
    .expect("the copy completes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_prompt_names_both_volumes_and_says_two_files_can_be_compared() {
    let engine = TestOperations::new();
    let src = volume_with("src", &[("/in/a.txt", b"incoming")]).await;
    let dst = volume_with("dst", &[("/out/a.txt", b"existing")]).await;
    let state = state_between(&engine, "src-volume", "dst-volume");
    let events = Answering::new(&state, answer(ConflictResolution::Skip, false));

    copy(
        &state,
        events.clone(),
        (&src, &["/in/a.txt"]),
        (&dst, "/out"),
        &volume_config(false),
    )
    .await;

    let prompts = events.prompts();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].source_volume_id.as_deref(), Some("src-volume"));
    assert_eq!(prompts[0].destination_volume_id.as_deref(), Some("dst-volume"));
    assert!(prompts[0].comparable);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_landing_on_a_folder_is_never_comparable() {
    let engine = TestOperations::new();
    let src = volume_with("src", &[("/in/a", b"a file")]).await;
    let dst = volume_with("dst", &[("/out/a/inside.txt", b"in a folder")]).await;
    let state = state_between(&engine, "src-volume", "dst-volume");
    let events = Answering::new(&state, answer(ConflictResolution::Skip, false));

    copy(
        &state,
        events.clone(),
        (&src, &["/in/a"]),
        (&dst, "/out"),
        &volume_config(true),
    )
    .await;

    let prompts = events.prompts();
    assert_eq!(prompts.len(), 1, "a cross-type clash still asks");
    assert!(!prompts[0].comparable);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skip_identical_skips_the_same_bytes_unasked_and_asks_about_the_rest() {
    let engine = TestOperations::new();
    let src = volume_with(
        "src",
        &[("/in/a_diff.txt", b"new bytes"), ("/in/b_same.txt", b"same bytes")],
    )
    .await;
    let dst = volume_with(
        "dst",
        &[("/out/a_diff.txt", b"old bytes"), ("/out/b_same.txt", b"same bytes")],
    )
    .await;
    let state = state_between(&engine, "src", "dst");
    let events = Answering::new(&state, answer(ConflictResolution::Overwrite, false));

    copy(
        &state,
        events.clone(),
        (&src, &["/in/a_diff.txt", "/in/b_same.txt"]),
        (&dst, "/out"),
        &volume_config(true),
    )
    .await;

    let prompts = events.prompts();
    assert_eq!(prompts.len(), 1, "only the different file asks");
    assert!(prompts[0].destination_path.ends_with("a_diff.txt"));
    assert_eq!(read(&dst, "/out/a_diff.txt").await.as_deref(), Some(&b"new bytes"[..]));
    assert_eq!(events.skipped_identical(), 1);
    let complete = events.inner.complete.lock_ignore_poison();
    assert!(complete[0].files_skipped >= 1, "an identical skip is still a skip");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_skip_identical_the_same_bytes_still_ask() {
    let engine = TestOperations::new();
    let src = volume_with("src", &[("/in/b_same.txt", b"same bytes")]).await;
    let dst = volume_with("dst", &[("/out/b_same.txt", b"same bytes")]).await;
    let state = state_between(&engine, "src", "dst");
    let events = Answering::new(&state, answer(ConflictResolution::Skip, false));

    copy(
        &state,
        events.clone(),
        (&src, &["/in/b_same.txt"]),
        (&dst, "/out"),
        &volume_config(false),
    )
    .await;

    assert_eq!(events.prompts().len(), 1);
    assert_eq!(events.skipped_identical(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skip_identical_reaches_the_files_inside_a_merged_folder() {
    let engine = TestOperations::new();
    let src = volume_with("src", &[("/in/dir/same.txt", b"same"), ("/in/dir/diff.txt", b"newer")]).await;
    let dst = volume_with(
        "dst",
        &[("/out/dir/same.txt", b"same"), ("/out/dir/diff.txt", b"older")],
    )
    .await;
    let state = state_between(&engine, "src", "dst");
    let events = Answering::new(&state, answer(ConflictResolution::Skip, false));

    copy(
        &state,
        events.clone(),
        (&src, &["/in/dir"]),
        (&dst, "/out"),
        &volume_config(true),
    )
    .await;

    let prompts = events.prompts();
    assert_eq!(prompts.len(), 1, "only the different child asks");
    assert!(prompts[0].destination_path.ends_with("diff.txt"));
    assert_eq!(events.skipped_identical(), 1);
}

/// "Skip identical from now on" on one answer: that clash still takes the
/// answer given, and every later identical one is skipped unasked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_can_latch_skip_identical_for_the_clashes_after_it() {
    let engine = TestOperations::new();
    let src = volume_with(
        "src",
        &[
            ("/in/a_diff.txt", b"new bytes"),
            ("/in/b_same.txt", b"same bytes"),
            ("/in/c_same.txt", b"twin"),
        ],
    )
    .await;
    let dst = volume_with(
        "dst",
        &[
            ("/out/a_diff.txt", b"old bytes"),
            ("/out/b_same.txt", b"same bytes"),
            ("/out/c_same.txt", b"twin"),
        ],
    )
    .await;
    let state = state_between(&engine, "src", "dst");
    let events = Answering::new(&state, answer(ConflictResolution::Overwrite, true));

    copy(
        &state,
        events.clone(),
        (&src, &["/in/a_diff.txt", "/in/b_same.txt", "/in/c_same.txt"]),
        (&dst, "/out"),
        &volume_config(false),
    )
    .await;

    let prompts = events.prompts();
    assert_eq!(prompts.len(), 1, "the identical files after the answer ask nothing");
    assert_eq!(
        read(&dst, "/out/a_diff.txt").await.as_deref(),
        Some(&b"new bytes"[..]),
        "the answer itself applied"
    );
    assert_eq!(events.skipped_identical(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_skips_an_identical_file_keeps_its_source() {
    let engine = TestOperations::new();
    let src = volume_with("src", &[("/in/same.txt", b"same bytes"), ("/in/new.txt", b"new")]).await;
    let dst = volume_with("dst", &[("/out/same.txt", b"same bytes")]).await;
    let state = state_between(&engine, "src", "dst");
    let events = Answering::new(&state, answer(ConflictResolution::Skip, false));

    crate::transfer::volume::move_volumes_with_progress(
        events.clone(),
        "op-move",
        &state,
        Arc::clone(&src) as Arc<dyn Volume>,
        &app_paths_of(["/in/same.txt", "/in/new.txt"]),
        Arc::clone(&dst) as Arc<dyn Volume>,
        app_path!("/out"),
        &volume_config(true),
    )
    .await
    .expect("the move completes");

    assert!(events.prompts().is_empty());
    assert_eq!(
        read(&src, "/in/same.txt").await.as_deref(),
        Some(&b"same bytes"[..]),
        "the source stays"
    );
    assert_eq!(read(&src, "/in/new.txt").await, None, "what moved left");
    assert_eq!(read(&dst, "/out/new.txt").await.as_deref(), Some(&b"new"[..]));
    assert_eq!(events.skipped_identical(), 1);
}

// ---------------------------------------------------------------------------
// The local engine
// ---------------------------------------------------------------------------

/// The local resolver runs on a blocking thread, so these run without a
/// runtime of their own, like `conflict_stop_tests.rs`.
fn local_clash(
    source_bytes: &[u8],
    dest_bytes: &[u8],
    config: &WriteOperationConfig,
    response: ConflictResolutionResponse,
) -> (Option<std::path::PathBuf>, Vec<WriteConflictEvent>, usize) {
    let dir = tempfile::TempDir::new().expect("a scratch dir");
    let src = dir.path().join("src.txt");
    let dst = dir.path().join("dst.txt");
    std::fs::write(&src, source_bytes).expect("the source");
    std::fs::write(&dst, dest_bytes).expect("the destination");
    let engine = TestOperations::new();
    engine.register_local_root();
    let state = engine.new_state();
    let events = Answering::new(&state, response);

    let resolved = resolve_conflict(
        &src,
        &dst,
        IncomingItem::Leaf,
        config,
        &*events,
        "op-local",
        &state,
        &mut ApplyToAll::default(),
    )
    .expect("the clash resolves");

    (resolved.map(|r| r.path), events.prompts(), state.skipped_identical())
}

#[test]
fn a_local_prompt_names_the_root_volume_on_both_sides_and_can_be_compared() {
    let (_, prompts, _) = local_clash(
        b"one",
        b"two",
        &WriteOperationConfig::default(),
        answer(ConflictResolution::Skip, false),
    );

    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].source_volume_id.as_deref(), Some("root"));
    assert_eq!(prompts[0].destination_volume_id.as_deref(), Some("root"));
    assert!(prompts[0].comparable);
}

#[test]
fn local_skip_identical_skips_the_same_bytes_and_asks_about_different_ones() {
    let config = WriteOperationConfig {
        skip_identical: true,
        conflict_resolution: ConflictResolution::Overwrite,
        ..WriteOperationConfig::default()
    };

    let (resolved, prompts, skipped) = local_clash(b"same", b"same", &config, answer(ConflictResolution::Skip, false));
    assert_eq!(resolved, None, "skipped");
    assert!(prompts.is_empty());
    assert_eq!(skipped, 1);

    let (resolved, _, skipped) = local_clash(b"same", b"SAME", &config, answer(ConflictResolution::Skip, false));
    assert!(
        resolved.is_some(),
        "the configured Overwrite applies to different bytes"
    );
    assert_eq!(skipped, 0);
}

#[cfg(unix)]
#[test]
fn a_local_link_is_never_compared() {
    let dir = tempfile::TempDir::new().expect("a scratch dir");
    let target = dir.path().join("target.txt");
    let src = dir.path().join("src.txt");
    let dst = dir.path().join("dst.txt");
    std::fs::write(&target, b"same").expect("the target");
    std::os::unix::fs::symlink(&target, &src).expect("the link");
    std::fs::write(&dst, b"same").expect("the destination");
    let engine = TestOperations::new();
    engine.register_local_root();
    let state = engine.new_state();
    let events = Answering::new(&state, answer(ConflictResolution::Skip, false));
    let config = WriteOperationConfig {
        skip_identical: true,
        ..WriteOperationConfig::default()
    };

    resolve_conflict(
        &src,
        &dst,
        IncomingItem::Leaf,
        &config,
        &*events,
        "op-local-link",
        &state,
        &mut ApplyToAll::default(),
    )
    .expect("the clash resolves");

    let prompts = events.prompts();
    assert_eq!(prompts.len(), 1, "a link that points at the same bytes still asks");
    assert!(!prompts[0].comparable);
    assert_eq!(state.skipped_identical(), 0);
}
