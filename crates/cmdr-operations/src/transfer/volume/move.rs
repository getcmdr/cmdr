//! Volume move operations: the DISPATCHER, and the managed-op lifecycle around
//! whichever engine it picks.
//!
//! Three strategies, asked in this order:
//! - Both local, no new names: delegates to `local_move_start`, which splits same-filesystem
//!   renames from staged copies. Asked FIRST, so a move between two folders of one local
//!   volume (or two local volumes) can cross a filesystem boundary and still copy: the
//!   same-volume path below has no cross-device fallback (`LocalPosixVolume::rename` answers
//!   `EXDEV`). Every door reaches this through `start_volume_move`, or `start_rename_by_move` (which
//!   always passes new names, so it keeps the same-volume path)
//! - Same volume (same Arc): `volume.rename()` per file (instant for MTP MoveObject) — `move_same`,
//!   which copies then deletes instead where the volume's renames copy (S3). A rename that runs
//!   as a move (new names) keeps this path on a local volume too
//! - Cross-volume: copy to destination then delete sources — `move_cross`
//!
//! ❗ The dependency runs ONE way: this module names both engines, and neither
//! names it back. Vocabulary the dispatcher and an engine both need belongs
//! where its contract is — the driver's closure future shapes in
//! `transfer_driver`, the source hints in `preflight.rs` — ❌ never parked here
//! for an engine to import. Three type aliases living here were the whole of a
//! three-module cycle. `DETAILS.md` § Files.

use std::future::Future;

use crate::summary::volume_items_at;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::super::super::ending_said::EndingSaid;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal;
use super::super::super::manager;
use super::super::super::source_binding::{ExpectedSources, retain_bound_sources_on};
use super::super::super::target_names::TargetNames;
use super::super::super::types::{
    VolumeCopyConfig, WriteOperationConfig, WriteOperationError, WriteOperationStartResult, WriteOperationType,
};
use super::super::super::wire_paths::{start_key, start_native_on, start_natives};
use cmdr_fs::app_path::AppPathBuf;
// The same-volume rename path lives in `volume::move_same`; the dispatcher below
// routes to its entry point.

use super::transfer_error::{WriteFailure, failed_path_text, write_error_event_from};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_operation_log::types::OpKind;

impl crate::Operations {
    /// Unified move across volume types.
    ///
    /// Picks the engine from the volume relationship, local first:
    /// - Both local, no new names: delegates to `local_move_start` (same-fs rename, or a staged
    ///   copy across a filesystem boundary)
    /// - Same volume (same Arc): `volume.rename()` per file (instant for MTP MoveObject)
    /// - Cross-volume: copy to destination then delete sources
    ///
    /// Emits the standard write events (`write-progress`, `write-complete`, `write-error`).
    #[allow(
        clippy::too_many_arguments,
        reason = "each volume travels with its ID (for the busy set) plus its Arc; bundling them would just shuffle the same fields into a struct at every call site"
    )]
    pub(crate) async fn move_between_volumes(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_volume: Arc<dyn Volume>,
        dest_path: AppPathBuf,
        config: VolumeCopyConfig,
        target_names: TargetNames,
        initiator: cmdr_operation_log::types::Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        self.move_between_volumes_timed(
            events,
            source_volume_id,
            source_volume,
            source_paths,
            dest_volume_id,
            dest_volume,
            dest_path,
            config,
            target_names,
            initiator,
            expected_sources,
            #[cfg(not(target_family = "wasm"))]
            crate::StartClock::new("move start"),
        )
        .await
    }

    /// [`Self::move_between_volumes`] with the start's stopwatch from where the start began
    /// (`start_volume_move`), so a local move's laps count the routing before the engine.
    #[allow(
        clippy::too_many_arguments,
        reason = "`move_between_volumes`' arguments plus the start's stopwatch"
    )]
    pub(crate) async fn move_between_volumes_timed(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_volume: Arc<dyn Volume>,
        dest_path: AppPathBuf,
        config: VolumeCopyConfig,
        target_names: TargetNames,
        initiator: cmdr_operation_log::types::Initiator,
        expected_sources: Option<ExpectedSources>,
        #[cfg(not(target_family = "wasm"))] mut clock: crate::StartClock,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // Idempotent; the routed start already held it (`held_to_its_answers`).
        let config = config.held_to_its_answers();
        // Both local, and no new names (the local engine has no use for one and would
        // silently drop it): delegate to the battle-tested move implementation, which
        // asks the disk whether the move crosses a filesystem. Before the same-volume
        // path, whose per-entry rename can't.
        #[cfg(not(target_family = "wasm"))]
        if target_names.is_empty()
            && let Some((src_root, dest_root)) = super::native_roots(source_volume.as_ref(), dest_volume.as_ref())
        {
            log::debug!(
                "move_between_volumes: both volumes are local, delegating to native move (src={}, dest={})",
                LogPrivate::dir_path(&src_root),
                LogPrivate::dir_path(&dest_root)
            );

            // The native engine takes `std::path` values: the start's crossing, made once
            // (`wire_paths::start_native`), the dest anchored under its volume's root
            // (`start_native_on`).
            let (source_natives, absolute_dest) = (
                start_natives(&source_paths)?,
                start_native_on(dest_volume.as_ref(), &dest_path)?,
            );
            let absolute_sources: Vec<PathBuf> = source_natives
                .iter()
                .map(|p| super::on_local_root(&src_root, p))
                .collect();
            // The dest is anchored, not joined: the IPC boundary already anchors what the
            // transfer dialog sends, and a raw join would re-root an absolute dest
            // under itself (`/Volumes/USB/sub` → `/Volumes/USB/Volumes/USB/sub`).

            let write_config = WriteOperationConfig {
                progress_interval_ms: config.progress_interval_ms,
                conflict_resolution: config.conflict_resolution,
                max_conflicts_to_show: config.max_conflicts_to_show,
                preview_id: config.preview_id,
                pre_known_conflicts: config.pre_known_conflicts,
                // Keyed by the re-rooted paths, in the same step as the sources.
                leaves: config.leaves.rebased(|p| super::on_local_root(&src_root, p)),
                source_kinds: config.source_kinds,
                os_junk_files: config.os_junk_files,
                warned_of_lost_streams: config.warned_of_lost_streams,
                // ❗ Carried, or a local↔local move forgets it was started with
                // its answers and parks on a person after all.
                answers: config.answers,
                already_gone: config.already_gone,
                landed_before: config.landed_before,
                // ❗ The person's yes, or the engine asks them the same again, forever.
                accept_hidden_links: config.accept_hidden_links,
                ..Default::default()
            };

            // Pass both volume IDs so a local→USB / DMG move still marks the
            // ejectable destination busy while it runs, plus the real
            // `Volume::lane_key()`s so the manager serializes against the mount. A move
            // inside one volume names it once.
            let same_volume = source_volume_id == dest_volume_id;
            let mut lanes = vec![source_volume.lane_key()];
            if !same_volume {
                lanes.push(dest_volume.lane_key());
            }
            // A move on the boot disk also holds the `root` lane a local delete or trash
            // reserves, so it waits for those as well as for copies (which take the volume's
            // own lane). A trash vs a copy stays as it was: they don't share a lane.
            let boot = cmdr_fs::volume::LaneKey::new(cmdr_fs::volume::DEFAULT_VOLUME_ID);
            if (source_volume_id.as_str() == cmdr_fs::volume::DEFAULT_VOLUME_ID
                || dest_volume_id.as_str() == cmdr_fs::volume::DEFAULT_VOLUME_ID)
                && !lanes.contains(&boot)
            {
                lanes.push(boot);
            }
            let volume_ids = if same_volume {
                vec![source_volume_id.clone()]
            } else {
                vec![source_volume_id.clone(), dest_volume_id.clone()]
            };
            // Both volumes, captured HERE. The destination-listed gate that guards
            // the source delete asks the mount table about `dest_root`, and a drive
            // that leaves can't be named afterwards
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
            clock.lap("routing and the native paths");
            return self
                .local_move_start(
                    clock,
                    events,
                    absolute_sources,
                    absolute_dest,
                    write_config,
                    volume_ids,
                    Some(lanes),
                    initiator,
                    expected_sources,
                    Some(sides),
                )
                .await;
        }

        let items = volume_items_at(
            &*source_volume,
            &source_paths,
            config.source_kinds,
            Some((&*dest_volume, &dest_path)),
        );
        // Same volume: use native rename/move (instant for MTP), or copy then
        // delete where the volume's renames copy (`move_same.rs`). Its paths as the
        // start trims them (`x/` names `x`, `wire_paths::start_key`).
        if Arc::ptr_eq(&source_volume, &dest_volume) {
            return self
                .move_within_same_volume(
                    events,
                    source_volume_id,
                    source_volume,
                    source_paths.iter().map(|path| start_key(path)).collect(),
                    start_key(&dest_path),
                    items,
                    config,
                    target_names,
                    initiator,
                    expected_sources,
                )
                .await;
        }

        // A rename runs within one volume: the local and cross-volume engines
        // below have no use for a new name, and would silently drop it.
        if !target_names.is_empty() {
            return Err(WriteOperationError::IoError {
                path: failed_path_text(&dest_path),
                message: "a rename that runs as a move stays on one volume".into(),
            });
        }

        // Cross-volume: copy each file to destination, then delete source
        log::info!(
            "move_between_volumes: cross-volume move, {} -> {}, {} sources",
            LogPrivate::volume(source_volume.name()),
            LogPrivate::volume(dest_volume.name()),
            source_paths.len()
        );

        let operation_id = cmdr_operation_log::new_operation_id();

        // The per-leaf record points inside `move_volumes_with_progress` journal under
        // these REAL volume ids (carried on the op state so the test call sites stay
        // unchanged); the deferred's open/finalize bracket uses them directly.
        let state = Arc::new(
            self.new_operation_state(Duration::from_millis(config.progress_interval_ms))
                .with_journal_volumes(source_volume_id.clone(), dest_volume_id.clone())
                .with_conflict_policy(config.conflict_resolution)
                .leaving_out(config.os_junk_files)
                .answering(config.answers.clone())
                .started_by(initiator, config.first_started_by_agent)
                .leaving_out_protected()
                .carrying_on_like_its_engine(),
        );
        state.note_hidden_links_accepted(config.accept_hidden_links);
        state.goes_on_from(&config.already_gone, &config.landed_before);
        let journal_source_volume_id = source_volume_id.clone();
        let journal_dest_volume_id = dest_volume_id.clone();

        // Occupies both volumes' lanes (source AND destination). Both volume IDs go
        // in `volume_ids` for the eject guard.
        let lanes = vec![source_volume.lane_key(), dest_volume.lane_key()];
        let settled_volume_id = source_volume_id.clone();
        let summary = manager::OperationSummaryText {
            source: Some(source_volume.name().to_string()),
            destination: Some(dest_volume.name().to_string()),
            items: Some(items),
        };
        let footprint = manager::Footprint::transfer(
            manager::places_on(&*source_volume, &source_paths),
            true,
            manager::place_on(&*dest_volume, &dest_path),
        )
        .landing_as(source_paths.iter().map(|source| config.leaves.chosen_name_at(source)));
        let descriptor = manager::OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::Move,
            lanes,
            volume_ids: vec![source_volume_id, dest_volume_id],
            summary,
            footprint,
            // A cross-volume move copies and deletes the source PER FILE, and this
            // driver never reverses: its `PostLoopIntent::Cancelled` arm treats
            // Stopped and RollingBack alike, leaving what's at the destination
            // alone and reporting `rolled_back: false` (see the arm below). Undoing
            // it would also mean re-creating source files it has already deleted.
            rollback_support: crate::types::RollbackSupport::CrossVolumeMove,
            preview_id: config.preview_id.clone(),
            reverses: None,
        };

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
                // terminal event and after `on_settled`'s cache cleanup.
                let _settled_guard = crate::state::WriteSettledGuard::new(
                    Arc::clone(&events),
                    op_id.clone(),
                    WriteOperationType::Move,
                    Some(settled_volume_id),
                )
                .reporting_skips(&state)
                .never_given(&config);
                // What the source keeps warm for this transfer, held until it settles
                // (`Volume::hold_for_transfer`).
                let _source_hold = source_volume.hold_for_transfer();

                // Wait out the confirming dialog's scan before journaling or
                // touching either device; see `cmdr_operations::start_write_operation`.
                if crate::scan_bridge::await_claimed_preview(&ops, &*events, &op_id, WriteOperationType::Move, &state)
                    .await
                    .stopped()
                {
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                }

                // Journal the cross-volume move under the REAL volume ids (per-leaf
                // rows land inside `move_volumes_with_progress`; this brackets the op).
                journal::open_volume_op(
                    state.scope(),
                    &op_id,
                    OpKind::Move,
                    initiator,
                    &journal_source_volume_id,
                    Some(&journal_dest_volume_id),
                    source_paths.len() as u64,
                );

                // Hold the operation to what its caller was promised, at the latest
                // moment there is: an approved operation can sit queued behind a long
                // transfer, so the check belongs after admission, not at approval.
                // `../../source_binding.rs`.
                let bound = retain_bound_sources_on(
                    source_volume.as_ref(),
                    &*events,
                    &op_id,
                    WriteOperationType::Move,
                    &state,
                    expected_sources.as_ref(),
                    source_paths,
                )
                .await;

                // The check that ended the operation already sent its terminal event; how it
                // ended (nothing left to do, or cancelled) is the journal's to say below.
                let result: Result<(), WriteFailure> = match bound {
                    Err(ended) => ended.outcome().map_err(WriteFailure::synthetic),
                    Ok(source_paths) => {
                        move_volumes_with_progress(
                            Arc::clone(&events),
                            &op_id,
                            &state,
                            source_volume,
                            &source_paths,
                            dest_volume,
                            &dest_path,
                            &config,
                        )
                        .await
                    }
                };

                let failed = result.as_ref().err().map(|f| &f.error);
                journal::finalize_transfer(&state, OpKind::Move, failed);

                match result {
                    Ok(()) => {}
                    Err(WriteFailure { ref error, .. }) if matches!(error, WriteOperationError::Cancelled { .. }) => {
                        log::info!("move_between_volumes: operation {} cancelled", op_id);
                        ending.say_cancelled(&op_id, WriteOperationType::Move, state.carry_on.not_transferred());
                    }
                    Err(failure) => {
                        log::warn!(target: "move", "move operation {} failed: detail={:?}", op_id, failure.error.log_detail());
                        events.emit_error(write_error_event_from(
                            &state,
                            &op_id,
                            WriteOperationType::Move,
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
            operation_type: WriteOperationType::Move,
        })
    }
}

// The cross-volume engine sits in its own file: this one is the dispatcher, and
// holding both made a 980-line file out of two separate decisions. Re-exported
// rather than reached directly, so `volume::mod`'s facade names it exactly where
// it always did. The move test suite lives beside the engine, in `move_cross`.
pub use super::move_cross::move_volumes_with_progress;
