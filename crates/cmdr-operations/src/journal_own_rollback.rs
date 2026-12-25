//! What the history hears of a rollback an operation ran on itself, as part of its cancel
//! (`cmdr-operation-log`'s `capture/own_rollback.rs`). Called right before `write-cancelled` says
//! the same to the person, by every place that sends one after a rollback.

use std::path::PathBuf;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_operation_log::capture::OwnRollback;
use cmdr_operation_log::rollback::ItemResult;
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
    let landed_on = |path: &PathBuf| scope.local_ids_for(path, Some(path)).1.to_string();
    let items = (decided.into_iter()).map(|(path, result)| (landed_on(&path), journal_split(&path), result));
    record(scope, outcome, items);
}

/// [`record_own_rollback`] for a copy onto the volume `dest_volume_id`.
pub(crate) fn record_own_rollback_on(
    scope: &OpScope,
    dest_volume_id: &str,
    outcome: CancelRollbackOutcome,
    decided: Vec<(AppPathBuf, ItemResult)>,
) {
    let items =
        (decided.into_iter()).map(|(path, result)| (dest_volume_id.to_string(), journal_split_app(&path), result));
    record(scope, outcome, items);
}

/// `decided` as (volume id, (folder, name), result), each folder and name split as its row's are.
fn record(
    scope: &OpScope,
    outcome: CancelRollbackOutcome,
    decided: impl Iterator<Item = (String, (String, String), ItemResult)>,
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
