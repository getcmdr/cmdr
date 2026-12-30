//! The test fixture for a live reversal: the production executor over a state a test can reach.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

use super::ReversalRunner;
use crate::event_sinks::OperationEventSink;
use crate::state::WriteOperationState;
use crate::types::{WriteOperationType, WriteProgressEvent};

/// A reversal a test can watch, stop, and park.
///
/// It carries what the manager would have registered — an operation state under a
/// unique id — plus a sink that keeps every frame and the PRODUCTION executor over
/// both. Registering the state is what lets a test stop or pause a running
/// reversal through the very calls the queue window makes
/// (`cancel_write_operation` / `pause_operation`) instead of reaching into the
/// intent atom, which `docs/testing.md` names as the anti-pattern for this hot
/// spot. `pub(crate)` because the planner's end-to-end suite (`planner_tests`)
/// drives the planner and this executor as the pair they are.
pub struct Reversal {
    /// The engine its state is registered in, which the controls ask.
    engine: crate::Operations,
    operation_id: OperationId,
    events: Arc<crate::CollectorEventSink>,
    runner: ReversalRunner,
}

impl Reversal {
    /// A reversal that behaves like a dispatched one: its own `Running` operation,
    /// reporting every frame it's given.
    ///
    /// The unthrottled interval is deliberate: a test that has to CATCH a reversal
    /// mid-file needs to see the bytes move, and an in-memory volume finishes a
    /// megabyte inside any real interval. The throttle itself is pinned separately.
    ///
    /// Registered under `tag` on `engine`, the engine the operation it reverses
    /// ran on; the registration lives as long as that engine does.
    pub fn on(engine: &crate::Operations, tag: &str) -> Self {
        Self::emitting_every(engine, tag, Duration::ZERO)
    }

    /// [`Self::on`] with an explicit progress interval.
    pub(crate) fn emitting_every(engine: &crate::Operations, tag: &str, progress_interval: Duration) -> Self {
        let state = Arc::new(engine.new_operation_state(progress_interval));
        let operation_id = OperationId::from_wire(tag);
        engine.registry().insert(operation_id.clone(), Arc::clone(&state));
        Self::running(crate::Operations::clone(engine), operation_id, state)
    }

    fn running(engine: crate::Operations, operation_id: OperationId, state: Arc<WriteOperationState>) -> Self {
        let events = Arc::new(crate::CollectorEventSink::new());
        let runner = ReversalRunner::new(
            operation_id.clone(),
            WriteOperationType::Move,
            state,
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
        );
        Reversal {
            engine,
            operation_id,
            events,
            runner,
        }
    }

    /// The executor, for `execute_rollback`.
    pub fn runner(&self) -> &ReversalRunner {
        &self.runner
    }

    /// The operation's state, for what a test has a drive or an item answer.
    #[cfg(test)]
    pub(crate) fn state(&self) -> &WriteOperationState {
        &self.runner.state
    }

    /// The id the reversal is registered under: what a test hands to
    /// `cancel_write_operation`, `pause_operation`, or `resume_operation`.
    pub fn op_id(&self) -> &OperationId {
        &self.operation_id
    }

    /// Every progress frame emitted so far, oldest first.
    pub fn frames(&self) -> Vec<WriteProgressEvent> {
        self.events.progress.lock_ignore_poison().clone()
    }

    /// Stop the reversal, through the call the queue window's Cancel makes.
    pub fn stop(&self) {
        self.engine.cancel_write_operation(self.op_id(), false);
    }

    /// Park the reversal, through the call `pause_operation` makes on the live
    /// state (the manager half of that pair only flips the row's status).
    pub fn pause(&self) {
        assert!(
            self.engine.pause_write_operation(self.op_id()),
            "the reversal's state must be registered for a pause to reach it"
        );
    }

    /// Let it go again, through `resume_operation`'s half of the same pair.
    pub fn resume(&self) {
        assert!(
            self.engine.resume_write_operation(self.op_id()),
            "the reversal's state must be registered for a resume to reach it"
        );
    }
}
