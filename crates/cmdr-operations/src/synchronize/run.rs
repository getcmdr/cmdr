//! The admitted run: deletes, then copies, each item re-checked right before it
//! acts.
//!
//! **Order.** Every file delete runs first, then every folder delete, deepest
//! first, each folder only once it's empty (❌ never recursive), then the copies.
//! So a type replacement (a folder where the plan copies a file, or the reverse)
//! is the removal of the old entry and then a copy into the empty place: the copy
//! never meets a cross-type clash, which no configured policy may resolve
//! (`conflict::resolution_for_clash`). A replacement is ONE unit: its removal
//! goes only when one of its copies still has its reviewed source, and its copies
//! only once the place is empty (else they're skipped as held back).
//! Copies then run batched per (direction, destination folder, overwrite), each
//! batch ONE call into the cross-volume copy engine, so streaming, conflict
//! handling, and the temp+rename overwrite are the engine's own.
//!
//! **The per-item re-check.** Right before an item acts, it is held to what the
//! plan saw: a delete's item to its expectation, a copy's source to its
//! fingerprint and its landing to its expectation. A copy batch re-checks all of
//! its items right before the batch starts; the window that leaves before a
//! later item's write is closed where it matters, at the write: an overwrite (or
//! any clash) asks the target binding again inside the resolver
//! (`target_binding.rs`). A mismatch skips the item with its typed reason and
//! the run goes on.
//!
//! **Stopping.** The run parks and stops at every item (`stop_or_park_async` on
//! the run's state, whose gate every part shares), and a part's driver parks
//! and stops inside itself. A failed part ends the run with that part's error;
//! a refused trash fails only its item, as a trash batch does.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId, SkipReason};

use super::super::event_sinks::OperationEventSink;
use super::super::manager::ManagedTaskGuard;
use super::super::source_binding::SourceFingerprint;
use super::super::state::{WriteOperationState, WriteSettledGuard};
use super::super::target_binding::TargetExpectation;
use super::super::transfer::volume::failed_path_text;
use super::super::types::{
    CancelRollback, SourceItemOutcome, TrashRefusedItems, VolumeCopyConfig, WriteCancelledEvent, WriteCompleteEvent,
    WriteErrorEvent, WriteOperationConfig, WriteOperationError, WriteOperationPhase, WriteOperationType,
    WriteSourceItemDoneEvent,
};
use super::super::wire_paths::{start_key, start_native};
use super::part_sink::{PartSink, Rebase, report_of, verdict_of};
use super::parts::{PartKind, PartVolumes, Parts, policy};
use super::tally::Tally;
use super::{SyncRun, SyncSide};

/// A run's steps, resolved under their roots and put in run order.
pub(super) struct Plan {
    pub(super) deletes: Vec<DeleteItem>,
    pub(super) batches: Vec<CopyBatch>,
}

impl Plan {
    fn items(&self) -> usize {
        self.deletes.len() + self.batches.iter().map(|b| b.items.len()).sum::<usize>()
    }

    fn bytes(&self) -> u64 {
        self.deletes.iter().map(|d| d.size).sum::<u64>()
            + self.batches.iter().flat_map(|b| &b.items).map(|i| i.size).sum::<u64>()
    }
}

/// One item a run takes away.
pub(super) struct DeleteItem {
    pub(super) side: SyncSide,
    pub(super) path: AppPathBuf,
    pub(super) via: DeleteVia,
    pub(super) target: TargetExpectation,
    pub(super) size: u64,
    /// The replaced entry this delete makes room for, if it's part of a type
    /// replacement.
    pub(super) replacement: Option<AppPathBuf>,
    /// How many names below its root: folders go deepest first.
    pub(super) depth: usize,
    /// Its folder lists two files under its name (`twin_names.rs`), so its path may open the one
    /// the comparison paired: it stays.
    pub(super) shares_its_name: bool,
}

impl DeleteItem {
    /// A folder: removed only once it's empty, never recursively.
    fn is_folder(&self) -> bool {
        self.target == TargetExpectation::Directory
    }

    pub(super) fn part_kind(&self) -> PartKind {
        match self.via {
            DeleteVia::Trash => PartKind::Trash(self.side),
            DeleteVia::Permanent => PartKind::Delete(self.side),
            DeleteVia::Aside { .. } => PartKind::Aside(self.side),
        }
    }
}

/// How a delete takes its item away.
pub(super) enum DeleteVia {
    Trash,
    Permanent,
    /// Into this folder, on the same volume.
    Aside {
        into: AppPathBuf,
    },
}

/// Copies from one side into one destination folder, under one policy.
pub(super) struct CopyBatch {
    pub(super) from: SyncSide,
    pub(super) overwrite: bool,
    pub(super) dest_parent: AppPathBuf,
    pub(super) items: Vec<CopyItem>,
}

/// One item a run copies.
pub(super) struct CopyItem {
    pub(super) source: AppPathBuf,
    pub(super) landing: AppPathBuf,
    pub(super) fingerprint: SourceFingerprint,
    pub(super) target: TargetExpectation,
    pub(super) size: u64,
    /// The replaced entry's place this copy lands in, if it's part of a type
    /// replacement: it runs only once that place is empty.
    pub(super) replacement: Option<AppPathBuf>,
    /// Its folder lists two files under its name (`twin_names.rs`): the one its path opens is
    /// copied, and the completion names the other.
    pub(super) shares_its_name: bool,
}

impl CopyItem {
    /// Whether its source is still what the plan saw (its fingerprint, in the
    /// namespace the fingerprint names).
    async fn source_holds(&self, volume: &dyn Volume) -> bool {
        self.fingerprint.still_holds_on(volume, &self.source).await
    }
}

/// Everything an admitted run owns.
pub(super) struct Admitted {
    pub(super) ops: crate::Operations,
    pub(super) events: Arc<dyn OperationEventSink>,
    pub(super) operation_id: OperationId,
    pub(super) state: Arc<WriteOperationState>,
    pub(super) left: Arc<dyn Volume>,
    pub(super) right: Arc<dyn Volume>,
    pub(super) run: SyncRun,
    pub(super) plan: Plan,
    pub(super) parts: Parts,
    pub(super) initiator: Initiator,
    pub(super) settle_volume: String,
}

/// How a run ended.
enum Ending {
    Completed,
    Cancelled,
    Failed(WriteOperationError),
}

/// The whole lifecycle of an admitted run: the items, the parts' journals, one
/// terminal event, `on_settled`, then `write-settled`.
pub(super) async fn drive(op: Admitted) {
    let Admitted {
        ops,
        events,
        operation_id,
        state,
        left,
        right,
        run,
        plan,
        parts,
        initiator,
        settle_volume,
    } = op;
    let task_guard = ManagedTaskGuard::new(ops.manager(), operation_id.clone());
    // Drops last: `write-settled` goes out after the terminal event and `on_settled`.
    let _settled = WriteSettledGuard::new(
        Arc::clone(&events),
        operation_id.to_string(),
        WriteOperationType::Sync,
        (settle_volume != cmdr_fs::volume::DEFAULT_VOLUME_ID).then_some(settle_volume),
    );

    let mut runner = Runner {
        events: Arc::clone(&events),
        id: operation_id.to_string(),
        state: Arc::clone(&state),
        left,
        right,
        progress_interval_ms: run.progress_interval_ms,
        space_shortfall: run.space_shortfall,
        left_id: run.left_volume_id.clone(),
        right_id: run.right_volume_id.clone(),
        parts,
        initiator,
        rebase: Arc::new(Mutex::new(Rebase::planned(plan.items(), plan.bytes()))),
        tally: Tally::default(),
        left_out_folders: Vec::new(),
        real_folders: RealFolders::default(),
    };
    let ending = runner.run(&plan).await;
    let Runner { parts, mut tally, .. } = runner;
    parts.finalize(match &ending {
        Ending::Completed => ExecutionStatus::Done,
        Ending::Cancelled => ExecutionStatus::Canceled,
        Ending::Failed(_) => ExecutionStatus::Failed,
    });

    let id = operation_id.to_string();
    match ending {
        Ending::Completed => events.emit_complete(WriteCompleteEvent {
            operation_id: id,
            operation_type: WriteOperationType::Sync,
            files_processed: tally.steps(),
            files_skipped: tally.skipped,
            bytes_processed: tally.bytes,
            appeared_during_move: None,
            top_level_skipped: None,
            refused: tally.refused.take(),
            metadata_left_behind: None,
            durability_unconfirmed: None,
            locked_kept: None,
            already_gone: None,
            attribute_skips: None,
            left_out: None,
            skip_reasons: tally.take_reasons(),
            out_of_reach: state.out_of_reach([]),
        }),
        Ending::Cancelled => events.emit_cancelled(WriteCancelledEvent {
            operation_id: id,
            operation_type: WriteOperationType::Sync,
            files_processed: tally.done,
            // What a run did stays: its parts are undone from History.
            rollback: CancelRollback::none(),
        }),
        Ending::Failed(error) => {
            log::warn!(target: "sync", "sync {operation_id} stopped: detail={:?}", error.log_detail());
            events.emit_error(WriteErrorEvent::new(id, WriteOperationType::Sync, error));
        }
    }
    task_guard.disarm();
    ops.manager().on_settled(&operation_id);
}

struct Runner {
    events: Arc<dyn OperationEventSink>,
    id: String,
    state: Arc<WriteOperationState>,
    left: Arc<dyn Volume>,
    right: Arc<dyn Volume>,
    progress_interval_ms: u64,
    space_shortfall: super::super::types::SpaceShortfall,
    left_id: String,
    right_id: String,
    parts: Parts,
    initiator: Initiator,
    rebase: Arc<Mutex<Rebase>>,
    tally: Tally,
    /// The folders a person left out because the destination can't store their name, each
    /// with the side it would have landed on (`run_refused_folder.rs`).
    left_out_folders: Vec<(SyncSide, AppPathBuf)>,
    /// The folders the server called folders a moment ago (`run_real_folders.rs`).
    real_folders: RealFolders,
}

impl Runner {
    async fn run(&mut self, plan: &Plan) -> Ending {
        let first_phase = if plan.deletes.is_empty() {
            WriteOperationPhase::Copying
        } else {
            WriteOperationPhase::Deleting
        };
        self.tick(first_phase);
        // A replacement is one unit: when none of its copies would land anything
        // (each source changed, or holds nothing but links whose target is gone),
        // nothing of the old entry goes. One that can't be read ends the run here,
        // ❌ never after the old entry went.
        let held = match self.replacements_held_back(plan).await {
            Ok(held) => held,
            Err(ending) => return ending,
        };
        for item in &plan.deletes {
            if self.state.stop_or_park_async().await {
                return Ending::Cancelled;
            }
            if let Some(why) = item.replacement.as_ref().and_then(|unit| held.get(unit)) {
                self.settle_unrun(
                    &item.path,
                    SourceItemOutcome::Skipped,
                    false,
                    Some(*why),
                    item.size,
                    phase_of(item),
                );
                continue;
            }
            if let Some(ending) = self.delete(item).await {
                return ending;
            }
        }
        // Which replaced places the deletes left empty, read once before any copy
        // lands in one.
        let cleared = self.replacements_cleared(plan).await;
        for batch in &plan.batches {
            if self.state.stop_or_park_async().await {
                return Ending::Cancelled;
            }
            if let Some(ending) = self.copy(batch, &cleared, &held).await {
                return ending;
            }
        }
        Ending::Completed
    }

    fn volume(&self, side: SyncSide) -> &Arc<dyn Volume> {
        match side {
            SyncSide::Left => &self.left,
            SyncSide::Right => &self.right,
        }
    }

    fn volume_id(&self, side: SyncSide) -> &str {
        match side {
            SyncSide::Left => &self.left_id,
            SyncSide::Right => &self.right_id,
        }
    }

    /// The run's own progress frame, between parts.
    fn tick(&self, phase: WriteOperationPhase) {
        let frame = self.rebase.lock_ignore_poison().frame(&self.id, phase);
        self.state.scope().status().update(
            &self.id,
            phase,
            None,
            frame.files_done,
            frame.files_total,
            frame.bytes_done,
            frame.bytes_total,
        );
        self.state.emit_progress_via_sink(&*self.events, frame);
    }

    /// Reports one step's verdict on `source_item_done`.
    fn report(&mut self, path: &AppPath, outcome: SourceItemOutcome, source_removed: bool, reason: Option<SkipReason>) {
        self.tally.note(outcome, reason);
        self.events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: self.id.clone(),
            source_path: failed_path_text(path),
            source_removed,
            outcome,
            skip_reason: reason,
        });
    }

    /// A step that settled before any part ran it.
    fn settle_unrun(
        &mut self,
        path: &AppPath,
        outcome: SourceItemOutcome,
        source_removed: bool,
        reason: Option<SkipReason>,
        size: u64,
        phase: WriteOperationPhase,
    ) {
        self.rebase.lock_ignore_poison().settle_unrun(size);
        if outcome == SourceItemOutcome::Skipped {
            // The rate never counts a skip as work done (`note_skipped`).
            self.state.note_skipped(1, size);
        }
        self.report(path, outcome, source_removed, reason);
        self.tick(phase);
    }

    /// The state `kind` runs on, opening its journal the first time. A trash part
    /// files its rows under the local drive holding `native`, its first item.
    fn open_part(&mut self, kind: PartKind, native: Option<&Path>) -> Arc<WriteOperationState> {
        let state = Arc::clone(&self.state);
        let host_volumes = state.scope().host().volumes();
        #[cfg(not(target_family = "wasm"))]
        let trash_side = || native.and_then(|first| crate::local_start::one_local_side(host_volumes, first));
        #[cfg(target_family = "wasm")]
        let trash_side = || {
            let _ = (host_volumes, native);
            None
        };
        let volumes = PartVolumes {
            left: &self.left_id,
            right: &self.right_id,
        };
        self.parts.open(kind, &state, &volumes, self.initiator, trash_side)
    }

    /// One delete step: re-check, then take the item away through its part.
    async fn delete(&mut self, item: &DeleteItem) -> Option<Ending> {
        let phase = phase_of(item);
        let volume = Arc::clone(self.volume(item.side));
        if item.shares_its_name {
            self.leave_unreached(&item.path, item.size, phase);
            return None;
        }
        // A folder on the way that's a link by now leads to files nobody reviewed.
        if let Some(reason) = self.real_folders.link_on_the_way(&volume, item).await {
            self.settle_unrun(
                &item.path,
                SourceItemOutcome::Skipped,
                false,
                Some(reason),
                item.size,
                phase,
            );
            return None;
        }
        match TargetExpectation::read(&*volume, &item.path).await {
            Err(_) => {
                self.settle_unrun(
                    &item.path,
                    SourceItemOutcome::Skipped,
                    false,
                    Some(SkipReason::UnverifiablePrecondition),
                    item.size,
                    phase,
                );
                return None;
            }
            // Already gone: what the step wanted holds (`delete/already_gone.rs`).
            Ok(TargetExpectation::Absent) => {
                if self.left_unreached(&*volume, &item.path, item.size, phase).await {
                    return None;
                }
                self.settle_unrun(&item.path, SourceItemOutcome::Done, true, None, item.size, phase);
                return None;
            }
            Ok(live) if !item.target.is_met_by(&live) => {
                self.settle_unrun(
                    &item.path,
                    SourceItemOutcome::Skipped,
                    false,
                    Some(SkipReason::TargetChanged),
                    item.size,
                    phase,
                );
                return None;
            }
            Ok(_) => {}
        }
        if item.is_folder() {
            self.remove_empty_folder(&volume, item, phase).await;
            return None;
        }

        let kind = item.part_kind();
        // The trash takes the item as a `std::path` value (`wire_paths::start_native`); an item
        // with no native spelling (a remote volume's) has no OS trash to go to.
        let native = start_native(&item.path);
        let part = self.open_part(kind, native.as_deref().ok());
        let sink = Arc::new(PartSink::new(
            Arc::clone(&self.events),
            Arc::clone(&self.state),
            Arc::clone(&self.rebase),
        ));
        self.rebase.lock_ignore_poison().begin(1, item.size);
        let result = match &item.via {
            DeleteVia::Permanent => {
                let config = WriteOperationConfig {
                    progress_interval_ms: self.progress_interval_ms,
                    ..WriteOperationConfig::default()
                };
                crate::delete::delete_volume_files_with_progress_inner(
                    Arc::clone(&volume),
                    self.volume_id(item.side),
                    &*sink,
                    &self.id,
                    &part,
                    std::slice::from_ref(&start_key(&item.path)),
                    &config,
                )
                .await
            }
            DeleteVia::Trash => match &native {
                Ok(native) => trash_one(&part, Arc::clone(&sink), &self.id, native.clone()).await,
                Err(refusal) => Err(refusal.clone()),
            },
            DeleteVia::Aside { into } => self.set_aside(&volume, &part, &sink, &item.path, into).await,
        };
        self.rebase.lock_ignore_poison().end();
        self.tally.bytes += sink.bytes_completed();
        let reports = sink.take_reports();
        let said = verdict_of(&reports, &item.path);
        // Whether the item is gone is the driver's answer where it gave one (a
        // folder a delete couldn't empty stays).
        let removed = report_of(&reports, &item.path).is_none_or(|r| r.source_removed);
        match result {
            Ok(()) => {
                let reason = match &item.via {
                    DeleteVia::Aside { into } => {
                        let landing = item.path.file_name().and_then(|name| into.join(name).ok());
                        landing.and_then(|landing| self.skip_reason_at(&landing))
                    }
                    _ => None,
                };
                match said {
                    Some(SourceItemOutcome::Failed) => self.report(&item.path, SourceItemOutcome::Failed, false, None),
                    Some(SourceItemOutcome::Skipped) => self.report(
                        &item.path,
                        SourceItemOutcome::Skipped,
                        false,
                        Some(reason.unwrap_or(SkipReason::TargetChanged)),
                    ),
                    Some(SourceItemOutcome::Done) | None => {
                        self.parts.note_done(kind, 1);
                        self.report(&item.path, SourceItemOutcome::Done, removed, None);
                    }
                }
                self.tick(phase);
                None
            }
            Err(WriteOperationError::Cancelled { .. }) => Some(Ending::Cancelled),
            // A trash refusal is the item's, as in a trash batch: it stays where it was.
            Err(WriteOperationError::TrashRefused {
                reason,
                finder_may_trash,
                ..
            }) => {
                let refused = self.tally.refused.get_or_insert(TrashRefusedItems {
                    item_count: 0,
                    reason,
                    finder_may_trash: Vec::new(),
                });
                refused.item_count += 1;
                refused.finder_may_trash.extend(finder_may_trash);
                self.report(&item.path, SourceItemOutcome::Failed, false, None);
                self.tick(phase);
                None
            }
            Err(error) => {
                self.report(&item.path, SourceItemOutcome::Failed, false, None);
                Some(Ending::Failed(error))
            }
        }
    }

    /// A set-aside: the folder it goes into, then a same-volume move.
    async fn set_aside(
        &self,
        volume: &Arc<dyn Volume>,
        part: &Arc<WriteOperationState>,
        sink: &Arc<PartSink>,
        source: &AppPath,
        into: &AppPath,
    ) -> Result<(), WriteOperationError> {
        volume.create_directory_all(into).await.map_err(|e| {
            super::super::transfer::volume::map_volume_error(
                &failed_path_text(into),
                super::super::transfer::volume::PathRole::Destination,
                e,
            )
        })?;
        let config = VolumeCopyConfig {
            progress_interval_ms: self.progress_interval_ms,
            conflict_resolution: policy(false),
            ..VolumeCopyConfig::default()
        };
        crate::transfer::volume::move_within_same_volume_with_progress(
            Arc::clone(sink) as Arc<dyn OperationEventSink>,
            &self.id,
            part,
            Arc::clone(volume),
            &[start_key(source)],
            &start_key(into),
            &config,
        )
        .await
    }

    /// The typed reason the target binding skipped a clash at `landing`, if it did.
    fn skip_reason_at(&self, landing: &AppPath) -> Option<SkipReason> {
        self.state
            .expected_targets
            .as_deref()
            .and_then(|targets| targets.skip_reason_for(landing))
    }

    /// Whether `item`, skipped by the copy engine with no reason of its own, was
    /// skipped for a clash. A file always was. A folder was only if the target
    /// binding skipped a clash inside it: it may also hold children left out for
    /// several reasons, and nothing at its landing changed then.
    fn clashed(&self, item: &CopyItem) -> bool {
        !item.fingerprint.is_directory() || self.clashes_inside(item) > 0
    }

    /// How many files met something new inside the folder `item` lands as, a place
    /// the review saw empty.
    fn clashes_inside(&self, item: &CopyItem) -> usize {
        let targets = self.state.expected_targets.as_deref();
        targets.map_or(0, |targets| targets.skipped_inside(&item.landing))
    }

    /// One copy batch: re-check each item, then one call into the copy engine.
    async fn copy(
        &mut self,
        batch: &CopyBatch,
        cleared: &HashSet<AppPathBuf>,
        held: &HashMap<AppPathBuf, SkipReason>,
    ) -> Option<Ending> {
        let phase = WriteOperationPhase::Copying;
        if self.left_out_with_its_folder(batch) {
            return None;
        }
        let source_volume = Arc::clone(self.volume(batch.from));
        let dest_volume = Arc::clone(self.volume(batch.from.other()));
        // Asked before anything looks at the landings: a drive that drops the period of `dir.`
        // would answer for `dir`.
        let (names, refused) = self.refused_by_name(batch).await;
        let mut kept: Vec<&CopyItem> = Vec::with_capacity(batch.items.len());
        for item in &batch.items {
            if self.state.stop_or_park_async().await {
                return Some(Ending::Cancelled);
            }
            if !item.source_holds(&*source_volume).await {
                if self
                    .left_unreached(&*source_volume, &item.source, item.size, phase)
                    .await
                {
                    continue;
                }
                let (gone, reason) = no_longer_held(&*source_volume, &item.source).await;
                self.settle_unrun(
                    &item.source,
                    SourceItemOutcome::Skipped,
                    gone,
                    Some(reason),
                    item.size,
                    phase,
                );
                continue;
            }
            // Part of a replacement whose old entry is still there: held back. When the
            // run kept that entry because these would land nothing, that's why.
            if let Some(unit) = item.replacement.as_ref().filter(|unit| !cleared.contains(*unit)) {
                let reason = match held.get(unit) {
                    Some(
                        why @ (SkipReason::NoContent | SkipReason::BrokenLink | SkipReason::UnverifiablePrecondition),
                    ) => *why,
                    _ => SkipReason::TargetChanged,
                };
                self.settle_unrun(
                    &item.source,
                    SourceItemOutcome::Skipped,
                    false,
                    Some(reason),
                    item.size,
                    phase,
                );
                continue;
            }
            if refused.is_some() || refuses_the_name_of(&names, &item.landing) {
                kept.push(item);
                continue;
            }
            match TargetExpectation::read_landing(&*dest_volume, &item.landing).await {
                Ok(live) if item.target.is_met_by(&live) => {
                    if live == TargetExpectation::Absent && self.name_taken(&*dest_volume, item, phase).await {
                        continue;
                    }
                    if item.shares_its_name {
                        self.note_unreached(&item.source);
                    }
                    kept.push(item);
                }
                Ok(_) => self.settle_unrun(
                    &item.source,
                    SourceItemOutcome::Skipped,
                    false,
                    Some(SkipReason::TargetChanged),
                    item.size,
                    phase,
                ),
                Err(_) => self.settle_unrun(
                    &item.source,
                    SourceItemOutcome::Skipped,
                    false,
                    Some(SkipReason::UnverifiablePrecondition),
                    item.size,
                    phase,
                ),
            }
        }
        if kept.is_empty() {
            return None;
        }
        if let Some(folder) = refused {
            return self.ask_before_the_copy(batch, &kept, folder).await;
        }

        let kind = PartKind::Copy {
            from: batch.from,
            overwrite: batch.overwrite,
        };
        let part = self.open_part(kind, None);
        let sink = Arc::new(PartSink::new(
            Arc::clone(&self.events),
            Arc::clone(&self.state),
            Arc::clone(&self.rebase),
        ));
        self.rebase
            .lock_ignore_poison()
            .begin(kept.len(), kept.iter().map(|i| i.size).sum());
        let sources: Vec<AppPathBuf> = kept.iter().map(|item| item.source.clone()).collect();
        let config = VolumeCopyConfig {
            progress_interval_ms: self.progress_interval_ms,
            conflict_resolution: policy(batch.overwrite),
            space_shortfall: self.space_shortfall,
            ..VolumeCopyConfig::default()
        };
        let result = crate::copy_volumes_with_progress(
            Arc::clone(&sink) as Arc<dyn OperationEventSink>,
            &self.id,
            &part,
            source_volume,
            &sources,
            Arc::clone(&dest_volume),
            &batch.dest_parent,
            &config,
        )
        .await;
        self.rebase.lock_ignore_poison().end();
        self.tally.bytes += sink.bytes_completed();
        if let Err(failure) = &result
            && let Some(folder) = refused_folder(&*dest_volume, &batch.dest_parent, &failure.error).await
        {
            return self.ask_about_refused_folder(&part, &sink, batch, &kept, folder).await;
        }
        let reports = sink.take_reports();
        let before = self.tally.before_batch();
        // Why the engine left out what it did, a file at a time. A clash is the binding's
        // to say: the engine skips one with no reason of its own.
        let mut left_out = sink.skip_reasons();
        for item in &kept {
            left_out.add(self.skip_reason_at(&item.landing), 1);
            left_out.add(Some(SkipReason::TargetChanged), self.clashes_inside(item));
        }
        for item in kept {
            let reason = self.skip_reason_at(&item.landing);
            let report = report_of(&reports, &item.source);
            match (reason, report.map(|r| r.outcome)) {
                (Some(reason), _) => self.report(&item.source, SourceItemOutcome::Skipped, false, Some(reason)),
                (None, Some(SourceItemOutcome::Failed)) => {
                    self.report(&item.source, SourceItemOutcome::Failed, false, None);
                }
                (None, Some(SourceItemOutcome::Skipped)) => {
                    let reason = report
                        .and_then(|r| r.skip_reason)
                        .or_else(|| self.clashed(item).then_some(SkipReason::TargetChanged));
                    self.report(&item.source, SourceItemOutcome::Skipped, false, reason);
                }
                (None, Some(SourceItemOutcome::Done)) => {
                    self.parts.note_done(kind, 1);
                    self.report(&item.source, SourceItemOutcome::Done, false, None);
                }
                // Nothing said: done if the batch finished, unreached if it stopped.
                (None, None) if result.is_ok() => {
                    self.parts.note_done(kind, 1);
                    self.report(&item.source, SourceItemOutcome::Done, false, None);
                }
                (None, None) => {}
            }
        }
        // A folder is one step, whatever stayed behind inside it, and one that landed in part
        // reads as done: the engine counted the files left out.
        self.tally.add_left_inside(&before, sink.files_skipped(), left_out);
        match result {
            Ok(()) => {
                self.tick(phase);
                None
            }
            Err(failure) if matches!(failure.error, WriteOperationError::Cancelled { .. }) => Some(Ending::Cancelled),
            Err(failure) => Some(Ending::Failed(failure.error)),
        }
    }
}

#[path = "run_out_of_reach.rs"]
mod out_of_reach;
#[path = "run_real_folders.rs"]
mod real_folders;
#[path = "run_refused_folder.rs"]
mod refused_folder;
#[path = "run_removal.rs"]
mod removal;

use real_folders::RealFolders;
use refused_folder::{refused_folder, refuses_the_name_of};
use removal::{no_longer_held, trash_one};

/// The phase a delete reports under.
fn phase_of(item: &DeleteItem) -> WriteOperationPhase {
    match item.via {
        DeleteVia::Trash => WriteOperationPhase::Trashing,
        DeleteVia::Permanent | DeleteVia::Aside { .. } => WriteOperationPhase::Deleting,
    }
}
