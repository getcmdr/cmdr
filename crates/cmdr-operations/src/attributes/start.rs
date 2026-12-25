//! A Change attributes operation's start, everything it refuses before it is queued, and
//! its managed lifecycle: settle guard, journal open, scan, write, terminal event, settle.
//! Modeled on the volume delete's (`delete/volume_start.rs`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::metadata::{AttributeModelAnswer, AttributesUnavailable};
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::{Initiator, OpKind, OperationId};

use super::AttributesConfig;
use super::walk::Walker;
use crate::event_sinks::OperationEventSink;
use crate::journal;
use crate::manager::{self, OperationDescriptor};
use crate::metadata_walk::settle_walk;
use crate::routed_writes::first_routed;
use crate::state::{WriteOperationState, WriteSettledGuard};
use crate::summary::{path_summary_at, volume_items_at};
use crate::transfer::volume::{PathRole, failed_path_text, unregistered_volume_error};
use crate::types::{
    RollbackSupport, WriteCompleteEvent, WriteOperationError, WriteOperationStartResult, WriteOperationType,
};

const OP_TYPE: WriteOperationType = WriteOperationType::Attributes;

impl crate::Operations {
    /// Starts a Change attributes operation on `sources` (one volume's items): each selected
    /// item takes `config.change`, and with `config.inside` so does what's inside the
    /// selected folders. Links are skipped, never followed; a folder where another drive is
    /// mounted is never entered. Every changed item is journaled with its before and after,
    /// so History undoes the operation exactly; a cancel stops and keeps what changed.
    ///
    /// Queued on the volume's lane like any managed op. A per-item refusal is a counted skip
    /// ([`crate::types::AttributeSkips`] on the completion); only a volume that left fails it.
    ///
    /// # Errors
    ///
    /// Refuses before anything is queued: an unregistered volume (as every start does), and
    /// an item where nothing can change ([`WriteOperationError::AttributesUnavailable`]: its
    /// filesystem, a read-only volume, a backend with no attributes, an archive).
    pub async fn start_change_attributes(
        &self,
        events: Arc<dyn OperationEventSink>,
        volume_id: String,
        sources: Vec<AppPathBuf>,
        config: AttributesConfig,
        initiator: Initiator,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // Each one at the root its share answers at now (`serving_root.rs`).
        let root = self.serving_root(&volume_id).await;
        let sources = crate::wire_paths::distinct_sources(root.places(sources));
        let Some(volume) = self.host().volumes().get(&volume_id) else {
            let first = sources
                .first()
                .map_or_else(|| volume_id.clone(), |p| failed_path_text(p));
            return Err(unregistered_volume_error(self.host(), &volume_id, &first, PathRole::Source).await);
        };
        let sources = self.models_of(&volume, &volume_id, sources).await?;

        let operation_id = cmdr_operation_log::new_operation_id();
        let state = Arc::new(self.new_operation_state(Duration::from_millis(config.progress_interval_ms)));
        let paths: Vec<AppPathBuf> = sources.iter().map(|(path, _)| path.clone()).collect();
        let mut summary = path_summary_at(&paths, None);
        summary.items = Some(volume_items_at(&*volume, &paths, None, None));
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: OP_TYPE,
            lanes: vec![volume.lane_key()],
            volume_ids: vec![volume_id.clone()],
            summary,
            rollback_support: RollbackSupport::AttributeChange,
            preview_id: None,
            reverses: None,
        };

        let deferred_state = Arc::clone(&state);
        let deferred_id = operation_id.clone();
        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(drive(Admitted {
                ops,
                events,
                operation_id: deferred_id,
                state: deferred_state,
                volume,
                volume_id,
                sources,
                config,
                initiator,
            }))
        };
        self.manager().spawn_managed(descriptor, state, Box::new(deferred));

        Ok(WriteOperationStartResult {
            operation_id: operation_id.to_string(),
            operation_type: OP_TYPE,
        })
    }

    /// Each source with what its filesystem lets a change touch. A source where nothing can
    /// change stays in the list (the walk counts it `unavailable` and leaves it as it is),
    /// unless NO source can change: then the start refuses with the first one's reason. A
    /// path a route serves (a zip, a repo's `.git`, a restic snapshot) refuses outright. The
    /// dialog never offers a selection where nothing can change; an MCP call or a race can.
    async fn models_of(
        &self,
        volume: &Arc<dyn Volume>,
        volume_id: &str,
        sources: Vec<AppPathBuf>,
    ) -> Result<Vec<(AppPathBuf, AttributeModelAnswer)>, WriteOperationError> {
        if first_routed(self.host(), volume_id, &sources).await.is_some() {
            let first = sources.first().map(|p| failed_path_text(p)).unwrap_or_default();
            return Err(WriteOperationError::AttributesUnavailable {
                path: first,
                reason: AttributesUnavailable::NotSupportedHere,
            });
        }
        let mut with_models = Vec::with_capacity(sources.len());
        for source in sources {
            let answer = volume.attribute_model_at(&source).await;
            with_models.push((source, answer));
        }
        if with_models
            .iter()
            .all(|(_, answer)| matches!(answer, AttributeModelAnswer::Unavailable(_)))
            && let Some((path, AttributeModelAnswer::Unavailable(reason))) = with_models.first()
        {
            return Err(WriteOperationError::AttributesUnavailable {
                path: failed_path_text(path),
                reason: *reason,
            });
        }
        Ok(with_models)
    }
}

/// Everything one admitted operation owns, moved in as a unit.
struct Admitted {
    ops: crate::Operations,
    events: Arc<dyn OperationEventSink>,
    operation_id: OperationId,
    state: Arc<WriteOperationState>,
    volume: Arc<dyn Volume>,
    volume_id: String,
    sources: Vec<(AppPathBuf, AttributeModelAnswer)>,
    config: AttributesConfig,
    initiator: Initiator,
}

/// The whole lifecycle of an admitted operation. `write-settled` fires when the settle
/// guard drops, after the terminal event and `on_settled`.
async fn drive(op: Admitted) {
    let Admitted {
        ops,
        events,
        operation_id,
        state,
        volume,
        volume_id,
        sources,
        config,
        initiator,
    } = op;
    let task_guard = manager::ManagedTaskGuard::new(ops.manager(), operation_id.clone());
    let _settled_guard = WriteSettledGuard::new(
        Arc::clone(&events),
        operation_id.to_string(),
        OP_TYPE,
        Some(volume_id.clone()),
    );

    // Under the REAL volume id; each changed item's row is recorded by the walk, right
    // after its write.
    journal::open_volume_op(
        state.scope(),
        &operation_id,
        OpKind::Attributes,
        initiator,
        &volume_id,
        None,
        sources.len() as u64,
    );

    let mut walker = Walker::new(
        &volume,
        &volume_id,
        &*events,
        operation_id.as_str(),
        &state,
        config.change,
        config.inside,
    );
    let outcome = match walker.scan(&sources).await {
        Ok(roots) => walker.write(&roots).await,
        Err(stop) => Err(stop),
    };
    let status = settle_walk(outcome, &*events, &operation_id, OP_TYPE, walker.done, || {
        WriteCompleteEvent {
            files_processed: walker.done,
            files_skipped: walker.skipped_items,
            attribute_skips: (walker.skips.total() > 0).then_some(walker.skips),
            left_out: None,
            skip_reasons: Vec::new(),
            out_of_reach: None,
            asked_about_archive: None,
            kept_aside: Vec::new(),
            ..WriteCompleteEvent::all_skipped(operation_id.as_str(), OP_TYPE, 0)
        }
    });
    let done = walker.done;
    drop(walker);
    journal::finalize_op_reporting(state.scope(), OpKind::Attributes, status, done);

    task_guard.disarm();
    ops.manager().on_settled(&operation_id);
}
