//! A reversal's start: gated and claimed by the operation log, queued as a managed operation, and
//! run with the engine's hands ([`ReversalRunner`]). See the parent's docs for the two entry points.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::volume::DEFAULT_VOLUME_ID;
use cmdr_operation_log::query::RollbackSelection;
use cmdr_operation_log::rollback::{
    InversePlan, RollbackDispatch, RollbackRefusal, RollbackReport, check_rollbackable,
    execute_rollback_with_selection, inverse_kind, rollback_operation_with_selection,
};
use cmdr_operation_log::store::{OperationRow, open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, OpKind, OperationId};
use cmdr_operation_log::writer::OperationLogWriter;
use tokio::sync::oneshot;

use super::operation_lookup::OperationLookup;
use super::{EditedFile, ReversalRunner, edited_file, write_op_type};
use crate::event_sinks::OperationEventSink;
use crate::manager::{Footprint, ManagedTaskGuard, OperationDescriptor, OperationSummaryText};
use crate::transfer::original_look::OriginalLook;
use crate::types::DEFAULT_PROGRESS_INTERVAL_MS;

/// Held by a reversal's start until it runs. Dropped unrun (cancelled while it waited in
/// the queue), it gives the claimed operation back: nothing else would, and it read
/// `rolling_back`, refusing every new undo, until the next launch's reconcile. Whoever waits for
/// its report hears that it was stopped.
struct UnrunReversal {
    writer: OperationLogWriter,
    /// The operation as the gate read it; `None` once the reversal runs and owns its ending.
    original: Option<OperationRow>,
    report: Option<oneshot::Sender<RollbackReport>>,
}

impl UnrunReversal {
    /// The reversal runs from here, and reports to the caller itself.
    fn starts(mut self) -> Option<oneshot::Sender<RollbackReport>> {
        self.original = None;
        self.report.take()
    }
}

impl Drop for UnrunReversal {
    fn drop(&mut self) {
        let Some(original) = &self.original else { return };
        // The gate admits only `rollbackable` and `partially_rolled_back`, so the state it
        // read is the one to go back to.
        let op_id = OperationId::from_wire(original.op_id.as_str());
        if let Err(e) = self.writer.set_rollback_state(&op_id, original.rollback_state, None) {
            log::warn!(target: "operation_log", "rollback: giving back an unrun claim failed: {e}");
        }
        if let Some(report) = self.report.take() {
            // Nobody looked at an item, and the operation is as it was.
            let _ = report.send(RollbackReport {
                reversed: 0,
                skipped: 0,
                left_out: 0,
                skips: Vec::new(),
                canceled: true,
                stopped_early: true,
                final_state: original.rollback_state,
                not_sure: Vec::new(),
            });
        }
    }
}

/// What a dispatched reversal is handed beyond the plan, and who hears of its end.
// DEFAULT-OK: a plain Roll back: nobody waits for it, and a changed file stays.
#[derive(Default)]
pub(super) struct Ends {
    /// Hears the report once the reversal has left the queue.
    pub(super) report: Option<oneshot::Sender<RollbackReport>>,
    /// The changed file an edit's undo may replace all the same.
    pub(super) over: Option<OriginalLook>,
    /// Where an edit's undo leaves the file it put back.
    pub(super) landed: edited_file::Landed,
}

impl crate::Operations {
    /// Roll back operation `op_id`: gate it, set it `rolling_back`, and spawn its
    /// inverse as a managed op. Returns the inverse op's id (the reversal runs
    /// asynchronously; poll the original op's `rollback_state` for the terminal
    /// result). A refusal (unknown / already rolling back / not rollbackable / a
    /// volume disconnected / a selection it can't run) surfaces typed; the entry
    /// resets `rolling_back` on a synchronous spawn failure so a retry isn't wedged.
    ///
    /// `selection` narrows the reversal to the rows it takes (the Operation log's
    /// item tree); `None` takes every row, the default "undo the whole thing" and
    /// "Roll back the rest". MCP and undo always pass `None`.
    ///
    /// `events` is built at the IPC/MCP edge like every other managed op's sink: the
    /// pipeline in here never constructs one (see `mod.rs`).
    pub fn dispatch_rollback(
        &self,
        op_id: &OperationId,
        initiator: Initiator,
        selection: Option<&RollbackSelection>,
        events: Arc<dyn OperationEventSink>,
    ) -> Result<RollbackDispatch, RollbackRefusal> {
        self.dispatch_inverse(op_id, initiator, selection, events, Ends::default())
    }

    /// Operation `op_id`'s journal row, if a rollback could start on it right now: the gate a
    /// dispatch runs first (unknown, already rolling back, not rollbackable, a volume it needs
    /// disconnected), run on its own so a caller can refuse or ask BEFORE anything is set
    /// `rolling_back`. Changes nothing; the dispatch gates again, so a race between the two
    /// still ends in a typed refusal.
    pub fn rollback_gate(&self, op_id: &OperationId) -> Result<OperationRow, RollbackRefusal> {
        let writer = self.operation_log().writer().ok_or(RollbackRefusal::UnknownOperation)?;
        let conn = open_read_connection(writer.db_path()).map_err(|_| RollbackRefusal::UnknownOperation)?;
        let row = read_operation(&conn, op_id)
            .map_err(|_| RollbackRefusal::UnknownOperation)?
            .ok_or(RollbackRefusal::UnknownOperation)?;
        check_rollbackable(self.host().volumes(), &row)?;
        Ok(row)
    }

    /// [`Self::dispatch_rollback`] answering the inverse's id plus a channel that resolves with its
    /// [`RollbackReport`] once the reversal finishes.
    ///
    /// This is what lets a caller reverse several operations IN ORDER (see
    /// [`Self::undo_operations`]) and report a complete tally, rather than dispatching them
    /// all and hoping the queue reverses them in the right sequence. The reversal is
    /// still a normal managed op — queued, lane-serialized, and cancelable — so
    /// awaiting it also waits out anything already holding the lane.
    pub(super) fn dispatch_inverse_reported(
        &self,
        op_id: &OperationId,
        initiator: Initiator,
        events: Arc<dyn OperationEventSink>,
    ) -> Result<(OperationId, oneshot::Receiver<RollbackReport>), RollbackRefusal> {
        let (report_tx, report_rx) = oneshot::channel();
        // An undo reverses the whole operation.
        let ends = Ends {
            report: Some(report_tx),
            ..Ends::default()
        };
        let dispatched = self.dispatch_inverse(op_id, initiator, None, events, ends)?;
        Ok((OperationId::from_wire(dispatched.inverse_op_id), report_rx))
    }

    pub(super) fn dispatch_inverse(
        &self,
        op_id: &OperationId,
        initiator: Initiator,
        selection: Option<&RollbackSelection>,
        events: Arc<dyn OperationEventSink>,
        ends: Ends,
    ) -> Result<RollbackDispatch, RollbackRefusal> {
        // No writer means the journal never opened, so there's nothing to roll back.
        let writer = self.operation_log().writer().ok_or(RollbackRefusal::UnknownOperation)?;
        let vm = self.host().volumes();

        let plan = rollback_operation_with_selection(vm, &writer, op_id, selection, |plan| {
            self.spawn_managed_inverse(&writer, plan, initiator, Arc::clone(&events), ends)
        })?;
        // The move is being taken back, so what it left standing is all there is of those files soon.
        self.stores().undated_originals().forget(op_id);
        Ok(RollbackDispatch {
            inverse_op_id: plan.inverse_op_id.to_string(),
        })
    }

    /// Register the inverse operation with the manager. Runs synchronously inside
    /// [`rollback_operation_with_selection`]'s spawn hook: a volume that dropped between the gate and
    /// here is a synchronous spawn failure — returned typed so the entry
    /// resets `rolling_back`.
    fn spawn_managed_inverse(
        &self,
        writer: &OperationLogWriter,
        plan: &InversePlan,
        initiator: Initiator,
        events: Arc<dyn OperationEventSink>,
        ends: Ends,
    ) -> Result<(), RollbackRefusal> {
        let vm = self.host().volumes();
        let original = plan.original.clone();
        // The gate's normalized selection; the engine normalizes it again before it runs.
        let selection = plan.selection.clone();
        let inverse_op_id = plan.inverse_op_id.clone();

        // Resolve the lanes + ejectable volume ids from the volumes the op touches.
        // A missing volume here is the sync spawn failure.
        let mut lanes = Vec::new();
        let mut volume_ids = Vec::new();
        for id in [original.source_volume_id.as_ref(), original.dest_volume_id.as_ref()]
            .into_iter()
            .flatten()
        {
            match vm.get(id) {
                Some(volume) => {
                    let lane = volume.lane_key();
                    if !lanes.contains(&lane) {
                        lanes.push(lane);
                    }
                    if id.as_str() != DEFAULT_VOLUME_ID && !volume_ids.contains(id) {
                        volume_ids.push(id.clone());
                    }
                }
                None => {
                    return Err(RollbackRefusal::VolumeUnavailable { volume_id: id.clone() });
                }
            }
        }
        // Only the journal rows know which files it takes back.
        let mut footprint = Footprint::unknown();
        if original.kind == OpKind::Edit
            && let Some((lane, one_file)) = edited_file::turn_of(vm, writer, &original)
        {
            // One small file, like the saves it undoes: it takes turns with those, and waits
            // behind no transfer (`../save_back.rs`).
            lanes = vec![lane];
            footprint = one_file;
        }
        if lanes.is_empty() {
            lanes.push(cmdr_fs::volume::LaneKey::new(DEFAULT_VOLUME_ID));
        }

        let shares = volume_ids.clone();
        let op_type = write_op_type(inverse_kind(original.kind));
        let descriptor = OperationDescriptor {
            operation_id: inverse_op_id.clone(),
            operation_type: op_type,
            lanes,
            volume_ids,
            // Where the reversal will act, read off the newest journal row at dispatch
            // (`cmdr_operation_log::rollback::summarize_inverse`), so the queue row isn't
            // nameless while it works.
            summary: OperationSummaryText {
                source: plan.summary.from.clone(),
                destination: plan.summary.to.clone(),
                items: None,
            },
            footprint,
            // This IS the reversal. Offering to roll back a rollback would ask the
            // engine to re-apply what the person just chose to undo.
            rollback_support: crate::types::RollbackSupport::IsReversal,
            // No scan preview: nothing walked a tree to plan this op.
            preview_id: None,
            // The ORIGINAL kind, so every surface naming this op words it by what the
            // reversal will DO ("Putting files back" for a move, not "Moving"). The
            // inverse kind alone can't say that: `Move` covers undoing a move AND
            // undoing a trash, and `Delete` covers undoing a copy, a new folder, and
            // a compress.
            reverses: Some(original.kind),
        };
        // The cadence every other transfer's bar runs at. A zero interval would mean
        // no throttle at all, and a million-item reversal emitting an event per item.
        let state = Arc::new(self.new_operation_state(Duration::from_millis(DEFAULT_PROGRESS_INTERVAL_MS)));

        let unrun = UnrunReversal {
            writer: writer.clone(),
            original: Some(original.clone()),
            report: ends.report,
        };
        let edit = EditedFile::of(&original, ends.over, ends.landed);
        let writer = writer.clone();
        let state_for_op = Arc::clone(&state);
        let state_for_lookup = Arc::clone(&state);
        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            let report = unrun.starts();
            Box::pin(async move {
                let guard = ManagedTaskGuard::new(ops.manager(), inverse_op_id.clone());
                // The engine's hands and its three live answers. The reversal is its OWN
                // managed operation, opened `Running`, so any move off `Running` is
                // somebody stopping the reversal itself.
                let runner =
                    ReversalRunner::new(inverse_op_id.clone(), op_type, state_for_op, events).undoing_edit(edit);
                // What goes back may be a link, whose target a mounted share would move or delete
                // instead (`share_links.rs`). Before the reversal takes either volume.
                for id in &shares {
                    ops.host().volumes().connect_share_soon(id).await;
                }
                let volumes = OperationLookup(&state_for_lookup);
                let outcome = execute_rollback_with_selection(
                    &volumes,
                    &writer,
                    &original,
                    &inverse_op_id,
                    initiator,
                    selection.as_ref(),
                    &runner,
                )
                .await;
                // Every reversal that ran, from either entry point, ends here, so this
                // is the one place its analytics can't be missed or doubled.
                ops.host()
                    .events()
                    .rollback_settled(initiator, selection.is_some(), &outcome);
                runner.hidden.release();
                edited_file::say_if_not_kept(&ops, &original, &outcome).await;
                guard.disarm();
                ops.manager().on_settled(&inverse_op_id);
                // Hand the tally to a caller awaiting it (a multi-operation undo), ❗ only
                // once the reversal has left the queue: a caller that asks the queue next
                // would find it still running. A dropped receiver (the caller went away)
                // is not a problem: the reversal already happened and is journaled.
                if let Some(report) = report {
                    let _ = report.send(outcome);
                }
            })
        };

        self.manager().spawn_managed(descriptor, state, Box::new(deferred));
        Ok(())
    }
}
