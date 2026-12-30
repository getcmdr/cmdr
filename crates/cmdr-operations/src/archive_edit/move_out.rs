//! The MOVE whose SOURCE is inside a zip: a compound op that extracts the
//! selected entries through the ordinary cross-volume copy engine, then rewrites
//! the archive with a batch `{ delete }` of exactly the sources that extracted in
//! FULL. The archive-side delete runs ONLY on durably-committed, non-rolled-back
//! extractions, so a crash or cancel can never lose both copies, and a
//! partially-interrupted move CONVERGES on retry instead of restarting.

use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::OperationEventSink;
use super::super::endings::Endings;
use super::super::event_sinks::SinkDecorator;
use super::super::journal::{finalize_archive_op, open_archive_op_between, with_what_stayed};
use super::super::manager::{ManagedTaskGuard, OperationDescriptor, OperationSummaryText};
use super::super::state::{WriteOperationState, WriteSettledGuard};
use super::super::summary::volume_items_at;
use super::super::transfer::original_look::OriginalLook;
use super::super::types::ReadOnlySide;
use super::super::types::{
    CancelRollback, OriginalsStillInPlace, VolumeCopyConfig, WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent,
    WriteOperationError, WriteOperationStartResult, WriteOperationType,
};
use super::edit_error::{EditError, changed_meanwhile};
use super::engine::{MutatorHooks, run_managed_edit};
use super::leftovers::EditLeftovers;
use super::opened_zip::{apply_edit, open_for_edit};
use super::outage_wait::{StepError, rerun_through_outages};
use super::routing::{archive_and_inner, ensure_archive_writable, normalize_inner_path, read_only_error};
use super::sources_left::{Edit, sources_left};
use crate::transfer::volume::{PathRole, failed_path_text};
use cmdr_archive::mutator::{Changeset, OriginalZip};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_operation_log::types::{ArchiveSubkind, ExecutionStatus, Initiator};

/// The zip a move out is about to extract from, for the delete that follows.
enum ExtractedFrom {
    /// Held open, so the delete runs on this very zip.
    Local(OriginalZip),
    Remote(OriginalLook),
    /// It couldn't be opened or looked at.
    CantTell,
}

impl ExtractedFrom {
    async fn now(state: &Arc<WriteOperationState>, parent_volume_id: &VolumeId, archive: &AppPath) -> Self {
        // Plain `get`: the `.zip` file itself is a plain file on its parent drive. A local
        // or unregistered one is edited in place (`engine::run_managed_edit`).
        let parent = state.volume(parent_volume_id).filter(|p| !p.supports_local_fs_access());
        if let Some(parent) = parent {
            let volumes = [&parent];
            let look = rerun_through_outages(state, &volumes, archive, || async {
                let stat = parent.fresh_metadata(archive).await;
                stat.map_err(|e| StepError::at(archive, PathRole::Source, e))
            });
            return look
                .await
                .map_or(Self::CantTell, |entry| Self::Remote(OriginalLook::of(&entry)));
        }
        let Ok(path) = crate::wire_paths::start_native(archive) else {
            return Self::CantTell;
        };
        let opening = state
            .scope()
            .host()
            .runtime()
            .spawn_blocking(move || OriginalZip::open(&path).ok());
        opening.await.ok().flatten().map_or(Self::CantTell, Self::Local)
    }
}

impl crate::Operations {
    /// Routes a MOVE whose SOURCE is inside a zip (extract-out + delete-inside) to a
    /// single managed compound op. The op extracts the selected entries to the
    /// destination through the ordinary cross-volume copy engine, then rewrites the
    /// archive with a `{ delete }` of exactly the sources that extracted in FULL.
    /// This is the MOVE INVARIANT for archives: an entry is deleted ONLY after its
    /// destination copy is durably committed (the copy engine fsyncs each file) AND
    /// won't be rolled back, so a crash can never lose both copies.
    ///
    /// **Partial-move policy: per-source convergence.** The copy engine reports
    /// (via `note_source_landed_clean`) each top-level source that extracted with
    /// nothing left out; the batch `{ delete }` drops exactly those. So:
    /// - A source with a deep-merge skip stays in the archive — deleting its subtree
    ///   would drop the un-landed child (the partial-merge-skip hazard). The DEEP
    ///   skip is what the copy engine now counts (`CreatedPaths::skipped_sources`);
    ///   an uncounted deep skip would let the old all-or-nothing gate delete the whole
    ///   subtree and lose data.
    /// - On a HARD error the durable PREFIX (sources that completed before the
    ///   failure) is deleted, so a retry moves only the remainder — the move converges
    ///   instead of restarting from zero.
    /// - On CANCEL or ROLLBACK nothing is deleted from the archive: cancel matches the
    ///   plain cross-volume move (its source-delete never runs on cancel), and a
    ///   rollback deletes the dest copies so nothing durable remains to move out.
    ///
    /// The delete is still ONE atomic O(archive) rewrite over the converged subset (a
    /// directory source takes what the reader showed under it), never n per-entry
    /// rewrites.
    ///
    /// `source_volume` is the read-only `ArchiveVolume`; `source_volume_id` is the
    /// parent drive's id (the FE tab volume) used for the lane + busy set. All
    /// `source_paths` must live in ONE archive (a multi-select can't straddle zips in
    /// one pane).
    ///
    /// `initiator` is whoever started the move, and the one journal row the op opens (an
    /// `archive_edit`, `not_rollbackable`) credits them.
    #[allow(
        clippy::too_many_arguments,
        reason = "the archive-source→dest move threads both volumes with their ids plus the resolved dest path and config; a struct would just shuffle the same fields"
    )]
    pub(crate) async fn route_archive_move_out(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume_id: VolumeId,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<AppPathBuf>,
        dest_volume_id: VolumeId,
        dest_volume: Arc<dyn Volume>,
        dest_path: AppPathBuf,
        config: VolumeCopyConfig,
        initiator: Initiator,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // Resolve the one archive every source belongs to, and the inner path of each
        // (the `{ delete }` changeset needs archive-root-relative names).
        let first = source_paths.first().ok_or_else(|| WriteOperationError::IoError {
            path: String::new(),
            message: "no entries to move".into(),
        })?;
        let (archive_path, _) = archive_and_inner(first).ok_or_else(|| read_only_error(first, ReadOnlySide::Source))?;
        // Moving OUT of a read-only archive would need to DELETE the source entries;
        // tar/7z can't be edited, so refuse (copy-out still works via the read path).
        ensure_archive_writable(self.host(), &source_volume_id, &archive_path, ReadOnlySide::Source).await?;
        // The inner (archive-root-relative) path of each top-level source, kept
        // paired with the source so the delete batch can be filtered to exactly the
        // sources that extract in full.
        let mut inner_by_source: Vec<(AppPathBuf, String)> = Vec::with_capacity(source_paths.len());
        for source in &source_paths {
            let (source_archive, inner) =
                archive_and_inner(source).ok_or_else(|| read_only_error(source, ReadOnlySide::Source))?;
            if source_archive != archive_path {
                return Err(WriteOperationError::IoError {
                    path: failed_path_text(source),
                    message: "can't move entries out of more than one archive at once".into(),
                });
            }
            // An entry name is text, so a source whose name isn't names no entry.
            let inner = normalize_inner_path(&inner).ok_or_else(|| WriteOperationError::SourceNotFound {
                path: failed_path_text(source),
            })?;
            inner_by_source.push((source.clone(), inner));
        }

        let operation_id = cmdr_operation_log::new_operation_id();
        let progress_interval_ms = config.progress_interval_ms;
        // An agent's move answers for itself and leaves out what an agent may not take, a link of
        // the archive included, as its copy does.
        let state = Arc::new(
            self.new_operation_state(Duration::from_millis(progress_interval_ms))
                // No journal target: the op's one row is the zip's (`open_archive_op_between`).
                .landing_on(dest_volume_id.clone())
                .answering(config.answers.clone())
                .leaving_out_protected()
                .carrying_on_like_its_engine(),
        );
        state.note_hidden_links_accepted(config.accept_hidden_links);
        state.goes_on_from(&config.already_gone, &config.landed_before);

        // The op holds BOTH lanes (the archive's parent drive AND the destination),
        // so it serializes against other work on either device. The archive delete
        // runs on the parent drive's lane, which this op already owns.
        let lanes = vec![
            source_volume.lane_key(),
            dest_volume.lane_key(),
            super::routing::zip_lane(&archive_path),
        ];
        let journal_source_volume_id = source_volume_id.clone();
        let journal_dest_volume_id = dest_volume_id.clone();
        let journal_item_count = source_paths.len() as u64;
        let summary = OperationSummaryText {
            source: Some(source_volume.name().to_string()),
            destination: Some(dest_volume.name().to_string()),
            items: Some(volume_items_at(
                &*source_volume,
                &source_paths,
                config.source_kinds,
                Some((&*dest_volume, &*dest_path)),
            )),
        };
        let footprint = crate::manager::Footprint::moving_out(
            crate::manager::place_on(&*source_volume, &archive_path),
            crate::manager::places_on(&*source_volume, &source_paths),
            crate::manager::place_on(&*dest_volume, &dest_path),
        )
        .landing_as(source_paths.iter().map(|source| config.leaves.chosen_name_at(source)));
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::Move,
            lanes,
            volume_ids: vec![source_volume_id.clone(), dest_volume_id],
            summary,
            footprint,
            // Moving OUT of a zip rewrites the archive to drop the entries: that
            // rewrite is all-or-nothing, so there's nothing partial to reverse.
            rollback_support: crate::types::RollbackSupport::ArchiveMoveOut,
            preview_id: config.preview_id.clone(),
            reverses: None,
        };

        let events_for_op = Arc::clone(&events);
        let op_id_outer = operation_id.clone();
        let state_for_op = Arc::clone(&state);
        let progress_interval = Duration::from_millis(progress_interval_ms);

        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let events = events_for_op;
                let op_id = op_id_outer;
                let state = state_for_op;
                let task_guard = ManagedTaskGuard::new(ops.manager(), op_id.clone());
                let settle_volume = (source_volume_id.as_str() != "root").then(|| source_volume_id.clone());
                let _settled = WriteSettledGuard::new(
                    Arc::clone(&events),
                    op_id.clone(),
                    WriteOperationType::Move,
                    settle_volume,
                );

                // Wait out the confirming dialog's scan; see
                // `cmdr_operations::start_write_operation`.
                if crate::scan_bridge::await_claimed_preview(&ops, &*events, &op_id, WriteOperationType::Move, &state)
                    .await
                    .stopped()
                {
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                }

                // The row that credits whoever started the move. A move out rewrites the
                // archive, which can't be reversed, so it finalizes `not_rollbackable`
                // like every zip-inner edit.
                open_archive_op_between(
                    state.scope(),
                    &op_id,
                    ArchiveSubkind::Edit,
                    initiator,
                    &journal_source_volume_id,
                    &journal_dest_volume_id,
                    journal_item_count,
                );

                // What left while this waited its turn is told, and the rest goes on (`queued_sources.rs`).
                let edit = Edit(&op_id, WriteOperationType::Move, ArchiveSubkind::Edit, false);
                let Some(source_paths) = sources_left(edit, &*source_volume, &*events, &state, source_paths).await
                else {
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                };
                let mut inner_by_source = inner_by_source;
                let still_there: HashSet<&AppPathBuf> = source_paths.iter().collect();
                inner_by_source.retain(|(source, _)| still_there.contains(source));

                // What the extract moved: what its completion says, or for one that stopped and so
                // completed nothing, what the operation's own record has.
                let said_by_extract: Endings;
                let moved: &Endings;
                let status: ExecutionStatus = 'run: {
                    // How the archive looked before the first entry was read. The delete below
                    // takes entries because of what the extract landed, so it only ever runs
                    // on that same zip.
                    let extracted_from = ExtractedFrom::now(&state, &source_volume_id, &archive_path).await;

                    // Phase 1 — extract. The suppressing sink forwards progress/conflict
                    // to the FE but withholds the copy's terminal events (the compound op
                    // owns the single Move terminal); it captures the completion so the
                    // move can pass on how each item ended.
                    let suppress = Arc::new(SuppressTerminalsSink::over(Arc::clone(&events)));
                    let extract = Box::pin(crate::copy_volumes_with_progress(
                        Arc::clone(&suppress) as Arc<dyn OperationEventSink>,
                        &op_id,
                        &state,
                        Arc::clone(&source_volume),
                        &source_paths,
                        Arc::clone(&dest_volume),
                        &dest_path,
                        &config,
                    ))
                    .await;

                    let captured = suppress.captured_complete.lock_ignore_poison().take();
                    let unlisted_in_archive = captured.as_ref().map_or(0, |c| c.unlisted_in_archive);
                    moved = match &captured {
                        Some(completion) => {
                            said_by_extract = Endings::said_by(completion);
                            &said_by_extract
                        }
                        None => &state.endings,
                    };
                    // The move's own completion: the extract's endings, and what it says beside them.
                    let completed = |durability_unconfirmed| WriteCompleteEvent {
                        metadata_left_behind: state.metadata_losses.left_behind(&op_id),
                        durability_unconfirmed,
                        out_of_reach: state.out_of_reach(inner_by_source.iter().map(|(src, _)| failed_path_text(src))),
                        unlisted_in_archive,
                        not_transferred: state.left_behind(),
                        ..moved.completion(&op_id, WriteOperationType::Move)
                    };

                    let failed_with = |error| {
                        WriteErrorEvent::new(&op_id, WriteOperationType::Move, error)
                            .listing(state.carry_on.not_transferred())
                    };

                    // Cancel / rollback: leave the archive byte-for-byte intact. This
                    // matches the plain cross-volume move, whose source-delete phase never
                    // runs on cancel — the least-surprising outcome is "nothing was removed
                    // from my archive". The extract already kept (cancel) or rolled back
                    // (rollback) its own destination copies. A cancel can land mid-extract
                    // (the extract returns `Cancelled`) or in the window after a clean
                    // extract (`is_cancelled` true, extract `Ok`); both route here.
                    let cancelled = state.intent().is_cancelled()
                        || matches!(&extract, Err(f) if matches!(f.error, WriteOperationError::Cancelled { .. }));
                    // The archive keeps every entry on a cancel, what is out included, so the
                    // message must not say that only "the rest" is still in it.
                    let still_in_archive =
                        (moved.landed() > 0).then(|| OriginalsStillInPlace::counted(inner_by_source.len(), 0, None));
                    if cancelled {
                        moved.only_went(0);
                        // What the extract's own summary names: an original it couldn't put back, and
                        // what it couldn't take off the destination.
                        let left = suppress.captured_cancel.lock_ignore_poison().take();
                        let left = left.unwrap_or_else(CancelRollback::none);
                        let rollback = CancelRollback::none()
                            .with_staged_leftovers(left.staged_leftovers)
                            .with_recovered(left.recovered);
                        events.emit_cancelled(WriteCancelledEvent {
                            operation_id: op_id.to_string(),
                            operation_type: WriteOperationType::Move,
                            not_transferred: state.carry_on.not_transferred(),
                            files_processed: moved.moved(),
                            rollback: match still_in_archive {
                                Some(originals) => rollback.with_originals_still_in_place(originals),
                                None => rollback,
                            },
                        });
                        break 'run ExecutionStatus::Canceled;
                    }

                    // Build the delete batch: the inner paths of exactly the sources that
                    // extracted in full. On `Ok` that's every non-skipped source; on a hard
                    // error it's the durable prefix that completed before the failure. A
                    // source with a deep skip, one that errored, or one never reached stays
                    // in the archive — deleting it would drop an un-landed child (data
                    // loss). This is the per-source refinement of the old all-or-nothing
                    // batch: still ONE O(archive) rewrite, but over the converged subset.
                    // `suppress` collected the top-level sources that extracted in FULL
                    // (every file durably written, nothing left out) via its
                    // `note_source_landed_clean` override.
                    // "Durably" is the destination's closing barrier, which a copy
                    // that stopped on an error never ran. So it runs here, for the
                    // success and the prefix alike, and a refusal deletes nothing
                    // (`Volume::flush_writes`).
                    let unconfirmed = dest_volume.flush_writes().await.err().map(|e| {
                    log::warn!(
                        target: "write_durability",
                        "archive move-out: every source stays in the archive of op={op_id}, the extract isn't proven durable: {}",
                        cmdr_fs::log_error::LogError(&e)
                    );
                    crate::types::DurabilityUnconfirmed {
                        volume_name: state.sides.as_ref().map(|sides| sides.destination.volume_name.clone()),
                    }
                });
                    let landed = if unconfirmed.is_none() {
                        suppress.landed_clean.lock_ignore_poison().clone()
                    } else {
                        Vec::new()
                    };
                    let moving: Vec<&(AppPathBuf, String)> =
                        inner_by_source.iter().filter(|(src, _)| landed.contains(src)).collect();
                    // The first source the rewrite would drop: what a refused rewrite
                    // names as the original that stayed.
                    let first_moving = moving.first().map(|(src, _)| src.clone());
                    let inner_deletes: Vec<String> = moving.into_iter().map(|(_, inner)| inner.clone()).collect();
                    let extract_error = match &extract {
                        Ok(()) => None,
                        Err(f) => Some(f.error.clone()),
                    };

                    // Nothing extracted cleanly (every source skipped, or the first source
                    // errored): leave the archive intact and surface the outcome.
                    if inner_deletes.is_empty() {
                        break 'run match extract_error {
                            None => {
                                events.emit_complete(completed(unconfirmed));
                                ExecutionStatus::Done
                            }
                            Some(err) => {
                                // What had landed of a broken-off source is in the zip too.
                                moved.only_went(0);
                                events.emit_error(failed_with(err));
                                ExecutionStatus::Failed
                            }
                        };
                    }

                    // Phase 2 — rewrite the archive to drop the fully-extracted sources.
                    // The MOVE INVARIANT holds: the copy engine synced every destination
                    // file, the closing barrier above confirmed them, and cancel/rollback
                    // was handled above, so no entry is deleted
                    // whose bytes aren't durably on disk and staying there.
                    // Only what the reader showed, so what it hid under a moved
                    // folder, which never extracted, stays in the archive.
                    let changeset = Changeset {
                        deletes: inner_deletes,
                        deletes_spare_hidden: true,
                        ..Default::default()
                    };
                    let hooks = Arc::new(MutatorHooks::new(
                        Arc::clone(&state),
                        Arc::clone(&events),
                        op_id.clone(),
                        WriteOperationType::Move,
                        progress_interval,
                    ));
                    let hooks_for_blocking = Arc::clone(&hooks);
                    let delete_result = match extracted_from {
                        // Nothing says what the extract read, so every entry stays.
                        ExtractedFrom::CantTell => Err(changed_meanwhile(&archive_path)),
                        ExtractedFrom::Local(zip) => {
                            run_managed_edit(
                                &source_volume_id,
                                archive_path.clone(),
                                Arc::clone(&state),
                                hooks.remote_commit(),
                                move |working: &Path| apply_edit(working, zip, &changeset, &*hooks_for_blocking),
                            )
                            .await
                        }
                        ExtractedFrom::Remote(look) => {
                            run_managed_edit(
                                &source_volume_id,
                                archive_path.clone(),
                                Arc::clone(&state),
                                hooks.remote_commit().since(look),
                                move |working: &Path| {
                                    let zip = open_for_edit(working)?;
                                    apply_edit(working, zip, &changeset, &*hooks_for_blocking)
                                },
                            )
                            .await
                        }
                    };
                    // What the rewrite left behind, as every archive edit's terminal
                    // takes it: its temps go to the background cleanup on the
                    // parent's drive, and a stop names them and the new archives it
                    // kept. The extract's own were its copy's cleanup's.
                    let left = EditLeftovers::of(&state, &source_volume_id, None);
                    match delete_result {
                        Ok(()) => match extract_error {
                            // Fully clean, or a partial converge (some sources skipped):
                            // the moved entries are gone from the archive.
                            None => {
                                events.emit_complete(completed(None));
                                ExecutionStatus::Done
                            }
                            // The durable prefix moved out, but a later source failed to
                            // extract — surface the failure. A retry moves the rest (it
                            // CONVERGES: the prefix is already gone from the archive).
                            Some(err) => {
                                // What the later source had landed is in the zip too.
                                moved.only_went(hooks.latest_progress().entries_changed);
                                events.emit_error(failed_with(left.beside(err)));
                                ExecutionStatus::Failed
                            }
                        },
                        Err(EditError::Cancelled) => {
                            moved.only_went(0);
                            // Cancelled during the archive rewrite: the extract already
                            // landed and the archive is intact (temp abandoned) —
                            // effectively a completed copy.
                            events.emit_cancelled(WriteCancelledEvent {
                                operation_id: op_id.to_string(),
                                operation_type: WriteOperationType::Move,
                                not_transferred: state.carry_on.not_transferred(),
                                files_processed: moved.moved(),
                                rollback: left.with_originals(still_in_archive).on_cancel(),
                            });
                            ExecutionStatus::Canceled
                        }
                        Err(EditError::Op(err)) => {
                            moved.only_went(0);
                            // The extract landed but the archive couldn't be rewritten: the
                            // entries are intact and the copies are at the destination (no
                            // data loss), a move whose sources couldn't be removed. Reported
                            // as a plain cross-volume move reports one (`SourceNotRemoved`,
                            // #1695), unless the extract failed too: as there, the
                            // transfer's own failure stays the one reported.
                            let err = match (extract_error, first_moving) {
                                (Some(extract_error), _) => left.beside(extract_error),
                                (None, Some(first)) => WriteOperationError::SourceNotRemoved {
                                    path: failed_path_text(&first),
                                    landed_at: failed_path_text(&dest_path),
                                    cause: Box::new(left.beside(err)),
                                },
                                (None, None) => left.beside(err),
                            };
                            events.emit_error(failed_with(err));
                            ExecutionStatus::Failed
                        }
                    }
                };

                // Closes the row the move opened, before the terminal's cleanup.
                let status = with_what_stayed(&state, status);
                finalize_archive_op(state.scope(), ArchiveSubkind::Edit, false, status, moved);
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

/// Wraps the real event sink for the extract phase of an out-of-zip move: it
/// forwards every non-terminal event (progress, conflict prompts, scan) to the FE
/// but WITHHOLDS the copy's terminal events (`write-complete` / `write-cancelled`
/// / `write-error`) — the compound move op emits the single Move terminal itself.
/// The completion is captured so the driver can pass on how each item ended, and a
/// cancel's summary so the move names what the extract left.
pub(super) struct SuppressTerminalsSink {
    inner: Arc<dyn OperationEventSink>,
    captured_complete: Mutex<Option<WriteCompleteEvent>>,
    captured_cancel: Mutex<Option<CancelRollback>>,
    /// Top-level sources that extracted in FULL (every file durably written,
    /// nothing left out), collected via `note_source_landed_clean`. The compound
    /// op deletes exactly these from the archive.
    landed_clean: Mutex<Vec<AppPathBuf>>,
}

impl SuppressTerminalsSink {
    /// A sink over `inner` that has captured nothing yet.
    pub(super) fn over(inner: Arc<dyn OperationEventSink>) -> Self {
        Self {
            inner,
            captured_complete: Mutex::new(None),
            captured_cancel: Mutex::new(None),
            landed_clean: Mutex::new(Vec::new()),
        }
    }
}

impl SinkDecorator for SuppressTerminalsSink {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        *self.captured_complete.lock_ignore_poison() = Some(event);
    }
    fn emit_cancelled(&self, event: WriteCancelledEvent) {
        *self.captured_cancel.lock_ignore_poison() = Some(event.rollback);
    }
    fn emit_error(&self, _event: WriteErrorEvent) {}
    fn note_source_landed_clean(&self, source: &AppPath) {
        self.landed_clean.lock_ignore_poison().push(source.to_owned());
    }
}
