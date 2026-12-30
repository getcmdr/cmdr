//! An attributes change's inverse: put each item's prior mode, flags, and DOS attributes back
//! (`DETAILS.md` § "An attributes change restores the exact prior state").

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{EntryKind, VolumeError};

use super::super::store::RollbackUnit;
use super::super::types::{EntryType, SkipReason};
use super::{ActRefusal, InverseAct, ItemResult, RollbackRunner, VolumeLookup, vanished_item};

/// Write an attributes change's prior values back onto the item.
///
/// Fails safe like every inverse: the item must still read EXACTLY the values the change
/// left, and still be the kind of thing the row records (a folder stays a folder, and a link
/// now at the name is never written through). Changed since (Finder, a `chmod`, a later Cmdr
/// change) ⇒ [`SkipReason::Drift`], and its new attributes stay. Already back to the prior
/// values (an earlier pass, a crash resume) ⇒ the end state holds, counted as reversed. Gone
/// ⇒ [`SkipReason::Vanished`].
///
/// The target is the live read with the prior values in it, so it carries the item's
/// identity: a node swapped in between this read and the write is refused by the volume
/// (`AttributeRefusal::NotTheScannedItem`), never written.
pub(super) async fn restore_attributes(
    volumes: &dyn VolumeLookup,
    runner: &dyn RollbackRunner,
    unit: &RollbackUnit,
) -> ItemResult {
    // A row without its values (or whose columns don't decode) is a journal shape bug:
    // nothing to compare against, nothing to restore to.
    let Some(change) = unit.attributes else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    let Some(volume) = volumes.get(&unit.source_volume_id) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    let path: &AppPath = &unit.source_path;
    let live = match volume.read_attributes(path).await {
        Ok(state) => state,
        Err(VolumeError::NotFound(_)) => return vanished_item(&[(&*volume, path)]),
        Err(e) => return ItemResult::Skipped(SkipReason::of_refusal(&e)),
    };
    let recorded_kind = match unit.entry_type {
        EntryType::Dir => EntryKind::Directory,
        EntryType::File => EntryKind::File,
    };
    if live.kind != recorded_kind {
        return ItemResult::Skipped(SkipReason::Drift);
    }
    let values = live.values();
    if values != change.after {
        return ItemResult::Skipped(if values == change.before {
            SkipReason::AlreadyGone
        } else {
            SkipReason::Drift
        });
    }
    let target = live.with_values(change.before);
    match runner
        .perform(InverseAct::WriteAttributes {
            volume_id: &unit.source_volume_id,
            volume: &volume,
            path,
            target: &target,
        })
        .await
    {
        Ok(()) => ItemResult::Reversed,
        Err(ActRefusal::Volume(VolumeError::NotFound(_))) => vanished_item(&[(&*volume, path)]),
        Err(ActRefusal::NotTheCheckedItem) => ItemResult::Skipped(SkipReason::Drift),
        // Only root clears `schg` / `sappnd`: the same lock a removal reports.
        Err(ActRefusal::Volume(VolumeError::PermissionDenied { .. })) if live.system_locked => {
            ItemResult::Skipped(SkipReason::Locked)
        }
        Err(ActRefusal::Volume(e)) => ItemResult::Skipped(SkipReason::of_refusal(&e)),
        Err(
            ActRefusal::Locked
            | ActRefusal::NoOriginal
            | ActRefusal::MovedCopyStays(_)
            | ActRefusal::MovedCopyWaits(_)
            | ActRefusal::MovedCopyHoldsMore,
        ) => ItemResult::Skipped(SkipReason::Failed),
    }
}
