//! Managed batch rename for Ask Cmdr's reviewed rename proposals.
//!
//! This module owns the server-side rows and collision-safe driver. Independent
//! rows and chains rename directly in dependency order. Each cycle and each
//! case-only rename uses one same-directory temporary name. Which rows run and in
//! what order (spelling, conflicts, look-alikes, the step plan) is `bulk/plan.rs`.

use super::super::state::IntentCell;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_operation_log::types::OperationId;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::super::endings::{Endings, ItemEnding, LeftOut};
use super::super::event_sinks::OperationEventSink;
use super::super::in_flight_temps::Parked;
use super::super::manager::{self, OperationDescriptor, OperationSummaryText};
use super::super::source_binding::SourceFingerprint;
use super::super::state::{WriteOperationState, WriteSettledGuard};
use super::super::types::{
    CancelRollback, SourceItemOutcome, WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent, WriteOperationError,
    WriteOperationStartResult, WriteOperationType, WriteProgressEvent, WriteSourceItemDoneEvent,
};
use crate::local_disk::rename_exclusive as rename_local_exclusive;
use crate::transfer::volume::label_of;
use cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX;
use cmdr_fs::twin_path;
use cmdr_fs::volume::{LaneKey, VolumeId};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, SkipReason};

mod by_move;
mod plan;
mod recorder;
mod refused;
mod remote;
use recorder::BulkRenameRecorder;
use refused::{refused_rows, split_refused};
use remote::bulk_rename_remote;

pub use by_move::RenamesStarted;

use plan::{RenamePlanStep, build_execution_plan, settle_local_conflicts, spelled_destinations};

/// One immutable row that the user allowed and preflight accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkRenameRow {
    /// The caller's id for the row, which its outcome names.
    pub row_id: String,
    /// The file to rename.
    pub source: AppPathBuf,
    /// Where it lands: the new name in the source's folder.
    pub destination: AppPathBuf,
    /// What the source looked like when the user reviewed it.
    pub expected_fingerprint: SourceFingerprint,
}

impl BulkRenameRow {
    /// The row renaming `old_name` to `new_name` in the folder `dir` (Multi-Rename's session
    /// folder, as its listing names it), each name joined typed, so a POSIX volume's
    /// `a\b.txt` stays one name on Windows.
    ///
    /// # Errors
    ///
    /// The validation reason a name breaks when it's no plain name in `dir` (empty, `.`,
    /// `..`, a `/` or NUL, or a `\` under a drive or UNC folder).
    pub fn in_folder(
        row_id: String,
        dir: &AppPath,
        (old_name, new_name): (&str, &str),
        expected_fingerprint: SourceFingerprint,
    ) -> Result<Self, cmdr_fs::validation::ValidationError> {
        Ok(Self {
            row_id,
            source: Self::source_in(dir, old_name)?,
            destination: Self::source_in(dir, new_name)?,
            expected_fingerprint,
        })
    }

    /// `name` in the folder `dir`, joined as [`Self::in_folder`] joins a row's names: what a
    /// host reads a row's source by before it has the fingerprint.
    ///
    /// # Errors
    ///
    /// As [`Self::in_folder`].
    pub fn source_in(dir: &AppPath, name: &str) -> Result<AppPathBuf, cmdr_fs::validation::ValidationError> {
        crate::wire_paths::app_child(dir, name)
    }
}

/// Why a reviewed batch of renames wouldn't start. Nothing was renamed.
///
/// ❌ Not prose: each surface words its own variant, and a volume refusal rides as the
/// `WriteOperationError` the transfer dialogs already word.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub enum RenameStartError {
    /// No row is left to run: every source was dropped before the batch got here (unreadable
    /// at preflight, or turned off in the review).
    NothingToRename,
    /// A row would move its file to another folder. Unreachable through a rename group, which
    /// binds one shared parent, and refused rather than run as a move.
    NotInOneFolder,
    /// The engine refused before anything ran: the volume isn't connected, or the batch's
    /// move couldn't start.
    Engine { error: WriteOperationError },
}

impl std::fmt::Display for RenameStartError {
    /// ❗ For logs and debugging only. A log line prints it through `LogError`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        cmdr_fs::log_error::write_plain(self, f)
    }
}

/// The one text behind `Display` and `LogError`: the engine's refusal marks its own paths.
impl cmdr_fs::log_error::ErrorLogText for RenameStartError {
    fn write_log_text(&self, out: &mut cmdr_fs::log_error::ErrorText<'_>) -> std::fmt::Result {
        use std::fmt::Write as _;
        match self {
            Self::NothingToRename => out.write_str("no rename left to run"),
            Self::NotInOneFolder => out.write_str("a row would change folders"),
            Self::Engine { error } => {
                out.write_str("the engine refused: ")?;
                out.error(error)
            }
        }
    }
}

/// How one row ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BulkRenameOutcome {
    /// Its item is at the new name.
    Done,
    /// Its item stayed under the old name.
    Left(LeftOut),
    /// The run stopped before its turn.
    NotReached,
}

impl BulkRenameOutcome {
    /// Something else has the new name, or a row it waits for stayed there.
    const TAKEN: Self = Self::Left(LeftOut::AlreadyThere);
    /// The item isn't the one the person reviewed any more.
    const CHANGED: Self = Self::Left(LeftOut::Because(SkipReason::Drift));
    /// The folder takes no such name.
    const REFUSED: Self = Self::Left(LeftOut::Because(SkipReason::NameRefused));
    const FAILED: Self = Self::Left(LeftOut::Because(SkipReason::Failed));

    #[cfg(test)]
    fn is_done(self) -> bool {
        self == Self::Done
    }
}

impl crate::Operations {
    /// Starts one queued, same-volume batch rename. The caller has already resolved
    /// the proposal id and exact accepted-preflight subset; this layer receives only
    /// immutable backend rows, never frontend paths or names.
    pub(crate) fn start_bulk_rename(
        &self,
        events: Arc<dyn OperationEventSink>,
        volume_id: VolumeId,
        rows: Vec<BulkRenameRow>,
        initiator: Initiator,
    ) -> Result<WriteOperationStartResult, RenameStartError> {
        if rows.is_empty() {
            return Err(RenameStartError::NothingToRename);
        }
        // A destination is a NEW name in its folder, so a same-named twin's pick on
        // it (the row's parent, joined) means nothing; and a twin's row sits in the
        // folder past its pick (`cmdr_fs::twin_path`).
        let rows: Vec<BulkRenameRow> = rows
            .into_iter()
            .map(|row| BulkRenameRow {
                destination: twin_path::unpicked_app(&row.destination).into_owned(),
                ..row
            })
            .collect();
        if rows
            .iter()
            .any(|row| twin_path::folder_of_app(&row.source) != twin_path::folder_of_app(&row.destination))
        {
            return Err(RenameStartError::NotInOneFolder);
        }

        // `root` is the only backend that owns raw local paths here. Every mounted
        // volume, including a locally mounted removable drive, stays on its Volume
        // route so its listing and connection semantics remain authoritative.
        let uses_local_paths = self.host().volumes().local_disk(&volume_id).is_some();
        let (lanes, volume_ids, settled_volume, rows, volume) = if uses_local_paths {
            (vec![LaneKey::new("root")], Vec::new(), None, rows, None)
        } else {
            // `start_renames` classified an unregistered id before this; one missing NOW left the
            // registry in between (an unmount race). Plain `get`: `start_renames` refused a
            // routed row.
            let volume = self
                .host()
                .volumes()
                .get(&volume_id)
                .ok_or_else(|| RenameStartError::Engine {
                    error: WriteOperationError::SourceNoLongerConnected {
                        path: rows[0].source.wire().into_owned(),
                    },
                })?;
            let rows = spelled_destinations(volume.as_ref(), rows);
            (
                vec![volume.lane_key()],
                vec![volume_id.clone()],
                Some(volume_id.clone()),
                rows,
                Some(volume),
            )
        };

        let operation_id = cmdr_operation_log::new_operation_id();
        let summary = OperationSummaryText {
            source: Some(format!("{} files", rows.len())),
            destination: None,
            items: None,
        };
        let footprint = manager::Footprint::renaming(
            rows.iter()
                .map(|row| manager::place_of(volume.as_deref(), &row.source))
                .collect(),
            rows.iter()
                .map(|row| manager::place_of(volume.as_deref(), &row.destination))
                .collect(),
        );
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::Rename,
            lanes,
            volume_ids,
            summary,
            footprint,
            // A rename moves no bytes: cancelling stops before the next name, and
            // the ones already renamed stay renamed.
            rollback_support: crate::types::RollbackSupport::InstantChange,
            // No scan preview: nothing walked a tree to plan this op.
            preview_id: None,
            reverses: None,
        };
        let state = Arc::new(self.new_operation_state(Duration::from_millis(200)));
        let events_for_task = Arc::clone(&events);
        let operation_id_for_task = operation_id.clone();
        let rows_for_task = rows.clone();
        let volume_id_for_task = volume_id.clone();
        let state_for_task = Arc::clone(&state);
        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let task_guard = manager::ManagedTaskGuard::new(ops.manager(), operation_id_for_task.clone());
                let _settled_guard = WriteSettledGuard::new(
                    Arc::clone(&events_for_task),
                    operation_id_for_task.clone(),
                    WriteOperationType::Rename,
                    settled_volume,
                );
                super::super::journal::open_volume_op(
                    state_for_task.scope(),
                    &operation_id_for_task,
                    OpKind::Rename,
                    initiator,
                    &volume_id_for_task,
                    Some(&volume_id_for_task),
                    rows_for_task.len() as u64,
                );

                let recorder = Arc::new(BulkRenameRecorder::new(
                    state_for_task.shared_scope(),
                    volume_id_for_task.clone(),
                ));
                // The folder's name rules, the same every other rename meets (`refused.rs`).
                let refused = refused_rows(ops.host(), &volume_id_for_task, &rows_for_task).await;
                let (kept, refused_rows) = split_refused(&rows_for_task, &refused);
                recorder.record_unmoved(&refused_rows, &vec![BulkRenameOutcome::REFUSED; refused_rows.len()]);
                let run = if kept.is_empty() {
                    BulkRenameRun {
                        outcomes: Vec::new(),
                        cancelled: false,
                    }
                } else if uses_local_paths {
                    let rows = kept.clone();
                    let intent = state_for_task.intent().clone();
                    let recorder = Arc::clone(&recorder);
                    let renaming = ops
                        .host()
                        .runtime()
                        .spawn_blocking(move || bulk_rename_local(&rows, &intent, &recorder));
                    match renaming.await {
                        Ok(result) => result,
                        Err(join_error) => BulkRenameRun::failed(kept.len(), join_error.to_string()),
                    }
                // By id, not by path: a bulk rename acts on the drive itself; it has no
                // archive or `.git` routing.
                } else if let Some(volume) = state_for_task.volume(&volume_id_for_task) {
                    bulk_rename_remote(
                        ops.host(),
                        &volume,
                        &kept,
                        &volume_id_for_task,
                        &state_for_task,
                        &recorder,
                    )
                    .await
                } else {
                    BulkRenameRun::failed(kept.len(), "volume unavailable".to_string())
                };
                let run = run.with_refused(&refused);
                let endings = &state_for_task.endings;
                run.settle_into(endings);

                if uses_local_paths {
                    for (row, outcome) in rows_for_task.iter().zip(run.outcomes.iter()) {
                        if *outcome == BulkRenameOutcome::Done && row.source != row.destination {
                            super::notify_rename_in_listing(
                                ops.host(),
                                &volume_id_for_task,
                                &row.source,
                                &row.destination,
                            )
                            .await;
                        }
                    }
                }

                emit_bulk_rename_progress(
                    events_for_task.as_ref(),
                    &state_for_task,
                    &operation_id_for_task,
                    &rows_for_task,
                    &run.outcomes,
                );
                let cut_short = (run.skipped() > 0 && !run.cancelled)
                    .then(|| state_for_task.held_volumes.any_switched_off())
                    .flatten();
                let status = if let Some(volume) = cut_short {
                    // The rows it never got to aren't refusals to count: a person switched
                    // the connection off under it, and the operation says so.
                    events_for_task.emit_error(WriteErrorEvent::new(
                        &operation_id_for_task,
                        WriteOperationType::Rename,
                        WriteOperationError::DirectConnectionOff {
                            path: volume.root().wire().into_owned(),
                            volume_name: volume.name().to_string(),
                        },
                    ));
                    ExecutionStatus::Failed
                } else if run.cancelled {
                    events_for_task.emit_cancelled(WriteCancelledEvent {
                        operation_id: operation_id_for_task.to_string(),
                        operation_type: WriteOperationType::Rename,
                        not_transferred: None,
                        files_processed: run.processed(),
                        rollback: CancelRollback::none(),
                    });
                    ExecutionStatus::Canceled
                } else {
                    events_for_task.emit_complete(WriteCompleteEvent {
                        // The rows are the picked items, and `files_skipped` counts them already.
                        top_level_skipped: None,
                        ..endings.completion(&operation_id_for_task, WriteOperationType::Rename)
                    });
                    ExecutionStatus::Done
                };
                super::super::journal::finalize_op_recorded(state_for_task.scope(), OpKind::Rename, status, endings);

                // After the finalize: the sweep adds to the rows of a finished operation.
                recorder.parked().release();
                task_guard.disarm();
                ops.manager().on_settled(&operation_id_for_task);
            })
        };

        self.manager().spawn_managed(descriptor, state, Box::new(deferred));
        Ok(WriteOperationStartResult {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Rename,
        })
    }
}

#[derive(Debug)]
struct BulkRenameRun {
    outcomes: Vec<BulkRenameOutcome>,
    cancelled: bool,
}

impl BulkRenameRun {
    fn failed(row_count: usize, _detail: String) -> Self {
        Self {
            outcomes: vec![BulkRenameOutcome::FAILED; row_count],
            cancelled: false,
        }
    }

    /// The verdict once no further hop will land: journals the rows that never moved,
    /// then hands the outcomes up.
    fn settled(
        rows: &[BulkRenameRow],
        outcomes: Vec<BulkRenameOutcome>,
        cancelled: bool,
        recorder: &BulkRenameRecorder,
    ) -> Self {
        recorder.record_unmoved(rows, &outcomes);
        Self { outcomes, cancelled }
    }

    fn skipped(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| **outcome != BulkRenameOutcome::Done)
            .count()
    }

    /// Says how each row ended. A row nobody reached has no ending.
    fn settle_into(&self, endings: &Endings) {
        endings.plan(self.outcomes.len(), 0);
        for outcome in &self.outcomes {
            let ending = match *outcome {
                BulkRenameOutcome::Done => ItemEnding::landed(0),
                BulkRenameOutcome::Left(why) => ItemEnding::LeftOut { why, bytes: 0 },
                BulkRenameOutcome::NotReached => continue,
            };
            endings.record(ending, 1);
        }
    }

    fn processed(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| **outcome == BulkRenameOutcome::Done)
            .count()
    }
}

/// Local batch engine used on the blocking pool. Acyclic rows move directly in
/// dependency order. Only cycles and case-only changes use a sibling temporary.
fn bulk_rename_local(rows: &[BulkRenameRow], intent: &IntentCell, recorder: &BulkRenameRecorder) -> BulkRenameRun {
    // A row on the local disk always has a native spelling; one without can't run here.
    let Some(ends) = rows.iter().map(StdEnds::of).collect::<Option<Vec<StdEnds>>>() else {
        return BulkRenameRun::failed(rows.len(), "a row with no native path".to_string());
    };
    let mut active: Vec<bool> = rows
        .iter()
        .zip(&ends)
        .map(|(row, ends)| local_fingerprint_matches(row, ends))
        .collect();
    let mut outcomes = before_the_first(&active);
    settle_local_conflicts(rows, &ends, &mut active, &mut outcomes);
    complete_noop_rows(rows, &active, &mut outcomes, recorder);
    for step in build_execution_plan(rows, &active) {
        if intent.is_cancelled() {
            return BulkRenameRun::settled(rows, outcomes, true, recorder);
        }
        match step {
            RenamePlanStep::Direct(index) => {
                rename_local_direct(&rows[index], &ends[index], &mut outcomes[index], recorder);
            }
            RenamePlanStep::CaseOnly(index) => {
                rename_local_case_only(&rows[index], &ends[index], &mut outcomes[index], recorder);
            }
            RenamePlanStep::Cycle(indices) => rename_local_cycle(rows, &ends, &indices, &mut outcomes, recorder),
        }
    }
    BulkRenameRun::settled(rows, outcomes, false, recorder)
}

/// Each row's outcome as the run starts: one that isn't `active` changed since the review.
fn before_the_first(active: &[bool]) -> Vec<BulkRenameOutcome> {
    let outcome = |active: &bool| match active {
        true => BulkRenameOutcome::NotReached,
        false => BulkRenameOutcome::CHANGED,
    };
    active.iter().map(outcome).collect()
}

/// A rotation that can't turn leaves each of its rows where it is, for the next one's item has the
/// name it wants. `why` is the one row's that stopped it.
fn leave_rotation(outcomes: &mut [BulkRenameOutcome], indices: &[usize], stopped_by: usize, why: BulkRenameOutcome) {
    for index in indices {
        outcomes[*index] = BulkRenameOutcome::TAKEN;
    }
    outcomes[stopped_by] = why;
}

/// Completes every active row whose destination is its source without touching the
/// filesystem. A no-op rename still belongs in the log as a `Done` row.
fn complete_noop_rows(
    rows: &[BulkRenameRow],
    active: &[bool],
    outcomes: &mut [BulkRenameOutcome],
    recorder: &BulkRenameRecorder,
) {
    for (index, row) in rows.iter().enumerate().filter(|(index, _)| active[*index]) {
        if row.source == row.destination {
            outcomes[index] = BulkRenameOutcome::Done;
            recorder.record_hop(row, &row.source, &row.destination);
        }
    }
}

/// Whether the row's local source is still the file the preflight recorded.
fn local_fingerprint_matches(row: &BulkRenameRow, ends: &StdEnds) -> bool {
    SourceFingerprint::capture_local(&ends.source).is_some_and(|actual| actual == row.expected_fingerprint)
}

fn rename_local_direct(
    row: &BulkRenameRow,
    ends: &StdEnds,
    outcome: &mut BulkRenameOutcome,
    recorder: &BulkRenameRecorder,
) {
    if !local_fingerprint_matches(row, ends) {
        *outcome = BulkRenameOutcome::CHANGED;
        return;
    }
    recorder.note_write(&ends.source, &ends.destination);
    *outcome = match rename_local_exclusive(&ends.source, &ends.destination) {
        Ok(()) => {
            recorder.record_hop(row, &row.source, &row.destination);
            BulkRenameOutcome::Done
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => BulkRenameOutcome::TAKEN,
        Err(_) => BulkRenameOutcome::FAILED,
    };
}

fn rename_local_case_only(
    row: &BulkRenameRow,
    ends: &StdEnds,
    outcome: &mut BulkRenameOutcome,
    recorder: &BulkRenameRecorder,
) {
    if !local_fingerprint_matches(row, ends) {
        *outcome = BulkRenameOutcome::CHANGED;
        return;
    }
    let Some(temporary) = unique_temporary_path(&row.source, &row.row_id) else {
        *outcome = BulkRenameOutcome::FAILED;
        return;
    };
    let Some(parked) = park_local(row, ends, &temporary, recorder) else {
        *outcome = BulkRenameOutcome::FAILED;
        return;
    };
    recorder.note_write(&temporary.path, &ends.destination);
    *outcome = match rename_local_exclusive(&temporary.path, &ends.destination) {
        Ok(()) => {
            recorder.record_hop(row, &temporary.app, &row.destination);
            recorder.parked().landed(parked);
            BulkRenameOutcome::Done
        }
        Err(error) => {
            unpark_local(row, ends, &temporary, parked, recorder);
            if error.kind() == io::ErrorKind::AlreadyExists {
                BulkRenameOutcome::TAKEN
            } else {
                BulkRenameOutcome::FAILED
            }
        }
    };
}

/// Moves `row`'s item onto its private name, written down first (`in_flight_parked.rs`). `None`
/// when it stayed where it was, or may have.
fn park_local(
    row: &BulkRenameRow,
    ends: &StdEnds,
    temporary: &Temporary,
    recorder: &BulkRenameRecorder,
) -> Option<Parked> {
    let parked = recorder
        .parked()
        .park_local(&temporary.path, &ends.source, &ends.destination)
        .ok()?;
    recorder.note_write(&ends.source, &temporary.path);
    if rename_local_exclusive(&ends.source, &temporary.path).is_err() {
        match cmdr_fs::disk::symlink_metadata(&ends.source) {
            Ok(_) => recorder.parked().landed(parked),
            // The disk went, maybe after it made the rename.
            Err(_) => recorder.parked().leave(parked),
        }
        return None;
    }
    recorder.record_hop(row, &row.source, &temporary.app);
    Some(parked)
}

/// Puts `row`'s item back from its private name, or leaves it to the ledger.
fn unpark_local(
    row: &BulkRenameRow,
    ends: &StdEnds,
    temporary: &Temporary,
    parked: Parked,
    recorder: &BulkRenameRecorder,
) {
    recorder.note_write(&temporary.path, &ends.source);
    if rename_local_exclusive(&temporary.path, &ends.source).is_ok() {
        recorder.record_hop(row, &temporary.app, &row.source);
        recorder.parked().landed(parked);
    } else {
        recorder.parked().leave(parked);
    }
}

/// Rotates a closed dependency component with one temporary. Once staging has
/// started, the bounded component finishes or rolls back before cancellation is
/// observed again, so Cmdr never intentionally strands a private temp name.
fn rename_local_cycle(
    rows: &[BulkRenameRow],
    ends: &[StdEnds],
    indices: &[usize],
    outcomes: &mut [BulkRenameOutcome],
    recorder: &BulkRenameRecorder,
) {
    let changed = indices
        .iter()
        .find(|index| !local_fingerprint_matches(&rows[**index], &ends[**index]));
    if let Some(changed) = changed {
        leave_rotation(outcomes, indices, *changed, BulkRenameOutcome::CHANGED);
        return;
    }
    let first = indices[0];
    let Some(temporary) = unique_temporary_path(&rows[first].source, &rows[first].row_id) else {
        leave_rotation(outcomes, indices, first, BulkRenameOutcome::FAILED);
        return;
    };
    let Some(parked) = park_local(&rows[first], &ends[first], &temporary, recorder) else {
        leave_rotation(outcomes, indices, first, BulkRenameOutcome::FAILED);
        return;
    };

    let mut moved = Vec::with_capacity(indices.len() - 1);
    for index in indices.iter().skip(1).rev().copied() {
        let (row, row_ends) = (&rows[index], &ends[index]);
        recorder.note_write(&row_ends.source, &row_ends.destination);
        if rename_local_exclusive(&row_ends.source, &row_ends.destination).is_err() {
            restore_local_cycle(rows, ends, (first, &temporary, parked), &moved, recorder);
            leave_rotation(outcomes, indices, index, BulkRenameOutcome::FAILED);
            return;
        }
        recorder.record_hop(row, &row.source, &row.destination);
        moved.push(index);
    }
    recorder.note_write(&temporary.path, &ends[first].destination);
    if rename_local_exclusive(&temporary.path, &ends[first].destination).is_err() {
        restore_local_cycle(rows, ends, (first, &temporary, parked), &moved, recorder);
        leave_rotation(outcomes, indices, first, BulkRenameOutcome::FAILED);
        return;
    }
    recorder.record_hop(&rows[first], &temporary.app, &rows[first].destination);
    recorder.parked().landed(parked);
    for index in indices {
        outcomes[*index] = BulkRenameOutcome::Done;
    }
}

/// Puts a half-rotated cycle back. Each reversal is itself a hop the filesystem
/// really made, so it gets its own row: the log stays a faithful list of what
/// happened, and a reverse-order replay of source→temp then temp→source is a net
/// no-op, which is what a restored cycle is.
fn restore_local_cycle(
    rows: &[BulkRenameRow],
    ends: &[StdEnds],
    (first, temporary, parked): (usize, &Temporary, Parked),
    moved: &[usize],
    recorder: &BulkRenameRecorder,
) {
    for index in moved.iter().rev().copied() {
        recorder.note_write(&ends[index].destination, &ends[index].source);
        if rename_local_exclusive(&ends[index].destination, &ends[index].source).is_ok() {
            recorder.record_hop(&rows[index], &rows[index].destination, &rows[index].source);
        }
    }
    unpark_local(&rows[first], &ends[first], temporary, parked, recorder);
}

/// A row's two ends as the local disk's `std::path` calls take them (the renames, the
/// fingerprints, the announcements): crossed once per row (`wire_paths::start_native`), while
/// the row itself (and the volume calls, the journal, and the plan) carries app paths.
pub(super) struct StdEnds {
    pub(super) source: PathBuf,
    pub(super) destination: PathBuf,
}

impl StdEnds {
    /// `None` for a row with no native spelling, which no local disk holds.
    fn of(row: &BulkRenameRow) -> Option<Self> {
        Some(Self {
            source: crate::wire_paths::start_native(&row.source).ok()?,
            destination: crate::wire_paths::start_native(&row.destination).ok()?,
        })
    }
}

/// A local rotation's temporary name, both ways: the app path the journal takes, and the
/// `std::path` value the local disk's calls and the announcements take.
struct Temporary {
    app: AppPathBuf,
    path: PathBuf,
}

impl Temporary {
    /// A fresh `.cmdr-bulk-rename-…` name beside `source`, past a twin's pick, joined
    /// typed. `None` for a source with no folder, or one the name can't join or cross.
    fn candidate(source: &AppPath, row_id: &str) -> Option<Self> {
        let app = temporary_beside(source, row_id)?;
        let path = crate::wire_paths::start_native(&app).ok()?;
        Some(Self { app, path })
    }
}

/// A fresh `.cmdr-bulk-rename-…` name beside `source`, joined typed. `None` for a source with
/// no folder, or one the name can't join.
fn temporary_beside(source: &AppPath, row_id: &str) -> Option<AppPathBuf> {
    let folder = twin_path::folder_of_app(source)?;
    let name = format!("{BULK_RENAME_TEMP_PREFIX}{row_id}-{}", Uuid::new_v4());
    crate::wire_paths::app_child(folder, &name).ok()
}

/// A local rotation's temporary: a fresh name nothing on the disk holds.
fn unique_temporary_path(source: &AppPath, row_id: &str) -> Option<Temporary> {
    for _ in 0..16 {
        let candidate = Temporary::candidate(source, row_id)?;
        if cmdr_fs::disk::symlink_metadata(&candidate.path).is_err() {
            return Some(candidate);
        }
    }
    None
}

fn emit_bulk_rename_progress(
    events: &dyn OperationEventSink,
    state: &WriteOperationState,
    operation_id: &OperationId,
    rows: &[BulkRenameRow],
    outcomes: &[BulkRenameOutcome],
) {
    for (index, (row, outcome)) in rows.iter().zip(outcomes.iter()).enumerate() {
        // The app path's own last name: on Windows `Path` read a POSIX volume's `a\b.txt` as `b.txt`.
        let label = label_of(&row.destination).unwrap_or_default();
        state.scope().status().update(
            operation_id,
            super::super::types::WriteOperationPhase::Copying,
            Some(label.clone()),
            index + 1,
            rows.len(),
            0,
            0,
        );
        state.emit_progress_via_sink(
            events,
            WriteProgressEvent::new(
                operation_id,
                WriteOperationType::Rename,
                super::super::types::WriteOperationPhase::Copying,
                Some(label),
                index + 1,
                rows.len(),
                0,
                0,
            ),
        );
        if *outcome == BulkRenameOutcome::Done {
            events.emit_source_item_done(WriteSourceItemDoneEvent {
                operation_id: operation_id.to_string(),
                source_path: row.source.wire().into_owned(),
                // `Done` means the row landed at its new name, so nothing answers
                // to the old path any more.
                source_removed: true,
                outcome: SourceItemOutcome::Done,
                skip_reason: None,
            });
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod look_alike_tests;

#[cfg(test)]
mod case_only_tests;
