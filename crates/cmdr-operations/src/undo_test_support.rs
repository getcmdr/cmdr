//! A journaled copy or move through the engine's own starts, undone the way the app undoes it, and
//! the sinks that stop one or answer it: for the cells about an undo that does what it says
//! (`local_undo_tests.rs`, `volume_undo_tests.rs`, `own_rollback_tests.rs`).

use cmdr_fs::testing::test_volume_id;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::query::{OperationDetail, OperationItemView, get_operation};
use cmdr_operation_log::store::{OperationRow, open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::event_sinks::CollectorEventSink;
use crate::host::{OperationEventSink, OwnWrites, SinkDecorator};
use crate::rollback::UndoReport;
use crate::testing::{TestOperationLog, TestOperations};
use crate::types::{
    ConflictResolution, VolumeCopyConfig, WriteCompleteEvent, WriteErrorEvent, WriteOperationPhase, WriteProgressEvent,
};

/// Keeps the row of an operation that failed or left files behind, as the app's sink does.
pub(crate) struct KeepsRows(pub(crate) Arc<CollectorEventSink>, pub(crate) crate::Operations);

impl SinkDecorator for KeepsRows {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.0
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        let id = OperationId::from_wire(event.operation_id.as_str());
        if let list @ Some(_) = event.not_transferred.as_ref() {
            self.1.retain_unfinished(&id, event.operation_type, None, list);
        }
        self.0.emit_complete(event);
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        let id = OperationId::from_wire(event.operation_id.as_str());
        let (error, list) = (Some(&event.error), event.not_transferred.as_ref());
        self.1.retain_unfinished(&id, event.operation_type, error, list);
        self.0.emit_error(event);
    }
}

/// How a transfer runs: its verb, and the ids of the volumes it reads and writes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Route {
    pub(crate) is_move: bool,
    pub(crate) from: &'static str,
    pub(crate) to: &'static str,
}

impl Route {
    pub(crate) fn on_the_disk(is_move: bool) -> Self {
        Self {
            is_move,
            from: "root",
            to: "root",
        }
    }
}

/// An engine journaling into a log of its own, with the local disk registered as `root`.
pub(crate) struct Journaled {
    pub(crate) engine: TestOperations,
    pub(crate) log: TestOperationLog,
    pub(crate) events: Arc<CollectorEventSink>,
}

impl Journaled {
    pub(crate) fn new() -> Self {
        let log = TestOperationLog::opened("undo");
        Self::over(TestOperations::journaling_into(&log), log)
    }

    /// One whose operation is cancelled when it's about to write a path `at` picks.
    pub(crate) fn stopping_at(at: fn(&Path) -> bool) -> Self {
        let log = TestOperationLog::opened("undo");
        let stop = Arc::new(StopAt {
            at,
            engine: OnceLock::new(),
        });
        let engine = TestOperations::with(|b| b.operation_log(log.log().clone()).own_writes(stop.clone()));
        stop.engine.set(engine.clone()).ok().expect("set once");
        Self::over(engine, log)
    }

    /// One that takes every picked item for another disk's, so a local move stages.
    pub(crate) fn between_disks() -> Self {
        let log = TestOperationLog::opened("undo");
        let engine = TestOperations::with(|b| b.operation_log(log.log().clone()).items_on_another_disk(|_| true));
        Self::over(engine, log)
    }

    /// One whose engine `customize` changes any other seam of.
    pub(crate) fn with(customize: impl FnOnce(crate::OperationsBuilder) -> crate::OperationsBuilder) -> Self {
        let log = TestOperationLog::opened("undo");
        let engine = TestOperations::with(|b| customize(b.operation_log(log.log().clone())));
        Self::over(engine, log)
    }

    fn over(engine: TestOperations, log: TestOperationLog) -> Self {
        engine.register_local_root();
        Self {
            engine,
            log,
            events: Arc::new(CollectorEventSink::new()),
        }
    }

    /// Runs one transfer to its end, telling `sink` (which passes everything on to `events`).
    pub(crate) async fn transfer(
        &self,
        route: Route,
        sources: Vec<AppPathBuf>,
        into: &AppPath,
        policy: ConflictResolution,
        sink: Arc<dyn OperationEventSink>,
    ) -> OperationId {
        self.events.settled.lock_ignore_poison().clear();
        let config = VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        };
        let (from, to, into) = (route.from.to_owned(), route.to.to_owned(), into.wire().into_owned());
        let engine = &self.engine;
        let started = if route.is_move {
            engine
                .start_volume_move(
                    sink,
                    test_volume_id(&from),
                    sources,
                    test_volume_id(&to),
                    into,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        } else {
            engine
                .start_volume_copy(
                    sink,
                    test_volume_id(&from),
                    sources,
                    test_volume_id(&to),
                    into,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        };
        cmdr_fs::testing::wait_until_async(Duration::from_secs(5), "the transfer settles", || {
            !self.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        self.log.writer().flush_blocking().expect("the journal drains");
        OperationId::from_wire(started.expect("the transfer starts").operation_id)
    }

    /// Undoes `id` as Undo and "Roll back the rest" do.
    pub(crate) async fn undo(&self, id: &OperationId) -> UndoReport {
        self.engine
            .undo_operations(
                std::slice::from_ref(id),
                Initiator::User,
                Arc::new(CollectorEventSink::new()),
            )
            .await
    }

    /// What the history says of `id`.
    pub(crate) fn row(&self, id: &OperationId) -> OperationRow {
        let conn = open_read_connection(self.log.db()).expect("a read connection");
        read_operation(&conn, id).expect("reads").expect("it's journaled")
    }

    /// The rows of `id`, as the history dialog reads them.
    pub(crate) fn items(&self, id: &OperationId) -> Vec<OperationItemView> {
        self.detail(id).items
    }

    /// `id` as the history dialog reads it.
    pub(crate) fn detail(&self, id: &OperationId) -> OperationDetail {
        let conn = open_read_connection(self.log.db()).expect("a read connection");
        get_operation(&conn, id, 1_000, 0)
            .expect("reads")
            .expect("it's journaled")
    }
}

/// Cancels the running operation, keeping what landed, when it's about to write a path `at` picks.
struct StopAt {
    at: fn(&Path) -> bool,
    engine: OnceLock<crate::Operations>,
}

impl OwnWrites for StopAt {
    fn announce(&self, path: &Path) {
        if (self.at)(path) {
            let engine = self.engine.get().expect("the engine is set before it runs");
            for id in engine.live_operation_ids() {
                engine.cancel_write_operation(&id, false);
            }
        }
    }
}

/// When a [`Clicks`] step is due, and what it does then.
type When = Box<dyn Fn(&WriteProgressEvent) -> bool + Send + Sync>;
type Click = Box<dyn Fn(&crate::Operations, &OperationId) + Send + Sync>;

/// Clicks through a running transfer: each step once, in order, at the first frame it's due.
pub(crate) struct Clicks {
    inner: Arc<CollectorEventSink>,
    engine: crate::Operations,
    steps: Vec<(When, Click)>,
    next: AtomicUsize,
}

impl Clicks {
    pub(crate) fn on(rig: &Journaled) -> Self {
        Self {
            inner: Arc::clone(&rig.events),
            engine: rig.engine.clone(),
            steps: Vec::new(),
            next: AtomicUsize::new(0),
        }
    }

    /// Then, at the first frame that is `when`, does `click`.
    pub(crate) fn then(
        mut self,
        when: impl Fn(&WriteProgressEvent) -> bool + Send + Sync + 'static,
        click: impl Fn(&crate::Operations, &OperationId) + Send + Sync + 'static,
    ) -> Self {
        self.steps.push((Box::new(when), Box::new(click)));
        self
    }

    /// Then cancels at the first frame that is `when`, with or without rollback.
    pub(crate) fn then_cancel(
        self,
        when: impl Fn(&WriteProgressEvent) -> bool + Send + Sync + 'static,
        rollback: bool,
    ) -> Self {
        self.then(when, move |engine, id| {
            engine.cancel_write_operation(id, rollback);
        })
    }
}

/// `items` items are through.
pub(crate) fn landed(items: usize) -> impl Fn(&WriteProgressEvent) -> bool + Send + Sync + 'static {
    move |event| event.phase == WriteOperationPhase::Copying && event.files_done >= items
}

impl SinkDecorator for Clicks {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        let at = self.next.load(Ordering::SeqCst);
        if let Some((when, click)) = self.steps.get(at)
            && when(&event)
            // Frames can come from several tasks at once, and one click is one click.
            && (self.next)
                .compare_exchange(at, at + 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            click(&self.engine, &OperationId::from_wire(event.operation_id.clone()));
        }
        self.inner.emit_progress(event);
    }
}

/// Answers every clash with Overwrite, for this one alone.
pub(crate) struct Overwrites(pub(crate) Arc<CollectorEventSink>, pub(crate) crate::Operations);

impl Overwrites {
    pub(crate) fn on(rig: &Journaled) -> Arc<Self> {
        Arc::new(Self(Arc::clone(&rig.events), rig.engine.clone()))
    }
}

impl SinkDecorator for Overwrites {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.0
    }
    fn emit_conflict(&self, event: crate::conflict_slot::ArmedConflict) {
        let event = event.into_event();
        let id = OperationId::from_wire(event.operation_id);
        let _ = self
            .1
            .resolve_write_conflict(&id, event.conflict_id, ConflictResolution::Overwrite, false);
    }
}
