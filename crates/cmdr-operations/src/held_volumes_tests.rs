//! An operation that waited in the queue, or looks its volume up part-way, never follows a
//! switched-off share onto what serves it next.
//!
//! The registry swap is the real one's shape: the id answers with another volume over the
//! same files (the OS mount), and a wrong answer would show as those files changing.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;

use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::manager::{OperationDescriptor, OperationSummaryText};
use crate::source_binding::SourceFingerprint;
use crate::testing::{TestOperationLog, TestOperations, app_path_buf, app_paths_of};
use crate::transfer::outage_volume_test_support::{OutageVolume, RenameDrop};
use crate::types::{RollbackSupport, VolumeCopyConfig, WriteOperationConfig, WriteOperationError, WriteOperationType};
use crate::{BulkRenameRow, WriteErrorEvent};
use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{Initiator, OperationId};

const WAIT: Duration = Duration::from_secs(10);
const SHARE: &str = "smb-switched-off";

/// A share on its direct connection, an operation occupying its lane, and the files both
/// connections show.
struct Queue {
    engine: TestOperations,
    files: Arc<InMemoryVolume>,
    direct: Arc<OutageVolume>,
    sink: Arc<CollectorEventSink>,
    release: Option<oneshot::Sender<()>>,
}

impl Queue {
    async fn on(engine: TestOperations) -> Self {
        let files = Arc::new(InMemoryVolume::new("docs").with_space_info(10_000_000, 10_000_000));
        files.create_directory(app_path!("/dir")).await.unwrap();
        for name in ["a.txt", "b.txt"] {
            let path = app_path_buf(&format!("/dir/{name}"));
            files.create_file(&path, name.as_bytes()).await.unwrap();
        }
        let direct = OutageVolume::wrap(Arc::clone(&files), SHARE);
        engine
            .volumes()
            .register(&test_volume_id(SHARE), Arc::clone(&direct) as Arc<dyn Volume>);
        Self {
            engine,
            files,
            direct,
            sink: Arc::new(CollectorEventSink::new()),
            release: None,
        }
    }

    /// Something else is running on the share, so what starts next waits its turn.
    fn occupy(&mut self) {
        let id = OperationId::from_wire("ahead-in-the-queue");
        let (release, released) = oneshot::channel::<()>();
        let settle_id = id.clone();
        self.engine.manager().spawn_managed(
            OperationDescriptor {
                footprint: crate::manager::Footprint::nothing(),
                operation_id: id,
                operation_type: WriteOperationType::Copy,
                lanes: vec![self.direct.lane_key()],
                volume_ids: vec![],
                summary: OperationSummaryText::default(),
                rollback_support: RollbackSupport::Supported,
                preview_id: None,
                reverses: None,
            },
            self.engine.new_state(),
            Box::new(move |ops: crate::Operations| {
                Box::pin(async move {
                    let _ = released.await;
                    ops.manager().on_settled(&settle_id);
                })
            }),
        );
        self.release = Some(release);
    }

    fn events(&self) -> Arc<dyn OperationEventSink> {
        Arc::clone(&self.sink) as Arc<dyn OperationEventSink>
    }

    /// The person switches direct connections off, the OS mount takes the share over, and
    /// then the waiting operation's turn comes.
    async fn switch_off_then_let_it_in(&mut self) {
        self.direct.switch_off();
        self.engine
            .volumes()
            .register(&test_volume_id(SHARE), Arc::clone(&self.files) as Arc<dyn Volume>);
        drop(self.release.take());
        let sink = Arc::clone(&self.sink);
        wait_until_async(WAIT, "the operation to settle", move || {
            !sink.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }

    fn error(&self) -> WriteOperationError {
        let errors: Vec<WriteErrorEvent> = self.sink.errors.lock_ignore_poison().clone();
        assert_eq!(errors.len(), 1, "one failure, and nothing reads as done");
        assert!(self.sink.complete.lock_ignore_poison().is_empty());
        errors[0].error.clone()
    }

    fn assert_stopped_by_the_switch(&self) {
        let error = self.error();
        assert!(
            matches!(&error, WriteOperationError::DirectConnectionOff { .. }),
            "{error:?}"
        );
        assert_eq!(self.direct.reconnect_attempts(), 0, "nothing dialed");
    }

    async fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .files
            .list_directory(app_path!("/dir"), None)
            .await
            .unwrap()
            .into_iter()
            .map(|entry| entry.name.wire().into_owned())
            .collect();
        names.sort();
        names
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_delete_deletes_nothing_over_the_mount() {
    let mut queue = Queue::on(TestOperations::new()).await;
    queue.occupy();
    queue
        .engine
        .delete_files_start(
            queue.events(),
            app_paths_of(["/dir"]),
            WriteOperationConfig::default(),
            Some(test_volume_id(SHARE)),
            Initiator::User,
            None,
        )
        .await
        .expect("it queues");
    queue.switch_off_then_let_it_in().await;
    queue.assert_stopped_by_the_switch();
    assert_eq!(queue.names().await, ["a.txt", "b.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_batch_rename_renames_nothing_over_the_mount() {
    let mut queue = Queue::on(TestOperations::new()).await;
    let source = app_path_buf("/dir/a.txt");
    let row = BulkRenameRow {
        row_id: "1".to_string(),
        expected_fingerprint: SourceFingerprint::capture_remote(queue.files.as_ref(), &source)
            .await
            .expect("the file is there"),
        source,
        destination: app_path_buf("/dir/renamed.txt"),
    };
    queue.occupy();
    crate::testing::start_bulk_rename(
        &queue.engine,
        queue.events(),
        test_volume_id(SHARE),
        vec![row],
        Initiator::User,
    )
    .expect("it queues");
    queue.switch_off_then_let_it_in().await;
    queue.assert_stopped_by_the_switch();
    assert_eq!(queue.names().await, ["a.txt", "b.txt"]);
}

/// From the moment it's registered: what drops while it waits its turn would lead it somewhere
/// else as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_is_held_to_its_place_from_the_queue_until_the_operation_settles() {
    let mut queue = Queue::on(TestOperations::new()).await;
    queue.occupy();
    assert_eq!(queue.files.live_same_place_holds(), 0);
    queue
        .engine
        .delete_files_start(
            queue.events(),
            app_paths_of(["/dir/a.txt"]),
            WriteOperationConfig::default(),
            Some(test_volume_id(SHARE)),
            Initiator::User,
            None,
        )
        .await
        .expect("it queues");
    assert_eq!(queue.files.live_same_place_holds(), 1, "it waits its turn");
    drop(queue.release.take());
    let files = Arc::clone(&queue.files);
    wait_until_async(WAIT, "the place to be let go of", move || {
        files.live_same_place_holds() == 0
    })
    .await;
    assert_eq!(queue.names().await, ["b.txt"], "and only once it's done");
}

/// Something that still works on a canceled operation keeps its state, and must not keep the
/// share's pane disconnected with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn canceling_a_queued_operation_lets_go_of_the_place_at_once() {
    let mut queue = Queue::on(TestOperations::new()).await;
    queue.occupy();
    let started = queue
        .engine
        .delete_files_start(
            queue.events(),
            app_paths_of(["/dir/a.txt"]),
            WriteOperationConfig::default(),
            Some(test_volume_id(SHARE)),
            Initiator::User,
            None,
        )
        .await
        .expect("it queues");
    let id = OperationId::from_wire(&started.operation_id);
    let state = queue.engine.registry().get(&id).expect("it's registered");
    assert_eq!(queue.files.live_same_place_holds(), 1);
    assert!(queue.engine.manager().cancel_if_queued(&id));
    assert_eq!(queue.files.live_same_place_holds(), 0);
    drop(state);
}

/// A share opened again meanwhile is another instance, and an undo looks it up for every item.
#[test]
fn a_volume_found_part_way_is_held_once_and_never_after_the_end() {
    let held = super::HeldVolumes::default();
    let (noted, found) = (
        Arc::new(InMemoryVolume::new("docs")),
        Arc::new(InMemoryVolume::new("docs")),
    );
    held.note(vec![(test_volume_id(SHARE), Arc::clone(&noted) as Arc<dyn Volume>)]);
    let found_volume = Arc::clone(&found) as Arc<dyn Volume>;
    for _ in 0..2 {
        held.hold_to_its_place(&found_volume);
    }
    assert_eq!((noted.live_same_place_holds(), found.live_same_place_holds()), (1, 1));
    held.let_go_of_places();
    held.hold_to_its_place(&found_volume);
    assert_eq!((noted.live_same_place_holds(), found.live_same_place_holds()), (0, 0));
}

/// A queue can stand for hours, and a drive that leaves meanwhile isn't its to keep alive.
#[test]
fn a_volume_nobody_can_switch_off_is_not_held() {
    let held = super::HeldVolumes::default();
    let drive: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("drive"));
    let share: Arc<dyn Volume> = OutageVolume::wrap(Arc::new(InMemoryVolume::new("docs")), SHARE);
    held.note(vec![
        (test_volume_id("drive"), Arc::clone(&drive)),
        (test_volume_id(SHARE), Arc::clone(&share)),
    ]);
    assert_eq!(Arc::strong_count(&drive), 1);
    assert_eq!(Arc::strong_count(&share), 2);
}

/// Two files trading names, cut off at each rename on either side of it. One of them can be left
/// under Cmdr's own dotted name, where nobody would look, so once the mount serves the share it
/// gets a name back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_rename_cut_off_mid_trade_leaves_no_file_under_cmdrs_own_name() {
    for renames_before in 0..3 {
        for side in [RenameDrop::BeforeTheServerSeesIt, RenameDrop::AfterTheServerPerformsIt] {
            let case = format!("after {renames_before}, {side:?}");
            let queue = Queue::on(TestOperations::new()).await;
            let mut rows = Vec::new();
            for (id, from, to) in [("1", "/dir/a.txt", "/dir/b.txt"), ("2", "/dir/b.txt", "/dir/a.txt")] {
                let source = app_path_buf(from);
                rows.push(BulkRenameRow {
                    row_id: id.to_string(),
                    expected_fingerprint: SourceFingerprint::capture_remote(queue.files.as_ref(), &source)
                        .await
                        .expect("the file is there"),
                    source,
                    destination: app_path_buf(to),
                });
            }
            queue.direct.switch_off_at_the_drop();
            queue.direct.drop_at_rename(renames_before, side);
            crate::testing::start_bulk_rename(
                &queue.engine,
                queue.events(),
                test_volume_id(SHARE),
                rows,
                Initiator::User,
            )
            .expect("it starts");
            let sink = Arc::clone(&queue.sink);
            wait_until_async(WAIT, "the batch to settle", move || {
                !sink.settled.lock_ignore_poison().is_empty()
            })
            .await;
            queue.assert_stopped_by_the_switch();

            queue
                .engine
                .volumes()
                .register(&test_volume_id(SHARE), Arc::clone(&queue.files) as Arc<dyn Volume>);
            let visible = async {
                while queue.names().await.iter().any(|name| name.starts_with('.')) {
                    tokio::task::yield_now().await;
                }
            };
            let named = tokio::time::timeout(WAIT, visible).await;
            assert!(named.is_ok(), "{case}: {:?}", queue.names().await);
            assert_eq!(queue.names().await.len(), 2, "{case}: both are there");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_copy_writes_nothing_over_the_mount() {
    let mut queue = Queue::on(TestOperations::new()).await;
    let laptop = Arc::new(InMemoryVolume::new("laptop").with_space_info(10_000_000, 10_000_000));
    laptop.create_file(app_path!("/new.txt"), b"new").await.unwrap();
    queue.occupy();
    crate::testing::copy_between_volumes(
        &queue.engine,
        queue.events(),
        test_volume_id("laptop"),
        laptop,
        app_paths_of(["/new.txt"]),
        test_volume_id(SHARE),
        Arc::clone(&queue.direct) as Arc<dyn Volume>,
        app_path_buf("/dir"),
        VolumeCopyConfig::default(),
        Initiator::User,
        None,
    )
    .await
    .expect("it queues");
    queue.switch_off_then_let_it_in().await;
    queue.assert_stopped_by_the_switch();
    assert_eq!(queue.names().await, ["a.txt", "b.txt"]);
}

/// An undo looks its volumes up item by item, so one that waited behind the switch would
/// otherwise take back files through the mount. Asked for again afterwards, it's a new
/// decision, and it runs on whatever serves the share by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_undo_takes_nothing_back_over_the_mount_and_a_new_one_does() {
    let log = TestOperationLog::opened("switched-off-undo");
    let mut queue = Queue::on(TestOperations::journaling_into(&log)).await;
    let laptop = Arc::new(InMemoryVolume::new("laptop").with_space_info(10_000_000, 10_000_000));
    laptop.create_file(app_path!("/new.txt"), b"new").await.unwrap();
    queue
        .engine
        .volumes()
        .register(&test_volume_id("laptop"), Arc::clone(&laptop) as Arc<dyn Volume>);
    let copy = crate::testing::copy_between_volumes(
        &queue.engine,
        queue.events(),
        test_volume_id("laptop"),
        laptop,
        app_paths_of(["/new.txt"]),
        test_volume_id(SHARE),
        Arc::clone(&queue.direct) as Arc<dyn Volume>,
        app_path_buf("/dir"),
        VolumeCopyConfig::default(),
        Initiator::User,
        None,
    )
    .await
    .expect("it starts");
    let sink = Arc::clone(&queue.sink);
    wait_until_async(WAIT, "the copy to finish", move || {
        !sink.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(queue.names().await, ["a.txt", "b.txt", "new.txt"]);
    log.writer().flush_blocking().expect("the journal flushes");

    queue.occupy();
    let ops = [OperationId::from_wire(copy.operation_id)];
    let (engine, undone, events) = (crate::Operations::clone(&queue.engine), ops.clone(), queue.events());
    let waiting = tokio::spawn(async move { engine.undo_operations(&undone, Initiator::User, events).await });
    let engine = crate::Operations::clone(&queue.engine);
    wait_until_async(WAIT, "the undo to queue", move || engine.list_operations().len() == 2).await;
    queue.direct.switch_off();
    queue
        .engine
        .volumes()
        .register(&test_volume_id(SHARE), Arc::clone(&queue.files) as Arc<dyn Volume>);
    drop(queue.release.take());
    let report = waiting.await.expect("the undo ends");
    assert_eq!(report.restored, 0, "{report:?}");
    assert_eq!(queue.names().await, ["a.txt", "b.txt", "new.txt"]);
    assert_eq!(queue.direct.reconnect_attempts(), 0);

    log.writer().flush_blocking().expect("the journal flushes");
    let again = queue
        .engine
        .undo_operations(&ops, Initiator::User, queue.events())
        .await;
    assert_eq!(again.restored, 1, "{again:?}");
    assert_eq!(queue.names().await, ["a.txt", "b.txt"]);
}
