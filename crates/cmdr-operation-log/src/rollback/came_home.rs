//! Finishing a move back whose file is home already: an earlier try brought it back and then
//! couldn't remove the moved copy (`DETAILS.md` § "A move back that's half done").
//!
//! **Data-safety-critical: this is where an undo deletes one of two files.** It does so only
//! when the row's record proves that the file at home is the one Cmdr brought back and that
//! the moved copy hasn't changed since, and the two hold the same bytes. ❌ Never on size or name
//! alone: the file at home may be the person's own. Any doubt keeps both
//! ([`SkipReason::BothKept`]).

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::store::{CameHome, FileLook, RollbackUnit};
use super::super::types::SkipReason;
use super::copy_links::{LinksSinceCopy, can_lead_to};
use super::last_try::LastTry;
use super::target::missing_item;
use super::{ActRefusal, HalfMoved, InverseAct, ItemResult, RollbackRunner};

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

/// The biggest file whose bytes a retry on the spot reads, too. A retry comes within half a
/// second of the copy home, so for a bigger one the looks do.
const READ_ON_THE_SPOT: u64 = 16 * 1024 * 1024;

/// Remove the moved copy at `moved`, once `record` proves both files are the two it left and
/// they hold the same bytes.
/// The caller found something at `home` and checked `moved` against the row's own snapshot.
///
/// ❗ A look alone can't tell: a tag editor saves in place at the same size and puts the date
/// back, and a store that dates files itself, in whole seconds, shows nothing of a second save
/// in that second. So the bytes decide, unless this is a retry `on_the_spot` of a big file.
pub(super) async fn remove_moved_copy(
    runner: &dyn RollbackRunner,
    unit: &RollbackUnit,
    record: &CameHome,
    moved: End<'_>,
    home: End<'_>,
    on_the_spot: bool,
) -> ItemResult {
    const KEEP: ItemResult = ItemResult::Skipped(SkipReason::BothKept);
    if matches!(moved.volume.read_link_target(moved.path).await, Ok(Some(_))) {
        if !still_the_two_links(record, moved, home).await {
            return KEEP;
        }
        return delete_moved_copy(runner, moved).await;
    }
    if !still_the_two(unit, record, moved, home).await {
        return KEEP;
    }
    let Some(size) = record.moved.size else { return KEEP };
    if !on_the_spot || size <= READ_ON_THE_SPOT {
        match runner
            .holds_the_same((moved.volume, moved.path), (home.volume, home.path), size)
            .await
        {
            Ok(true) => {}
            Ok(false) => return KEEP,
            // Only a stop answers this, and what it stopped was waiting for a holder.
            Err(VolumeError::Cancelled(_)) => return ItemResult::Skipped(SkipReason::MovedCopyInUse),
            Err(refused) => return ItemResult::Skipped(moved_copy_stays(&refused)),
        }
        // Reading them can take minutes, so everything else is looked at again, right before
        // the act.
        if !still_the_two(unit, record, moved, home).await {
            return KEEP;
        }
    }
    delete_moved_copy(runner, moved).await
}

async fn delete_moved_copy(runner: &dyn RollbackRunner, moved: End<'_>) -> ItemResult {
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
        Err(
            ActRefusal::Locked
            | ActRefusal::NotTheCheckedItem
            | ActRefusal::MovedCopyStays(_)
            | ActRefusal::MovedCopyWaits(_),
        ) => ItemResult::Skipped(SkipReason::MovedCopyStays),
    }
}

/// Whether `moved` and `home` are the two links `record` left: each the very node, unchanged, two
/// of them, and both leading to the same place, so what stays says all that goes. Where a place
/// names no node, nothing proves that, and both stay.
async fn still_the_two_links(record: &CameHome, moved: End<'_>, home: End<'_>) -> bool {
    let (moved_leads, home_leads) = (
        moved.volume.read_link_target(moved.path).await,
        home.volume.read_link_target(home.path).await,
    );
    let same_place = matches!((moved_leads, home_leads), (Ok(Some(a)), Ok(Some(b))) if a == b);
    // The looks come last, right before the act.
    let live_moved = FileLook::at_link(moved.volume.as_ref(), moved.path).await;
    let live_home = FileLook::at_link(home.volume.as_ref(), home.path).await;
    let two_nodes =
        live_moved.identity.is_some() && live_home.identity.is_some() && live_moved.identity != live_home.identity;
    same_place && two_nodes && record.moved.is_still(&live_moved) && record.home.is_still(&live_home)
}

/// The verdict on a file that's home while its moved copy stayed, remembered in `last_try` so that
/// a retry or the next undo removes only that copy.
pub(super) fn home_with_its_copy(last_try: &mut LastTry, half: &HalfMoved) -> ItemResult {
    last_try.came_home = Some(CameHome {
        home: half.landed,
        moved: half.source,
        at: super::super::now_secs(),
    });
    ItemResult::Skipped(half.refused.as_ref().map_or(SkipReason::BothKept, moved_copy_stays))
}

/// Whether `moved` and `home` are the two files `record` left, unchanged as far as their looks
/// tell, and not one file under two names.
async fn still_the_two(unit: &RollbackUnit, record: &CameHome, moved: End<'_>, home: End<'_>) -> bool {
    // A copy is as long as what it was read from.
    if record.home.size != record.moved.size {
        return false;
    }
    // A link made since could show one file at both places. One made in the very second the
    // file came home can't be told from an older one, so it counts as newer.
    let mut links = LinksSinceCopy::new(record.at - 1);
    if links
        .keep_the_ends_apart(home.volume.as_ref(), moved.volume.as_ref(), unit)
        .await
        .is_err()
    {
        return false;
    }
    // ❗ Where a file has no node to know it by, its path may lead to the other one by now.
    for (end, look, other) in [(home, &record.home, moved), (moved, &record.moved, home)] {
        if look.identity.is_none()
            && can_lead_to(end.volume.as_ref(), other.volume.as_ref())
            && LinksSinceCopy::none_leads_to(end.volume.as_ref(), end.path)
                .await
                .is_err()
        {
            return false;
        }
    }
    // The looks come last, right before the act.
    let live_moved = moved.look().await;
    let live_home = home.look().await;
    let one_node = live_home.identity.is_some() && live_home.identity == live_moved.identity;
    record.moved.is_still(&live_moved) && record.home.is_still(&live_home) && !one_node
}

/// Why the moved copy is still there though the file is home: held by something else, or
/// refused.
fn moved_copy_stays(refused: &VolumeError) -> SkipReason {
    if refused.is_in_use() {
        SkipReason::MovedCopyInUse
    } else {
        SkipReason::MovedCopyStays
    }
}
