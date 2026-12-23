//! ❗ Undoing a rotation of a batch rename: all of it, or none of it. `DETAILS.md`
//! § "A rotation comes back whole, or stays".
//!
//! Names that swap (`a → b, b → a`), and a change of case alone, went through a private name
//! ([`BULK_RENAME_TEMP_PREFIX`]), one row per hop. Undone hop by hop, the first item steps
//! onto that name and leaves it with the last row. When something in between can't go back
//! (edited since, held by another app), the last hop finds its place taken, and the item
//! would stay under a name nobody knows, hidden. So the rows between are kept aside with
//! their results, and when the item can't come home, every hop is done again the other way
//! round: each item is back under the name it had before the undo, and says why it stayed.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX;

use super::super::store::RollbackUnit;
use super::super::types::{OpKind, SkipReason};
use super::ItemResult;
use super::bookkeeping::RunAcc;
use super::in_use::{InUseWaits, reverse_with_retries};
use super::last_try::LastTry;
use super::originals::OriginalChecks;
use super::runner::{RollbackRunner, VolumeLookup};

/// The rotation the run is inside of: rows stream newest first and a batch runs one rotation
/// after the other, so there's never a second.
#[derive(Default)]
pub(super) struct Rotations {
    open: Option<Rotation>,
}

struct Rotation {
    /// The private name its first item went through.
    temporary: AppPathBuf,
    /// The hops undone or refused so far, in the order the run met them, the first item's
    /// first.
    hops: Vec<Hop>,
}

struct Hop {
    unit: RollbackUnit,
    result: ItemResult,
    /// It went back, then forward again.
    returned: bool,
}

impl Hop {
    /// Its item sits where the undo wanted it.
    fn is_home(&self) -> bool {
        !self.returned && went_home(&self.result)
    }
}

fn went_home(result: &ItemResult) -> bool {
    match result {
        ItemResult::Reversed => true,
        ItemResult::Skipped(reason) => reason.counts_as_reversed(),
    }
}

/// What undoing a hop again takes.
pub(super) struct Hands<'a, 'o> {
    pub(super) volumes: &'a dyn VolumeLookup,
    pub(super) runner: &'a dyn RollbackRunner,
    pub(super) originals: &'a mut OriginalChecks<'o>,
    pub(super) waits: &'a mut InUseWaits,
}

impl Rotations {
    /// Opens a rotation when `unit` is its newest hop: the one that left the private name.
    /// One still open that `unit` isn't part of ends first: its last row isn't coming.
    pub(super) async fn meet(&mut self, kind: OpKind, unit: &RollbackUnit, hands: Hands<'_, '_>, acc: &mut RunAcc) {
        if self.open.as_ref().is_some_and(|rotation| !rotation.goes_on_with(unit)) {
            self.abandon(false, hands, acc).await;
        }
        if kind == OpKind::Rename && self.open.is_none() && is_temporary(&unit.source_path) {
            self.open = Some(Rotation {
                temporary: unit.source_path.clone(),
                hops: Vec::new(),
            });
        }
    }

    /// Whether `unit` is the last hop of a rotation whose item never went back onto the
    /// private name, so there's nothing to bring home: trying would find another item there
    /// and count this one as home.
    pub(super) fn has_nothing_to_bring_home(&self, unit: &RollbackUnit) -> bool {
        self.open
            .as_ref()
            .is_some_and(|rotation| rotation.ends_with(unit) && rotation.hops.first().is_none_or(|hop| !hop.is_home()))
    }

    /// Books `unit`'s result: at once outside a rotation, with its last hop inside one.
    pub(super) async fn settle(
        &mut self,
        unit: RollbackUnit,
        result: ItemResult,
        hands: Hands<'_, '_>,
        acc: &mut RunAcc,
    ) {
        let Some(rotation) = &mut self.open else {
            acc.record(&unit, result);
            return;
        };
        let last = rotation.ends_with(&unit);
        rotation.hops.push(Hop {
            unit,
            result,
            returned: false,
        });
        if last && let Some(rotation) = self.open.take() {
            rotation.close(hands, acc).await;
        }
    }

    /// Ends a rotation whose last hop never came: the undo `stopped`, or the selection left
    /// that row out.
    pub(super) async fn abandon(&mut self, stopped: bool, hands: Hands<'_, '_>, acc: &mut RunAcc) {
        if let Some(rotation) = self.open.take() {
            let refused = (!stopped).then_some(SkipReason::RestoreTargetOccupied);
            rotation.give_up(refused, None, hands, acc).await;
        }
    }
}

impl Rotation {
    /// Whether `unit` is the hop that went onto the private name, which the undo meets last.
    fn ends_with(&self, unit: &RollbackUnit) -> bool {
        unit.dest_path.as_ref() == Some(&self.temporary)
    }

    /// Whether `unit` is this rotation's next hop: each one goes back to the name the hop
    /// before it left, and the last leaves the private one.
    fn goes_on_with(&self, unit: &RollbackUnit) -> bool {
        self.ends_with(unit)
            || self
                .hops
                .last()
                .is_some_and(|before| before.unit.dest_path.as_ref() == Some(&unit.source_path))
    }

    async fn close(mut self, hands: Hands<'_, '_>, acc: &mut RunAcc) {
        let Some(last) = self.hops.pop() else {
            return;
        };
        let refused = match last.result {
            // Nothing sits under the private name either, so there's no one to save.
            ItemResult::Skipped(SkipReason::Vanished) | ItemResult::Reversed => None,
            ItemResult::Skipped(reason) => (!reason.counts_as_reversed()).then_some(reason),
        };
        if refused.is_some() {
            self.give_up(refused, Some(last), hands, acc).await;
            return;
        }
        for hop in self.hops {
            acc.record(&hop.unit, hop.result);
        }
        acc.record(&last.unit, last.result);
    }

    /// Does every undone hop again the other way round, newest first, and books why each item
    /// stayed: the first one for `refused`, or nothing when the undo stopped, as for any item
    /// it never got to. `last` is the refused hop off the private name, if the run met it.
    async fn give_up(
        mut self,
        refused: Option<SkipReason>,
        last: Option<Hop>,
        mut hands: Hands<'_, '_>,
        acc: &mut RunAcc,
    ) {
        for hop in self.hops.iter_mut().rev().filter(|hop| hop.is_home()) {
            if !go_forward_again(&hop.unit, &mut hands).await {
                // The name it would take is still held, so nothing older can move either.
                break;
            }
            hop.returned = true;
        }
        // One item, one line: the refused hop speaks for the first item only when that one
        // is still under the private name.
        let mut still_away = false;
        for (index, hop) in self.hops.into_iter().enumerate() {
            let first = index == 0;
            still_away |= first && hop.is_home();
            if !hop.returned {
                acc.record(&hop.unit, hop.result);
            } else if let Some(reason) = refused {
                let reason = if first {
                    reason
                } else {
                    SkipReason::RestoreTargetOccupied
                };
                acc.record(&hop.unit, ItemResult::Skipped(reason));
            }
        }
        if still_away && let Some(last) = last {
            acc.record(&last.unit, last.result);
        }
    }
}

/// Moves `unit`'s item from its old name to the one the batch gave it. The undo of the
/// undo, through every check an undo makes: it's still the same item, and the name is free.
async fn go_forward_again(unit: &RollbackUnit, hands: &mut Hands<'_, '_>) -> bool {
    let (Some(volume_id), Some(path)) = (&unit.dest_volume_id, &unit.dest_path) else {
        return false;
    };
    let flipped = RollbackUnit {
        source_volume_id: volume_id.clone(),
        source_path: path.clone(),
        dest_volume_id: Some(unit.source_volume_id.clone()),
        dest_path: Some(unit.source_path.clone()),
        ..unit.clone()
    };
    let result = reverse_with_retries(
        hands.volumes,
        hands.runner,
        OpKind::Rename,
        &flipped,
        hands.originals,
        &mut LastTry::default(),
        hands.waits,
    )
    .await;
    if !matches!(result, ItemResult::Reversed) {
        log::warn!(target: "operation_log", "rollback: a rotation's hop couldn't be put back where it was");
        return false;
    }
    true
}

fn is_temporary(path: &AppPath) -> bool {
    path.file_name()
        .is_some_and(|name| name.wire().starts_with(BULK_RENAME_TEMP_PREFIX))
}
