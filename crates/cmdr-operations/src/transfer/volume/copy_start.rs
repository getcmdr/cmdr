//! The managed lifecycle of a copy between two volumes: both-local ones go to the native engine,
//! and any other is described to the operation manager with a deferred start that waits out the
//! preview's scan, opens the journal, runs `copy.rs`'s engine, and says how it ended.
//!
//! Its log lines keep the engine's target, which is what a log filter names.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::super::super::ending_said::EndingSaid;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::host::OperationErrorReport;
use super::super::super::journal;
use super::super::super::manager;
use super::super::super::types::{
    VolumeCopyConfig, WriteOperationConfig, WriteOperationError, WriteOperationStartResult, WriteOperationType,
};
use super::super::super::wire_paths::{start_native_on, start_natives};
use super::copy::copy_volumes_with_progress;
use super::sources_at_turn::{SourcesAtTurn, Turn};
use super::transfer_error::{WriteFailure, failed_path_text, write_error_event_from};
use crate::summary::volume_items_at;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{LeftOutFiles, Volume, VolumeId};
use cmdr_operation_log::types::OpKind;

impl crate::Operations {
    /// Starts a copy operation between two volumes.
    ///
    /// This is the unified entry point for all copy operations:
    /// - Local → Local
    /// - Local → MTP
    /// - MTP → Local
    ///
    /// The function determines the appropriate copy strategy based on volume types
    /// and handles progress reporting, conflict detection, and cancellation.
    ///
    /// # Arguments
    ///
    /// * `app` - Tauri app handle for event emission
    /// * `source_volume_id` - Source volume ID (recorded in the "busy volumes" set)
    /// * `source_volume` - The source volume to copy from
    /// * `source_paths` - Paths of files/directories to copy (relative to source volume root)
    /// * `dest_volume_id` - Destination volume ID (recorded in the "busy volumes" set)
    /// * `dest_volume` - The destination volume to copy to
    /// * `dest_path` - Destination directory path (relative to dest volume root)
    /// * `config` - Copy operation configuration
    /// * `at_turn` - What becomes of the sources once the operation's turn comes
    ///
    /// # Events emitted
    ///
    /// * `write-progress` - Every progress_interval_ms with WriteProgressEvent
    /// * `write-complete` - On success with WriteCompleteEvent
    /// * `write-error` - On error with WriteErrorEvent
    /// * `write-cancelled` - If cancelled with WriteCancelledEvent
    #[allow(
        clippy::too_many_arguments,
        reason = "each volume travels with its ID (for the busy set) plus its Arc; bundling them would just shuffle the same fields into a struct at every call site"
    )]
    pub(crate) async fn copy_between_volumes(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_volume: Arc<dyn Volume>,
        dest_path: AppPathBuf,
        config: VolumeCopyConfig,
        initiator: cmdr_operation_log::types::Initiator,
        at_turn: SourcesAtTurn,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // Idempotent; the routed start already held it (`held_to_its_answers`).
        let config = config.held_to_its_answers();
        // Optimization: If both volumes are local filesystem paths, use the battle-tested
        // copy.rs implementation which has proper cancellation support via macOS copyfile API.
        #[cfg(not(target_family = "wasm"))]
        if let Some((src_root, dest_root)) = super::native_roots(source_volume.as_ref(), dest_volume.as_ref()) {
            log::debug!(
                target: "cmdr_operations::transfer::volume::copy",
                "copy_between_volumes: both volumes are local, delegating to native copy (src={}, dest={})",
                LogPrivate::dir_path(&src_root),
                LogPrivate::dir_path(&dest_root)
            );

            // The native engine takes `std::path` values: the start's crossing, made once
            // (`wire_paths::start_native`). The streaming engine takes the app paths. The dest is
            // ANCHORED under its volume's root (`start_native_on`), not joined: the IPC boundary
            // already anchors what the transfer dialog sends, and a raw join would re-root an
            // absolute dest under itself (`/Volumes/USB/sub` → `/Volumes/USB/Volumes/USB/sub`).
            let (source_natives, absolute_dest) = (
                start_natives(&source_paths)?,
                start_native_on(dest_volume.as_ref(), &dest_path)?,
            );
            let absolute_sources: Vec<PathBuf> = source_natives
                .iter()
                .map(|p| super::on_local_root(&src_root, p))
                .collect();

            // Convert VolumeCopyConfig to WriteOperationConfig, preserving preview_id
            // and the pre-flight conflict list so local↔local copies get the same
            // bulk-skip-under-Skip UX as cross-volume copies.
            let write_config = WriteOperationConfig {
                progress_interval_ms: config.progress_interval_ms,
                conflict_resolution: config.conflict_resolution,
                max_conflicts_to_show: config.max_conflicts_to_show,
                preview_id: config.preview_id,
                pre_known_conflicts: config.pre_known_conflicts,
                // Keyed by the re-rooted paths, in the same step as the sources.
                leaves: config.leaves.rebased(|p| super::on_local_root(&src_root, p)),
                space_shortfall: config.space_shortfall,
                source_kinds: config.source_kinds,
                os_junk_files: config.os_junk_files,
                only_files: config.only_files,
                // ❗ Carried, or a local↔local copy forgets it was started with
                // its answers and parks on a person after all.
                answers: config.answers,
                already_gone: config.already_gone,
                landed_before: config.landed_before,
                // ❗ The person's yes, or the engine asks them the same again, forever.
                accept_hidden_links: config.accept_hidden_links,
                ..Default::default()
            };

            // Delegate to the existing copy implementation with full cancellation
            // support. Pass both volume IDs so a local→USB / DMG copy still marks
            // the ejectable destination busy (this branch handles every both-local
            // transfer, including ones whose dest is a removable local-FS volume).
            // Pass the real `Volume::lane_key()`s so the operation manager
            // serializes against the same mount (two copies to one USB disk wait).
            let lanes = vec![source_volume.lane_key(), dest_volume.lane_key()];
            // Both volumes, captured HERE. A drive that vanishes mid-copy is out of
            // the volume list and the mount table by the time the error is worded,
            // so this is the one moment its name can still be read
            // (`crates/cmdr-operations/src/transfer_sides.rs`).
            use crate::transfer_sides::{TransferSide, TransferSides};
            let sides = TransferSides::new(
                TransferSide::at_start(
                    source_volume_id.clone(),
                    source_volume.name().to_string(),
                    src_root.clone(),
                ),
                TransferSide::at_start(
                    dest_volume_id.clone(),
                    dest_volume.name().to_string(),
                    dest_root.clone(),
                ),
            );
            return self
                .copy_files_start(
                    events,
                    absolute_sources,
                    absolute_dest,
                    write_config,
                    vec![source_volume_id, dest_volume_id],
                    Some(lanes),
                    initiator,
                    at_turn.binding(),
                    Some(sides),
                )
                .await;
        }

        // Only the streaming engine below reads the source through its `Volume`
        // streams; the native shortcut above reads the disk itself, so it never
        // asks. Windows' local volume has no export streams yet, and checking
        // first refused every local copy there.
        if !source_volume.supports_export() {
            return Err(WriteOperationError::IoError {
                path: failed_path_text(source_volume.root()),
                message: format!("Source volume '{}' does not support export", source_volume.name()).into(),
            });
        }

        let operation_id = cmdr_operation_log::new_operation_id();
        log::info!(
            target: "cmdr_operations::transfer::volume::copy",
            "copy_between_volumes: operation_id={}, source_volume_id={}, dest_volume_id={}, {} sources, dest={}",
            operation_id,
            source_volume_id,
            dest_volume_id,
            source_paths.len(),
            LogPrivate::dir_path(&dest_path)
        );

        // The per-leaf record points inside `copy_volumes_with_progress` journal under
        // these REAL volume ids (carried on the op state so the ~80 test call sites
        // stay unchanged); the open/finalize bracket below uses them directly.
        let state = Arc::new(
            self.new_operation_state(Duration::from_millis(config.progress_interval_ms))
                .with_journal_volumes(source_volume_id.clone(), dest_volume_id.clone())
                .with_conflict_policy(config.conflict_resolution)
                .leaving_out(LeftOutFiles::of_copy(config.os_junk_files, &config.only_files))
                .answering(config.answers.clone())
                .leaving_out_protected()
                .carrying_on_like_its_engine(),
        );
        state.note_hidden_links_accepted(config.accept_hidden_links);
        state.goes_on_from(&config.already_gone, &config.landed_before);
        let journal_source_volume_id = source_volume_id.clone();
        let journal_dest_volume_id = dest_volume_id.clone();

        // The op occupies both volumes' lanes (source AND destination); the manager
        // serializes it against anything else touching either lane. Both volume IDs
        // go in `volume_ids` so the picker disables Eject for the source and
        // destination devices (MTP/SMB/USB) while the copy runs.
        let lanes = vec![source_volume.lane_key(), dest_volume.lane_key()];
        let settled_volume_id = source_volume_id.clone();
        let items = volume_items_at(
            &*source_volume,
            &source_paths,
            config.source_kinds,
            Some((&*dest_volume, &dest_path)),
        );
        let summary = manager::OperationSummaryText {
            source: Some(source_volume.name().to_string()),
            destination: Some(dest_volume.name().to_string()),
            items: Some(manager::OperationItems {
                extracts: config.is_extract,
                ..items
            }),
        };
        let footprint = manager::Footprint::transfer(
            manager::places_on(&*source_volume, &source_paths),
            false,
            manager::place_on(&*dest_volume, &dest_path),
        )
        .landing_as(source_paths.iter().map(|source| config.leaves.chosen_name_at(source)));
        let descriptor = manager::OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::Copy,
            lanes,
            volume_ids: vec![source_volume_id, dest_volume_id],
            summary,
            footprint,
            // Every file this writes is a NEW one at the destination, so cancelling
            // with rollback can delete them again (`cleanup.rs`).
            rollback_support: crate::types::RollbackSupport::Supported,
            preview_id: config.preview_id.clone(),
            reverses: None,
        };
        // Only an extract plans its sources at its turn.
        if matches!(at_turn, SourcesAtTurn::Planned(_)) {
            state
                .scope()
                .note_job(crate::interrupted_jobs::note_of_extract(&descriptor));
        }

        // Deferred start: the manager spawns this only once both lanes are free.
        let events_for_op = Arc::clone(&events);
        let op_id_outer = operation_id.clone();
        let state_for_op = Arc::clone(&state);
        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let (events, ending) = EndingSaid::over(events_for_op);
                let op_id = op_id_outer;
                let state = state_for_op;
                let task_guard = manager::ManagedTaskGuard::new(ops.manager(), op_id.clone());
                // Settle guard: emits `write-settled` at end of scope, after the
                // terminal write-* event and after `on_settled`'s cache cleanup.
                let _settled_guard = crate::state::WriteSettledGuard::new(
                    Arc::clone(&events),
                    op_id.clone(),
                    WriteOperationType::Copy,
                    Some(settled_volume_id),
                )
                .reporting_skips(&state)
                .never_given(&config);
                // What the source keeps warm for this copy (a restic repo's index),
                // held through every pause and dropped with this body when the copy
                // settles, however it settles (`Volume::hold_for_transfer`).
                let _source_hold = source_volume.hold_for_transfer();

                // Wait out the confirming dialog's scan before journaling or
                // touching either device; see `cmdr_operations::start_write_operation`.
                if crate::scan_bridge::await_claimed_preview(&ops, &*events, &op_id, WriteOperationType::Copy, &state)
                    .await
                    .stopped()
                {
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                }

                // Journal the cross-volume copy under the REAL volume ids (the local
                // helpers bake in `"root"`). Per-leaf rows land inside
                // `copy_volumes_with_progress`; this brackets the op.
                journal::open_volume_op(
                    state.scope(),
                    &op_id,
                    OpKind::Copy,
                    initiator,
                    &journal_source_volume_id,
                    Some(&journal_dest_volume_id),
                    source_paths.len() as u64,
                );

                // Hold the operation to what its caller was promised, at the latest
                // moment there is: an approved operation can sit queued behind a long
                // transfer, so the check belongs after admission, not at approval. What an
                // extract lands is settled here too (`sources_at_turn.rs`).
                let turn = Turn {
                    events: &*events,
                    operation_id: &op_id,
                    state: &state,
                    source_volume: &source_volume,
                    dest_volume: &dest_volume,
                    dest_path: &dest_path,
                };
                let settled = at_turn.settle(turn, source_paths, config).await;

                // How a check that ended the operation ended it (nothing left to do, or
                // cancelled) is the journal's to say below.
                let result: Result<(), WriteFailure> = match settled {
                    Err(error) => Err(WriteFailure::synthetic(error)),
                    Ok(None) => Ok(()),
                    Ok(Some(planned)) => {
                        copy_volumes_with_progress(
                            Arc::clone(&events),
                            &op_id,
                            &state,
                            source_volume,
                            &planned.sources,
                            dest_volume,
                            &dest_path,
                            &planned.config,
                        )
                        .await
                    }
                };

                let failed = result.as_ref().err().map(|f| &f.error);
                journal::finalize_transfer(&state, OpKind::Copy, failed);

                match result {
                    Ok(()) => {
                        // write-complete already emitted by copy_volumes_with_progress
                    }
                    Err(WriteFailure { ref error, .. }) if matches!(error, WriteOperationError::Cancelled { .. }) => {
                        // Only a write-cancelled: the FE would log a write-error as an error.
                        log::info!(target: "cmdr_operations::transfer::volume::copy", "copy_between_volumes: operation {} cancelled", op_id);
                        ending.say_cancelled(&op_id, WriteOperationType::Copy, state.carry_on.not_transferred());
                    }
                    Err(failure) if failure.error.is_expected_recoverable() => {
                        // Expected, recoverable control flow (an encrypted-archive
                        // source prompting for a password), NOT a reportable failure:
                        // log at `warn` so it stays below the error-reporter's
                        // auto-report threshold. See `WriteOperationError::is_expected_recoverable`.
                        log::warn!(
                            target: "copy",
                            "copy_between_volumes: operation {} needs user input: detail={:?}",
                            op_id,
                            failure.error.log_detail()
                        );
                        events.emit_error(write_error_event_from(
                            &state,
                            &op_id,
                            WriteOperationType::Copy,
                            failure,
                        ));
                    }
                    Err(failure) if failure.error.is_expected_refusal() => {
                        // The world said no (a permission, a full disk, a file gone
                        // or open somewhere else) and the dialog says what to do, so no
                        // error report: `warn` keeps it below the auto-report threshold
                        // (cmdr-reports#99, #111). The same rule as the frontend's
                        // `logLevelFor`: `WriteOperationError::is_expected_refusal`.
                        log::warn!(
                            target: "copy",
                            "copy_between_volumes: operation {} refused: detail={:?}",
                            op_id,
                            failure.error.log_detail()
                        );
                        events.emit_error(write_error_event_from(
                            &state,
                            &op_id,
                            WriteOperationType::Copy,
                            failure,
                        ));
                    }
                    Err(failure) => {
                        // Toast-visible failure for cross-volume copy (Local↔SMB↔MTP).
                        state
                            .scope()
                            .host()
                            .events()
                            .error_report(OperationErrorReport::VolumeCopyFailed {
                                operation_id: op_id.clone(),
                                error: failure.error.clone(),
                            });
                        events.emit_error(write_error_event_from(
                            &state,
                            &op_id,
                            WriteOperationType::Copy,
                            failure,
                        ));
                    }
                }

                task_guard.disarm();
                ops.manager().on_settled(&op_id);
            })
        };

        self.manager().spawn_managed(descriptor, state, Box::new(deferred));

        Ok(WriteOperationStartResult {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Copy,
        })
    }
}
