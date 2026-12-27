//! A tag rename's start, what it refuses before it is queued, and its managed lifecycle:
//! settle guard, journal open, find, write, terminal event, settle. Modeled on Change
//! attributes' (`attributes/start.rs`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::metadata::AttributesUnavailable;
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_operation_log::types::{Initiator, OpKind, OperationId};

use super::walk::Walker;
use super::{TagRenameConfig, TagRenameReach};
use crate::event_sinks::OperationEventSink;
use crate::journal;
use crate::manager::{self, OperationDescriptor};
use crate::metadata_walk::settle_walk;
use crate::routed_writes::first_routed;
use crate::state::{WriteOperationState, WriteSettledGuard};
use crate::summary::path_summary_at;
use crate::transfer::volume::{PathRole, failed_path_text, unregistered_volume_error};
use crate::types::{
    RollbackSupport, WriteCompleteEvent, WriteOperationError, WriteOperationStartResult, WriteOperationType,
};

const OP_TYPE: WriteOperationType = WriteOperationType::Tag;

impl crate::Operations {
    /// Starts renaming a Finder tag on `volume_id` within `config.reach`: every item carrying
    /// `config.rename.from` (in any spelling) gets the new name, its other tags untouched.
    /// Each changed file is journaled with its exact before and after, so History undoes the
    /// rename; a cancel stops before the next file and keeps what changed.
    ///
    /// Queued on the volume's lane like any managed op. A file whose tags can't be read or
    /// decoded, or that no longer carries the tag, is a counted skip; only a volume that left
    /// fails the operation.
    ///
    /// # Errors
    ///
    /// Refuses before anything is queued: an unregistered volume, a volume that stores no
    /// tags, a reach a route serves (an archive's insides), or a name Finder can't hold.
    pub async fn start_tag_rename(
        &self,
        events: Arc<dyn OperationEventSink>,
        volume_id: VolumeId,
        config: TagRenameConfig,
        initiator: Initiator,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        self.adopt_unregistered(&volume_id).await;
        let roots = roots_of(&config.reach);
        let Some(volume) = self.host().volumes().get(&volume_id) else {
            let first = roots
                .first()
                .map_or_else(|| volume_id.to_string(), |p| failed_path_text(p));
            return Err(unregistered_volume_error(self.host(), &volume_id, first.as_str(), PathRole::Source).await);
        };
        refuse_unrunnable(self, &volume, &volume_id, &roots).await?;

        let operation_id = cmdr_operation_log::new_operation_id();
        let state = Arc::new(self.new_operation_state(Duration::from_millis(config.progress_interval_ms)));
        let footprint = manager::Footprint::changing(manager::places_on(&*volume, &roots));
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: OP_TYPE,
            lanes: vec![volume.lane_key()],
            volume_ids: vec![volume_id.clone()],
            summary: path_summary_at(&roots, None),
            footprint,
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
}

/// The paths a reach starts from, for the summary and the up-front checks.
fn roots_of(reach: &TagRenameReach) -> Vec<AppPathBuf> {
    match reach {
        TagRenameReach::Folder(folder) | TagRenameReach::FolderAndInside(folder) => vec![folder.clone()],
        TagRenameReach::Items(items) => crate::wire_paths::distinct_sources(items.clone()),
    }
}

/// A reach where nothing stores tags (a volume without extended attributes, or an archive's
/// insides a route serves), refused as the extended attribute it is: Change attributes' own
/// refusal, `AttributesUnavailable` with `NotSupportedHere`. The names were checked when the
/// `TagRename` was made, so nothing else can be wrong here.
async fn refuse_unrunnable(
    ops: &crate::Operations,
    volume: &Arc<dyn Volume>,
    volume_id: &VolumeId,
    roots: &[AppPathBuf],
) -> Result<(), WriteOperationError> {
    let routed = first_routed(ops.host(), volume_id, roots).await.is_some();
    if volume.supports_xattrs() && !routed {
        return Ok(());
    }
    Err(WriteOperationError::AttributesUnavailable {
        path: roots.first().map(|p| failed_path_text(p)).unwrap_or_default(),
        reason: AttributesUnavailable::NotSupportedHere,
    })
}

/// Everything one admitted operation owns, moved in as a unit.
struct Admitted {
    ops: crate::Operations,
    events: Arc<dyn OperationEventSink>,
    operation_id: OperationId,
    state: Arc<WriteOperationState>,
    volume: Arc<dyn Volume>,
    volume_id: VolumeId,
    config: TagRenameConfig,
    initiator: Initiator,
}

/// The whole lifecycle of an admitted operation. `write-settled` fires when the settle guard
/// drops, after the terminal event and `on_settled`.
async fn drive(op: Admitted) {
    let Admitted {
        ops,
        events,
        operation_id,
        state,
        volume,
        volume_id,
        config,
        initiator,
    } = op;
    let task_guard = manager::ManagedTaskGuard::new(ops.manager(), operation_id.clone());
    let _settled_guard = WriteSettledGuard::new(
        Arc::clone(&events),
        operation_id.clone(),
        OP_TYPE,
        Some(volume_id.clone()),
    );

    // Under the REAL volume id; each changed file's row is recorded right after its write.
    journal::open_volume_op(
        state.scope(),
        &operation_id,
        OpKind::Tag,
        initiator,
        &volume_id,
        None,
        0,
    );

    let mut walker = Walker::new(
        &volume,
        &volume_id,
        Some((&*events, &operation_id)),
        &state,
        &config.rename,
        None,
    );
    let outcome = match walker.find(&config.reach).await {
        Ok(tagged) => walker.write(tagged).await,
        Err(stop) => Err(stop),
    };
    let status = settle_walk(outcome, &*events, &operation_id, OP_TYPE, walker.done, || {
        WriteCompleteEvent {
            // The walk doesn't track which picked items the skipped ones were.
            top_level_skipped: None,
            ..state.endings.completion(&operation_id, OP_TYPE)
        }
    });
    drop(walker);
    journal::finalize_op_recorded(state.scope(), OpKind::Tag, status, &state.endings);

    task_guard.disarm();
    ops.manager().on_settled(&operation_id);
}
