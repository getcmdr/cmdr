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

use rusqlite::Connection;

use super::super::store::{RollbackUnit, awaits_leaving};
use super::super::types::{ItemOutcome, OpKind, OperationId, SkipReason};
use super::super::writer::{ItemOutcomeUpdate, OperationLogWriter};
use super::ItemResult;
use super::bookkeeping::RunAcc;
use super::in_use::InUseWaits;
use super::inverse::reverse_item;
use super::last_try::LastTry;
use super::names;
use super::originals::OriginalChecks;
use super::runner::{RollbackRunner, VolumeLookup};

/// The rotation the run is inside of: rows stream newest first and a batch runs one rotation
/// after the other, so there's never a second.
#[derive(Default)]
pub(super) struct Rotations {
    open: Option<Rotation>,
    /// The waiting every way back of the run may do. Its own, ❌ never the run's: an undo that
    /// waited its allowance out on held files would give up on a hidden one at once.
    way_back: InUseWaits,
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

/// What undoing a hop again takes, and the journal it's written down in.
pub(super) struct Hands<'a, 'o> {
    pub(super) volumes: &'a dyn VolumeLookup,
    pub(super) runner: &'a dyn RollbackRunner,
    pub(super) originals: &'a mut OriginalChecks<'o>,
    pub(super) writer: &'a OperationLogWriter,
    pub(super) original_op_id: &'a OperationId,
}

impl<'o> Hands<'_, 'o> {
    /// The same hands for one call, back with the caller after it.
    pub(super) fn lend(&mut self) -> Hands<'_, 'o> {
        Hands {
            volumes: self.volumes,
            runner: self.runner,
            originals: &mut *self.originals,
            writer: self.writer,
            original_op_id: self.original_op_id,
        }
    }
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

    /// Whether an item sits on the private name right now, so ❌ nothing may park the run.
    pub(super) fn holds_one_away(&self) -> bool {
        self.open.as_ref().is_some_and(Rotation::holds_one_away)
    }

    /// The private name `unit`, a rotation's last hop, would bring its item home from, when the
    /// first hop still awaits its undo but isn't in this run (left out by the selection, or
    /// unreadable). With nothing there, the item never went onto it, and whoever sits at its old
    /// name isn't it, so the row stays as it is: ❌ neither tried nor done.
    pub(super) fn lone_last_hop<'u>(
        &self,
        conn: &Connection,
        kind: OpKind,
        unit: &'u RollbackUnit,
        op_id: &OperationId,
    ) -> Option<&'u AppPath> {
        let private = unit.dest_path.as_deref()?;
        let is_lone = kind == OpKind::Rename
            && self.open.is_none()
            && is_temporary(private)
            && first_hop_awaits(conn, op_id, private);
        is_lone.then_some(private)
    }

    /// Whether `unit` is the last hop of a rotation whose item never went back onto the
    /// private name, so there's nothing to bring home: trying would find another item there
    /// and count this one as home.
    pub(super) fn has_nothing_to_bring_home(&self, unit: &RollbackUnit) -> bool {
        self.open
            .as_ref()
            .is_some_and(|rotation| rotation.ends_with(unit) && !rotation.holds_one_away())
    }

    /// ❗ Before the last hop: writes down that the others went home, so an app that quits
    /// right after it leaves that one row, which the next undo finds done. Without this, it
    /// would find a finished swap with no row touched, and swap two folders all over again.
    pub(super) fn book_ahead(&self, unit: &RollbackUnit, hands: &Hands<'_, '_>) {
        if let Some(rotation) = self.open.as_ref().filter(|rotation| rotation.ends_with(unit)) {
            rotation.mark_the_ones_home(ItemOutcome::RolledBack, hands);
        }
    }

    /// `result` of undoing `unit`, corrected for a rotation's first hop: an undo that a quit
    /// cut short left its item on the private name already, whoever sits at its new name by
    /// now. Nothing else can hold a name with that random part.
    pub(super) async fn already_away(
        &self,
        unit: &RollbackUnit,
        result: ItemResult,
        volumes: &dyn VolumeLookup,
    ) -> ItemResult {
        let is_first = self.open.as_ref().is_some_and(|rotation| rotation.hops.is_empty());
        if is_first && !went_home(&result) && is_there(volumes, &unit.source_volume_id, &unit.source_path).await {
            return ItemResult::Skipped(SkipReason::AlreadyGone);
        }
        result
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
            rotation.close(hands, &mut self.way_back, acc).await;
        }
    }

    /// Ends a rotation whose last hop never came: the undo `stopped`, or the selection left
    /// that row out.
    pub(super) async fn abandon(&mut self, stopped: bool, hands: Hands<'_, '_>, acc: &mut RunAcc) {
        if let Some(rotation) = self.open.take() {
            let refused = (!stopped).then_some(SkipReason::RestoreTargetOccupied);
            rotation.give_up(refused, None, hands, &mut self.way_back, acc).await;
        }
    }
}

impl Rotation {
    /// Whether `unit` is the hop that went onto the private name, which the undo meets last.
    fn ends_with(&self, unit: &RollbackUnit) -> bool {
        unit.dest_path.as_ref() == Some(&self.temporary)
    }

    /// Whether `unit` is this rotation's next hop: each one goes back to the name the hop
    /// before it left, and the last leaves the private one. In whichever spelling: `b → A`
    /// frees the name `a → B` took.
    fn goes_on_with(&self, unit: &RollbackUnit) -> bool {
        self.ends_with(unit)
            || self
                .hops
                .last()
                .and_then(|before| before.unit.dest_path.as_ref())
                .is_some_and(|freed| names::key(freed) == names::key(&unit.source_path))
    }

    /// Whether its first item went back onto the private name, and is still there.
    fn holds_one_away(&self) -> bool {
        self.hops.first().is_some_and(Hop::is_home)
    }

    /// Writes `outcome` down for every hop that's home, right now.
    fn mark_the_ones_home(&self, outcome: ItemOutcome, hands: &Hands<'_, '_>) {
        let updates: Vec<_> = self
            .hops
            .iter()
            .filter(|hop| hop.is_home())
            .map(|hop| ItemOutcomeUpdate {
                seq: hop.unit.seq,
                outcome,
                skip_reason: None,
            })
            .collect();
        if updates.is_empty() {
            return;
        }
        if let Err(e) = hands.writer.set_item_outcomes(hands.original_op_id, updates) {
            log::warn!(target: "operation_log", "rollback: writing a rotation's hops down failed: {e}");
        }
    }

    async fn close(mut self, hands: Hands<'_, '_>, waits: &mut InUseWaits, acc: &mut RunAcc) {
        let Some(last) = self.hops.pop() else {
            return;
        };
        let gone = matches!(last.result, ItemResult::Skipped(SkipReason::Vanished));
        if !self.holds_one_away() || !(gone || went_home(&last.result)) {
            // A quit on the way back must find every row waiting again.
            self.mark_the_ones_home(ItemOutcome::Done, &hands);
            let refused = match last.result {
                ItemResult::Skipped(reason) => reason,
                ItemResult::Reversed => SkipReason::RestoreTargetOccupied,
            };
            self.give_up(Some(refused), Some(last), hands, waits, acc).await;
            return;
        }
        for (index, hop) in self.hops.into_iter().enumerate() {
            // The first item left the private name for nowhere: that's its line.
            let result = if index == 0 && gone {
                ItemResult::Skipped(SkipReason::Vanished)
            } else {
                hop.result
            };
            acc.record(&hop.unit, result);
        }
        // The first item's second hop. One item, one line, so it isn't counted again.
        acc.record_uncounted(&last.unit, last.result);
    }

    /// Does every undone hop again the other way round, newest first, and books why each item
    /// stayed: the first one for `refused`, or nothing when the undo stopped, as for any item
    /// it never got to. `last` is the refused hop off the private name, if the run met it.
    ///
    /// With nothing on the private name there's no one to save, so every item stays where it
    /// got to. Someone did get home then only because another item is gone.
    async fn give_up(
        mut self,
        refused: Option<SkipReason>,
        last: Option<Hop>,
        mut hands: Hands<'_, '_>,
        waits: &mut InUseWaits,
        acc: &mut RunAcc,
    ) {
        if self.holds_one_away() {
            for hop in self.hops.iter_mut().rev().filter(|hop| hop.is_home()) {
                if !go_forward_again(&hop.unit, &mut hands, waits).await {
                    // The name it would take is still held, so nothing older can move either.
                    break;
                }
                hop.returned = true;
            }
        }
        // One item, one line: the refused hop speaks for the first item only when that one
        // is still under the private name.
        let still_away = self.holds_one_away();
        for (index, hop) in self.hops.into_iter().enumerate() {
            let first = index == 0;
            if hop.returned {
                let Some(reason) = refused else { continue };
                let reason = if first {
                    reason
                } else {
                    SkipReason::RestoreTargetOccupied
                };
                acc.record(&hop.unit, ItemResult::Skipped(reason));
            } else if !(first && still_away) {
                acc.record(&hop.unit, hop.result);
            } else if last.is_some() {
                acc.record_uncounted(&hop.unit, hop.result);
            } else {
                // No other row of this run says it: it's still owed, and the next undo finds
                // it on the private name (`Rotations::already_away`).
                let reason = refused.unwrap_or(SkipReason::RestoreTargetOccupied);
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
/// ❗ A stop or a pause doesn't cut its waits short: they're what keeps the item from staying
/// hidden, and they're bounded.
async fn go_forward_again(unit: &RollbackUnit, hands: &mut Hands<'_, '_>, waits: &mut InUseWaits) -> bool {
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
    let mut last_try = LastTry::default();
    let mut retries = 0;
    loop {
        let result = reverse_item(
            hands.volumes,
            hands.runner,
            OpKind::Rename,
            &flipped,
            hands.originals,
            &mut last_try,
        )
        .await;
        if matches!(result, ItemResult::Reversed) {
            return true;
        }
        let Some(wait) = waits.before_retry(&result, retries) else {
            log::warn!(target: "operation_log", "rollback: a rotation's hop couldn't be put back where it was");
            return false;
        };
        retries += 1;
        InUseWaits::wait(wait, &|| false).await;
    }
}

/// Whether the hop that left the `private` name still awaits its undo. A read that fails says
/// yes: ❌ never claim an item home on an unanswered question.
fn first_hop_awaits(conn: &Connection, op_id: &OperationId, private: &AppPath) -> bool {
    let Some(name) = private.file_name() else {
        return false;
    };
    awaits_leaving(conn, op_id.as_str(), &name.wire()).unwrap_or_else(|e| {
        log::warn!(target: "operation_log", "rollback: reading a rotation's rows failed: {e}");
        true
    })
}

/// Whether something is at `path`. A volume that can't say says no: the item's own answer
/// stands then.
pub(super) async fn is_there(volumes: &dyn VolumeLookup, volume_id: &str, path: &AppPath) -> bool {
    match volumes.get(volume_id) {
        Some(volume) => volume.get_metadata(path).await.is_ok(),
        None => false,
    }
}

fn is_temporary(path: &AppPath) -> bool {
    path.file_name()
        .is_some_and(|name| name.wire().starts_with(BULK_RENAME_TEMP_PREFIX))
}
