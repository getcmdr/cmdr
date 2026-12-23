//! Whether everything a run writes fits, found out before its first delete: the copy engine's own
//! check comes with each copy, after the deletes (`crates/cmdr-operations/DETAILS.md` § "Synchronize").

use super::super::super::target_binding::TargetExpectation;
use super::super::super::transfer::volume::room_at;
use super::super::super::types::{SpaceShortfall, WriteOperationError};
use super::super::SyncSide;
use super::{CopyBatch, DeleteItem, DeleteVia, Ending, Plan, Runner};

impl Runner {
    /// The refusal for a run whose steps don't fit, `None` when they do, when a side can't say how
    /// much room it has, or when the person chose to go ahead anyway. A run that deletes nothing
    /// leaves it to each copy's own check, which then comes first anyway.
    pub(super) async fn refuse_without_room(&self, plan: &Plan) -> Option<Ending> {
        if self.space_shortfall == SpaceShortfall::Proceed || plan.all_deletes().next().is_none() {
            return None;
        }
        // One drive on both sides is one pool of room.
        let one_drive = self.left_id == self.right_id;
        let pools: &[(SyncSide, &[SyncSide])] = if one_drive {
            &[(SyncSide::Left, &[SyncSide::Left, SyncSide::Right])]
        } else {
            &[
                (SyncSide::Left, &[SyncSide::Left]),
                (SyncSide::Right, &[SyncSide::Right]),
            ]
        };
        for (asked, sides) in pools {
            let required = room_needed(plan, sides);
            if required == 0 {
                continue;
            }
            let volume = self.volume(*asked);
            let available = match room_at(&self.state, volume, self.root(*asked)).await {
                Ok(Some(available)) => available,
                Ok(None) => continue,
                Err(WriteOperationError::Cancelled { .. }) => return Some(Ending::Cancelled),
                Err(error) => return Some(Ending::Failed(error)),
            };
            if available < required {
                return Some(Ending::Failed(WriteOperationError::InsufficientSpace {
                    required,
                    available,
                    volume_name: Some(volume.name().to_string()),
                }));
            }
        }
        None
    }
}

/// The free room `sides` need at the moment the run needs the most of it, by the plan's sizes.
///
/// The steps in the order the run takes them. A permanent delete frees its bytes; the trash and
/// the dated folder free nothing. An overwrite needs its whole new file beside the old one, and
/// frees the old one after. A replacement needs all of the new entry beside all of the old one,
/// which frees its bytes only once the new one is complete.
fn room_needed(plan: &Plan, sides: &[SyncSide]) -> u64 {
    let mut room = Room::default();
    let frees = |item: &DeleteItem| {
        let freed = sides.contains(&item.side) && matches!(item.via, DeleteVia::Permanent);
        if freed { item.size } else { 0 }
    };
    let land = |room: &mut Room, batches: &[CopyBatch]| {
        for batch in batches.iter().filter(|b| sides.contains(&b.from.other())) {
            for item in &batch.items {
                room.take(item.size);
                if let (true, TargetExpectation::File { size: Some(old), .. }) = (batch.overwrite, &item.target) {
                    room.free(*old);
                }
            }
        }
    };
    plan.deletes.iter().for_each(|item| room.free(frees(item)));
    land(&mut room, &plan.batches);
    for replacement in &plan.replacements {
        land(&mut room, &replacement.batches);
        replacement.deletes.iter().for_each(|item| room.free(frees(item)));
    }
    room.needed
}

/// The room a run has used and given back so far, and the most it was ever short of what it
/// started with.
// DEFAULT-OK: a run that has written nothing needs nothing.
#[derive(Default)]
struct Room {
    freed: u64,
    taken: u64,
    needed: u64,
}

impl Room {
    fn take(&mut self, bytes: u64) {
        self.taken = self.taken.saturating_add(bytes);
        self.needed = self.needed.max(self.taken.saturating_sub(self.freed));
    }

    fn free(&mut self, bytes: u64) {
        self.freed = self.freed.saturating_add(bytes);
    }
}
