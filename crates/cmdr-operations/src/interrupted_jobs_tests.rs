//! What a crash cut off is told at the next start by what its queue row said, once, and never when
//! somebody had stopped it (#2670).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::store::open_read_connection;
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId};
use cmdr_operation_log::writer::OpenOperation;

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::state::WriteOperationState;
use crate::testing::{TestOperationLog, TestOperations, app_path_buf, app_path_of, copy_between_volumes};
use crate::types::VolumeCopyConfig;

const WAIT: Duration = Duration::from_secs(10);

fn next_start(log: &TestOperationLog) -> (TestOperationLog, TestOperations) {
    let next = log.after_a_crash("interrupted-jobs-next");
    let engine = TestOperations::journaling_into(&next);
    (next, engine)
}

fn row(op_id: &str, kind: OpKind, started_at: i64, rolls_back: Option<&str>) -> OpenOperation {
    OpenOperation {
        op_id: OperationId::from_wire(op_id),
        kind,
        archive_subkind: None,
        initiator: Initiator::User,
        source_volume_id: Some(test_volume_id("left")),
        dest_volume_id: Some(test_volume_id("right")),
        item_count: 3,
        started_at,
        rolls_back_op_id: rolls_back.map(OperationId::from_wire),
        execution_status: ExecutionStatus::Running,
    }
}

fn said(run: &str, operation_type: WriteOperationType, names: [&str; 2]) -> JobNote {
    let summary = OperationSummaryText {
        source: Some(names[0].to_string()),
        destination: Some(names[1].to_string()),
        items: None,
    };
    JobNote {
        run: OperationId::from_wire(run),
        text: serde_json::to_string(&JobSaid {
            operation_type,
            summary,
            extracts: false,
            reverses: None,
        })
        .expect("serializes"),
    }
}

fn type_and_names(job: &InterruptedJob) -> (WriteOperationType, Option<&str>, Option<&str>) {
    let OperationSummaryText {
        source, destination, ..
    } = &job.summary;
    (job.operation_type, source.as_deref(), destination.as_deref())
}

/// A crash in the middle of one file: no item landed, so the log holds no row to name it by.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_cut_off_in_its_only_file_is_named_once_whoever_started_it() {
    for initiator in [Initiator::User, Initiator::Agent, Initiator::AiClient] {
        let log = TestOperationLog::opened("interrupted-jobs");
        let engine = TestOperations::journaling_into(&log);
        // Its first chunk never comes.
        let left = InMemoryVolume::new("Left").with_read_chunk_delay(Duration::from_secs(3_600));
        left.create_file(&app_path_of(Path::new("/trip.mov")), b"bytes")
            .await
            .expect("a file");
        let left: Arc<dyn Volume> = Arc::new(left);
        let right: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Right").with_space_info(10_000_000, 9_000_000));
        right
            .create_directory_all(&app_path_of(Path::new("/Movies")))
            .await
            .expect("a folder");
        engine.volumes().register(&test_volume_id("left"), Arc::clone(&left));
        engine.volumes().register(&test_volume_id("right"), Arc::clone(&right));
        let started = copy_between_volumes(
            &engine,
            Arc::new(CollectorEventSink::new()),
            test_volume_id("left"),
            left,
            vec![app_path_of(Path::new("/trip.mov"))],
            test_volume_id("right"),
            right,
            app_path_of(Path::new("/Movies")),
            VolumeCopyConfig::default(),
            initiator,
            None,
        )
        .await
        .expect("a start");
        wait_until_async(WAIT, "the copy to note what it does", || {
            let conn = open_read_connection(log.db()).expect("a connection");
            let noted = "SELECT EXISTS (SELECT 1 FROM operations WHERE op_id = ?1 AND job IS NOT NULL)";
            conn.query_row(noted, [&started.operation_id], |row| row.get::<_, bool>(0))
                .expect("read")
        })
        .await;

        let (next_log, next) = next_start(&log);
        let [job] = &next.take_interrupted_jobs()[..] else {
            panic!("the copy didn't finish");
        };
        assert_eq!(job.operation_type, WriteOperationType::Copy);
        assert_eq!((job.reverses, job.extracts), (None, false));
        let items = job.summary.items.clone().expect("its items");
        assert_eq!((items.count, items.names), (1, vec!["trip.mov".to_string()]));
        assert_eq!(items.to.as_deref(), Some("Right/Movies"));
        assert!(next.take_interrupted_jobs().is_empty(), "a second ask");

        let (_log, after_that) = next_start(&next_log);
        assert!(after_that.take_interrupted_jobs().is_empty(), "a second crash");
    }
}

/// A second copy waits behind one that never gets its first byte, and a third is taken out of the queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_still_in_the_queue_is_told_as_one_that_never_started() {
    let log = TestOperationLog::opened("interrupted-jobs-queue");
    let engine = TestOperations::journaling_into(&log);
    let left = InMemoryVolume::new("Left").with_read_chunk_delay(Duration::from_secs(3_600));
    let files = ["/one.mov", "/two.mov", "/three.mov"].map(app_path_buf);
    for file in &files {
        left.create_file(file, b"bytes").await.expect("a file");
    }
    let left: Arc<dyn Volume> = Arc::new(left);
    let right: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Right").with_space_info(10_000_000, 9_000_000));
    engine.volumes().register(&test_volume_id("left"), Arc::clone(&left));
    engine.volumes().register(&test_volume_id("right"), Arc::clone(&right));
    let mut ids = Vec::new();
    for file in files {
        let started = copy_between_volumes(
            &engine,
            Arc::new(CollectorEventSink::new()),
            test_volume_id("left"),
            Arc::clone(&left),
            vec![file],
            test_volume_id("right"),
            Arc::clone(&right),
            app_path_of(Path::new("/")),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("a start");
        ids.push(OperationId::from_wire(started.operation_id));
    }
    engine.cancel_operation(&ids[2]);
    wait_until_async(WAIT, "the first copy to note what it does", || {
        let conn = open_read_connection(log.db()).expect("a connection");
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM operations WHERE job IS NOT NULL)",
            [],
            |row| row.get::<_, bool>(0),
        )
        .expect("read")
    })
    .await;
    log.writer().flush_blocking().expect("flush");

    let jobs = next_start(&log).1.take_interrupted_jobs();
    let said: Vec<_> = jobs
        .iter()
        .map(|job| {
            (
                job.started,
                job.summary.items.as_ref().expect("items").names[0].as_str(),
            )
        })
        .collect();
    assert_eq!(said, [(true, "one.mov"), (false, "two.mov")]);
}

/// The history names a job that never got to its first item by the note it wrote, which the log reads on
/// its own: this holds the two spellings together.
#[test]
fn the_history_names_what_was_cut_off_by_the_engines_note() {
    let log = TestOperationLog::opened("interrupted-jobs-history");
    let items = |count: u32, names: &[&str]| OperationSummaryText {
        items: Some(OperationItems {
            count,
            kinds: None,
            names: names.iter().map(|name| (*name).to_string()).collect(),
            from: None,
            to: Some("Backup/Movies".to_string()),
            zip_edit: None,
            extracts: false,
        }),
        ..OperationSummaryText::default()
    };
    let sides = OperationSummaryText {
        source: Some("~/Photos".to_string()),
        destination: Some("Backup/Photos".to_string()),
        items: None,
    };
    for (op_id, operation_type, summary) in [
        ("lone", WriteOperationType::Copy, items(1, &["trip.mov"])),
        ("several", WriteOperationType::Copy, items(3, &[])),
        ("part", WriteOperationType::Sync, sides),
    ] {
        let run = OperationId::from_wire(op_id);
        log.writer()
            .open_operation(row(op_id, OpKind::Copy, 1, None))
            .expect("open");
        let text = serde_json::to_string(&JobSaid {
            operation_type,
            summary,
            extracts: false,
            reverses: None,
        })
        .expect("serializes");
        log.writer().note_job(&run.clone(), JobNote { run, text });
    }
    log.writer().flush_blocking().expect("flush");
    let conn = open_read_connection(log.db()).expect("a connection");
    let read = |conn: &_, op_id: &str| {
        cmdr_operation_log::store::read_operation(conn, &OperationId::from_wire(op_id))
            .expect("read")
            .expect("its row")
            .cut_off
    };
    assert_eq!(read(&conn, "lone"), None, "it still runs");

    let (next, _engine) = next_start(&log);
    let conn = open_read_connection(next.db()).expect("a connection");
    let said = |op_id| {
        let job = read(&conn, op_id).expect("its job");
        (job.in_sync, job.name, job.items, job.to)
    };
    let text = |text: &str| Some(text.to_string());
    assert_eq!(said("lone"), (false, text("trip.mov"), Some(1), text("Backup/Movies")));
    assert_eq!(said("several"), (false, None, Some(3), text("Backup/Movies")));
    assert_eq!(said("part"), (true, text("~/Photos"), None, text("Backup/Photos")));
}

/// The rollback's own note says what it was undoing, since it has no row to say it.
#[test]
fn a_rollback_that_still_waited_is_told_as_one() {
    let log = TestOperationLog::opened("interrupted-jobs-waiting-undo");
    let run = OperationId::from_wire("undo");
    let mut said: JobSaid =
        serde_json::from_str(&said("undo", WriteOperationType::Move, ["Movies", "Backup"]).text).expect("a note");
    said.reverses = Some(OpKind::Move);
    let text = serde_json::to_string(&said).expect("serializes");
    log.writer().note_job(&run.clone(), JobNote { run, text });
    log.writer().flush_blocking().expect("flush");

    let jobs = next_start(&log).1.take_interrupted_jobs();
    assert_eq!(
        (jobs.len(), jobs[0].started, jobs[0].reverses),
        (1, false, Some(OpKind::Move))
    );
    assert_eq!(
        type_and_names(&jobs[0]),
        (WriteOperationType::Move, Some("Movies"), None)
    );
}

#[test]
fn a_cancel_or_a_quit_says_nothing_even_when_the_crash_beats_the_ending() {
    let log = TestOperationLog::opened("interrupted-jobs-stopped");
    let engine = TestOperations::journaling_into(&log);
    let open = |op_id: &str| {
        log.writer()
            .open_operation(row(op_id, OpKind::Copy, 1, None))
            .expect("open")
    };
    for (op_id, rollback) in [("cancelled", false), ("rolled-back", true)] {
        open(op_id);
        engine.register(op_id);
        engine.cancel_write_operation(&OperationId::from_wire(op_id), rollback);
    }
    open("quit");
    engine.register("quit");
    engine.cancel_all_write_operations();
    log.writer().flush_blocking().expect("flush");

    assert!(next_start(&log).1.take_interrupted_jobs().is_empty());
}

/// A synchronize run logs its copies, its deletes, and more, each as its own operation.
#[test]
fn a_synchronize_run_is_one_job_and_the_newest_job_comes_first() {
    let log = TestOperationLog::opened("interrupted-jobs-many");
    let engine = TestOperations::journaling_into(&log);
    let run = engine.new_state();
    run.scope()
        .note_job(said("sync", WriteOperationType::Sync, ["Photos", "Backup"]));
    for (part, kind) in [("sync-copy", OpKind::Copy), ("sync-delete", OpKind::Delete)] {
        WriteOperationState::child_of(&run)
            .scope()
            .open_journal(row(part, kind, 7, None));
    }
    log.writer()
        .open_operation(row("older", OpKind::Move, 5, None))
        .expect("open");
    log.writer().flush_blocking().expect("flush");

    let jobs = next_start(&log).1.take_interrupted_jobs();
    assert_eq!(jobs.len(), 2);
    let expected = (WriteOperationType::Sync, Some("Photos"), Some("Backup"));
    assert_eq!(type_and_names(&jobs[0]), expected);
    assert_eq!(jobs[1].operation_type, WriteOperationType::Move);

    // And a Cancel of the run, which has no row of its own, reaches its parts.
    engine.register_state("sync", run);
    engine.cancel_write_operation(&OperationId::from_wire("sync"), false);
    log.writer().flush_blocking().expect("flush");
    let jobs = next_start(&log).1.take_interrupted_jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].operation_type, WriteOperationType::Move);
}

/// One from before the notes were kept, or whose note doesn't read, still counts its items.
#[test]
fn a_job_without_a_readable_note_goes_by_its_row() {
    for note in [None, Some("{}")] {
        let log = TestOperationLog::opened("interrupted-jobs-bare");
        log.writer()
            .open_operation(row("bare", OpKind::Move, 1, None))
            .expect("open");
        if let Some(text) = note {
            let run = OperationId::from_wire("bare");
            log.writer().note_job(
                &run.clone(),
                JobNote {
                    run,
                    text: text.to_string(),
                },
            );
        }
        log.writer().flush_blocking().expect("flush");
        let job = next_start(&log).1.take_interrupted_jobs().remove(0);
        assert_eq!(job.operation_type, WriteOperationType::Move);
        let items = job.summary.items.expect("its items");
        assert_eq!((items.count, items.names.len(), items.to), (3, 0, None));
    }
}

/// An undo goes the other way, so the folder the first one went to isn't its destination.
#[test]
fn a_cut_off_rollback_names_no_destination() {
    let log = TestOperationLog::opened("interrupted-jobs-undo");
    let writer = log.writer();
    let moved = OperationId::from_wire("moved");
    writer
        .open_operation(row("moved", OpKind::Move, 1, None))
        .expect("open");
    writer.note_job(&moved, said("moved", WriteOperationType::Move, ["a.txt", "Backup"]));
    writer.note_stopped(&moved);
    writer
        .open_operation(row("undo", OpKind::Move, 2, Some("moved")))
        .expect("open");
    writer.flush_blocking().expect("flush");

    let jobs = next_start(&log).1.take_interrupted_jobs();
    assert_eq!((jobs.len(), jobs[0].reverses), (1, Some(OpKind::Move)));
    assert_eq!(
        type_and_names(&jobs[0]),
        (WriteOperationType::Move, Some("a.txt"), None)
    );
}

/// The words in every journal out there: a rename of a field would lose them.
#[test]
fn the_notes_spelling_is_stable() {
    let text = said("x", WriteOperationType::CreateFolder, ["a", "b"]).text;
    assert_eq!(
        text,
        r#"{"operationType":"create_folder","summary":{"source":"a","destination":"b","items":null}}"#
    );
}
