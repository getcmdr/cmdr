//! Whether everything a run writes fits, found out before its first delete: the copy engine's own
//! check comes with each copy, after the deletes (`crates/cmdr-operations/DETAILS.md` § "Synchronize").
//! A run turned away here can't be started anyway, so ❌ never on a guess: what isn't known to be
//! needed isn't counted, and no answer lets it go ahead.

use std::collections::HashMap;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::SpaceInfo;
use cmdr_operation_log::types::SkipReason;

use super::super::super::target_binding::TargetExpectation;
use super::super::super::transfer::volume::space_at;
use super::super::super::types::{SpaceShortfall, WriteOperationError};
use super::super::SyncSide;
use super::{CopyBatch, DeleteItem, DeleteVia, Ending, Plan, Runner};

const BOTH: &[SyncSide] = &[SyncSide::Left, SyncSide::Right];

impl Runner {
    /// The refusal for a run whose steps don't fit, `None` when they do, when a side can't say how
    /// much room it has, or when the person chose to go ahead anyway. A run that deletes nothing
    /// leaves it to each copy's own check, which then comes first anyway. `held` names the
    /// replacements that won't run.
    pub(super) async fn refuse_without_room(
        &self,
        plan: &Plan,
        held: &HashMap<AppPathBuf, SkipReason>,
    ) -> Option<Ending> {
        if self.space_shortfall == SpaceShortfall::Proceed || plan.all_deletes().next().is_none() {
            return None;
        }
        // One drive on both sides is one pool of room.
        let pools: &[(SyncSide, &[SyncSide])] = if self.left_id == self.right_id {
            &[(SyncSide::Left, BOTH)]
        } else {
            &[
                (SyncSide::Left, &[SyncSide::Left]),
                (SyncSide::Right, &[SyncSide::Right]),
            ]
        };
        for (asked, sides) in pools {
            let required = room_needed(plan, held, sides);
            if required == 0 {
                continue;
            }
            let space = match self.space_of(*asked).await {
                Ok(space) => space,
                Err(ending) => return Some(ending),
            };
            let Some(available) = space.and_then(|space| space.available_bytes()) else {
                continue;
            };
            if available >= required {
                continue;
            }
            // Two shares of one server, or two volumes on one disk: what the deletes on the other
            // side free is free here too.
            if sides.len() == 1
                && room_needed(plan, held, BOTH) <= available
                && matches!(self.space_of(asked.other()).await, Ok(other) if other == space)
            {
                continue;
            }
            return Some(Ending::Failed(WriteOperationError::InsufficientSpace {
                required,
                available,
                volume_name: Some(self.volume(*asked).name().to_string()),
            }));
        }
        None
    }

    /// The space at `side`'s folder, `None` when nothing says. `Err` ends the run.
    async fn space_of(&self, side: SyncSide) -> Result<Option<SpaceInfo>, Ending> {
        match space_at(&self.state, self.volume(side), self.root(side)).await {
            Ok(space) => Ok(space),
            Err(WriteOperationError::Cancelled { .. }) => Err(Ending::Cancelled),
            Err(error) => Err(Ending::Failed(error)),
        }
    }
}

/// The free room `sides` need at the moment the run needs the most of it, by the plan's sizes.
///
/// The steps in the order the run takes them. A permanent delete frees its bytes; the trash and
/// the dated folder free nothing. An overwrite needs its whole new file beside the old one, and
/// frees the old one after. A replacement needs all of the new entry beside all of the old one,
/// which frees its bytes only once the new one is complete. One in `held` does neither.
fn room_needed(plan: &Plan, held: &HashMap<AppPathBuf, SkipReason>, sides: &[SyncSide]) -> u64 {
    let mut room = Room::default();
    let runs = |replacement: &Option<AppPathBuf>| replacement.as_ref().is_none_or(|unit| !held.contains_key(unit));
    let frees = |item: &DeleteItem| {
        let freed = sides.contains(&item.side) && matches!(item.via, DeleteVia::Permanent) && runs(&item.replacement);
        if freed { item.size } else { 0 }
    };
    let land = |room: &mut Room, batches: &[CopyBatch]| {
        for batch in batches.iter().filter(|b| sides.contains(&b.from.other())) {
            for item in batch.items.iter().filter(|item| runs(&item.replacement)) {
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
