//! An undo's report comes after its reversal left the queue. A caller acts on the report at once
//! (`operations_rollback` asks the queue whether the next id it's given still runs), so a report
//! that overtook the settle found the finished reversal still listed as running.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, VolumeId};
use cmdr_operation_log::OperationLog;
use cmdr_operation_log::store::operation_log_db_path;
use cmdr_operation_log::types::{Initiator, OperationId};
use futures_util::FutureExt;

use super::analytics_tests::seed_rename;
use super::test_support::*;
use crate::Operations;
use crate::host::testing::{FakeVolumes, RecordingEngineEvents};
use crate::host::{EngineEvents, InstantMutationFact, OperationErrorReport};
use crate::testing::CollectorEventSink;
use crate::types::{
    LeftoversKeptEvent, OperationsChanged, RenamedItemBack, WriteConflictCompareProgressEvent,
    WriteConflictComparedEvent, WriteProgressEvent,
};
use cmdr_operation_log::rollback::RollbackReport;
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::RollbackState;

/// Holds the settling reversal at the moment the queue empties, until the test lets it go.
struct HeldAtTheEmptyQueue {
    reached: Mutex<Option<Sender<()>>>,
    release: Mutex<Receiver<()>>,
}

impl EngineEvents for HeldAtTheEmptyQueue {
    fn operations_changed(&self, snapshot: OperationsChanged) {
        if !snapshot.operations.is_empty() {
            return;
        }
        if let Some(reached) = self.reached.lock_ignore_poison().take() {
            let _ = reached.send(());
            let _ = self.release.lock_ignore_poison().recv_timeout(Duration::from_secs(10));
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
async fn an_undo_reports_once_its_reversal_has_left_the_queue() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log = OperationLog::detached();
    log.open(&operation_log_db_path(dir.path()), &|_| None)
        .expect("open the log");
    let writer = log.writer().expect("an opened log has a writer");
    let (reached_tx, reached) = channel();
    let (release, release_rx) = channel();
    let events = Arc::new(HeldAtTheEmptyQueue {
        reached: Mutex::new(Some(reached_tx)),
        release: Mutex::new(release_rx),
    });
    let volumes = Arc::new(FakeVolumes::default());
    let engine = Operations::builder(volumes.clone(), events).operation_log(log).build();
    let v = Arc::new(InMemoryVolume::new("V"));
    volumes.register(&test_volume_id("v"), v.clone());
    put(&v, "/b.txt", b"data").await;
    seed_rename(&writer, "op", vec![file_unit(0, "v", "/a.txt", "v", "/b.txt", 4)]);

    let undoing = engine.clone();
    let mut undo = tokio::spawn(async move {
        undoing
            .undo_operations(
                &[OperationId::from_wire("op")],
                Initiator::User,
                Arc::new(CollectorEventSink::new()) as _,
            )
            .await
    });
    wait_until_async(Duration::from_secs(10), "the queue to empty", || {
        reached.try_recv().is_ok()
    })
    .await;

    // Still settling, so nobody may hear the outcome yet.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut undo)
            .await
            .is_err(),
        "the undo reported before its reversal finished settling"
    );
    release.send(()).expect("the reversal is waiting");

    assert_eq!(undo.await.expect("the undo runs to its end").restored, 1);
    assert!(engine.list_operations().is_empty());
}

/// A reversal still waiting for its drive never ran, so cancelling it puts the operation
/// back as it was. It stayed `rolling_back` until the next launch, with every new undo
/// refused as already running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_an_undo_that_still_waits_gives_the_operation_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = operation_log_db_path(dir.path());
    let log = OperationLog::detached();
    log.open(&db, &|_| None).expect("open the log");
    let writer = log.writer().expect("an opened log has a writer");
    let pacing = Arc::new(crate::host::testing::SettablePacing::default());
    let volumes = Arc::new(FakeVolumes::default());
    let engine = Operations::builder(volumes.clone(), Arc::new(RecordingEngineEvents::default()))
        .operation_log(log)
        .pacing(Arc::clone(&pacing) as _)
        .build();
    let v = Arc::new(InMemoryVolume::new("V"));
    volumes.register(&test_volume_id("v"), v.clone());
    let state_of = |op: &str| {
        let conn = open_read_connection(&db).expect("read conn");
        let row = read_operation(&conn, &OperationId::from_wire(op))
            .expect("read")
            .expect("the operation");
        row.rollback_state
    };
    for (op, from, to) in [("first", "/a.txt", "/b.txt"), ("second", "/c.txt", "/d.txt")] {
        put(&v, to, b"data").await;
        seed_rename(&writer, op, vec![file_unit(0, "v", from, "v", to, 4)]);
    }
    // The first undo holds the drive, so the second waits in the queue.
    pacing.set_rollback_pace(Some(Duration::from_secs(30)));
    let undo = |op: &str| {
        engine
            .dispatch_rollback(
                &OperationId::from_wire(op),
                Initiator::User,
                None,
                Arc::new(CollectorEventSink::new()) as _,
            )
            .expect("dispatch the undo")
            .inverse_op_id
    };
    let first = undo("first");
    let second = undo("second");
    assert_eq!(state_of("second"), RollbackState::RollingBack);
    // Only its journal rows know which files it takes, so "Start now" asks first.
    assert_eq!(
        engine.start_queued_operation_now(&OperationId::from_wire(second.clone()), false),
        crate::StartNowOutcome::MayShareFiles
    );

    engine.cancel_operation(&OperationId::from_wire(second));

    assert_eq!(state_of("second"), RollbackState::Rollbackable);
    engine.cancel_operation(&OperationId::from_wire(first));
}

/// What the journal said of `op` each time the queue changed.
struct StateAtEveryChange {
    db: std::path::PathBuf,
    op: &'static str,
    said: Mutex<Vec<(usize, RollbackState)>>,
}

impl EngineEvents for StateAtEveryChange {
    fn operations_changed(&self, snapshot: OperationsChanged) {
        let conn = open_read_connection(&self.db).expect("read conn");
        let row = read_operation(&conn, &OperationId::from_wire(self.op))
            .expect("read")
            .expect("the operation");
        let said = (snapshot.operations.len(), row.rollback_state);
        self.said.lock_ignore_poison().push(said);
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

/// "Roll back the rest", cancelled while it waits: the operation is partly rolled back again
/// before the queue says the undo is gone (a history row read on that word shows it), and the
/// next try reverses what's left, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_retry_that_is_cancelled_leaves_a_partial_undo_to_try_again() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = operation_log_db_path(dir.path());
    let log = OperationLog::detached();
    log.open(&db, &|_| None).expect("open the log");
    let writer = log.writer().expect("an opened log has a writer");
    let events = Arc::new(StateAtEveryChange {
        db: db.clone(),
        op: "op",
        said: Mutex::default(),
    });
    let volumes = Arc::new(FakeVolumes::default());
    let v = Arc::new(InMemoryVolume::new("V"));
    volumes.register(&test_volume_id("v"), v.clone());
    put(&v, "/d.txt", b"data").await;
    seed_rename(&writer, "op", vec![file_unit(0, "v", "/c.txt", "v", "/d.txt", 4)]);
    let op = OperationId::from_wire("op");
    writer
        .set_rollback_state(&op, RollbackState::PartiallyRolledBack, None)
        .expect("an earlier try got partway");
    let engine = Operations::builder(volumes.clone(), Arc::clone(&events) as _)
        .operation_log(log)
        .build();
    let undo = || engine.dispatch_rollback(&op, Initiator::User, None, Arc::new(CollectorEventSink::new()) as _);
    let last_said = || events.said.lock_ignore_poison().last().copied();

    // Nothing starts on a drive that's being ejected, so the undo waits.
    volumes.set_ejecting(&test_volume_id("v"), true);
    let waiting = undo().expect("dispatch").inverse_op_id;
    assert_eq!(last_said(), Some((1, RollbackState::RollingBack)));
    assert!(undo().is_err(), "it's already rolling back");

    engine.cancel_operation(&OperationId::from_wire(waiting));

    assert_eq!(last_said(), Some((0, RollbackState::PartiallyRolledBack)));
    volumes.set_ejecting(&test_volume_id("v"), false);
    undo().expect("the operation is free to roll back again");
    wait_until_async(Duration::from_secs(5), "the undo to finish", || {
        last_said() == Some((0, RollbackState::RolledBack))
    })
    .await;
    assert!(exists(&v, "/c.txt").await && !exists(&v, "/d.txt").await);
}

/// A job of two batches, `/a1` to `/b1` and so on first, then `/c1` to `/d1` and so on, and the
/// engine it's undone on. The drive can be told to hold everything back (`set_ejecting`).
struct TwoBatches {
    engine: Operations,
    volumes: Arc<FakeVolumes>,
    pacing: Arc<crate::host::testing::SettablePacing>,
    v: Arc<InMemoryVolume>,
    db: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

/// The job's batches, in the order they were applied.
const BATCHES: [&str; 2] = ["older", "newer"];

impl TwoBatches {
    async fn seeded() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = operation_log_db_path(dir.path());
        let log = OperationLog::detached();
        log.open(&db, &|_| None).expect("open the log");
        let writer = log.writer().expect("an opened log has a writer");
        let pacing = Arc::new(crate::host::testing::SettablePacing::default());
        let volumes = Arc::new(FakeVolumes::default());
        let engine = Operations::builder(volumes.clone(), Arc::new(RecordingEngineEvents::default()))
            .operation_log(log)
            .pacing(Arc::clone(&pacing) as _)
            .build();
        let v = Arc::new(InMemoryVolume::new("V"));
        volumes.register(&test_volume_id("v"), v.clone());
        for (op, from, to) in [(BATCHES[0], "a", "b"), (BATCHES[1], "c", "d")] {
            let mut rows = Vec::new();
            for n in 1..=3 {
                put(&v, &format!("/{to}{n}"), b"data").await;
                rows.push(file_unit(n, "v", &format!("/{from}{n}"), "v", &format!("/{to}{n}"), 4));
            }
            seed_rename(&writer, op, rows);
        }
        Self {
            engine,
            volumes,
            pacing,
            v,
            db,
            _dir: dir,
        }
    }

    /// Undoes the whole job, on a task of its own.
    fn undo(&self) -> tokio::task::JoinHandle<crate::rollback::UndoReport> {
        let engine = self.engine.clone();
        tokio::spawn(async move {
            let ids = BATCHES.map(OperationId::from_wire);
            let sink = Arc::new(CollectorEventSink::new()) as _;
            engine.undo_operations(&ids, Initiator::User, sink).await
        })
    }

    /// Cancels the one undo in the queue, as its row's Cancel does.
    async fn cancel_the_undo(&self) {
        let listed = || self.engine.list_operations();
        wait_until_async(Duration::from_secs(5), "an undo in the queue", || !listed().is_empty()).await;
        let id = listed()[0].operation_id.to_string();
        self.engine.cancel_operation(&OperationId::from_wire(id));
    }

    fn state_of(&self, op: &str) -> RollbackState {
        let conn = open_read_connection(&self.db).expect("read conn");
        let row = read_operation(&conn, &OperationId::from_wire(op))
            .expect("read")
            .expect("the operation");
        row.rollback_state
    }

    async fn holds(&self, names: &[&str]) -> bool {
        for name in names {
            if !exists(&self.v, name).await {
                return false;
            }
        }
        true
    }
}

/// Someone cancels the undo of a job: it stops there, with the older batches as they were. It went
/// on with them, so one click on Cancel stopped one batch of many. Undoing the job again finishes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_one_undo_of_a_job_stops_the_job_there() {
    let job = TwoBatches::seeded().await;
    job.pacing.set_rollback_pace(Some(Duration::from_millis(100)));
    let undoing = job.undo();
    wait_until_async(Duration::from_secs(5), "the first file to be back", || {
        exists(&job.v, "/c3").now_or_never() == Some(true)
    })
    .await;
    job.cancel_the_undo().await;
    let report = undoing.await.expect("the undo ends");

    let said: Vec<_> = report
        .operations
        .iter()
        .map(|op| (op.operation_id.as_str(), op.stopped_early))
        .collect();
    assert_eq!(said, [("newer", true), ("older", true)]);
    assert!(report.operations.iter().all(|op| op.refusal.is_none()), "{report:?}");
    assert!((1..3).contains(&report.restored), "what came back stays: {report:?}");
    assert_eq!(job.state_of("newer"), RollbackState::PartiallyRolledBack);
    assert_eq!(job.state_of("older"), RollbackState::Rollbackable);
    assert_eq!(report.operations[1].final_state, Some(RollbackState::Rollbackable));
    assert!(job.holds(&["/b1", "/b2", "/b3"]).await, "the older batch is as it was");

    job.pacing.set_rollback_pace(None);
    let again = job.undo().await.expect("the undo ends");
    assert_eq!(again.restored, 6 - report.restored, "exactly the rest: {again:?}");
    assert!(job.holds(&["/a1", "/a2", "/a3", "/c1", "/c2", "/c3"]).await);
}

/// The same for one that's still waiting its turn: nothing ran, and the caller hears that it was
/// stopped, ❌ not that there's no such operation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_waiting_undo_of_a_job_stops_the_job_before_it_starts() {
    let job = TwoBatches::seeded().await;
    job.volumes.set_ejecting(&test_volume_id("v"), true);
    let undoing = job.undo();
    job.cancel_the_undo().await;
    let report = tokio::time::timeout(Duration::from_secs(5), undoing)
        .await
        .expect("no older batch waits in its place")
        .expect("the undo ends");

    let stopped = |op: &crate::rollback::undo::OperationUndoOutcome| op.stopped_early && op.refusal.is_none();
    assert!(
        report.operations.len() == 2 && report.operations.iter().all(stopped),
        "{report:?}"
    );
    assert_eq!((report.restored, report.skipped), (0, 0));
    for op in BATCHES {
        assert_eq!(job.state_of(op), RollbackState::Rollbackable, "{op}");
    }
    assert!(job.engine.list_operations().is_empty());
}
