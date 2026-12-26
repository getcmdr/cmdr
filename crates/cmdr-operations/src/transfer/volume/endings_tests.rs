//! What a finished or stopped copy or move between volumes says about each item (#2528, #2339): the
//! reason on the completion event, one count whichever driver ran, and what the history's header
//! says. The local engines' twin is `../endings_tests.rs`.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic as _};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId, SkipReason};

use super::move_same::move_within_same_volume_with_progress;
use super::{SourcesAtTurn, copy_volumes_with_progress, move_volumes_with_progress};
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::source_binding::ExpectedSources;
use crate::state::{OperationIntent, WriteOperationState};
use crate::testing::{TestOperationLog, TestOperations, app_path_buf, app_path_bufs};
use crate::types::{
    ConflictResolution, SourceItemOutcome, VolumeCopyConfig, WriteCompleteEvent, WriteOperationType,
    WriteSourceItemDoneEvent,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verb {
    Copy,
    Move,
}

fn volume(name: &str) -> Arc<dyn Volume> {
    Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000))
}

/// Writes four bytes at each path, with the folders above it.
async fn seed(volume: &Arc<dyn Volume>, files: &[&str]) {
    for file in files {
        let path = app_path_buf(file);
        if let Some(folder) = path.parent().filter(|folder| folder.names().next().is_some()) {
            volume.create_directory_all(folder).await.expect("a folder");
        }
        volume.create_file(&path, b"data").await.expect("a file");
    }
}

fn state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::ZERO))
}

fn skipping() -> VolumeCopyConfig {
    VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    }
}

/// Runs `verb` over `sources` into the root of `dest`, skipping every clash.
async fn run(
    verb: Verb,
    state: &Arc<WriteOperationState>,
    source: &Arc<dyn Volume>,
    sources: &[&str],
    dest: &Arc<dyn Volume>,
) -> Arc<CollectorEventSink> {
    let events = Arc::new(CollectorEventSink::new());
    let (source, dest, sink) = (Arc::clone(source), Arc::clone(dest), Arc::clone(&events) as _);
    let (sources, root, config) = (app_path_bufs(sources), app_path_buf("/"), skipping());
    match verb {
        Verb::Copy => {
            copy_volumes_with_progress(
                sink,
                &OperationId::from_wire("op"),
                state,
                source,
                &sources,
                dest,
                &root,
                &config,
            )
            .await
        }
        Verb::Move => {
            move_volumes_with_progress(
                sink,
                &OperationId::from_wire("op"),
                state,
                source,
                &sources,
                dest,
                &root,
                &config,
            )
            .await
        }
    }
    .expect("it finishes");
    events
}

fn completed(events: &Arc<CollectorEventSink>) -> WriteCompleteEvent {
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "one ending");
    complete[0].clone()
}

fn reasons(complete: &WriteCompleteEvent) -> Vec<(SkipReason, usize)> {
    complete.skip_reasons.iter().map(|c| (c.reason, c.count)).collect()
}

fn top_level(complete: &WriteCompleteEvent) -> (usize, usize) {
    let top = complete.top_level_skipped.expect("a tally");
    (top.files, top.folders)
}

fn verdict(events: &CollectorEventSink, source: &str) -> (SourceItemOutcome, Option<SkipReason>) {
    let done = events.source_items_done.lock_ignore_poison();
    let last = done
        .iter()
        .rfind(|event| event.source_path == source)
        .expect("a verdict");
    (last.outcome, last.skip_reason)
}

/// A link back up its own path was never at the destination, and the clash beside it was.
#[cfg(unix)] // POSIX links on a `LocalPosixVolume`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_back_up_is_its_own_reason() {
    let engine = TestOperations::new();
    for verb in [Verb::Copy, Verb::Move] {
        let dir = cmdr_fs::testing::TestDir::new("volume-endings-loop");
        std::fs::create_dir(dir.join("album")).expect("a folder");
        std::fs::write(dir.join("album/a.txt"), b"data").expect("a file");
        std::fs::write(dir.join("album/clash.txt"), b"data").expect("a file");
        cmdr_fs::testing::symlink("..", dir.join("album/up")).expect("a link");
        let source: Arc<dyn Volume> = Arc::new(cmdr_local::LocalPosixVolume::local_folder(
            "Local",
            dir.to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));
        let dest = volume("No links");
        seed(&dest, &["/album/clash.txt"]).await;

        let events = run(verb, &state(&engine), &source, &["/album"], &dest).await;

        let complete = completed(&events);
        assert_eq!((complete.files_processed, complete.files_skipped), (3, 2), "{verb:?}");
        assert_eq!(reasons(&complete), [(SkipReason::LinkLoop, 1)], "{verb:?}");
        // The link keeps the moved folder standing; a copy leaves every folder.
        let kept = complete.top_level_skipped.map(|top| top.folders_kept);
        assert_eq!(kept, Some(usize::from(verb == Verb::Move)), "{verb:?}");
    }
}

/// One folder runs on the serial driver and three sources on the concurrent one, and both count a
/// file left inside a folder the same way: an item, whose bytes nobody brought over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_drivers_count_a_file_left_inside_a_folder_alike() {
    let engine = TestOperations::new();
    for (sources, items) in [(&["/a"][..], 2), (&["/a", "/b", "/c"][..], 4)] {
        let (source, dest) = (volume("Source"), volume("Dest"));
        seed(&source, &["/a/clash.txt", "/a/new.txt", "/b/new.txt", "/c/new.txt"]).await;
        seed(&dest, &["/a/clash.txt"]).await;

        let complete = completed(&run(Verb::Copy, &state(&engine), &source, sources, &dest).await);

        assert_eq!((complete.files_processed, complete.files_skipped), (items, 1));
        assert_eq!(
            complete.bytes_processed,
            4 * (items as u64 - 1),
            "four bytes for each that landed"
        );
        assert_eq!(top_level(&complete), (0, 0), "a folder that partly landed");
    }
}

/// A folder left out whole is one skipped item, in the message and in the history alike.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_history_counts_what_landed_beside_a_folder_left_out_whole() {
    let engine = TestOperations::new();
    // Alone on the serial driver, with two more on the concurrent one.
    for (verb, others) in [
        (Verb::Copy, &[][..]),
        (Verb::Copy, &["/x.txt", "/y.txt"][..]),
        (Verb::Move, &[][..]),
    ] {
        let (source, dest) = (volume("Source"), volume("Dest"));
        seed(&source, &["/album/one.txt", "/album/two.txt", "/album/three.txt"]).await;
        seed(&source, others).await;
        // A file has the folder's name, which a blanket Skip leaves.
        seed(&dest, &["/album"]).await;
        let state = state(&engine);
        let sources = [&["/album"][..], others].concat();

        let complete = completed(&run(verb, &state, &source, &sources, &dest).await);

        let landed = others.len();
        assert_eq!(
            (complete.files_processed, complete.files_skipped),
            (landed + 1, 1),
            "{verb:?}"
        );
        assert_eq!(
            complete.bytes_processed,
            4 * landed as u64,
            "{verb:?}: nothing of the folder"
        );
        assert_eq!(top_level(&complete), (0, 1), "{verb:?}");
        let header = state.endings.header(ExecutionStatus::Done);
        let done = landed as u64;
        assert_eq!((header.item_count, header.items_done), (Some(done), done), "{verb:?}");
    }
}

/// Stops or rolls back the operation once a source is done.
struct StopsAfterOne {
    inner: CollectorEventSink,
    state: Arc<WriteOperationState>,
    to: OperationIntent,
}

impl crate::host::SinkDecorator for StopsAfterOne {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.inner
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        if event.outcome == SourceItemOutcome::Done {
            self.state.intent().set_for_test(self.to);
        }
        self.inner.emit_source_item_done(event);
    }
}

/// A stopped copy says what landed, without the file it skipped, and an undone one says nothing did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_history_of_a_stopped_copy_counts_what_landed_and_is_still_there() {
    let engine = TestOperations::new();
    for (to, landed) in [(OperationIntent::Stopped, 1), (OperationIntent::RollingBack, 0)] {
        // Two sources run one at a time.
        let (source, dest) = (volume("Source"), volume("Dest"));
        seed(&source, &["/a/clash.txt", "/a/new.txt", "/b-never.txt"]).await;
        seed(&dest, &["/a/clash.txt"]).await;
        let state = state(&engine);
        let events = Arc::new(StopsAfterOne {
            inner: CollectorEventSink::new(),
            state: Arc::clone(&state),
            to,
        });

        let sources = app_path_bufs(["/a", "/b-never.txt"]);
        let ended = copy_volumes_with_progress(
            events,
            &OperationId::from_wire("op"),
            &state,
            source,
            &sources,
            dest,
            &app_path_buf("/"),
            &skipping(),
        )
        .await;

        assert!(ended.is_err(), "{to:?}");
        let header = state.endings.header(ExecutionStatus::Canceled);
        assert_eq!((header.item_count, header.items_done), (Some(3), landed), "{to:?}");
    }
}

/// A synchronize run hands one state to copy after copy and starts its record over before each
/// (`synchronize/parts.rs`), so each message is its own copy's. The part's history counts apart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_copy_on_one_state_reports_only_itself() {
    let engine = TestOperations::new();
    let (source, dest) = (volume("Source"), volume("Dest"));
    seed(&source, &["/clash.txt", "/one.txt", "/two.txt"]).await;
    seed(&dest, &["/clash.txt"]).await;
    let state = state(&engine);

    let first = completed(&run(Verb::Copy, &state, &source, &["/clash.txt", "/one.txt"], &dest).await);
    state.endings.start_over();
    let second = completed(&run(Verb::Copy, &state, &source, &["/two.txt"], &dest).await);

    assert_eq!((first.files_processed, first.files_skipped), (2, 1));
    assert_eq!((second.files_processed, second.files_skipped), (1, 0));
    assert_eq!((second.bytes_processed, top_level(&second)), (4, (0, 0)));
    let header = state.endings.header(ExecutionStatus::Done);
    assert_eq!((header.item_count, header.items_done), (Some(1), 1));
}

async fn move_inside(
    volume: &Arc<dyn Volume>,
    state: &Arc<WriteOperationState>,
    source: &str,
) -> Arc<CollectorEventSink> {
    let events = Arc::new(CollectorEventSink::new());
    move_within_same_volume_with_progress(
        Arc::clone(&events) as _,
        &OperationId::from_wire("op"),
        state,
        Arc::clone(volume),
        &app_path_bufs([source]),
        &app_path_buf("/dst"),
        &skipping(),
    )
    .await
    .expect("it finishes");
    events
}

/// A folder that merges inside one volume says which files it kept, as the local move does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_inside_one_volume_counts_what_it_left_behind() {
    let engine = TestOperations::new();
    let volume = volume("Share");
    seed(&volume, &["/src/a/clash.txt", "/src/a/new.txt", "/src/b/clash.txt"]).await;
    seed(&volume, &["/dst/a/clash.txt", "/dst/b/clash.txt"]).await;

    let partly = move_inside(&volume, &state(&engine), "/src/a").await;
    let complete = completed(&partly);
    assert_eq!(
        (complete.files_processed, complete.files_skipped),
        (2, 1),
        "the folder, and the file"
    );
    assert_eq!(top_level(&complete), (0, 0));
    assert_eq!(verdict(&partly, "/src/a").0, SourceItemOutcome::Done);

    let state = state(&engine);
    let nothing = move_inside(&volume, &state, "/src/b").await;
    let complete = completed(&nothing);
    assert_eq!(
        (complete.files_processed, complete.files_skipped),
        (1, 1),
        "nothing moved"
    );
    assert_eq!(top_level(&complete), (0, 1));
    assert_eq!(verdict(&nothing, "/src/b"), (SourceItemOutcome::Skipped, None));
    assert_eq!(state.endings.header(ExecutionStatus::Canceled).items_done, 0);
}

/// A folder that merges inside one volume and still stands for a reason isn't one that moved: the message
/// and the history both count the files that did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_inside_one_volume_that_a_reason_keeps_counts_its_files() {
    let engine = TestOperations::new();
    let volume = volume("Share");
    seed(&volume, &["/src/a/clash.txt", "/src/a/one.txt", "/src/a/two.txt"]).await;
    seed(&volume, &["/dst/a/clash.txt"]).await;
    // A binding that names nothing holds every clash back.
    let nothing_reviewed = Arc::new(crate::target_binding::ExpectedTargets::new([]));
    let state = Arc::new(
        engine
            .new_operation_state(Duration::ZERO)
            .with_expected_targets(nothing_reviewed),
    );
    let events = Arc::new(CollectorEventSink::new());

    move_within_same_volume_with_progress(
        Arc::clone(&events) as _,
        &OperationId::from_wire("op"),
        &state,
        volume,
        &app_path_bufs(["/src/a"]),
        &app_path_buf("/dst"),
        &VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..skipping()
        },
    )
    .await
    .expect("it finishes");

    let complete = completed(&events);
    assert_eq!((complete.files_processed, complete.files_skipped), (3, 1));
    assert_eq!(reasons(&complete), [(SkipReason::UnverifiablePrecondition, 1)]);
    let top = complete.top_level_skipped.expect("a tally");
    assert_eq!((top.folders, top.folders_kept), (0, 1));
    let header = state.endings.header(ExecutionStatus::Done);
    assert_eq!((header.item_count, header.items_done), (Some(2), 2));
}

/// A move inside one server that stops on a refusal says how many items it had moved, the number its
/// history has, ❌ never the one it skipped too, which the bar's count holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_stops_says_how_many_items_it_had_moved() {
    let log = TestOperationLog::new("volume-endings-items-moved");
    let engine = TestOperations::journaling_into(&log);
    let share = Arc::new(InMemoryVolume::new("Share").with_space_info(10_000_000, 10_000_000));
    let volume: Arc<dyn Volume> = Arc::clone(&share) as _;
    seed(
        &volume,
        &["/src/a.txt", "/src/clash.txt", "/src/b.txt", "/dst/clash.txt"],
    )
    .await;
    share.set_rename_to_failing(&app_path_buf("/dst/b.txt"));
    let events = Arc::new(CollectorEventSink::new());

    let started = engine
        .move_between_volumes(
            Arc::clone(&events) as _,
            test_volume_id("share"),
            Arc::clone(&volume),
            app_path_bufs(["/src/a.txt", "/src/clash.txt", "/src/b.txt"]),
            test_volume_id("share"),
            Arc::clone(&volume),
            app_path_buf("/dst"),
            skipping(),
            crate::target_names::TargetNames::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("it starts");
    cmdr_fs::testing::wait_until_async(Duration::from_secs(10), "the operation to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;

    assert!(volume.exists(&app_path_buf("/dst/a.txt")).await);
    assert!(volume.exists(&app_path_buf("/src/b.txt")).await);
    let errors = events.errors.lock_ignore_poison();
    let stop = errors[0].progress_at_stop.as_ref().expect("how far it got");
    assert_eq!((stop.items_moved, stop.items_done), (Some(1), 1));
    let conn = open_read_connection(log.db()).expect("read conn");
    let row = read_operation(&conn, &OperationId::from_wire(&started.operation_id)).expect("read op");
    assert_eq!(row.expect("op row").items_done, 1, "and its history");
}

/// An item that's where it was asked to go counts, whether the rest renames or copies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_already_in_place_counts_on_a_volume_that_renames_by_copy() {
    let engine = TestOperations::new();
    let bucket: Arc<dyn Volume> = Arc::new(
        InMemoryVolume::new("Bucket")
            .with_whole_publish()
            .with_renames_by_copy()
            .with_space_info(10_000_000, 10_000_000),
    );
    seed(&bucket, &["/dst/here.txt", "/src/album/one.txt"]).await;
    let events = Arc::new(CollectorEventSink::new());
    let state = state(&engine);
    move_within_same_volume_with_progress(
        Arc::clone(&events) as _,
        &OperationId::from_wire("op"),
        &state,
        bucket,
        &app_path_bufs(["/dst/here.txt", "/src/album"]),
        &app_path_buf("/dst"),
        &skipping(),
    )
    .await
    .expect("it finishes");

    let complete = completed(&events);
    assert_eq!((complete.files_processed, complete.files_skipped), (2, 0));
    let header = state.endings.header(ExecutionStatus::Done);
    assert_eq!((header.item_count, header.items_done), (Some(2), 2));
    assert_eq!(
        state.endings.header(ExecutionStatus::Canceled).items_done,
        1,
        "stopped, it says what it moved"
    );
}

/// What a started copy or move writes into the history's header: `(item_count, items_done)`.
async fn journaled(verb: WriteOperationType, bound: Option<ExpectedSources>) -> (u64, u64) {
    let log = TestOperationLog::new("volume-endings-header");
    let engine = TestOperations::journaling_into(&log);
    let (source, dest) = (volume("Source"), volume("Dest"));
    seed(&source, &["/clash.txt", "/new.txt"]).await;
    seed(&dest, &["/clash.txt"]).await;
    let events = Arc::new(CollectorEventSink::new());
    let sink: Arc<dyn OperationEventSink> = Arc::clone(&events) as _;
    let sources: Vec<AppPathBuf> = app_path_bufs(["/clash.txt", "/new.txt"]);
    let (from, to, root) = ("share".to_string(), "phone".to_string(), app_path_buf("/"));
    let started = if verb == WriteOperationType::Copy {
        engine
            .copy_between_volumes(
                sink,
                test_volume_id(&from),
                source,
                sources,
                test_volume_id(&to),
                dest,
                root,
                skipping(),
                Initiator::User,
                SourcesAtTurn::AsAsked(bound),
            )
            .await
    } else {
        engine
            .move_between_volumes(
                sink,
                test_volume_id(&from),
                source,
                sources,
                test_volume_id(&to),
                dest,
                root,
                skipping(),
                crate::target_names::TargetNames::default(),
                Initiator::User,
                bound,
            )
            .await
    }
    .expect("it starts");
    cmdr_fs::testing::wait_until_async(Duration::from_secs(10), "the operation to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let conn = open_read_connection(log.db()).expect("read conn");
    let row = read_operation(&conn, &OperationId::from_wire(&started.operation_id))
        .expect("read op")
        .expect("op row");
    (row.item_count, row.items_done)
}

/// The header counts what landed: neither the clash nor what the start's own check left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_operations_header_counts_what_landed() {
    for verb in [WriteOperationType::Copy, WriteOperationType::Move] {
        assert_eq!(journaled(verb, None).await, (1, 1), "{verb:?}");
        // Nothing in this binding vouches for either file.
        let none_of_them = ExpectedSources::new([]);
        assert_eq!(
            journaled(verb, Some(none_of_them)).await,
            (0, 0),
            "{verb:?}, all left out"
        );
    }
}
