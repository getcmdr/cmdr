//! A stop while an operation still prepares says `write-cancelled` once and changes nothing, in
//! every engine: counting (a move to another disk, a delete), an agent's walk for protected
//! entries (a rename, a trash), and a volume's first step. Without that event the dialog waits
//! for good. A copy's own places: `copy_cancel_before_first_file_tests.rs`. The stop comes from
//! the step itself, so no cell waits on a clock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::rollback::VolumeLookup;
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId};

use crate::OperationsBuilder;
use crate::event_sinks::CollectorEventSink;
use crate::host::{Grounds, OperationEventSink, ProtectedEntries, SinkDecorator};
use crate::testing::{TestOperationLog, TestOperations, app_path_of, app_paths_of};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::{
    CancelRollbackOutcome, StartAnswers, VolumeCopyConfig, WriteOperationConfig, WriteOperationError,
    WriteOperationPhase, WriteOperationStartResult, WriteProgressEvent,
};

/// An engine journaling into its own log, and what its one operation said.
struct Rig {
    log: TestOperationLog,
    engine: TestOperations,
    heard: Arc<CollectorEventSink>,
}

impl Rig {
    fn new(customize: impl FnOnce(OperationsBuilder) -> OperationsBuilder) -> Self {
        let log = TestOperationLog::opened("cancel-while-preparing");
        let engine = TestOperations::with(|builder| customize(builder.operation_log(log.log().clone())));
        engine.register_local_root();
        Self {
            log,
            engine,
            heard: Arc::new(CollectorEventSink::new()),
        }
    }

    /// Passes everything on, and stops the operation at its first word about counting.
    fn stopping_the_count(&self, rollback: bool) -> Arc<dyn OperationEventSink> {
        Arc::new(StopsTheCount {
            engine: (*self.engine).clone(),
            inner: Arc::clone(&self.heard),
            rollback,
        })
    }

    async fn assert_said_so(&self, started: Result<WriteOperationStartResult, WriteOperationError>, what: &str) {
        let started = started.unwrap_or_else(|error| panic!("{what} starts: {error:?}"));
        wait_until_async(Duration::from_secs(10), "the operation to settle", || {
            !self.heard.settled.lock_ignore_poison().is_empty()
        })
        .await;
        let cancelled = self.heard.cancelled.lock_ignore_poison();
        assert_eq!(cancelled.len(), 1, "{what}: one write-cancelled");
        assert_eq!(cancelled[0].operation_id, started.operation_id, "{what}");
        assert_eq!(cancelled[0].operation_type, started.operation_type, "{what}");
        assert_eq!(cancelled[0].files_processed, 0, "{what}");
        assert_ne!(
            cancelled[0].rollback.outcome,
            CancelRollbackOutcome::PartiallyRolledBack,
            "{what}"
        );
        assert!(self.heard.complete.lock_ignore_poison().is_empty(), "{what}");
        assert!(self.heard.errors.lock_ignore_poison().is_empty(), "{what}");
        self.log.writer().flush_blocking().expect("the journal drains");
        let conn = open_read_connection(self.log.db()).expect("the log reads");
        let row = read_operation(&conn, &OperationId::from_wire(&started.operation_id))
            .expect("the log reads")
            .expect("journaled");
        assert_eq!(row.execution_status, ExecutionStatus::Canceled, "{what}");
    }
}

struct StopsTheCount {
    engine: crate::Operations,
    inner: Arc<CollectorEventSink>,
    rollback: bool,
}

impl SinkDecorator for StopsTheCount {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        if event.phase == WriteOperationPhase::Scanning {
            let id = OperationId::from_wire(event.operation_id.as_str());
            self.engine.cancel_write_operation(&id, self.rollback);
        }
        self.inner.emit_progress(event);
    }
}

/// Protects nothing, and stops the running operation at the first entry an agent's walk asks about.
#[derive(Default)] // DEFAULT-OK: the engine comes once it's built.
struct StopsTheWalk(OnceLock<crate::Operations>);

impl ProtectedEntries for StopsTheWalk {
    fn sits_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        let engine = self.0.get().expect("the engine is set before it runs");
        for id in engine.live_operation_ids() {
            engine.cancel_write_operation(&id, false);
        }
        Grounds::NONE
    }
    fn lands_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds::NONE
    }
}

/// `from/album/{a.txt, inner/b.txt}` and an empty `to/`.
fn tree() -> (TestDir, PathBuf, PathBuf) {
    let dir = TestDir::new("cancel_while_preparing");
    let (album, to) = (dir.join("from/album"), dir.join("to"));
    std::fs::create_dir_all(album.join("inner")).expect("seed");
    std::fs::create_dir(&to).expect("seed");
    std::fs::write(album.join("a.txt"), b"a").expect("seed");
    std::fs::write(album.join("inner/b.txt"), b"b").expect("seed");
    (dir, album, to)
}

fn assert_untouched(album: &Path, to: &Path) {
    assert_eq!(std::fs::read(album.join("a.txt")).expect("a.txt stays"), b"a");
    assert_eq!(std::fs::read(album.join("inner/b.txt")).expect("b.txt stays"), b"b");
    assert_eq!(std::fs::read_dir(to).expect("reads").count(), 0, "nothing arrived");
}

async fn move_on_the_disk(
    rig: &Rig,
    sink: Arc<dyn OperationEventSink>,
    album: &Path,
    to: &Path,
    answers: Option<StartAnswers>,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        answers,
        ..VolumeCopyConfig::default()
    };
    let (root, sources) = ("root".to_owned(), vec![app_path_of(album)]);
    let into = app_path_of(to).wire().into_owned();
    rig.engine
        .start_volume_move(sink, root.clone(), sources, root, into, config, Initiator::User, None)
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_to_another_disk_stopped_while_it_counts_says_so() {
    for rollback in [false, true] {
        let rig = Rig::new(|builder| builder.items_on_another_disk(|_| true));
        let (_dir, album, to) = tree();
        let started = move_on_the_disk(&rig, rig.stopping_the_count(rollback), &album, &to, None).await;
        rig.assert_said_so(started, &format!("a staged move, rollback {rollback}"))
            .await;
        assert_untouched(&album, &to);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_stopped_while_it_counts_says_so() {
    let rig = Rig::new(|builder| builder);
    let (_dir, album, to) = tree();
    let config = WriteOperationConfig {
        progress_interval_ms: 0,
        ..WriteOperationConfig::default()
    };
    let started = rig
        .engine
        .delete_files_start(
            rig.stopping_the_count(false),
            app_paths_of(std::slice::from_ref(&album)),
            config,
            None,
            Initiator::User,
            None,
        )
        .await;
    rig.assert_said_so(started, "a delete").await;
    assert_untouched(&album, &to);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_rename_and_trash_stopped_in_their_walk_say_so() {
    for trash in [false, true] {
        let rules = Arc::new(StopsTheWalk::default());
        let rig = Rig::new(|builder| builder.protected_entries(Arc::clone(&rules) as Arc<_>));
        rules.0.set((*rig.engine).clone()).ok().expect("set once");
        let (_dir, album, to) = tree();
        #[cfg(target_os = "macos")]
        let _cleanup = crate::testing::TrashCleanup::of(std::slice::from_ref(&album));
        let sink = Arc::clone(&rig.heard) as Arc<dyn OperationEventSink>;
        let answers = Some(StartAnswers::skipping_clashes());
        let started = if trash {
            let config = WriteOperationConfig {
                answers,
                ..WriteOperationConfig::default()
            };
            let picked = app_paths_of(std::slice::from_ref(&album));
            rig.engine
                .trash_files_start(sink, picked, None, config, Initiator::Agent, None)
                .await
        } else {
            move_on_the_disk(&rig, sink, &album, &to, answers).await
        };
        rig.assert_said_so(started, if trash { "a trash" } else { "a rename" })
            .await;
        assert_untouched(&album, &to);
    }
}

/// The share left while the transfer made its folder, and the person stopped the wait
/// (`through_outages` answers that call's error as the cancel it was).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transfer_between_volumes_stopped_at_its_first_step_says_so() {
    for (is_move, from) in [(false, "from"), (true, "from"), (true, "to")] {
        let what = format!("from {from}, is a move: {is_move}");
        let rig = Rig::new(|builder| builder);
        let inner = |id: &str| Arc::new(InMemoryVolume::new(id).with_space_info(10_000_000, 10_000_000));
        let to = FaultyVolume::wrapping(inner("to"))
            .failing_call(FaultyOp::CreateDirectory, 1, VolumeError::Cancelled("stopped".into()))
            .arc();
        rig.engine.volumes().register("to", Arc::clone(&to) as Arc<dyn Volume>);
        rig.engine.volumes().register("from", inner("from"));
        let source = AppPath::from_normalized("/a.txt").expect("canonical");
        let volume = rig.engine.volumes().get(from).expect("registered");
        volume.create_file(source, b"a").await.expect("seed");
        let sink = Arc::clone(&rig.heard) as Arc<dyn OperationEventSink>;
        let (config, sources) = (VolumeCopyConfig::default(), vec![source.to_owned()]);
        let (from, into) = (from.to_owned(), "/new".to_owned());
        let started = if is_move {
            rig.engine
                .start_volume_move(sink, from, sources, "to".into(), into, config, Initiator::User, None)
                .await
        } else {
            rig.engine
                .start_volume_copy(sink, from, sources, "to".into(), into, config, Initiator::User, None)
                .await
        };
        rig.assert_said_so(started, &what).await;
        assert!(to.fault_fired(FaultyOp::CreateDirectory), "{what}");
        assert!(volume.exists(source).await, "{what}: the original stays");
    }
}
