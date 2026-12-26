//! A rename that replaces an existing entry (`force`) journals honestly (#2100):
//! it runs through the move engine's Overwrite path, so its row says it
//! `Overwrote` something, and an undo refuses instead of reporting success over
//! a file that's gone. A case-only self-rename stays an instant rename.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::rollback::RollbackRefusal;
use cmdr_operation_log::store::{OperationRow, open_read_connection, read_operation_items, recent_operations};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, NotRollbackableReason, OperationId, RollbackState};

use crate::OperationEventSink;
use crate::testing::{CollectorEventSink, TestOperationLog, TestOperations, app_path_of, rename_target};

/// How long a test waits for the background move a replacing rename runs as.
const WAIT: Duration = Duration::from_secs(10);

/// An engine that journals into `log` and reports its operations to `sink`, as
/// the app's does, with the local disk registered as the `root` volume.
fn engine(log: &TestOperationLog, sink: &Arc<CollectorEventSink>) -> TestOperations {
    let (log, sink) = (log.log().clone(), Arc::clone(sink));
    let engine = TestOperations::with(move |builder| {
        builder
            .operation_log(log)
            .operation_sinks(Box::new(move || Arc::clone(&sink) as Arc<dyn OperationEventSink>))
    });
    engine.register_local_root();
    engine
}

/// The finished journal row of the operation that renamed `source_name`.
async fn finished_op_naming(log: &TestOperationLog, source_name: &str) -> OperationRow {
    let mut found = None;
    wait_until_async(WAIT, "a finished op naming the renamed source", || {
        let conn = open_read_connection(log.db()).expect("read conn");
        found = recent_operations(&conn, 50).expect("ops").into_iter().find(|op| {
            !matches!(op.execution_status, ExecutionStatus::Queued | ExecutionStatus::Running)
                && read_operation_items(&conn, &OperationId::from_wire(&op.op_id), 10)
                    .expect("items")
                    .iter()
                    .any(|item| item.source_name == source_name)
        });
        found.is_some()
    })
    .await;
    found.expect("the wait returned once it was found")
}

/// The journal says the replaced file is gone, and undo refuses at the gate.
fn assert_undo_refuses(engine: &TestOperations, op: &OperationRow, sink: &Arc<CollectorEventSink>) {
    assert_eq!(op.execution_status, ExecutionStatus::Done);
    assert_eq!(op.rollback_state, RollbackState::NotRollbackable);
    assert_eq!(op.not_rollbackable_reason, Some(NotRollbackableReason::Overwrote));
    let refusal = engine
        .dispatch_rollback(
            &OperationId::from_wire(&op.op_id),
            Initiator::User,
            None,
            Arc::clone(sink) as Arc<dyn OperationEventSink>,
        )
        .expect_err("an undo can't bring the replaced file back");
    assert_eq!(
        refusal,
        RollbackRefusal::NotRollbackable(NotRollbackableReason::Overwrote)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_rename_that_replaces_a_file_is_not_rollbackable() {
    let log = TestOperationLog::opened("rename_replace_local");
    let sink = Arc::new(CollectorEventSink::new());
    let engine = engine(&log, &sink);
    let tmp = cmdr_fs::testing::TestDir::new("rename_replace_local");
    let (old, new) = (tmp.join("replacing-old.txt"), tmp.join("replaced.txt"));
    fs::write(&old, "incoming").unwrap();
    fs::write(&new, "the original").unwrap();

    engine
        .rename_managed(
            app_path_of(&old),
            rename_target(&app_path_of(&new)),
            true,
            "root".to_string(),
            Initiator::User,
        )
        .await
        .expect("a confirmed replace goes ahead");

    let op = finished_op_naming(&log, "replacing-old.txt").await;
    assert!(!old.exists(), "the source moved");
    assert_eq!(fs::read_to_string(&new).unwrap(), "incoming", "it replaced the target");
    assert_undo_refuses(&engine, &op, &sink);
    assert!(!old.exists(), "the refused undo touched nothing");
    assert_eq!(fs::read_to_string(&new).unwrap(), "incoming");
    let only_one: Vec<_> = cmdr_fs::dir_read::read_dir(&tmp).unwrap().flatten().collect();
    assert_eq!(only_one.len(), 1, "no aside or temp left behind: {only_one:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_rename_that_replaces_a_file_is_not_rollbackable() {
    let log = TestOperationLog::opened("rename_replace_volume");
    let sink = Arc::new(CollectorEventSink::new());
    let engine = engine(&log, &sink);
    let volume = Arc::new(InMemoryVolume::new("Testnas"));
    volume.create_directory(app_path!("/dir")).await.unwrap();
    volume.create_file(app_path!("/dir/a.txt"), b"incoming").await.unwrap();
    volume
        .create_file(app_path!("/dir/b.txt"), b"the original")
        .await
        .unwrap();
    engine
        .volumes()
        .register("testnas-replace", Arc::clone(&volume) as Arc<dyn Volume>);

    engine
        .rename_managed(
            app_path!("/dir/a.txt").to_owned(),
            rename_target(app_path!("/dir/b.txt")),
            true,
            "testnas-replace".to_string(),
            Initiator::User,
        )
        .await
        .expect("a confirmed replace goes ahead");

    let op = finished_op_naming(&log, "a.txt").await;
    assert!(!volume.exists(app_path!("/dir/a.txt")).await, "the source moved");
    assert_eq!(
        volume.get_metadata(app_path!("/dir/b.txt")).await.unwrap().size,
        Some(8)
    );
    assert_undo_refuses(&engine, &op, &sink);
    assert!(
        !volume.exists(app_path!("/dir/a.txt")).await,
        "the refused undo touched nothing"
    );
}

/// A confirmed replace of a FOLDER stays an instant rename, never a move: a move
/// would merge into it. The rename refuses a folder that holds something, and one
/// it replaced (an empty one) is gone, so the journal says it overwrote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_rename_onto_an_empty_folder_says_it_overwrote() {
    let log = TestOperationLog::opened("rename_force_folder");
    let sink = Arc::new(CollectorEventSink::new());
    let engine = engine(&log, &sink);
    let tmp = cmdr_fs::testing::TestDir::new("rename_force_folder");
    let (old, empty, full) = (
        tmp.join("folder-old"),
        tmp.join("folder-empty"),
        tmp.join("folder-full"),
    );
    fs::create_dir(&old).unwrap();
    fs::write(old.join("kept.txt"), "inside").unwrap();
    fs::create_dir(&empty).unwrap();
    fs::create_dir(&full).unwrap();
    fs::write(full.join("theirs.txt"), "theirs").unwrap();

    let onto_full = engine
        .rename_managed(
            app_path_of(&old),
            rename_target(&app_path_of(&full)),
            true,
            "root".to_string(),
            Initiator::User,
        )
        .await;
    assert!(onto_full.is_err(), "a folder that holds something isn't replaced");
    assert_eq!(fs::read_to_string(full.join("theirs.txt")).unwrap(), "theirs");
    assert!(!full.join("kept.txt").exists(), "nor merged into");

    engine
        .rename_managed(
            app_path_of(&old),
            rename_target(&app_path_of(&empty)),
            true,
            "root".to_string(),
            Initiator::User,
        )
        .await
        .expect("an empty folder gives way");
    let op = finished_op_naming(&log, "folder-old").await;
    assert_eq!(fs::read_to_string(empty.join("kept.txt")).unwrap(), "inside");
    assert!(sink.settled.lock().unwrap().is_empty(), "no background move ran");
    assert_undo_refuses(&engine, &op, &sink);
}

/// A forced rename onto a free name replaces nothing, so its undo stays on offer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_rename_onto_a_free_name_stays_rollbackable() {
    let log = TestOperationLog::opened("rename_force_free");
    let sink = Arc::new(CollectorEventSink::new());
    let engine = engine(&log, &sink);
    let tmp = cmdr_fs::testing::TestDir::new("rename_force_free");
    let (old, new) = (tmp.join("forced-free-old.txt"), tmp.join("forced-free-new.txt"));
    fs::write(&old, "content").unwrap();

    engine
        .rename_managed(
            app_path_of(&old),
            rename_target(&app_path_of(&new)),
            true,
            "root".to_string(),
            Initiator::User,
        )
        .await
        .expect("rename");

    let op = finished_op_naming(&log, "forced-free-old.txt").await;
    assert_eq!(op.execution_status, ExecutionStatus::Done);
    assert_eq!(op.rollback_state, RollbackState::Rollbackable);
    assert_eq!(fs::read_to_string(&new).unwrap(), "content");
}

/// A forced case-only rename lands on its own entry (one entry on a
/// case-insensitive disk) and stays the instant, rollbackable rename it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_case_only_rename_stays_an_instant_rename() {
    let log = TestOperationLog::opened("rename_force_case_only");
    let sink = Arc::new(CollectorEventSink::new());
    let engine = engine(&log, &sink);
    let tmp = cmdr_fs::testing::TestDir::new("rename_force_case_only");
    let (old, new) = (tmp.join("case-only.txt"), tmp.join("Case-Only.txt"));
    fs::write(&old, "content").unwrap();

    engine
        .rename_managed(
            app_path_of(&old),
            rename_target(&app_path_of(&new)),
            true,
            "root".to_string(),
            Initiator::User,
        )
        .await
        .expect("a case-only rename lands");

    let op = finished_op_naming(&log, "case-only.txt").await;
    assert_eq!(op.execution_status, ExecutionStatus::Done);
    assert_eq!(op.rollback_state, RollbackState::Rollbackable);
    let names: Vec<String> = cmdr_fs::dir_read::read_dir(&tmp)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["Case-Only.txt".to_string()], "one entry, newly spelled");
    assert_eq!(fs::read_to_string(&new).unwrap(), "content");
}
