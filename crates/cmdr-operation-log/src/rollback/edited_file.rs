//! An edit's inverse: put the version kept from before the editing session back over the file
//! (`DETAILS.md` § "An edit puts its kept original back").

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::VolumeError;

use super::super::store::RollbackUnit;
use super::super::types::SkipReason;
use super::{
    ActRefusal, InverseAct, ItemResult, RollbackRunner, SnapshotVerdict, VolumeLookup, vanished_item, verify_snapshot,
};

/// Put the kept version back.
///
/// Fails safe like every inverse: the file must still have the size and date the session's last
/// save left. Changed since ⇒ [`SkipReason::Drift`], unless the person saw exactly this file and
/// said it may go ([`RollbackRunner::may_replace_changed`]). Gone ⇒ [`SkipReason::Vanished`]:
/// somebody took it away, and an undo doesn't bring it back behind their back. No kept version ⇒
/// [`SkipReason::KeptOriginalGone`].
///
/// ❗ The act lands only over the file read HERE. A person's yes is to one look, so whatever
/// came after it stays.
pub(super) async fn restore_original(
    volumes: &dyn VolumeLookup,
    runner: &dyn RollbackRunner,
    unit: &RollbackUnit,
) -> ItemResult {
    let path: &AppPath = &unit.source_path;
    // An edited file may be inside a zip, which its drive can't look into.
    let Some(volume) = volumes.serving(&unit.source_volume_id, path).await else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    let live = match volume.get_metadata(path).await {
        Ok(entry) => entry,
        Err(VolumeError::NotFound(_)) => return vanished_item(&[(&*volume, path)]),
        Err(e) => return ItemResult::Skipped(SkipReason::of_refusal(&e)),
    };
    let refused = match verify_snapshot(unit.size, unit.mtime, live.size, live.modified_at) {
        SnapshotVerdict::Match => None,
        SnapshotVerdict::Drift => Some(SkipReason::Drift),
        SnapshotVerdict::Unverifiable => Some(SkipReason::UnverifiablePrecondition),
    };
    if let Some(reason) = refused
        && !runner.may_replace_changed(&live)
    {
        return ItemResult::Skipped(reason);
    }
    match runner
        .perform(InverseAct::RestoreOriginal {
            volume_id: &unit.source_volume_id,
            volume: &volume,
            path,
            over: &live,
        })
        .await
    {
        Ok(()) => ItemResult::Reversed,
        Err(ActRefusal::NotTheCheckedItem) => ItemResult::Skipped(SkipReason::Drift),
        Err(ActRefusal::NoOriginal) => ItemResult::Skipped(SkipReason::KeptOriginalGone),
        Err(ActRefusal::Volume(VolumeError::NotFound(_))) => vanished_item(&[(&*volume, path)]),
        Err(ActRefusal::Volume(e)) => ItemResult::Skipped(SkipReason::of_refusal(&e)),
        Err(
            ActRefusal::Locked
            | ActRefusal::MovedCopyStays(_)
            | ActRefusal::MovedCopyWaits(_)
            | ActRefusal::MovedCopyHoldsMore,
        ) => ItemResult::Skipped(SkipReason::Failed),
    }
}
