//! The managed lifecycle of a delete that runs through the `Volume` trait.
//!
//! A local delete rides `start_write_operation`'s generic spawn, but a volume
//! delete's body is `async` (the trait's I/O is), so it owns its own deferred
//! start: settle guard, scan-wait, journal open, the walk, the terminal event,
//! and `on_settled`. That lifecycle lives here rather than inline in the module
//! facade, beside the walker it drives.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::super::ending_said::EndingSaid;
use super::super::event_sinks::OperationEventSink;
use super::super::manager::{self, OperationDescriptor};
use super::super::share_links::WayIn;
use super::super::source_binding::{ExpectedSources, retain_bound_sources_on};
use super::super::state::{WriteOperationState, WriteSettledGuard};
use super::super::summary::{path_summary_at, volume_items_at};
use super::super::transfer::volume::{PathRole, UndatedOriginals, failed_path_text, unregistered_volume_error};
use super::super::types::{
    WriteErrorEvent, WriteOperationConfig, WriteOperationError, WriteOperationStartResult, WriteOperationType,
};
use super::super::{journal, scan_bridge};
use super::already_gone::{self, AlreadyGoneSink};
use super::packed_sweep::delete_packed_originals;
use super::undated_originals::delete_undated_originals;
use super::volume_walker::delete_volume_files_with_progress_probed;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{LaneKey, VolumeId};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};

/// Registers a volume-aware delete with the manager and hands it a deferred
/// async start.
///
/// The lane is the volume's own `Volume::lane_key()`, falling back to the volume
/// id when the volume isn't registered yet (the not-found surfaces on admission).
/// The manager owns lifecycle, cache cleanup, and the busy registration; the
/// deferred owns the op body, its terminal event, and settle.
impl super::super::Operations {
    pub(crate) fn start_volume_delete(
        &self,
        events: Arc<dyn OperationEventSink>,
        sources: Vec<AppPathBuf>,
        config: WriteOperationConfig,
        volume_id: VolumeId,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> WriteOperationStartResult {
        self.spawn_volume_delete(events, sources, config, volume_id, initiator, expected_sources, None)
    }

    /// Starts the delete of what a move left standing for want of a date (`undated_originals.rs`). It
    /// waits for the copies' volume too, so nothing that takes those (an undo of the move) runs beside it.
    pub(super) fn start_undated_delete(
        &self,
        events: Arc<dyn OperationEventSink>,
        originals: UndatedOriginals,
        moved_by: OperationId,
    ) -> WriteOperationStartResult {
        self.spawn_volume_delete(
            events,
            originals.sources().iter().map(|(source, _)| source.clone()).collect(),
            WriteOperationConfig::default(),
            originals.source_volume_id().clone(),
            // Whoever started the move, this is a person's own word.
            Initiator::User,
            None,
            Some((originals, moved_by)),
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the delete's own inputs plus the move it follows"
    )]
    fn spawn_volume_delete(
        &self,
        events: Arc<dyn OperationEventSink>,
        sources: Vec<AppPathBuf>,
        config: WriteOperationConfig,
        volume_id: VolumeId,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
        undated: Option<(UndatedOriginals, OperationId)>,
    ) -> WriteOperationStartResult {
        let operation_id = cmdr_operation_log::new_operation_id();
        let state = Arc::new(self.new_operation_state(Duration::from_millis(config.progress_interval_ms)));

        // Plain `get`: the drive's lane and how it names the items; `delete_files_start`
        // sent an in-zip batch to the archive-edit driver before this.
        let volume = state.scope().host().volumes().get(&volume_id);
        let lane = volume
            .as_ref()
            .map(|volume| volume.lane_key())
            .unwrap_or_else(|| LaneKey::new(volume_id.as_str()));
        let mut summary = path_summary_at(&sources, config.source_kinds);
        // The volume names where the items are, the way a person reads it; an
        // unregistered one (it surfaces as not-found on admission) keeps the raw path.
        if let Some(volume) = &volume {
            summary.items = Some(volume_items_at(&**volume, &sources, config.source_kinds, None));
        }

        let places: Vec<String> = sources
            .iter()
            .map(|source| manager::place_of(volume.as_deref(), source))
            .collect();
        let mut lanes = vec![lane];
        let mut volume_ids = vec![volume_id.clone()];
        let footprint = match &undated {
            None => manager::Footprint::changing(places),
            Some((originals, _)) => {
                let copies_id = originals.destination_volume_id();
                let copies_on = state.scope().host().volumes().get(copies_id);
                let lane = copies_on.as_ref().map(|volume| volume.lane_key());
                lanes.extend(lane.filter(|lane| !lanes.contains(lane)));
                volume_ids.push(copies_id.clone());
                // It only reads the copies, and whoever changes one of them has to wait all the same.
                let copies = originals.landed_at();
                let copies = copies.map(|copy| manager::place_of(copies_on.as_deref(), copy));
                manager::Footprint::changing(places.into_iter().chain(copies).collect())
            }
        };
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::Delete,
            lanes,
            volume_ids,
            summary,
            footprint,
            // Deleted is deleted; there's nothing for a rollback to put back.
            rollback_support: crate::types::RollbackSupport::NothingToPutBack,
            preview_id: config.preview_id.clone(),
            reverses: None,
        };

        let deferred_state = Arc::clone(&state);
        let deferred_id = operation_id.clone();
        // A named future rather than a giant inline `async move` block: the body is
        // the whole lifecycle, and it reads better next to the walker than nested
        // four levels deep inside a closure inside a starter.
        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(drive_volume_delete(DeferredDelete {
                ops,
                events,
                operation_id: deferred_id,
                state: deferred_state,
                volume_id,
                sources,
                config,
                initiator,
                expected_sources,
                undated,
            }))
        };

        self.manager().spawn_managed(descriptor, state, Box::new(deferred));

        WriteOperationStartResult {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Delete,
        }
    }
}

/// Everything one volume delete's deferred start owns, moved in as a unit so the
/// closure captures one value instead of eight.
struct DeferredDelete {
    ops: crate::Operations,
    events: Arc<dyn OperationEventSink>,
    operation_id: OperationId,
    state: Arc<WriteOperationState>,
    volume_id: VolumeId,
    sources: Vec<AppPathBuf>,
    config: WriteOperationConfig,
    initiator: Initiator,
    expected_sources: Option<ExpectedSources>,
    /// The move whose undated originals these are, `None` for any other delete.
    undated: Option<(UndatedOriginals, OperationId)>,
}

/// The whole lifecycle of an admitted volume delete: settle guard, scan-wait,
/// journal open, the walk, the terminal event, and `on_settled`.
async fn drive_volume_delete(op: DeferredDelete) {
    let DeferredDelete {
        ops,
        events,
        operation_id,
        state,
        volume_id,
        sources,
        config,
        initiator,
        expected_sources,
        undated,
    } = op;
    // Again now: the share's letter may have gone or changed while this waited, and at its old
    // root every file would read as already gone (`../serving_root.rs`).
    let root = ops.serving_root_again(&volume_id);
    let sources = root.places(sources);
    let expected_sources = root.bound(expected_sources);
    let task_guard = manager::ManagedTaskGuard::new(ops.manager(), operation_id.clone());
    // Fires `write-settled` at end of scope, AFTER the terminal event and AFTER
    // `on_settled`'s cache cleanup (this guard drops last). The FE ordering
    // contract depends on it.
    let _settled_guard = WriteSettledGuard::new(
        Arc::clone(&events),
        operation_id.clone(),
        WriteOperationType::Delete,
        // The local disk's id is no volume to settle (a compress's originals can be on it).
        (volume_id.as_str() != cmdr_fs::volume::DEFAULT_VOLUME_ID).then(|| volume_id.clone()),
    );

    // Wait out the confirming dialog's scan before journaling or touching the
    // device; see `cmdr_operations::start_write_operation`.
    if scan_bridge::await_claimed_preview(&ops, &*events, &operation_id, WriteOperationType::Delete, &state)
        .await
        .stopped()
    {
        task_guard.disarm();
        ops.manager().on_settled(&operation_id);
        return;
    }

    // Journal under the REAL volume id (not the hardcoded `"root"` the local
    // helpers bake in). Per-leaf rows are recorded inside the walker.
    journal::open_volume_op(
        state.scope(),
        &operation_id,
        OpKind::Delete,
        initiator,
        &volume_id,
        None,
        sources.len() as u64,
    );

    let (events, ending) = EndingSaid::over(events);
    let execution_status = run_volume_delete(
        &*events,
        &operation_id,
        &state,
        &volume_id,
        sources,
        &config,
        expected_sources.as_ref(),
        undated.as_ref(),
    )
    .await;
    journal::finalize_op_recorded(state.scope(), OpKind::Delete, execution_status, &state.endings);
    if matches!(execution_status, ExecutionStatus::Canceled) {
        ending.say_cancelled(&operation_id, WriteOperationType::Delete, None);
    }

    task_guard.disarm();
    ops.manager().on_settled(&operation_id);
}

/// The op body: resolve the volume, hold it to the caller's source binding, walk.
/// Returns the `ExecutionStatus` the journal finalizes with, and emits the
/// terminal event for every outcome that owes one.
#[allow(clippy::too_many_arguments, reason = "the op's own inputs plus its emit context")]
async fn run_volume_delete(
    events: &dyn OperationEventSink,
    op_id: &OperationId,
    state: &Arc<WriteOperationState>,
    volume_id: &VolumeId,
    sources: Vec<AppPathBuf>,
    config: &WriteOperationConfig,
    expected_sources: Option<&ExpectedSources>,
    undated: Option<&(UndatedOriginals, OperationId)>,
) -> ExecutionStatus {
    state.note_hidden_links_accepted(config.accept_hidden_links);
    let host = state.scope().host();
    // By id, not by path: `delete_files_start` sent an in-zip batch to the archive-edit driver.
    let volume = match state.held_volumes.switched_off(volume_id) {
        // The connection it started on: it ends there and says why (`../held_volumes.rs`).
        Some(off) => Some(off),
        // Asked again now: the delete may have waited behind others, and the share's direct
        // connection may have gone since its start (`share_links.rs`). ❗ The very volume that was
        // asked, ❌ never whichever serves the id a moment later.
        None => match crate::share_links::way_into(host, volume_id, &sources, config.accept_hidden_links).await {
            Ok(WayIn::Direct { volume, .. }) => {
                state.held_volumes.hold_to_its_place(&volume);
                Some(volume)
            }
            Ok(WayIn::AsAsked) => state.volume(volume_id),
            Err(refusal) => {
                events.emit_error(WriteErrorEvent::new(op_id, WriteOperationType::Delete, refusal));
                return ExecutionStatus::Failed;
            }
        },
    };
    let Some(volume) = volume else {
        let first_source = sources
            .first()
            .map_or_else(|| volume_id.to_string(), |p| failed_path_text(p));
        events.emit_error(WriteErrorEvent::new(
            op_id,
            WriteOperationType::Delete,
            unregistered_volume_error(state.scope().host(), volume_id, &first_source, PathRole::Source).await,
        ));
        return ExecutionStatus::Failed;
    };

    // By the move's own record alone: an original that's gone by now was still copied, and is counted.
    if let Some((originals, moved_by)) = undated {
        return match delete_undated_originals(&volume, events, op_id, state, originals, moved_by).await {
            Ok(()) => ExecutionStatus::Done,
            Err(WriteOperationError::Cancelled { .. }) => ExecutionStatus::Canceled,
            Err(error) => {
                events.emit_error(WriteErrorEvent::new(op_id, WriteOperationType::Delete, error));
                ExecutionStatus::Failed
            }
        };
    }

    // An item that's already gone is done (`already_gone.rs`).
    let already_gone::VolumeGoneSplit { split, probed } =
        already_gone::split_on(state, volume.as_ref(), events, op_id, &sources).await;
    if split.kept.is_empty() && !sources.is_empty() {
        already_gone::complete_all_gone(state, events, op_id, WriteOperationType::Delete, split.already_gone);
        return ExecutionStatus::Done;
    }
    let sources = split.select(&sources);
    let gone_sink = AlreadyGoneSink::new(events, split.already_gone);
    let events: &dyn OperationEventSink = &gone_sink;

    let bound = retain_bound_sources_on(
        volume.as_ref(),
        events,
        op_id,
        WriteOperationType::Delete,
        state,
        expected_sources,
        sources,
    )
    .await;
    // Nothing left to delete, or cancelled while the sources were checked: the terminal event
    // is out either way, and the journal says which.
    let sources = match bound {
        Ok(sources) => sources,
        Err(ended) => return journal::execution_status_from_error(ended.outcome().as_ref().err()),
    };

    // A picked link its mount gives away: a delete there takes what it leads to.
    if let Err(refusal) = crate::share_links::refuse_picked_links(state, volume_id, &*volume, &sources).await {
        events.emit_error(WriteErrorEvent::new(op_id, WriteOperationType::Delete, refusal));
        return ExecutionStatus::Failed;
    }

    let asked = Arc::clone(&volume);
    let deleted = match &config.packed_by {
        // A compress's originals: only what it packed, while it's still that. A dry
        // run removes nothing, so it scans like any other.
        Some(packed_by) if !config.dry_run => {
            let packed_by = OperationId::from_wire(packed_by.as_str());
            delete_packed_originals(&volume, volume_id, events, op_id, state, &sources, &packed_by).await
        }
        _ => {
            delete_volume_files_with_progress_probed(volume, volume_id, events, op_id, state, &sources, config, &probed)
                .await
        }
    };
    match deleted {
        Ok(()) => ExecutionStatus::Done,
        Err(ref error) if matches!(error, WriteOperationError::Cancelled { .. }) => ExecutionStatus::Canceled,
        Err(error) => {
            let error = crate::share_links::name_the_way_out(host, volume_id, &*asked, error).await;
            events.emit_error(WriteErrorEvent::new(op_id, WriteOperationType::Delete, error));
            ExecutionStatus::Failed
        }
    }
}
