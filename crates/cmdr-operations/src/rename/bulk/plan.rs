//! Which rows of a batch rename run, and in what order, decided before the first
//! hop: each destination spelled as the new name it is, every row whose
//! destination something outside the batch holds (exactly or as a Unicode
//! look-alike) dropped, and the rest ordered into direct steps, case-only steps,
//! and cycles. The hops themselves live in `bulk.rs`.

use std::collections::{HashMap, HashSet};

use super::super::super::look_alike::{ListedFolders, NewEntry};
use super::super::same_local_file;
use super::{BulkRenameOutcome, BulkRenameRow, StdEnds};
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{Volume, VolumeError};

/// Every destination is a NEW name: spelled the way `volume` wants new names
/// before anything plans, runs, or journals, so all three see where each row
/// really lands.
pub(super) fn spelled_destinations(volume: &dyn Volume, rows: Vec<BulkRenameRow>) -> Vec<BulkRenameRow> {
    rows.into_iter()
        .map(|row| BulkRenameRow {
            destination: spelled_new(volume, &row.destination),
            ..row
        })
        .collect()
}

/// `path` with its last name spelled the way `volume` wants a NEW name
/// (`Volume::spell_new_name`), joined back typed: `look_alike::spelled_new_path`'s answer
/// for a row the batch holds as an app path. A path with no last name, a name with no
/// text to respell (one that isn't UTF-8), or a spelling the folder can't join keeps
/// `path` as it was.
fn spelled_new(volume: &dyn Volume, path: &AppPath) -> AppPathBuf {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return path.to_owned();
    };
    let Some(text) = name.native_text() else {
        return path.to_owned();
    };
    let spelled = volume.spell_new_name(&text);
    if spelled == text {
        return path.to_owned();
    }
    // Native text re-enters through the native door (`look_alike::spelled_new_path`'s rule),
    // so a literal escape-range character stays literal.
    cmdr_fs::app_path::AppNameBuf::from_native_text(spelled.as_ref(), cmdr_fs::app_path::Namer::HOST)
        .ok()
        .and_then(|name| crate::wire_paths::named_child(folder, &name).ok())
        .unwrap_or_else(|| path.to_owned())
}

/// The comparison key the plan matches a row's ends by, so two spellings of one
/// name (case on a case-insensitive host, Unicode form) are one entry, as the
/// fingerprints' `normalized_path` folds them.
fn key(path: &AppPath) -> String {
    cmdr_fs::name_fold::normalize_for_comparison(&path.wire())
}

/// One collision-safe unit in a batch rename. Direct steps consume a free
/// destination. A cycle rotates through one temporary name, while a case-only
/// change uses one because the volume may treat both spellings as the same key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RenamePlanStep {
    Direct(usize),
    Cycle(Vec<usize>),
    CaseOnly(usize),
}

/// Orders active rows without filesystem access. The rename graph is
/// functional after preflight: every source and destination has at most one
/// owner. Removing rows whose destination is currently free peels all acyclic
/// chains in execution order; the remaining components are cycles.
pub(super) fn build_execution_plan(rows: &[BulkRenameRow], active: &[bool]) -> Vec<RenamePlanStep> {
    let mut remaining: HashSet<usize> = rows
        .iter()
        .enumerate()
        .filter(|(index, row)| active[*index] && row.source != row.destination)
        .map(|(index, _)| index)
        .collect();
    let mut plan = Vec::with_capacity(remaining.len());

    loop {
        let source_to_index: HashMap<String, usize> = remaining
            .iter()
            .map(|index| (key(&rows[*index].source), *index))
            .collect();
        let mut ready: Vec<usize> = remaining
            .iter()
            .copied()
            .filter(|index| {
                let source = key(&rows[*index].source);
                let destination = key(&rows[*index].destination);
                source == destination || !source_to_index.contains_key(&destination)
            })
            .collect();
        ready.sort_unstable();
        if ready.is_empty() {
            break;
        }
        for index in ready {
            if !remaining.remove(&index) {
                continue;
            }
            if key(&rows[index].source) == key(&rows[index].destination) {
                plan.push(RenamePlanStep::CaseOnly(index));
            } else {
                plan.push(RenamePlanStep::Direct(index));
            }
        }
    }

    while let Some(start) = remaining.iter().min().copied() {
        let source_to_index: HashMap<String, usize> = remaining
            .iter()
            .map(|index| (key(&rows[*index].source), *index))
            .collect();
        let mut cycle = vec![start];
        let mut current = start;
        loop {
            let destination = key(&rows[current].destination);
            let next = source_to_index[&destination];
            if next == start {
                break;
            }
            cycle.push(next);
            current = next;
        }
        for index in &cycle {
            remaining.remove(index);
        }
        plan.push(RenamePlanStep::Cycle(cycle));
    }
    plan
}

/// Drops every active row whose destination is already taken by something outside the
/// batch. Each pass frees the destinations of the rows it drops, so it repeats until a
/// pass changes nothing.
pub(super) fn settle_local_conflicts(rows: &[BulkRenameRow], ends: &[StdEnds], active: &mut [bool]) {
    loop {
        let mut changed = false;
        for index in rows_with_unclaimed_destination(rows, active) {
            let row = &ends[index];
            if let Ok(destination_meta) = std::fs::symlink_metadata(&row.destination) {
                let destination_is_source = std::fs::symlink_metadata(&row.source)
                    .is_ok_and(|source_meta| same_local_file(&source_meta, &destination_meta));
                if !destination_is_source {
                    active[index] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            return;
        }
    }
}

/// The remote twin of [`settle_local_conflicts`]. A byte-exact volume finds a
/// destination only by its own bytes, so a miss asks once more whether the folder
/// holds the name under another Unicode spelling (`look_alike.rs`): such a
/// look-alike is taken like an exact clash, two of them are too many to guess
/// between, and the row's own source is a respell. A look-alike some other active
/// row moves away never gets here: its destination counts as claimed. The folder
/// a pane shows is read from that pane's listing, the rest once each.
pub(super) async fn settle_remote_conflicts(
    rows: &[BulkRenameRow],
    ends: &[StdEnds],
    active: &mut [bool],
    outcomes: &mut [BulkRenameOutcome],
    listings: &dyn ListingHost,
    volume: &dyn Volume,
    volume_id: &str,
) {
    let mut folders = ListedFolders::with_pane_listings(listings, volume, volume_id);
    loop {
        let mut changed = false;
        for index in rows_with_unclaimed_destination(rows, active) {
            // The look-alike check's ends are `std::path` values (`StdEnds`).
            let row_ends = &ends[index];
            let clash = match volume.get_metadata(&rows[index].destination).await {
                Ok(_) => Some(BulkRenameOutcome::Skipped),
                Err(VolumeError::NotFound(_)) => {
                    match folders
                        .place_new_entry(&row_ends.destination, Some(&row_ends.source))
                        .await
                    {
                        Ok(NewEntry::Free(_)) => None,
                        Ok(NewEntry::Taken(_) | NewEntry::Ambiguous) => Some(BulkRenameOutcome::Skipped),
                        // Couldn't list the folder, so couldn't tell: ❌ never "free".
                        Err(_) => Some(BulkRenameOutcome::Failed),
                    }
                }
                // The rename itself answers for a destination it can't reach.
                Err(_) => None,
            };
            if let Some(outcome) = clash {
                active[index] = false;
                outcomes[index] = outcome;
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

/// The active rows that change their name and whose destination no active row
/// vacates, in row order. Whatever sits at such a destination is outside the batch.
fn rows_with_unclaimed_destination(rows: &[BulkRenameRow], active: &[bool]) -> Vec<usize> {
    let sources: HashSet<String> = rows
        .iter()
        .zip(active.iter())
        .filter(|(_, active)| **active)
        .map(|(row, _)| key(&row.source))
        .collect();
    rows.iter()
        .enumerate()
        .filter(|(index, row)| active[*index] && row.source != row.destination)
        .filter(|(_, row)| !sources.contains(&key(&row.destination)))
        .map(|(index, _)| index)
        .collect()
}
