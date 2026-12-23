//! Finishing a move back whose file is home already: an earlier try brought it back and then
//! couldn't remove the moved copy (`DETAILS.md` § "A move back that's half done").
//!
//! **Data-safety-critical: this is where an undo deletes one of two files.** It does so only
//! when the row's record proves that the file at home is the one Cmdr brought back and that
//! the moved copy hasn't changed since. ❌ Never on size or name alone: the file at home may be
//! the person's own. Any doubt keeps both ([`SkipReason::BothKept`]).

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::store::{CameHome, FileLook, RollbackUnit};
use super::super::types::SkipReason;
use super::copy_links::LinksSinceCopy;
use super::target::missing_item;
use super::{ActRefusal, InverseAct, ItemResult, RollbackRunner};

/// One end of a move back.
#[derive(Clone, Copy)]
pub(super) struct End<'a> {
    pub(super) volume: &'a Arc<dyn Volume>,
    pub(super) path: &'a AppPath,
}

impl End<'_> {
    async fn look(&self) -> FileLook {
        FileLook::at(self.volume.as_ref(), self.path).await
    }
}

/// Remove the moved copy at `moved`, once `record` proves both files are the two it left.
/// The caller found something at `home` and checked `moved` against the row's own snapshot.
pub(super) async fn remove_moved_copy(
    runner: &dyn RollbackRunner,
    unit: &RollbackUnit,
    record: &CameHome,
    moved: End<'_>,
    home: End<'_>,
) -> ItemResult {
    const KEEP: ItemResult = ItemResult::Skipped(SkipReason::BothKept);
    // A link made since could show one file at both places. One made in the very second the
    // file came home can't be told from an older one, so it counts as newer.
    let mut links = LinksSinceCopy::new(record.at - 1);
    if links
        .keep_the_ends_apart(home.volume.as_ref(), moved.volume.as_ref(), unit)
        .await
        .is_err()
    {
        return KEEP;
    }
    // The looks come last, right before the act.
    let live_moved = moved.look().await;
    let live_home = home.look().await;
    if !record.moved.is_still(&live_moved) || !record.home.is_still(&live_home) {
        return KEEP;
    }
    // One node under both names is one file.
    let one_volume = unit.dest_volume_id.as_deref() == Some(unit.source_volume_id.as_str());
    if one_volume && live_home.identity.is_some() && live_home.identity == live_moved.identity {
        return KEEP;
    }
    let removed = runner
        .perform(InverseAct::RemoveMovedCopy {
            volume: moved.volume,
            path: moved.path,
        })
        .await;
    match removed {
        Ok(()) => ItemResult::Reversed,
        Err(ActRefusal::Volume(VolumeError::NotFound(_))) => missing_item(&[(moved.volume.as_ref(), moved.path)]),
        Err(ActRefusal::Volume(refused)) => ItemResult::Skipped(moved_copy_stays(&refused)),
        Err(ActRefusal::Locked | ActRefusal::NotTheCheckedItem | ActRefusal::MovedCopyStays(_)) => {
            ItemResult::Skipped(SkipReason::MovedCopyStays)
        }
    }
}

/// Why the moved copy is still there though the file is home: held by something else, or
/// refused.
pub(super) fn moved_copy_stays(refused: &VolumeError) -> SkipReason {
    if refused.is_in_use() {
        SkipReason::MovedCopyInUse
    } else {
        SkipReason::MovedCopyStays
    }
}
