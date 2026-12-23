//! The bulk rename's remote engine: every row renames through its volume (`Volume::rename`),
//! named by its app paths, and a hop is announced at each end's local twin, if any
//! (`BulkRenameRecorder::note_write_on`). The local engine (`bulk.rs`) renames on the disk.
//!
//! ❗ A rotation holds one whole file under a name of Cmdr's own for a moment. When the server
//! goes in that moment, putting it back fails as well, and nobody would find the file there: so
//! it's left with the ledger that gives such files their names back once the volume serves
//! again ([`leave_for_the_arrival`]).

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::Volume;

use super::super::super::host::EngineHost;
use super::super::super::in_flight_temps::{self, ItemKind, VolumeHome};
use super::super::super::state::WriteOperationState;
use super::plan::{RenamePlanStep, build_execution_plan, settle_remote_conflicts};
use super::recorder::BulkRenameRecorder;
use super::{BulkRenameOutcome, BulkRenameRow, BulkRenameRun, complete_noop_rows, temporary_beside};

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
        state,
        recorder,
    };
    let mut outcomes = vec![BulkRenameOutcome::Skipped; rows.len()];
    let mut active = Vec::with_capacity(rows.len());
    for row in rows {
        active.push(remote_fingerprint_matches(volume.as_ref(), row).await);
    }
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
            RenamePlanStep::Blocked(index) => outcomes[index] = BulkRenameOutcome::Skipped,
        }
    }
    BulkRenameRun::settled(rows, outcomes, false, recorder)
}

/// What a rotation works with: the volume, and the operation it's a part of.
struct OnVolume<'a> {
    volume: &'a dyn Volume,
    volume_id: &'a str,
    state: &'a WriteOperationState,
    recorder: &'a BulkRenameRecorder,
}

/// Leaves the file a rotation may have stranded at `temporary` to the ledger's sweep, which
/// renames it to `home` once the volume serves again, or beside it with a visible name when
/// `home` is taken. ❌ It never deletes one, and finds nothing to do when the rename that would
/// have stranded it never happened.
async fn leave_for_the_arrival(on: &OnVolume<'_>, temporary: &AppPath, home: &AppPath) {
    let kind = ItemKind::VolumeAside {
        destination: home.to_owned(),
    };
    let (record, _on_disk) = in_flight_temps::track_in(on.state, VolumeHome::new(on.volume_id), kind, temporary).await;
    in_flight_temps::keep_for_arrival(on.state, record);
}

async fn rename_remote_direct(
    volume: &dyn Volume,
    row: &BulkRenameRow,
    outcome: &mut BulkRenameOutcome,
    recorder: &BulkRenameRecorder,
) {
    if !remote_fingerprint_matches(volume, row).await {
        return;
    }
    recorder.note_write_on(volume, &row.source, &row.destination);
    *outcome = if volume.rename(&row.source, &row.destination, false).await.is_ok() {
        recorder.record_hop(row, &row.source, &row.destination);
        BulkRenameOutcome::Done
    } else if volume.get_metadata(&row.destination).await.is_ok() {
        BulkRenameOutcome::Skipped
    } else {
        BulkRenameOutcome::Failed
    };
}

async fn rename_remote_case_only(on: &OnVolume<'_>, row: &BulkRenameRow, outcome: &mut BulkRenameOutcome) {
    let OnVolume { volume, recorder, .. } = *on;
    if !remote_fingerprint_matches(volume, row).await {
        return;
    }
    let Some(temporary) = unique_remote_temporary_path(volume, &row.source, &row.row_id).await else {
        *outcome = BulkRenameOutcome::Failed;
        return;
    };
    recorder.note_write_on(volume, &row.source, &temporary);
    if let Err(error) = volume.rename(&row.source, &temporary, false).await {
        if error.transport_fault().is_some() {
            leave_for_the_arrival(on, &temporary, &row.source).await;
        }
        *outcome = BulkRenameOutcome::Failed;
        return;
    }
    recorder.record_hop(row, &row.source, &temporary);
    recorder.note_write_on(volume, &temporary, &row.destination);
    if volume.rename(&temporary, &row.destination, false).await.is_ok() {
        recorder.record_hop(row, &temporary, &row.destination);
        *outcome = BulkRenameOutcome::Done;
    } else {
        recorder.note_write_on(volume, &temporary, &row.source);
        let destination_exists = volume.get_metadata(&row.destination).await.is_ok();
        if volume.rename(&temporary, &row.source, false).await.is_ok() {
            recorder.record_hop(row, &temporary, &row.source);
        } else {
            leave_for_the_arrival(on, &temporary, &row.source).await;
        }
        *outcome = if destination_exists {
            BulkRenameOutcome::Skipped
        } else {
            BulkRenameOutcome::Failed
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
            return;
        }
    }
    let first = indices[0];
    let Some(temporary) = unique_remote_temporary_path(volume, &rows[first].source, &rows[first].row_id).await else {
        outcomes[first] = BulkRenameOutcome::Failed;
        return;
    };
    recorder.note_write_on(volume, &rows[first].source, &temporary);
    if let Err(error) = volume.rename(&rows[first].source, &temporary, false).await {
        if error.transport_fault().is_some() {
            leave_for_the_arrival(on, &temporary, &rows[first].source).await;
        }
        outcomes[first] = BulkRenameOutcome::Failed;
        return;
    }
    recorder.record_hop(&rows[first], &rows[first].source, &temporary);
    let mut moved = Vec::with_capacity(indices.len() - 1);
    for index in indices.iter().skip(1).rev().copied() {
        let row = &rows[index];
        recorder.note_write_on(volume, &row.source, &row.destination);
        if volume.rename(&row.source, &row.destination, false).await.is_err() {
            restore_remote_cycle(on, rows, first, &temporary, &moved).await;
            outcomes[index] = BulkRenameOutcome::Failed;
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
        restore_remote_cycle(on, rows, first, &temporary, &moved).await;
        outcomes[first] = BulkRenameOutcome::Failed;
        return;
    }
    recorder.record_hop(&rows[first], &temporary, &rows[first].destination);
    for index in indices {
        outcomes[*index] = BulkRenameOutcome::Done;
    }
}

async fn restore_remote_cycle(
    on: &OnVolume<'_>,
    rows: &[BulkRenameRow],
    first: usize,
    temporary: &AppPath,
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
    recorder.note_write_on(volume, temporary, &rows[first].source);
    if volume.rename(temporary, &rows[first].source, false).await.is_ok() {
        recorder.record_hop(&rows[first], temporary, &rows[first].source);
        return;
    }
    // Its own name, unless a file of the rotation has taken it: then the one it was on its way to.
    let home = match moved.is_empty() {
        true => &rows[first].source,
        false => &rows[first].destination,
    };
    leave_for_the_arrival(on, temporary, home).await;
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
