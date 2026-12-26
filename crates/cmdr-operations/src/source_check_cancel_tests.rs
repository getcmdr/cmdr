//! An operation cancelled while its sources are checked says "cancelled" in both places that
//! speak: on screen and in the history (#2250). One cell per route that runs the check
//! (`source_binding.rs`), each through its real start with a journal behind it: every source
//! changed since it was reviewed, and the cancel lands while the check says so. The same run
//! without the cancel is the control: nothing left to do is `Done`.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId};

use crate::event_sinks::CollectorEventSink;
use crate::host::{OperationEventSink, SinkDecorator};
use crate::source_binding::{ExpectedSources, LocalContent, RemoteContent, SourceFingerprint};
use crate::testing::{TestOperationLog, TestOperations, app_path_of};
use crate::types::{VolumeCopyConfig, WriteOperationConfig, WriteOperationStartResult, WriteSourceItemDoneEvent};

const WAIT: Duration = Duration::from_secs(10);

/// Cancels the operation the moment it reports its first source, when `cancels`.
struct CancelsOnTheFirstSource {
    engine: crate::Operations,
    inner: Arc<CollectorEventSink>,
    cancels: bool,
}

impl SinkDecorator for CancelsOnTheFirstSource {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        if self.cancels {
            self.engine
                .cancel_write_operation(&OperationId::from_wire(event.operation_id.as_str()), false);
        }
        self.inner.emit_source_item_done(event);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    LocalCopy,
    LocalMove,
    LocalTrash,
    LocalDelete,
    VolumeCopy,
    VolumeMove,
    VolumeMoveWithin,
    VolumeDelete,
}

const ROUTES: [Route; 8] = [
    Route::LocalCopy,
    Route::LocalMove,
    Route::LocalTrash,
    Route::LocalDelete,
    Route::VolumeCopy,
    Route::VolumeMove,
    Route::VolumeMoveWithin,
    Route::VolumeDelete,
];

/// A binding `source` can't meet: it was reviewed as a folder, and it's a file.
fn reviewed_as_a_folder(source: &AppPath, local: bool) -> Option<ExpectedSources> {
    let fingerprint = if local {
        SourceFingerprint::Local {
            id: None,
            content: LocalContent::Directory,
        }
    } else {
        SourceFingerprint::Remote {
            normalized_path: source.wire().into_owned(),
            content: RemoteContent::Directory,
        }
    };
    Some(ExpectedSources::new([(source.to_owned(), fingerprint)]))
}

async fn start(
    route: Route,
    engine: &TestOperations,
    events: Arc<dyn OperationEventSink>,
    source: AppPathBuf,
    destination: String,
    changed: bool,
) -> WriteOperationStartResult {
    let local = matches!(
        route,
        Route::LocalCopy | Route::LocalMove | Route::LocalTrash | Route::LocalDelete
    );
    let expected = if changed {
        reviewed_as_a_folder(&source, local)
    } else {
        None
    };
    let (from, to) = match route {
        _ if local => ("root", "root"),
        Route::VolumeMoveWithin => ("one", "one"),
        _ => ("one", "two"),
    };
    let (sources, by) = (vec![source], Initiator::Agent);
    match route {
        Route::LocalCopy | Route::VolumeCopy => {
            let config = VolumeCopyConfig::default();
            engine
                .start_volume_copy(
                    events,
                    from.into(),
                    sources,
                    to.into(),
                    destination,
                    config,
                    by,
                    expected,
                )
                .await
        }
        Route::LocalMove | Route::VolumeMove | Route::VolumeMoveWithin => {
            let config = VolumeCopyConfig::default();
            engine
                .start_volume_move(
                    events,
                    from.into(),
                    sources,
                    to.into(),
                    destination,
                    config,
                    by,
                    expected,
                )
                .await
        }
        Route::LocalTrash => {
            let config = WriteOperationConfig::default();
            engine
                .trash_files_start(events, sources, None, config, by, expected)
                .await
        }
        Route::LocalDelete | Route::VolumeDelete => {
            let config = WriteOperationConfig::default();
            engine
                .delete_files_start(events, sources, config, Some(from.into()), by, expected)
                .await
        }
    }
    .expect("it starts")
}

/// Runs `route` over one source to its end, `changed` since it was reviewed or not reviewed at
/// all, and answers what the sink heard and what the journal holds.
async fn run(route: Route, changed: bool, cancels: bool) -> (Arc<CollectorEventSink>, ExecutionStatus) {
    let log = TestOperationLog::new("source-check-cancel");
    let engine = TestOperations::journaling_into(&log);
    engine.register_local_root();
    let dir = TestDir::new("source_check_cancel");
    let on_disk = dir.join("a.txt");
    std::fs::write(&on_disk, b"a").expect("seed");
    for id in ["one", "two"] {
        let volume = InMemoryVolume::new(id).with_space_info(10_000_000, 10_000_000);
        volume.create_directory(app_path!("/from")).await.expect("seed");
        volume.create_directory(app_path!("/to")).await.expect("seed");
        volume.create_file(app_path!("/from/a.txt"), b"a").await.expect("seed");
        engine.volumes().register(id, Arc::new(volume) as Arc<dyn Volume>);
    }
    let (source, destination) = match route {
        Route::LocalCopy | Route::LocalMove | Route::LocalTrash | Route::LocalDelete => {
            (app_path_of(&on_disk), app_path_of(&dir.join("to")).into_string())
        }
        _ => (app_path!("/from/a.txt").to_owned(), "/to".to_string()),
    };
    let collector = Arc::new(CollectorEventSink::new());
    let events: Arc<dyn OperationEventSink> = Arc::new(CancelsOnTheFirstSource {
        engine: (*engine).clone(),
        inner: Arc::clone(&collector),
        cancels,
    });

    let started = start(route, &engine, events, source, destination, changed).await;
    wait_until_async(WAIT, "the operation to settle", || {
        !collector.settled.lock_ignore_poison().is_empty()
    })
    .await;

    assert!(!changed || on_disk.exists(), "{route:?}: nothing touched the source");
    let conn = open_read_connection(log.db()).expect("the log reads");
    let row = read_operation(&conn, &OperationId::from_wire(&started.operation_id))
        .expect("the log reads")
        .expect("the operation is journaled");
    (collector, row.execution_status)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_the_sources_are_checked_is_journaled_as_canceled_on_every_route() {
    for route in ROUTES {
        let (events, journaled) = run(route, true, true).await;

        assert_eq!(journaled, ExecutionStatus::Canceled, "{route:?}");
        assert_eq!(events.cancelled.lock_ignore_poison().len(), 1, "{route:?}: one cancel");
        assert!(events.complete.lock_ignore_poison().is_empty(), "{route:?}");
        assert!(events.errors.lock_ignore_poison().is_empty(), "{route:?}");
    }
}

/// The control: a check that leaves nothing to do, with nobody cancelling, is a done operation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_that_leaves_nothing_to_do_is_journaled_as_done_on_every_route() {
    for route in ROUTES {
        let (events, journaled) = run(route, true, false).await;

        assert_eq!(journaled, ExecutionStatus::Done, "{route:?}");
        assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{route:?}: one complete");
        assert!(events.cancelled.lock_ignore_poison().is_empty(), "{route:?}");
        assert!(events.errors.lock_ignore_poison().is_empty(), "{route:?}");
    }
}

/// ❗ A cancel that lands once the last item is done has nothing left to stop: the operation did
/// everything it was asked, so both places say done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_after_the_last_item_is_done_still_reads_as_done_on_every_route() {
    for route in ROUTES {
        let (events, journaled) = run(route, false, true).await;

        // Its original is still in both places: a Stop before the closing barrier keeps it.
        if route == Route::VolumeMove {
            assert_eq!(journaled, ExecutionStatus::Canceled, "{route:?}");
            continue;
        }
        assert_eq!(journaled, ExecutionStatus::Done, "{route:?}");
        assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{route:?}: one complete");
        assert!(events.cancelled.lock_ignore_poison().is_empty(), "{route:?}");
        assert!(events.errors.lock_ignore_poison().is_empty(), "{route:?}");
    }
}
