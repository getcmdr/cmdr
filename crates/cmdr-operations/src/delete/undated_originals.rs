//! The delete a person may ask for once a move left originals standing for want of a date
//! (`../transfer/volume/undated_originals.rs`): a camera or an e-reader that dates nothing, where the
//! move could only copy (#2552).
//!
//! ❗ It deletes people's originals for good, so in doubt a file stays:
//!
//! - **The answer names the move, ❌ never a path.** What may go is the engine's own record of that move,
//!   handed out once. An unknown move, one answered already, one that was undone since, and one from
//!   before a restart delete nothing.
//! - **Only a person's word deletes.** "Always do this" is a person's word for their own moves alone
//!   ([`Answer::DeleteAsAlways`]): a move an agent started asks, whatever the setting says.
//! - **Each file is looked at right before its own delete**, its copy first, by the sweep every move
//!   between volumes ends with (`source_sweep.rs`, with an `UndatedCheck`). What differs in anything the
//!   device says stays, and so does everything once the device was connected anew.
//! - **A folder goes only once it lists nothing**, ❌ never with something in it.
//!
//! It runs as a delete like any other: queued on both volumes' lanes, so no undo of the move runs
//! beside it, with its Pause, its Cancel, its waits for a dropped server, and its own history. The move's
//! history counts each original that went as moved from then on.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::types::{EntryType, ItemOutcome, OperationId, SkipReason};

use super::super::endings::{ItemEnding, ORIGINAL_KEPT};
use super::super::event_sinks::OperationEventSink;
use super::super::locked_sources::LockedPlan;
use super::super::state::WriteOperationState;
use super::super::transfer::left_in_source::LeftInSource;
use super::super::transfer::originals_progress::OriginalsProgress;
use super::super::transfer::volume::{
    CarriedSource, Removals, Sparing, Swept, UndatedCheck, UndatedOriginals, failed_path_text, label_of,
    leftover_folder_name, sweep_carried_source,
};
use super::super::types::{
    SourceItemOutcome, UndatedOriginalsAnswer as Answer, UndatedOriginalsOutcome as Outcome, WriteCompleteEvent,
    WriteOperationError, WriteOperationType, WriteSourceItemDoneEvent,
};
use super::completed::{completion, emit_stopped};
use crate::removal::ends_the_sweep;

impl super::super::Operations {
    /// Answers what becomes of the originals that the finished move `moved_by` left because their device
    /// gives no dates (`AppearedDuringMove::undated_count`). A delete runs as an operation of its own.
    pub fn answer_undated_originals(
        &self,
        events: Arc<dyn OperationEventSink>,
        moved_by: &OperationId,
        answer: Answer,
    ) -> Outcome {
        let taken = self.stores().undated_originals().take_if(moved_by, |originals| {
            answer != Answer::DeleteAsAlways || originals.started_by_a_person()
        });
        let outcome = match (taken, answer) {
            (Err(_), _) => Outcome::AskThePerson,
            (Ok(None), _) => Outcome::NothingWaits,
            (Ok(Some(_)), Answer::Keep) => Outcome::Kept,
            (Ok(Some(originals)), Answer::Delete | Answer::DeleteAsAlways) => {
                let started = self.start_undated_delete(events, originals, moved_by.clone());
                Outcome::Deleting {
                    operation_id: started.operation_id,
                }
            }
        };
        log::info!(target: "delete", "undated originals of move {moved_by}: {answer:?} -> {outcome:?}");
        outcome
    }
}

/// The delete's body, for `volume`, what serves the originals' volume id by now.
pub(super) async fn delete_undated_originals(
    volume: &Arc<dyn Volume>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    originals: &UndatedOriginals,
    moved_by: &OperationId,
) -> Result<(), WriteOperationError> {
    let picked: Vec<AppPathBuf> = originals.sources().iter().map(|(source, _)| source.clone()).collect();
    super::super::mount_boundary::refuse_deleting_a_volume_mount(&**volume, &picked, state).await?;
    let size_of = |file: &AppPath| originals.size_of(file).unwrap_or(0);
    let total = originals.file_count();
    state.endings.plan_removal(total, originals.files().map(size_of).sum());
    let copies_on = state.volume(originals.destination_volume_id());
    let mut left = LeftInSource::default();
    let progress = OriginalsProgress::open(events, state, (operation_id, WriteOperationType::Delete), 0, total);
    let nothing_skipped = HashSet::new();
    let mut through = 0;
    for (source, carried) in originals.sources() {
        if state.stop_or_park_async().await {
            return Err(emit_stopped(
                events,
                state,
                operation_id,
                WriteOperationType::Delete,
                None,
            ));
        }
        let files = carried.file_count();
        let journaled: Mutex<HashSet<AppPathBuf>> = Mutex::default();
        let journal = |file: &AppPath| {
            if originals.size_of(file).is_some() && journaled.lock_ignore_poison().insert(file.to_owned()) {
                super::super::journal::record_volume_leaf(
                    state.scope(),
                    EntryType::File,
                    originals.source_volume_id(),
                    file,
                    None,
                    i64::try_from(size_of(file)).ok(),
                    None,
                    false,
                    ItemOutcome::Done,
                );
            }
        };
        let tell = |gone: usize, last: &AppPath| progress.tick(through + gone.min(files), || label_of(last));
        let removals = Removals::telling_each(&tell, &journal);
        let swept = match &copies_on {
            Some(copies_on) => {
                let check = UndatedCheck {
                    originals,
                    state,
                    copies_on,
                };
                let sparing = Sparing {
                    held: None,
                    keeps_streams: false,
                    undated: Some(&check),
                    skipped: &nothing_skipped,
                    locked: &LockedPlan::none(),
                };
                sweep_carried_source(state, volume, source, carried, sparing, &removals).await
            }
            // Nothing can say that a copy is there.
            None => Ok(Swept::Through(Default::default())),
        };
        // An answer that was lost with the connection leaves open whether a file went until now.
        let gone = removals.files_gone(source, carried);
        for file in files_of(source, carried).filter(|file| removals.took(file)) {
            journal(file);
        }
        let bytes = files_of(source, carried)
            .filter(|file| removals.took(file))
            .map(size_of)
            .sum();
        state.settle(ItemEnding::Removed { bytes }, gone);
        if gone > 0
            && let Some(journal) = state.scope().journal()
        {
            journal.note_originals_gone(moved_by, gone);
        }
        let mut went_whole = false;
        match swept {
            // A folder may hold what the move had left there for another reason, and then it stays.
            Ok(Swept::Through(left)) => {
                went_whole = gone == files && left.appeared + left.unproven + left.unreached == 0
            }
            Ok(Swept::Stopped) => {
                return Err(emit_stopped(
                    events,
                    state,
                    operation_id,
                    WriteOperationType::Delete,
                    None,
                ));
            }
            Err(e) if matches!(e.error, VolumeError::Cancelled(_)) => {
                return Err(emit_stopped(
                    events,
                    state,
                    operation_id,
                    WriteOperationType::Delete,
                    None,
                ));
            }
            Err(e) if ends_the_sweep(&e.error) => return Err(e.into_write_error()),
            // One the device won't let go of stays, like any other: the rest can still go.
            Err(e) => log::warn!(
                target: "delete",
                "op={operation_id}: {} stays: {}",
                LogPrivate::path(&e.path),
                LogError(&e.error)
            ),
        }
        let stayed = files - gone;
        state.settle(ORIGINAL_KEPT, stayed);
        let is_folder = matches!(carried, CarriedSource::Folder(_));
        if stayed > 0 {
            let folder = leftover_folder_name(source, is_folder);
            left.note_packed(folder, 0, 0, u32::try_from(stayed).unwrap_or(u32::MAX), 0);
        }
        source_done(events, state, operation_id, source, went_whole, gone, is_folder);
        through += files;
        progress.tick(through, || label_of(source));
    }
    progress.close(total);
    events.emit_complete(WriteCompleteEvent {
        appeared_during_move: left.appeared_during_move(),
        ..completion(state, operation_id, WriteOperationType::Delete)
    });
    Ok(())
}

/// The files of one source that may go.
fn files_of<'a>(source: &'a AppPathBuf, carried: &'a CarriedSource) -> impl Iterator<Item = &'a AppPath> {
    let (own, inside) = match carried {
        CarriedSource::File(_) => (Some(source.as_app_path()), None),
        CarriedSource::Folder(ledger) => (None, Some(ledger.carried_files())),
    };
    own.into_iter().chain(inside.into_iter().flatten())
}

fn source_done(
    events: &dyn OperationEventSink,
    state: &WriteOperationState,
    operation_id: &OperationId,
    source: &AppPath,
    went_whole: bool,
    gone: usize,
    is_folder: bool,
) {
    let left_alone = gone == 0;
    if left_alone {
        state.endings.source_left_out(is_folder);
    }
    events.emit_source_item_done(WriteSourceItemDoneEvent {
        operation_id: operation_id.to_string(),
        source_path: failed_path_text(source),
        source_removed: went_whole,
        outcome: if left_alone {
            SourceItemOutcome::Skipped
        } else {
            SourceItemOutcome::Done
        },
        skip_reason: left_alone.then_some(SkipReason::OriginalKept),
    });
}
