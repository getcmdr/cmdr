//! The admitted run: deletes, then copies, each item re-checked right before it
//! acts.
//!
//! **Order.** Every file delete runs first, then every folder delete, deepest
//! first, each folder only once it's empty (❌ never recursive), then the copies,
//! then each type replacement (a folder where the plan copies a file, or the
//! reverse) as ONE step: the old entry goes aside, its copies land in the empty
//! place, and only a complete replacement lets the old entry go
//! (`run_replacement.rs`). So a copy never meets a cross-type clash, which no
//! configured policy may resolve (`conflict::resolution_for_clash`). A replacement
//! starts only when one of its copies still has its reviewed source, and its copies
//! run only once the place is empty (else they're skipped as held back). An old
//! entry bound for the trash or the dated folder goes there first, in that same step.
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

use super::super::endings::LeftOut;
use super::super::event_sinks::OperationEventSink;
use super::super::manager::ManagedTaskGuard;
use super::super::state::{WriteOperationState, WriteSettledGuard};
use super::super::target_binding::TargetExpectation;
use super::super::transfer::recovered_name::with_originals_kept;
use super::super::transfer::volume::failed_path_text;
use super::super::types::{
    CancelRollback, RecoveredOriginal, SourceItemOutcome, TransferLeaves, TrashRefusedItems, VolumeCopyConfig,
    WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent, WriteOperationConfig, WriteOperationError,
    WriteOperationPhase, WriteOperationType, WriteSourceItemDoneEvent,
};
use super::super::wire_paths::{start_key, start_native};
use super::part_sink::{PartSink, Rebase, report_of, verdict_of};
use super::parts::{PartKind, PartVolumes, Parts, policy};
use super::plan::{CopyBatch, CopyItem, DeleteItem, DeleteVia, Plan};
use super::tally::{LeftOutByEngine, Tally};
use super::{SyncRun, SyncSide};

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
        left_root: run.left_root.clone(),
        right_root: run.right_root.clone(),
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
        withheld: None,
        kept_aside: Vec::new(),
    };
    let ending = runner.run(&plan).await;
    // Only an archive leaves any out, and a run never writes into one.
    let unlisted_in_archive = [SyncSide::Left, SyncSide::Right]
        .map(|side| runner.volume(side).unlisted_files())
        .into_iter()
        .sum();
    let Runner {
        parts,
        mut tally,
        kept_aside,
        ..
    } = runner;
    parts.finalize(match &ending {
        Ending::Completed => ExecutionStatus::Done,
        Ending::Cancelled => ExecutionStatus::Canceled,
        Ending::Failed(_) => ExecutionStatus::Failed,
    });

    let id = operation_id.to_string();
    match ending {
        Ending::Completed => {
            tally.settle_into(&state.endings);
            events.emit_complete(WriteCompleteEvent {
                refused: tally.refused.take(),
                may_be_deleted: tally.may_be_deleted.take(),
                out_of_reach: state.out_of_reach([]),
                kept_aside,
                unlisted_in_archive,
                // The steps are the plan's rows, and nobody picked those one by one.
                top_level_skipped: None,
                ..state.endings.completion(&id, WriteOperationType::Sync)
            });
        }
        Ending::Cancelled => events.emit_cancelled(WriteCancelledEvent {
            operation_id: id,
            operation_type: WriteOperationType::Sync,
            files_processed: tally.done(),
            // What a run did stays: its parts are undone from History.
            rollback: CancelRollback::none()
                .with_recovered(tally.recovered.drain(..).chain(kept_aside).collect())
                .with_may_be_deleted(tally.may_be_deleted.take()),
        }),
        Ending::Failed(error) => {
            let error = with_originals_kept(error, kept_aside);
            log::warn!(target: "sync", "sync {operation_id} stopped: detail={:?}", error.log_detail());
            events.emit_error(
                WriteErrorEvent::new(id, WriteOperationType::Sync, error)
                    .with_may_be_deleted(tally.may_be_deleted.take()),
            );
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
    left_root: AppPathBuf,
    right_root: AppPathBuf,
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
    /// The verdicts on a replacement's copies, held until it's settled: one whose old entry came
    /// back didn't land after all (`run_replacement.rs`). `None` outside a replacement.
    withheld: Option<Vec<WriteSourceItemDoneEvent>>,
    /// What a replacement left under another name, for the terminal event to say.
    kept_aside: Vec<RecoveredOriginal>,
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
        // (each source changed, or holds nothing but links that lead nowhere),
        // nothing of the old entry goes. One that can't be read ends the run here,
        // ❌ never after the old entry went.
        let held = match self.replacements_held_back(plan).await {
            Ok(held) => held,
            Err(ending) => return ending,
        };
        // Found out before the first delete: a copy's own check comes after them all.
        if let Some(ending) = self.refuse_without_room(plan, &held).await {
            return ending;
        }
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
        // Last, so whatever ends the run before them leaves their old entries untouched.
        self.replace_each(&plan.replacements, &held)
            .await
            .unwrap_or(Ending::Completed)
    }

    fn volume(&self, side: SyncSide) -> &Arc<dyn Volume> {
        match side {
            SyncSide::Left => &self.left,
            SyncSide::Right => &self.right,
        }
    }

    fn root(&self, side: SyncSide) -> &AppPath {
        match side {
            SyncSide::Left => &self.left_root,
            SyncSide::Right => &self.right_root,
        }
    }

    fn volume_id(&self, side: SyncSide) -> &str {
        match side {
            SyncSide::Left => &self.left_id,
            SyncSide::Right => &self.right_id,
        }
    }

    /// A state for something the run itself puts on `side`: a record of it names the volume it's
    /// on, which the run's own state has two of.
    fn state_writing_to(&self, side: SyncSide) -> Arc<WriteOperationState> {
        let (from, to) = (self.volume_id(side.other()).into(), self.volume_id(side).into());
        Arc::new(WriteOperationState::child_of(&self.state).with_journal_volumes(from, to))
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

    /// The running part ended. `settled` says each of its items has its verdict now, whatever that
    /// is; a cancel or a failure leaves the rest of them to do.
    fn end_part(&self, settled: bool) {
        let mut rebase = self.rebase.lock_ignore_poison();
        match settled {
            true => rebase.end(),
            false => rebase.stop(),
        }
    }

    /// Reports one step's verdict on `source_item_done`.
    fn report(&mut self, path: &AppPath, outcome: SourceItemOutcome, source_removed: bool, reason: Option<SkipReason>) {
        self.tally.note(outcome, source_removed, reason);
        self.tell(path, outcome, source_removed, reason);
    }

    /// [`Self::report`]'s event alone, for a step the tally counts another way.
    fn tell(&mut self, path: &AppPath, outcome: SourceItemOutcome, source_removed: bool, reason: Option<SkipReason>) {
        let verdict = WriteSourceItemDoneEvent {
            operation_id: self.id.clone(),
            source_path: failed_path_text(path),
            source_removed,
            outcome,
            skip_reason: reason,
        };
        match &mut self.withheld {
            Some(withheld) => withheld.push(verdict),
            None => self.events.emit_source_item_done(verdict),
        }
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
        if self.left_behind_a_link(&volume, item, phase).await {
            return None;
        }
        match TargetExpectation::read(&*volume, &item.path).await {
            Err(_) => {
                self.settle_left(&item.path, item.size, phase);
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
                Box::pin(crate::delete::delete_volume_files_with_progress_inner(
                    Arc::clone(&volume),
                    self.volume_id(item.side),
                    &*sink,
                    &self.id,
                    &part,
                    std::slice::from_ref(&start_key(&item.path)),
                    &config,
                ))
                .await
            }
            DeleteVia::Trash => match &native {
                Ok(native) => trash_one(&part, Arc::clone(&sink), &self.id, native.clone()).await,
                Err(refusal) => Err(refusal.clone()),
            },
            DeleteVia::Aside { into } => self.set_aside(&volume, &part, &sink, &item.path, into).await,
        };
        self.end_part(matches!(result, Ok(()) | Err(WriteOperationError::TrashRefused { .. })));
        self.tally.take_ending(&sink);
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
                self.tally.refused = match (
                    self.tally.refused.take(),
                    TrashRefusedItems::of([(reason, 1)], finder_may_trash),
                ) {
                    (Some(so_far), Some(more)) => Some(so_far.and(more)),
                    (so_far, more) => so_far.or(more),
                };
                self.tell(&item.path, SourceItemOutcome::Failed, false, None);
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
        Box::pin(crate::transfer::volume::move_within_same_volume_with_progress(
            Arc::clone(sink) as Arc<dyn OperationEventSink>,
            &self.id,
            part,
            Arc::clone(volume),
            &[start_key(source)],
            &start_key(into),
            &config,
        ))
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
        if self.left_out_with_its_landing(&*dest_volume, batch).await {
            return None;
        }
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
                        why @ (SkipReason::NoContent
                        | SkipReason::BrokenLink
                        | SkipReason::LinkNotHeld
                        | SkipReason::LinkToDestination
                        | SkipReason::UnverifiablePrecondition),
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
            leaves: TransferLeaves::per_source(kept.iter().filter_map(|item| item.landing_name())),
            ..VolumeCopyConfig::default()
        };
        // ❗ The engine goes on the heap, here and for a delete: every step up to `drive` holds this
        // call, a replacement's several of them, and inline they took a runtime worker past its
        // stack (2 MB, a debug build).
        let unreached_before = self.skipped_out_of_reach();
        let result = Box::pin(crate::copy_volumes_with_progress(
            Arc::clone(&sink) as Arc<dyn OperationEventSink>,
            &self.id,
            &part,
            source_volume,
            &sources,
            Arc::clone(&dest_volume),
            &batch.dest_parent,
            &config,
        ))
        .await;
        self.tally.take_ending(&sink);
        let refused = match &result {
            Err(failure) => refused_folder(&*dest_volume, &batch.dest_parent, &failure.error).await,
            Ok(()) => None,
        };
        self.end_part(result.is_ok() || refused.is_some());
        if let Some(folder) = refused {
            return self.ask_about_refused_folder(&part, &sink, batch, &kept, folder).await;
        }
        let reports = sink.take_reports();
        let before = self.tally.before_batch();
        // Why the engine left out what it did, a file at a time. A clash is the binding's
        // to say: the engine skips one with no reason of its own.
        let unreached = self.skipped_out_of_reach().saturating_sub(unreached_before);
        let mut left_out = sink.left_out(unreached);
        for item in &kept {
            if let Some(reason) = self.skip_reason_at(&item.landing) {
                left_out.explain(LeftOut::Because(reason), 1);
            }
            left_out.explain(LeftOut::Because(SkipReason::TargetChanged), self.clashes_inside(item));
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
        let engine = LeftOutByEngine {
            reasons: left_out,
            unreached,
        };
        self.tally.add_left_inside(&before, engine);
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

#[path = "run_landing_folder.rs"]
mod landing_folder;
#[path = "run_out_of_reach.rs"]
mod out_of_reach;
#[path = "run_real_folders.rs"]
mod real_folders;
#[path = "run_refused_folder.rs"]
mod refused_folder;
#[path = "run_removal.rs"]
mod removal;
#[path = "run_replacement.rs"]
mod replacement;
#[path = "run_space.rs"]
mod space;

use real_folders::RealFolders;
use refused_folder::{refused_folder, refuses_the_name_of};
use removal::{no_longer_held, phase_of, trash_one};
