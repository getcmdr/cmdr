//! A queued operation whose sources left while it waited asks before carrying on
//! (ERR-962JD). Each case queues a real local move behind a lane holder on an
//! engine of its own, changes the sources while it waits, and lets it in.

use cmdr_fs::app_path::AppPath;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;

use super::super::check_ended::CheckEnded;
use super::super::event_sinks::{CollectorEventSink, OperationEventSink};
use super::super::manager::{OperationDescriptor, OperationSummaryText};
use super::super::testing::{TestOperationLog, TestOperations};
use super::super::types::{
    ConflictResolution, LifecycleStatus, SourceItemOutcome, SourcesGoneAnswerOutcome, SourcesGoneNext,
    WriteOperationConfig, WriteOperationError, WriteOperationType,
};
use super::{kept_after_queue_local, kept_after_queue_on};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, LaneKey, Volume, root_volume_id};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId, SkipReason};

const WAIT: Duration = Duration::from_secs(5);

/// A running operation that owns `lane` until dropped, so whatever registers on
/// the same lane after it waits `Queued`.
struct LaneHolder {
    release: Option<oneshot::Sender<()>>,
}

impl LaneHolder {
    fn hold(engine: &TestOperations, lane: &LaneKey) -> Self {
        let id = OperationId::from_wire("holder");
        let (release, released) = oneshot::channel::<()>();
        let settle_id = id.clone();
        engine.manager().spawn_managed(
            OperationDescriptor {
                footprint: crate::manager::Footprint::nothing(),
                operation_id: id.clone(),
                operation_type: WriteOperationType::Copy,
                lanes: vec![lane.clone()],
                volume_ids: vec![],
                summary: OperationSummaryText::default(),
                rollback_support: crate::types::RollbackSupport::Supported,
                preview_id: None,
                reverses: None,
            },
            engine.new_state(),
            Box::new(move |ops: crate::Operations| {
                Box::pin(async move {
                    let _ = released.await;
                    ops.manager().on_settled(&settle_id);
                })
            }),
        );
        assert_eq!(engine.manager().lifecycle_status(&id), Some(LifecycleStatus::Running));
        Self { release: Some(release) }
    }

    fn release(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
    }
}

impl Drop for LaneHolder {
    fn drop(&mut self) {
        self.release();
    }
}

/// A source folder holding `names` (each file's bytes are its own name) and an
/// empty destination beside it.
struct Fixture {
    src: TestDir,
    dst: TestDir,
    sources: Vec<PathBuf>,
}

fn fixture(tag: &str, names: &[&str]) -> Fixture {
    let src = TestDir::new(&format!("queued_src_{tag}"));
    let dst = TestDir::new(&format!("queued_dst_{tag}"));
    let sources = names
        .iter()
        .map(|name| {
            let path = src.join(name);
            std::fs::write(&path, name.as_bytes()).expect("seed a source");
            path
        })
        .collect();
    Fixture { src, dst, sources }
}

/// Starts a move of every fixture source on `lane`, returning its id.
/// A source as the start took it and reports it back: app text, `C:/…` on Windows, ❌
/// never the OS's `C:\…` spelling.
fn sent(path: &Path) -> String {
    crate::testing::app_path_of(path).into_string()
}

async fn start_move(
    engine: &TestOperations,
    collector: &Arc<CollectorEventSink>,
    fx: &Fixture,
    lane: &LaneKey,
) -> String {
    start_move_with(engine, collector, fx, lane, WriteOperationConfig::default()).await
}

/// [`start_move`] with `config`.
async fn start_move_with(
    engine: &TestOperations,
    collector: &Arc<CollectorEventSink>,
    fx: &Fixture,
    lane: &LaneKey,
    config: WriteOperationConfig,
) -> String {
    let events: Arc<dyn OperationEventSink> = collector.clone();
    engine
        .move_files_start(
            events,
            crate::testing::app_paths_of(fx.sources.clone()),
            crate::testing::app_path_of(&fx.dst),
            config,
            vec![],
            Some(vec![lane.clone()]),
            Initiator::User,
            None,
            None,
        )
        .await
        .expect("the move registers")
        .operation_id
}

async fn settled(collector: &CollectorEventSink) {
    wait_until_async(WAIT, "the operation to settle", || {
        !collector.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

fn reasons(complete: &crate::types::WriteCompleteEvent) -> Vec<(SkipReason, usize)> {
    complete.skip_reasons.iter().map(|r| (r.reason, r.count)).collect()
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(dir)
        .expect("read the folder")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_move_whose_sources_partly_left_asks_then_moves_the_rest() {
    let engine = TestOperations::new();
    let fx = fixture("partly", &["a.mp3", "b.mp3", "c.mp3"]);
    let lane = LaneKey::new("lane");
    let mut holder = LaneHolder::hold(&engine, &lane);
    let collector = Arc::new(CollectorEventSink::new());
    let op_id = OperationId::from_wire(start_move(&engine, &collector, &fx, &lane).await);
    assert_eq!(engine.manager().lifecycle_status(&op_id), Some(LifecycleStatus::Queued));

    // The person moves one of the files away while the move waits its turn.
    std::fs::remove_file(&fx.sources[1]).expect("move b away");
    holder.release();

    wait_until_async(WAIT, "the move to ask about its sources", || {
        engine.pending_sources_gone(&op_id).is_some()
    })
    .await;
    let asked = engine.pending_sources_gone(&op_id).expect("it is asking");
    assert_eq!(asked.next, SourcesGoneNext::AwaitingAnswer);
    assert_eq!((asked.gone_count, asked.total_count), (1, 3), "an honest count: 1 of 3");
    assert_eq!(asked.gone_sample, vec![sent(&fx.sources[1])]);
    assert_eq!(
        collector.sources_gone.lock_ignore_poison().clone(),
        vec![asked],
        "the question went out once"
    );
    assert!(names_in(&fx.dst).is_empty(), "nothing moves before the answer");

    assert_eq!(
        engine.continue_without_gone_sources(&op_id),
        SourcesGoneAnswerOutcome::Continued
    );
    settled(&collector).await;

    assert!(
        collector.errors.lock_ignore_poison().is_empty(),
        "no failure: the rest moved"
    );
    let complete = collector.complete.lock_ignore_poison().clone();
    assert_eq!(complete.len(), 1);
    assert_eq!((complete[0].files_processed, complete[0].files_skipped), (3, 1));
    assert_eq!(reasons(&complete[0]), [(SkipReason::SourceGone, 1)], "and it's told");
    assert!(!complete[0].nothing_left);
    let top = complete[0].top_level_skipped.expect("a tally");
    assert_eq!(
        (top.files, top.folders, top.kind_unknown),
        (0, 0, 1),
        "nobody can look at it any more"
    );
    assert_eq!(names_in(&fx.dst), vec!["a.mp3", "c.mp3"]);
    let gone_item = collector
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .find(|item| item.source_path == sent(&fx.sources[1]))
        .cloned()
        .expect("the gone source gets its own verdict");
    assert_eq!(gone_item.outcome, SourceItemOutcome::Skipped);
    assert!(gone_item.source_removed, "it really is gone from where the move looked");
    drop(fx.src);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_queued_move_while_it_asks_ends_it_as_cancelled() {
    let log = TestOperationLog::new("queued-sources-cancel");
    let engine = TestOperations::journaling_into(&log);
    let fx = fixture("cancel", &["a.mp3", "b.mp3"]);
    let lane = LaneKey::new("lane");
    let mut holder = LaneHolder::hold(&engine, &lane);
    let collector = Arc::new(CollectorEventSink::new());
    let op_id = OperationId::from_wire(start_move(&engine, &collector, &fx, &lane).await);

    std::fs::remove_file(&fx.sources[0]).expect("move a away");
    holder.release();
    wait_until_async(WAIT, "the move to ask", || {
        engine.pending_sources_gone(&op_id).is_some()
    })
    .await;

    engine.cancel_operation(&op_id);
    settled(&collector).await;

    assert_eq!(
        collector.cancelled.lock_ignore_poison().len(),
        1,
        "a cancel, not a failure"
    );
    assert!(collector.errors.lock_ignore_poison().is_empty());
    assert!(collector.complete.lock_ignore_poison().is_empty());
    assert!(names_in(&fx.dst).is_empty(), "nothing moved");
    assert!(fx.sources[1].exists(), "the source still there stays put");
    let conn = open_read_connection(log.db()).expect("the log reads");
    let row = read_operation(&conn, &op_id).expect("the log reads");
    assert_eq!(
        row.map(|row| row.execution_status),
        Some(ExecutionStatus::Canceled),
        "the history says what the screen said"
    );
    assert_eq!(
        engine.continue_without_gone_sources(&op_id),
        SourcesGoneAnswerOutcome::UnknownOperation,
        "a late answer finds nothing to carry on"
    );
}

/// The cancel landed while the operation still checked its sources: the question would flash
/// up only to vanish, so it never goes out.
#[test]
fn a_queued_move_cancelled_before_it_asks_shows_no_question() {
    for rollback in [false, true] {
        let engine = TestOperations::new();
        let op = engine.register("op-gone-stopped");
        op.state().note_waited_in_queue();
        engine.cancel_write_operation(op.id(), rollback);
        let collector = CollectorEventSink::new();
        let fx = fixture("stopped", &["a.mp3", "b.mp3"]);
        std::fs::remove_file(&fx.sources[0]).expect("move a away");

        let kept = kept_after_queue_local(&collector, op.id(), WriteOperationType::Move, op.state(), &fx.sources);

        assert_eq!(
            kept,
            Err(CheckEnded::Cancelled),
            "rollback={rollback}: the operation is over"
        );
        assert_ended_without_asking(&engine, op.id(), &collector);
    }
}

/// [`a_queued_move_cancelled_before_it_asks_shows_no_question`] on a volume route.
#[tokio::test]
async fn on_a_volume_a_move_cancelled_before_it_asks_shows_no_question() {
    for rollback in [false, true] {
        let engine = TestOperations::new();
        let op = engine.register("op-gone-stopped");
        op.state().note_waited_in_queue();
        engine.cancel_write_operation(op.id(), rollback);
        let collector = CollectorEventSink::new();
        let volume = InMemoryVolume::new("queued-sources-stopped");
        volume
            .create_file(AppPath::from_normalized("/b.mp3").expect("a canonical path"), b"b")
            .await
            .expect("seed");

        let kept = kept_after_queue_on(
            &volume as &dyn Volume,
            &collector,
            op.id(),
            WriteOperationType::Move,
            op.state(),
            &crate::testing::app_path_bufs(["/a.mp3", "/b.mp3"]),
        )
        .await;

        assert_eq!(
            kept,
            Err(CheckEnded::Cancelled),
            "rollback={rollback}: the operation is over"
        );
        assert_ended_without_asking(&engine, op.id(), &collector);
    }
}

/// ❗ With every source gone there's nothing to ask, but a cancelled operation still says it was
/// cancelled, ❌ never that it's done, and shows no notice about its sources.
#[tokio::test]
async fn an_operation_cancelled_with_every_source_gone_says_cancelled() {
    for (route, rollback) in [("local", false), ("local", true), ("volume", false), ("volume", true)] {
        let engine = TestOperations::new();
        let op = engine.register("op-all-gone-stopped");
        op.state().note_waited_in_queue();
        engine.cancel_write_operation(op.id(), rollback);
        let collector = CollectorEventSink::new();

        let kept = if route == "local" {
            let fx = fixture("all-gone-stopped", &["a.mp3"]);
            std::fs::remove_file(&fx.sources[0]).expect("move a away");
            kept_after_queue_local(&collector, op.id(), WriteOperationType::Move, op.state(), &fx.sources)
        } else {
            kept_after_queue_on(
                &InMemoryVolume::new("queued-sources-all-gone") as &dyn Volume,
                &collector,
                op.id(),
                WriteOperationType::Move,
                op.state(),
                &crate::testing::app_path_bufs(["/a.mp3"]),
            )
            .await
        };

        assert_eq!(
            kept,
            Err(CheckEnded::Cancelled),
            "{route}, rollback={rollback}: the operation is over"
        );
        assert_ended_without_asking(&engine, op.id(), &collector);
        assert!(
            collector.complete.lock_ignore_poison().is_empty(),
            "{route}, rollback={rollback}: ❌ never done"
        );
    }
}

fn assert_ended_without_asking(engine: &TestOperations, op_id: &OperationId, collector: &CollectorEventSink) {
    let asked = collector.sources_gone.lock_ignore_poison().clone();
    assert!(asked.is_empty(), "nobody is asked: {asked:?}");
    assert_eq!(
        engine.pending_sources_gone(op_id),
        None,
        "and no late window finds a question"
    );
    assert_eq!(collector.cancelled.lock_ignore_poison().len(), 1, "one cancel");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_move_whose_sources_all_left_completes_and_says_why() {
    let engine = TestOperations::new();
    let fx = fixture("all", &["a.mp3", "b.mp3"]);
    let lane = LaneKey::new("lane");
    let mut holder = LaneHolder::hold(&engine, &lane);
    let collector = Arc::new(CollectorEventSink::new());
    let op_id = OperationId::from_wire(start_move(&engine, &collector, &fx, &lane).await);

    for source in &fx.sources {
        std::fs::remove_file(source).expect("move it away");
    }
    holder.release();
    settled(&collector).await;

    assert!(
        collector.errors.lock_ignore_poison().is_empty(),
        "no error tone: nothing went wrong"
    );
    let notices = collector.sources_gone.lock_ignore_poison().clone();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].next, SourcesGoneNext::NothingLeft);
    assert_eq!((notices[0].gone_count, notices[0].total_count), (2, 2));
    let complete = collector.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "it completes with nothing to do");
    assert_eq!((complete[0].files_processed, complete[0].files_skipped), (2, 2));
    assert_eq!(reasons(&complete[0]), [(SkipReason::SourceGone, 2)]);
    assert!(
        complete[0].nothing_left,
        "the notice above says it, so the finished message needn't"
    );
    assert_eq!(engine.pending_sources_gone(&op_id), None, "and asks nobody anything");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_admitted_at_once_is_not_checked() {
    let engine = TestOperations::new();
    let fx = fixture("unqueued", &["a.mp3"]);
    std::fs::remove_file(&fx.sources[0]).expect("remove the source before the move starts");
    let collector = Arc::new(CollectorEventSink::new());
    // A fresh lane: nothing ahead, so it never waited.
    start_move(&engine, &collector, &fx, &LaneKey::new("lane")).await;
    settled(&collector).await;

    assert!(
        collector.sources_gone.lock_ignore_poison().is_empty(),
        "nothing to ask about"
    );
    let errors = collector.errors.lock_ignore_poison();
    assert!(
        matches!(
            errors.first().map(|e| &e.error),
            Some(WriteOperationError::SourceNotFound { .. })
        ),
        "the engine's own typed refusal stands: {errors:?}"
    );
}

#[test]
fn an_answer_to_an_operation_that_is_not_asking_changes_nothing() {
    let engine = TestOperations::new();
    let op = engine.register("not-asking");
    assert_eq!(
        engine.continue_without_gone_sources(op.id()),
        SourcesGoneAnswerOutcome::NotAsking
    );
    assert_eq!(
        engine.continue_without_gone_sources(&OperationId::from_wire("never-registered")),
        SourcesGoneAnswerOutcome::UnknownOperation
    );
}

/// The volume probe counts only a POSITIVE absence: a source whose stat fails
/// for another reason is left for the engine, so a dead connection can never
/// read as "all your files were moved".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_a_volume_only_a_source_that_is_really_missing_counts_as_gone() {
    let engine = TestOperations::new();
    let volume = InMemoryVolume::new("queued-sources-vol");
    for name in ["/kept.txt", "/unreadable.txt"] {
        volume
            .create_file(AppPath::from_normalized(name).expect("a canonical path"), b"x")
            .await
            .expect("seed");
    }
    volume.set_stat_failing(Path::new("/unreadable.txt"));
    let sources = vec![
        PathBuf::from("/kept.txt"),
        PathBuf::from("/missing.txt"),
        PathBuf::from("/unreadable.txt"),
    ];
    let app_sources = crate::testing::app_paths_of(&sources);
    let op = engine.register("volume-probe");
    op.state().note_waited_in_queue();
    let collector = CollectorEventSink::new();

    let op_id = op.id().clone();
    let check = kept_after_queue_on(
        &volume as &dyn Volume,
        &collector,
        &op_id,
        WriteOperationType::Copy,
        op.state(),
        &app_sources,
    );
    let answer = async {
        wait_until_async(WAIT, "the copy to ask", || {
            engine.pending_sources_gone(&op_id).is_some()
        })
        .await;
        let asked = engine.pending_sources_gone(&op_id).expect("asking");
        assert_eq!((asked.gone_count, asked.total_count), (1, 3));
        assert_eq!(
            engine.continue_without_gone_sources(&op_id),
            SourcesGoneAnswerOutcome::Continued
        );
    };
    let (kept, ()) = tokio::join!(check, answer);
    assert_eq!(
        kept,
        Ok(vec![0, 2]),
        "the unreadable source stays for the engine to report"
    );
}

/// An operation started with its answers has nobody to ask: it carries on
/// without the sources that left, and its skip list names each one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_move_with_answers_carries_on_without_the_sources_that_left() {
    let engine = TestOperations::new();
    let fx = fixture("answered", &["a.mp3", "b.mp3", "c.mp3"]);
    let lane = LaneKey::new("lane");
    let mut holder = LaneHolder::hold(&engine, &lane);
    let collector = Arc::new(CollectorEventSink::new());
    let config = WriteOperationConfig {
        answers: Some(crate::types::StartAnswers::skipping_clashes()),
        ..WriteOperationConfig::default()
    };
    let op_id = OperationId::from_wire(start_move_with(&engine, &collector, &fx, &lane, config).await);
    assert_eq!(engine.manager().lifecycle_status(&op_id), Some(LifecycleStatus::Queued));

    std::fs::remove_file(&fx.sources[1]).expect("move b away");
    holder.release();
    settled(&collector).await;

    assert!(
        collector.sources_gone.lock_ignore_poison().is_empty(),
        "nobody was asked"
    );
    assert!(collector.errors.lock_ignore_poison().is_empty());
    assert_eq!(names_in(&fx.dst), vec!["a.mp3", "c.mp3"]);
    let settled = collector.settled.lock_ignore_poison().clone();
    let skipped = settled[0].skipped.clone().expect("a move carries its skip list");
    assert_eq!(skipped.total, 1);
    assert_eq!(skipped.items[0].path, sent(&fx.sources[1]));
    assert_eq!(skipped.items[0].reason, crate::types::SkipCause::SourceGone);
    drop(fx.src);
}

/// Starts a copy into an existing zip, or a compress into a new one, of every fixture source.
async fn start_zip(
    engine: &TestOperations,
    collector: &Arc<CollectorEventSink>,
    fx: &Fixture,
    lane: &LaneKey,
    compress: bool,
) -> OperationId {
    let events = Arc::clone(collector) as Arc<dyn OperationEventSink>;
    let source: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
        "src",
        fx.src.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let archive = fx.dst.join("made.zip");
    let parent = lane.to_string();
    let started = if compress {
        engine
            .compress_start(
                events,
                source,
                fx.sources.clone(),
                archive,
                test_volume_id(&parent),
                ConflictResolution::Overwrite,
                0,
                None,
                None,
                Initiator::User,
            )
            .await
    } else {
        crate::archive_edit::test_support::write_multi_zip(&archive, &[("old.txt", b"old")]);
        engine
            .route_archive_copy_into(
                events,
                source,
                fx.sources.clone(),
                archive,
                test_volume_id(&parent),
                ConflictResolution::Skip,
                0,
                false,
                None,
                None,
            )
            .await
    };
    OperationId::from_wire(started.expect("it registers").operation_id)
}

/// A zip edit and a compress read their sources only once they get their turn, so what left by then is
/// asked about and told, as for a copy. They ended on the first one that was gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_zip_edit_or_compress_tells_what_left_and_packs_the_rest() {
    for (compress, all_left) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("compress: {compress}, all left: {all_left}");
        let engine = TestOperations::new();
        let fx = fixture("zip", &["a.txt", "b.txt"]);
        let lane = LaneKey::new("zip-lane");
        let mut holder = LaneHolder::hold(&engine, &lane);
        let collector = Arc::new(CollectorEventSink::new());
        let op_id = start_zip(&engine, &collector, &fx, &lane, compress).await;
        assert_eq!(
            engine.manager().lifecycle_status(&op_id),
            Some(LifecycleStatus::Queued),
            "{what}"
        );

        std::fs::remove_file(&fx.sources[0]).expect("move a away");
        if all_left {
            std::fs::remove_file(&fx.sources[1]).expect("move b away");
        }
        holder.release();
        if !all_left {
            wait_until_async(WAIT, "it to ask about its sources", || {
                engine.pending_sources_gone(&op_id).is_some()
            })
            .await;
            engine.continue_without_gone_sources(&op_id);
        }
        settled(&collector).await;

        let errors = collector.errors.lock_ignore_poison().clone();
        assert!(errors.is_empty(), "{what}: {errors:?}");
        let complete = collector.complete.lock_ignore_poison()[0].clone();
        let gone = if all_left { 2 } else { 1 };
        assert_eq!((complete.files_processed, complete.files_skipped), (2, gone), "{what}");
        assert_eq!(reasons(&complete), [(SkipReason::SourceGone, gone)], "{what}");
        assert_eq!(complete.nothing_left, all_left, "{what}");
        assert_eq!(
            fx.dst.join("made.zip").exists(),
            !compress || !all_left,
            "{what}: a compress of nothing makes no zip"
        );
    }
}

/// Cancel in the question leaves everything as it was: the zip byte for byte, no new one, and no leftovers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_queued_zip_edit_or_compress_while_it_asks_changes_nothing() {
    for compress in [false, true] {
        let log = TestOperationLog::new("queued-zip-cancel");
        let engine = TestOperations::journaling_into(&log);
        let fx = fixture("zip_cancel", &["a.txt", "b.txt"]);
        let lane = LaneKey::new("zip-lane");
        let mut holder = LaneHolder::hold(&engine, &lane);
        let collector = Arc::new(CollectorEventSink::new());
        let op_id = start_zip(&engine, &collector, &fx, &lane, compress).await;
        let zip = || std::fs::read(fx.dst.join("made.zip")).ok();
        let (names, bytes) = (names_in(&fx.dst), zip());
        assert_eq!(bytes.is_some(), !compress);

        std::fs::remove_file(&fx.sources[0]).expect("move a away");
        holder.release();
        wait_until_async(WAIT, "it to ask about its sources", || {
            engine.pending_sources_gone(&op_id).is_some()
        })
        .await;
        engine.cancel_operation(&op_id);
        settled(&collector).await;

        assert_eq!((names_in(&fx.dst), zip()), (names, bytes), "compress: {compress}");
        assert!(fx.sources[1].exists());
        assert!(collector.complete.lock_ignore_poison().is_empty());
        assert!(collector.errors.lock_ignore_poison().is_empty());
        assert_eq!(collector.cancelled.lock_ignore_poison()[0].files_processed, 0);
        let conn = open_read_connection(log.db()).expect("the log reads");
        let row = read_operation(&conn, &op_id).expect("the log reads").expect("a row");
        assert_eq!((row.execution_status, row.items_done), (ExecutionStatus::Canceled, 0));
    }
}

/// A move out of a zip whose entry went while it waited asks, then moves the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_move_out_of_a_zip_tells_what_left_and_moves_the_rest() {
    use crate::archive_edit::test_support::write_multi_zip;
    use cmdr_archive::{ArchiveFormat, ArchiveVolume};
    let engine = TestOperations::new();
    let fx = fixture("zip_out", &[]);
    let archive = fx.src.join("a.zip");
    write_multi_zip(&archive, &[("a.txt", b"a"), ("b.txt", b"b"), ("keep.txt", b"keep")]);
    let lane = LaneKey::new("zip-lane");
    let mut holder = LaneHolder::hold(&engine, &lane);
    let parent = InMemoryVolume::new("parent")
        .with_local_fs_access()
        .with_lane_key(lane.to_string());
    let source = ArchiveVolume::new_at(
        Arc::new(parent),
        crate::testing::app_path_of(&archive),
        ArchiveFormat::Zip,
        cmdr_fs::volume::host::VolumeHost::detached(),
    );
    let dest =
        cmdr_local::LocalVolume::local_folder("dest", fx.dst.to_path_buf(), crate::host::testing::pane_order_host());
    let collector = Arc::new(CollectorEventSink::new());
    let started = engine
        .route_archive_move_out(
            Arc::clone(&collector) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            Arc::new(source),
            crate::testing::app_paths_of([archive.join("a.txt"), archive.join("b.txt")]),
            test_volume_id("dest"),
            Arc::new(dest),
            crate::testing::app_path_of(&fx.dst),
            crate::VolumeCopyConfig::default(),
            Initiator::User,
        )
        .await
        .expect("it registers");
    let op_id = OperationId::from_wire(started.operation_id);
    assert_eq!(engine.manager().lifecycle_status(&op_id), Some(LifecycleStatus::Queued));

    write_multi_zip(&archive, &[("b.txt", b"b"), ("keep.txt", b"keep")]);
    holder.release();
    wait_until_async(WAIT, "it to ask about its sources", || {
        engine.pending_sources_gone(&op_id).is_some()
    })
    .await;
    engine.continue_without_gone_sources(&op_id);
    settled(&collector).await;

    let errors = collector.errors.lock_ignore_poison().clone();
    assert!(errors.is_empty(), "{errors:?}");
    let complete = collector.complete.lock_ignore_poison()[0].clone();
    assert_eq!((complete.files_processed, complete.files_skipped), (2, 1));
    assert_eq!(reasons(&complete), [(SkipReason::SourceGone, 1)]);
    assert_eq!(names_in(&fx.dst), ["b.txt"]);
    let zip = std::fs::File::open(&archive).expect("the zip opens");
    let zip = zip::ZipArchive::new(zip).expect("a zip");
    assert_eq!(zip.len(), 1, "only what nobody picked is left in the zip");
}
