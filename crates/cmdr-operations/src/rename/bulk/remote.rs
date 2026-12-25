//! The bulk rename's remote engine: every row renames through its volume (`Volume::rename`),
//! named by its app paths, and a hop is announced at each end's local twin, if any
//! (`BulkRenameRecorder::note_write_on`). The local engine (`bulk.rs`) renames on the disk.
//!
//! ❗ A rotation holds one whole file under a name of Cmdr's own for a moment. When Cmdr dies or the
//! server goes in that moment, nobody would find the file there. So it's in the ledger before it
//! moves (`in_flight_parked.rs`), which gives it a name back.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::Volume;

use super::super::super::host::EngineHost;
use super::super::super::in_flight_temps::Parked;
use super::super::super::state::WriteOperationState;
use super::plan::{RenamePlanStep, build_execution_plan, settle_remote_conflicts};
use super::recorder::BulkRenameRecorder;
use super::{
    BulkRenameOutcome, BulkRenameRow, BulkRenameRun, before_the_first, complete_noop_rows, leave_rotation,
    temporary_beside,
};

pub(super) async fn bulk_rename_remote(
    host: &EngineHost,
    volume: &Arc<dyn Volume>,
    rows: &[BulkRenameRow],
    volume_id: &str,
    state: &WriteOperationState,
    recorder: &BulkRenameRecorder,
) -> BulkRenameRun {
    let on = OnVolume {
        volume: volume.as_ref(),
        volume_id,
        recorder,
    };
    let mut active = Vec::with_capacity(rows.len());
    for row in rows {
        active.push(remote_fingerprint_matches(volume.as_ref(), row).await);
    }
    let mut outcomes = before_the_first(&active);
    settle_remote_conflicts(
        rows,
        &mut active,
        &mut outcomes,
        host.listings(),
        volume.as_ref(),
        volume_id,
    )
    .await;
    complete_noop_rows(rows, &active, &mut outcomes, recorder);
    for step in build_execution_plan(rows, &active) {
        if state.intent().is_cancelled() {
            return BulkRenameRun::settled(rows, outcomes, true, recorder);
        }
        match step {
            RenamePlanStep::Direct(index) => {
                rename_remote_direct(on.volume, &rows[index], &mut outcomes[index], recorder).await;
            }
            RenamePlanStep::CaseOnly(index) => {
                rename_remote_case_only(&on, &rows[index], &mut outcomes[index]).await;
            }
            RenamePlanStep::Cycle(indices) => {
                rename_remote_cycle(&on, rows, &indices, &mut outcomes).await;
            }
        }
    }
    BulkRenameRun::settled(rows, outcomes, false, recorder)
}

/// What a rotation works with.
struct OnVolume<'a> {
    volume: &'a dyn Volume,
    volume_id: &'a str,
    recorder: &'a BulkRenameRecorder,
}

/// Moves `row`'s item onto the private name `temporary`, written down first. `None` when it
/// stayed where it was, or may have.
async fn park(on: &OnVolume<'_>, row: &BulkRenameRow, temporary: &AppPath) -> Option<Parked> {
    let OnVolume { volume, recorder, .. } = *on;
    let parked = recorder
        .parked()
        .park_on(on.volume_id, volume, temporary, &row.source, &row.destination)
        .await
        .ok()?;
    recorder.note_write_on(volume, &row.source, temporary);
    if volume.rename(&row.source, temporary, false).await.is_err() {
        match volume.get_metadata(&row.source).await {
            Ok(_) => recorder.parked().landed(parked),
            // The answer may have been lost after the rename was made.
            Err(_) => recorder.parked().leave(parked),
        }
        return None;
    }
    recorder.record_hop(row, &row.source, temporary);
    Some(parked)
}

/// Puts `row`'s item back from the private name `temporary`, or leaves it to the ledger.
async fn unpark(on: &OnVolume<'_>, row: &BulkRenameRow, temporary: &AppPath, parked: Parked) {
    let OnVolume { volume, recorder, .. } = *on;
    recorder.note_write_on(volume, temporary, &row.source);
    if volume.rename(temporary, &row.source, false).await.is_ok() {
        recorder.record_hop(row, temporary, &row.source);
        recorder.parked().landed(parked);
    } else {
        recorder.parked().leave(parked);
    }
}

async fn rename_remote_direct(
    volume: &dyn Volume,
    row: &BulkRenameRow,
    outcome: &mut BulkRenameOutcome,
    recorder: &BulkRenameRecorder,
) {
    if !remote_fingerprint_matches(volume, row).await {
        *outcome = BulkRenameOutcome::CHANGED;
        return;
    }
    recorder.note_write_on(volume, &row.source, &row.destination);
    *outcome = if volume.rename(&row.source, &row.destination, false).await.is_ok() {
        recorder.record_hop(row, &row.source, &row.destination);
        BulkRenameOutcome::Done
    } else if volume.get_metadata(&row.destination).await.is_ok() {
        BulkRenameOutcome::TAKEN
    } else {
        BulkRenameOutcome::FAILED
    };
}

async fn rename_remote_case_only(on: &OnVolume<'_>, row: &BulkRenameRow, outcome: &mut BulkRenameOutcome) {
    let OnVolume { volume, recorder, .. } = *on;
    if !remote_fingerprint_matches(volume, row).await {
        *outcome = BulkRenameOutcome::CHANGED;
        return;
    }
    let Some(temporary) = unique_remote_temporary_path(volume, &row.source, &row.row_id).await else {
        *outcome = BulkRenameOutcome::FAILED;
        return;
    };
    let Some(parked) = park(on, row, &temporary).await else {
        *outcome = BulkRenameOutcome::FAILED;
        return;
    };
    recorder.note_write_on(volume, &temporary, &row.destination);
    if volume.rename(&temporary, &row.destination, false).await.is_ok() {
        recorder.record_hop(row, &temporary, &row.destination);
        recorder.parked().landed(parked);
        *outcome = BulkRenameOutcome::Done;
    } else {
        let destination_exists = volume.get_metadata(&row.destination).await.is_ok();
        unpark(on, row, &temporary, parked).await;
        *outcome = if destination_exists {
            BulkRenameOutcome::TAKEN
        } else {
            BulkRenameOutcome::FAILED
        };
    }
}

async fn rename_remote_cycle(
    on: &OnVolume<'_>,
    rows: &[BulkRenameRow],
    indices: &[usize],
    outcomes: &mut [BulkRenameOutcome],
) {
    let OnVolume { volume, recorder, .. } = *on;
    for index in indices {
        if !remote_fingerprint_matches(volume, &rows[*index]).await {
            leave_rotation(outcomes, indices, *index, BulkRenameOutcome::CHANGED);
            return;
        }
    }
    let first = indices[0];
    let Some(temporary) = unique_remote_temporary_path(volume, &rows[first].source, &rows[first].row_id).await else {
        leave_rotation(outcomes, indices, first, BulkRenameOutcome::FAILED);
        return;
    };
    let Some(parked) = park(on, &rows[first], &temporary).await else {
        leave_rotation(outcomes, indices, first, BulkRenameOutcome::FAILED);
        return;
    };
    let mut moved = Vec::with_capacity(indices.len() - 1);
    for index in indices.iter().skip(1).rev().copied() {
        let row = &rows[index];
        recorder.note_write_on(volume, &row.source, &row.destination);
        if volume.rename(&row.source, &row.destination, false).await.is_err() {
            restore_remote_cycle(on, rows, first, &temporary, parked, &moved).await;
            leave_rotation(outcomes, indices, index, BulkRenameOutcome::FAILED);
            return;
        }
        recorder.record_hop(row, &row.source, &row.destination);
        moved.push(index);
    }
    recorder.note_write_on(volume, &temporary, &rows[first].destination);
    if volume
        .rename(&temporary, &rows[first].destination, false)
        .await
        .is_err()
    {
        restore_remote_cycle(on, rows, first, &temporary, parked, &moved).await;
        leave_rotation(outcomes, indices, first, BulkRenameOutcome::FAILED);
        return;
    }
    recorder.record_hop(&rows[first], &temporary, &rows[first].destination);
    recorder.parked().landed(parked);
    for index in indices {
        outcomes[*index] = BulkRenameOutcome::Done;
    }
}

async fn restore_remote_cycle(
    on: &OnVolume<'_>,
    rows: &[BulkRenameRow],
    first: usize,
    temporary: &AppPath,
    parked: Parked,
    moved: &[usize],
) {
    let OnVolume { volume, recorder, .. } = *on;
    for index in moved.iter().rev().copied() {
        let row = &rows[index];
        recorder.note_write_on(volume, &row.destination, &row.source);
        if volume.rename(&row.destination, &row.source, false).await.is_ok() {
            recorder.record_hop(row, &row.destination, &row.source);
        }
    }
    unpark(on, &rows[first], temporary, parked).await;
}

/// A remote rotation's temporary: a fresh name the volume holds nothing under.
async fn unique_remote_temporary_path(volume: &dyn Volume, source: &AppPath, row_id: &str) -> Option<AppPathBuf> {
    for _ in 0..16 {
        let candidate = temporary_beside(source, row_id)?;
        if volume.get_metadata(&candidate).await.is_err() {
            return Some(candidate);
        }
    }
    None
}

/// Whether the row's source on `volume` is still the file the preflight recorded, re-read the
/// way the preflight read it. ❗ Never `SourceFingerprint::capture_remote` outright: a drive
/// or share the OS mounted is fingerprinted off the disk (`SourceFingerprint::read_on`), and
/// the two kinds never match, so every row would pass for changed and stay as it is.
async fn remote_fingerprint_matches(volume: &dyn Volume, row: &BulkRenameRow) -> bool {
    row.expected_fingerprint.still_holds_on(volume, &row.source).await
}
