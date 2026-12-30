//! The journal says how an operation ended BEFORE the queue drops it. The Operation
//! log re-reads a row the moment `operations-changed` no longer lists it, so a row
//! that still read `running` then would stay that way on screen.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeId};
use cmdr_operation_log::OperationLog;
use cmdr_operation_log::rollback::RollbackReport;
use cmdr_operation_log::store::{open_read_connection, operation_log_db_path, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};

use crate::Operations;
use crate::host::testing::FakeVolumes;
use crate::host::{EngineEvents, InstantMutationFact, OperationErrorReport};
use crate::testing::{CollectorEventSink, compress_start, rename_target};
use crate::types::{
    ConflictResolution, LeftoversKeptEvent, OperationsChanged, RenamedItemBack, WriteConflictCompareProgressEvent,
    WriteConflictComparedEvent, WriteProgressEvent,
};

/// What the journal said about each operation when the queue stopped listing it.
struct JournalAsTheyLeave {
    db: PathBuf,
    listed: Mutex<BTreeSet<String>>,
    left: Mutex<Vec<Option<(OpKind, ExecutionStatus)>>>,
}

impl EngineEvents for JournalAsTheyLeave {
    fn operations_changed(&self, snapshot: OperationsChanged) {
        let now: BTreeSet<String> = snapshot.operations.into_iter().map(|op| op.operation_id).collect();
        let before = std::mem::replace(&mut *self.listed.lock_ignore_poison(), now.clone());
        for gone in before.difference(&now) {
            let conn = open_read_connection(&self.db).expect("read conn");
            let row = read_operation(&conn, &OperationId::from_wire(gone)).expect("read");
            let ending = row.map(|row| (row.kind, row.execution_status));
            self.left.lock_ignore_poison().push(ending);
        }
    }
    fn volumes_busy_changed(&self, _: Vec<VolumeId>) {}
    fn transfer_started(&self, _: &[VolumeId]) {}
    fn transfer_finished(&self, _: &[VolumeId]) {}
    fn renamed_item_back(&self, _: RenamedItemBack) {}
    fn leftovers_kept(&self, _: LeftoversKeptEvent) {}
    fn item_left(&self, _place: &cmdr_fs::app_path::AppPath) {}
    fn instant_mutation_settled(&self, _: InstantMutationFact) {}
    fn rollback_settled(&self, _: Initiator, _: bool, _: &RollbackReport) {}
    fn error_report(&self, _: OperationErrorReport) {}
    fn scan_wait_progress(&self, _: WriteProgressEvent) {}
    fn conflict_compare_progress(&self, _: WriteConflictCompareProgressEvent) {}
    fn conflict_compared(&self, _: WriteConflictComparedEvent) {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_operation_leaves_the_queue_with_its_ending_journaled() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = operation_log_db_path(dir.path());
    let log = OperationLog::detached();
    log.open(&db, &|_| None).expect("open the log");
    let events = Arc::new(JournalAsTheyLeave {
        db,
        listed: Mutex::default(),
        left: Mutex::default(),
    });
    let volumes = Arc::new(FakeVolumes::default());
    let engine = Operations::builder(volumes.clone(), Arc::clone(&events) as _)
        .operation_log(log)
        .build();
    let server = Arc::new(InMemoryVolume::new("Server"));
    volumes.register(&test_volume_id("server"), Arc::clone(&server) as Arc<dyn Volume>);
    let on_server = Some("server".to_string());
    let root = app_path!("/").to_owned();

    let folder = engine.create_directory_managed(
        on_server.clone().map(VolumeId::from_wire),
        root.clone(),
        "new".into(),
        Initiator::User,
    );
    folder.await.expect("a new folder");
    let file = engine.create_file_managed(
        on_server.clone().map(VolumeId::from_wire),
        root.clone(),
        "a.txt".into(),
        Initiator::User,
    );
    file.await.expect("a new file");
    let taken = engine.create_file_managed(
        on_server.map(VolumeId::from_wire),
        root,
        "a.txt".into(),
        Initiator::User,
    );
    taken.await.expect_err("a taken name");
    engine
        .rename_managed(
            app_path!("/a.txt").to_owned(),
            rename_target(app_path!("/b.txt")),
            false,
            test_volume_id("server"),
            Initiator::User,
        )
        .await
        .expect("a rename");
    compress_start(
        &engine,
        Arc::new(CollectorEventSink::new()) as _,
        server,
        vec![PathBuf::from("/b.txt")],
        dir.path().join("b.zip"),
        test_volume_id("local"),
        ConflictResolution::Stop,
        0,
        None,
        None,
        Initiator::User,
    )
    .await
    .expect("start a compress");
    wait_until_async(Duration::from_secs(5), "every operation to leave", || {
        events.left.lock_ignore_poison().len() == 5
    })
    .await;

    assert_eq!(
        *events.left.lock_ignore_poison(),
        [
            Some((OpKind::CreateFolder, ExecutionStatus::Done)),
            Some((OpKind::CreateFile, ExecutionStatus::Done)),
            Some((OpKind::CreateFile, ExecutionStatus::Failed)),
            Some((OpKind::Rename, ExecutionStatus::Done)),
            Some((OpKind::ArchiveEdit, ExecutionStatus::Done)),
        ]
    );
}
