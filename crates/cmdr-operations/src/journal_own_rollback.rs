//! What the history hears of a rollback an operation ran on itself, as part of its cancel
//! (`cmdr-operation-log`'s `capture/own_rollback.rs`), called right before `write-cancelled` says
//! the same to the person, by every place that sends one after a rollback. And of the originals a
//! move left standing.

use cmdr_fs::volume::VolumeId;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_operation_log::capture::OwnRollback;
use cmdr_operation_log::rollback::ItemResult;
use cmdr_operation_log::store::FileLook;
use cmdr_operation_log::types::RollbackState;

use super::super::scope::OpScope;
use super::super::types::CancelRollbackOutcome;
use super::split::{journal_split, journal_split_app};

/// Tell the history how the rollback of a local copy or move ended: `decided` is what became of
/// each item, by where it had landed.
pub(crate) fn record_own_rollback(
    scope: &OpScope,
    outcome: CancelRollbackOutcome,
    decided: Vec<(PathBuf, ItemResult)>,
) {
    let landed_on = |path: &PathBuf| scope.local_ids_for(path, Some(path)).1.clone();
    let items = (decided.into_iter()).map(|(path, result)| (landed_on(&path), journal_split(&path), result));
    record(scope, outcome, items);
}

/// [`record_own_rollback`] for a copy onto the volume `dest_volume_id`.
pub(crate) fn record_own_rollback_on(
    scope: &OpScope,
    dest_volume_id: &VolumeId,
    outcome: CancelRollbackOutcome,
    decided: Vec<(AppPathBuf, ItemResult)>,
) {
    let items = (decided.into_iter()).map(|(path, result)| (dest_volume_id.clone(), journal_split_app(&path), result));
    record(scope, outcome, items);
}

/// `decided` as (volume id, (folder, name), result), each folder and name split as its row's are.
fn record(
    scope: &OpScope,
    outcome: CancelRollbackOutcome,
    decided: impl Iterator<Item = (VolumeId, (String, String), ItemResult)>,
) {
    let Some(journal) = scope.journal() else { return };
    let mut own = OwnRollback {
        left: match outcome {
            CancelRollbackOutcome::RolledBack => RollbackState::RolledBack,
            CancelRollbackOutcome::PartiallyRolledBack => RollbackState::PartiallyRolledBack,
            CancelRollbackOutcome::NotRolledBack => RollbackState::Rollbackable,
        },
        items: Default::default(),
    };
    for (volume_id, (folder, name), result) in decided {
        let folders = own.items.entry(volume_id).or_default();
        folders
            .entry(folder)
            .or_default()
            .insert(name, result.on_the_original());
    }
    journal.record_own_rollback(own);
}

/// Tell the history which originals on `volume_id`, each with its size, a move between two volumes left
/// standing for want of a date. ❗ Their look holds no date, so an undo that finds one still there keeps
/// both files (`came_home.rs`), and one that finds it gone brings it home from its copy.
pub(crate) fn record_undated_originals_left(scope: &OpScope, volume_id: &VolumeId, left: &[(AppPathBuf, u64)]) {
    let Some(journal) = scope.journal() else { return };
    for (original, size) in left {
        let (folder, name) = journal_split_app(original);
        let read_as = FileLook {
            size: Some(*size),
            modified_at: None,
            identity: None,
        };
        journal.record_original_left((volume_id, folder, name), read_as);
    }
}

/// Tell the history which originals a move on this computer's disks left standing though their copies
/// landed in `destination`, each as the move read it.
pub(crate) fn record_originals_left<'a>(
    scope: &OpScope,
    destination: &Path,
    left: impl Iterator<Item = (&'a Path, FileLook)>,
) {
    let Some(journal) = scope.journal() else { return };
    for (original, read_as) in left {
        let (folder, name) = journal_split(original);
        let volume_id = scope.local_ids_for(original, Some(destination)).0;
        journal.record_original_left((volume_id, folder, name), read_as);
    }
}
