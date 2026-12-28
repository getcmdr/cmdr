//! Tracked rollback: removes the files a copy created, emitting reverse progress.

use crate::event_sinks::OperationEventSink;
use crate::ledger::{CopyTransaction, WrittenFile};
use crate::reversal::{
    LastTry, LocalRetries, OnDisk, Removals, ReversalTally, drained, is_undone, remove_local_dir_if_empty,
    remove_local_file,
};
use crate::state::{WindDown, WriteOperationState};
use crate::types::{WriteCancelledEvent, WriteOperationPhase, WriteOperationType, WriteProgressEvent};
use cmdr_operation_log::rollback::{ItemResult, WaitPhase};
use cmdr_operation_log::types::OperationId;
use cmdr_operation_log::types::SkipReason;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::settle::stop_keeping_displaced_aside;

/// Rolls back created files with progress events, checking for cancellation between deletions.
///
/// Emits progress events with _decreasing_ `files_done` / `bytes_done` so the frontend's
/// progress bars count backwards from the cancellation point toward zero (no UI flicker,
/// no separate rollback view). Both axes are interpolated over the LEDGER's own length, so
/// a reversal that walks its whole ledger lands the bar on zero whether it removed every
/// entry or left some standing — a bar stranded at 94% reads as a crash, and a user who
/// thinks the app crashed never reads the summary that would have explained things.
///
/// Every entry is rechecked immediately before it's removed; one something else changed
/// since is left alone and counted, never deleted. What got left, and why, comes back in
/// the returned [`ReversalTally`]. Does NOT call `transaction.commit()`: the caller must
/// commit unconditionally, since this function already removed whatever it removed.
///
/// A file something else holds is tried again on the spot, then once more after every other
/// file and before the folders (`reversal.rs`), each time rechecked first.
#[allow(
    clippy::too_many_arguments,
    reason = "Needs the full progress state at cancellation time to emit reverse progress"
)]
pub(super) fn rollback_with_progress(
    transaction: &mut CopyTransaction,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    wind_down: &WindDown,
    operation_type: WriteOperationType,
    files_at_cancel: usize,
    bytes_at_cancel: u64,
    files_total: usize,
    bytes_total: u64,
) -> ReversalTally<PathBuf> {
    rollback_through(
        &OnDisk,
        transaction,
        events,
        operation_id,
        wind_down,
        operation_type,
        files_at_cancel,
        bytes_at_cancel,
        files_total,
        bytes_total,
    )
}

/// Undoes a stopped copy, then tells the person what went and what stayed. Takes the
/// transaction, because nothing may touch its files after this.
#[allow(
    clippy::too_many_arguments,
    reason = "rollback_with_progress's arguments, with the state its wind-down comes from"
)]
pub(super) fn roll_back_and_report(
    mut transaction: CopyTransaction,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    files_done: usize,
    bytes_done: u64,
    files_total: usize,
    bytes_total: u64,
) {
    let mut reversal = rollback_with_progress(
        &mut transaction,
        events,
        operation_id,
        &WindDown::of(state),
        WriteOperationType::Copy,
        files_done,
        bytes_done,
        files_total,
        bytes_total,
    );
    // Before any is taken back: `rollback` says what became of those.
    let landed = state.endings.landed();
    let made: HashSet<PathBuf> = transaction.created_dirs.iter().cloned().collect();
    let recovered = stop_keeping_displaced_aside(transaction, state, operation_id);
    let (outcome, decided) = (reversal.outcome(), reversal.take_decided());
    // The folders it made were never items of its own.
    let gone = decided
        .iter()
        .filter(|(path, result)| is_undone(*result) && !made.contains(path));
    state.endings.taken_back(gone.count());
    crate::journal::record_own_rollback(state.scope(), outcome, decided);
    events.emit_cancelled(WriteCancelledEvent {
        operation_id: operation_id.to_string(),
        operation_type: WriteOperationType::Copy,
        not_transferred: state.carry_on.not_transferred(),
        files_processed: landed,
        rollback: reversal.into_cancel_rollback().with_recovered(recovered),
    });
}

/// [`rollback_with_progress`] with its removals as a seam ([`Removals`]).
#[allow(
    clippy::too_many_arguments,
    reason = "rollback_with_progress's arguments plus the seam"
)]
fn rollback_through(
    removals: &dyn Removals,
    transaction: &mut CopyTransaction,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    wind_down: &WindDown,
    operation_type: WriteOperationType,
    files_at_cancel: usize,
    bytes_at_cancel: u64,
    files_total: usize,
    bytes_total: u64,
) -> ReversalTally<PathBuf> {
    let files_to_process = transaction.created_files().len();
    let mut tally = ReversalTally::default();
    let mut last_progress_time = crate::rt::now();

    // Emit initial rollback phase event (same values as cancellation point)
    let emit = |current_file: Option<String>, files_left: usize, bytes_left: u64| {
        wind_down.report(
            events,
            WriteProgressEvent::new(
                operation_id,
                operation_type,
                WriteOperationPhase::RollingBack,
                current_file,
                files_left,
                files_total,
                bytes_left,
                bytes_total,
            ),
        );
    };
    emit(None, files_at_cancel, bytes_at_cancel);

    let mut retries = LocalRetries::telling(wind_down, |in_use| wind_down.report_waiting(events, in_use, None));
    let mut held: Vec<(WrittenFile, LastTry)> = Vec::new();
    // Throttled progress events with decreasing values. The counters advance
    // for every entry the reversal decided, removed or not.
    let mut show_progress = |tally: &ReversalTally<PathBuf>, path: &Path| {
        if crate::rt::since(last_progress_time) < wind_down.progress_interval() {
            return;
        }
        let (files_left, bytes_left) = drained(files_at_cancel, bytes_at_cancel, tally.processed(), files_to_process);
        let name = path.file_name().map(|n| n.to_string_lossy().to_string());
        emit(Some(name.unwrap_or_default()), files_left, bytes_left);
        last_progress_time = crate::rt::now();
    };

    // Reverse newest first, draining the ledger as it goes and checking for
    // cancellation before each. The intent is read BEFORE the pop: an entry taken
    // off the ledger and then left standing would be a file on disk nothing
    // claims any more.
    loop {
        // Check if user cancelled the rollback (RollingBack → Stopped)
        if wind_down.stop_requested() {
            log::info!(
                "rollback_with_progress: rollback cancelled at {}/{} files, keeping remaining",
                tally.processed(),
                files_to_process,
            );
            // These were found in use, whatever the stop left unlooked at.
            for (file, _) in held {
                tally.record(ItemResult::Skipped(SkipReason::InUse), file.path);
            }
            tally.mark_canceled();
            return tally;
        }

        let Some(entry) = transaction.pop_file() else {
            break;
        };
        // Rechecked here, one item before the act — ❌ never in a batch, where a
        // verification would age while other items were processed.
        let mut last_try = LastTry::default();
        let result = retries.run(WaitPhase::Files, &entry.path, || {
            remove_local_file(&entry, &mut last_try, removals)
        });
        if matches!(result, ItemResult::Skipped(SkipReason::InUse)) {
            // Its last try comes once the others are done, so it isn't decided yet.
            held.push((entry, last_try));
            retries.set_aside();
            continue;
        }
        tally.record(result, entry.path.clone());

        show_progress(&tally, &entry.path);

        // E2E-only, like the copy loop's throttle: the host's rollback pace.
        if let Some(pause) = wind_down.pace() {
            std::thread::sleep(pause);
        }
    }

    let finished = retries.last_tries(
        held,
        |(file, _)| &file.path,
        |(file, last_try)| remove_local_file(file, last_try, removals),
        |result, (file, _)| {
            tally.record(result, file.path.clone());
            show_progress(&tally, &file.path);
        },
    );
    if !finished {
        tally.mark_canceled();
        return tally;
    }

    // The directories this copy created, deepest-first and empty-only. No
    // progress events: this is fast, and it's leftovers rather than anything a
    // person is waiting on.
    for dir in transaction.created_dirs.iter().rev() {
        let result = retries.run(WaitPhase::Folders, dir, || remove_local_dir_if_empty(dir, removals));
        tally.record(result, dir.clone());
    }

    // And the entries this copy renamed out of the way come home, now that the
    // directories standing on their names are gone. Not tallied: the counters
    // are about the items the person asked to copy, and one of their own files
    // returning isn't one of those. `reversal.rs` says the same.
    transaction.restore_displaced();

    // The frame that lands on zero, so a run whose last items fell inside the
    // throttle window still ends where it ended.
    emit(None, 0, 0);
    tally
}

#[cfg(test)]
#[path = "rollback_tests.rs"]
mod tests;
