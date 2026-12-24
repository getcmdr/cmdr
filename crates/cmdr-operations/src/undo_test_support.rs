//! A journaled copy or move through the engine's own starts, undone the way the app undoes it, and
//! the sink that answers it: for the cells about an undo that does what it says
//! (`local_undo_tests.rs`, `volume_undo_tests.rs`).

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::event_sinks::CollectorEventSink;
use crate::host::{OperationEventSink, SinkDecorator};
use crate::rollback::UndoReport;
use crate::testing::{TestOperationLog, TestOperations};
use crate::types::{ConflictResolution, VolumeCopyConfig};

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
                .start_volume_move(sink, from, sources, to, into, config, Initiator::User, None)
                .await
        } else {
            engine
                .start_volume_copy(sink, from, sources, to, into, config, Initiator::User, None)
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
