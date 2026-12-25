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

use super::super::store::{
    RollbackUnit, UnitReader, UnitReading, awaits_leaving, half_undone_pairs, read_item_row, row_leading_to,
};
use super::super::types::{ItemOutcome, OpKind, OperationId, SkipReason};
use super::super::writer::{ItemOutcomeUpdate, OperationLogWriter};
use super::ItemResult;
use super::bookkeeping::RunAcc;
use super::in_use::{InUseWaits, WaitPhase};
use super::inverse::reverse_item;
use super::last_try::LastTry;
use super::live_roots::LiveRoots;
use super::originals::OriginalChecks;
use super::runner::{HiddenItem, RollbackRunner, VolumeLookup};
use super::target::known_name;

/// The rotation whose first item is on its private name right now, if any: rows stream newest
/// first and a batch runs one rotation after the other, so there's never a second. A rotation
/// whose first item stayed where it was is none: nobody is hidden, so its other rows are undone
/// like any chain's.
#[derive(Default)]
pub(super) struct Rotations {
    open: Option<Rotation>,
}

struct Rotation {
    /// The private name its first item is on.
    temporary: AppPathBuf,
    /// The `seq` of the row that went onto it, the lowest of the rotation's rows.
    last_seq: i64,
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
pub(super) struct Hands<'a, 'o, 'w> {
    pub(super) volumes: &'a dyn VolumeLookup,
    pub(super) runner: &'a dyn RollbackRunner,
    pub(super) originals: &'a mut OriginalChecks<'o>,
    pub(super) waits: &'a mut InUseWaits<'w>,
    pub(super) writer: &'a OperationLogWriter,
    pub(super) original_op_id: &'a OperationId,
}

impl<'o, 'w> Hands<'_, 'o, 'w> {
    /// The same hands, lent for one call.
    pub(super) fn lent(&mut self) -> Hands<'_, 'o, 'w> {
        Hands {
            volumes: self.volumes,
            runner: self.runner,
            originals: self.originals,
            waits: self.waits,
            writer: self.writer,
            original_op_id: self.original_op_id,
        }
    }
}

impl Rotations {
    /// Whether an item sits on a private name right now, so ❌ nothing may park the run.
    pub(super) fn holds_one_away(&self) -> bool {
        self.open.is_some()
    }

    /// Whether `unit` would bring an item home from a private name it isn't on: the row that
    /// took it off that name still waits, because its item stayed or the selection left it out.
    /// Tried, this one could find another item at the old name and count its own as home.
    pub(super) fn has_nothing_to_bring_home(
        &self,
        conn: &Connection,
        kind: OpKind,
        unit: &RollbackUnit,
        op_id: &OperationId,
    ) -> bool {
        kind == OpKind::Rename
            && self.open.is_none()
            && unit
                .dest_path
                .as_deref()
                .is_some_and(|dest| is_temporary(dest) && first_hop_awaits(conn, op_id, dest))
    }

    /// What comes before `unit`: ends the open rotation if `unit` is past it (its last row isn't
    /// coming).
    ///
    /// ❗ If `unit` is its last hop, writes the others down for good, so an app that quits right
    /// after it leaves that one row, which the next undo finds done. Without this, it would take
    /// a finished rotation for one whose first item is gone.
    pub(super) async fn before(&mut self, unit: &RollbackUnit, hands: Hands<'_, '_, '_>, acc: &mut RunAcc) {
        let Some(rotation) = &self.open else { return };
        if unit.seq < rotation.last_seq {
            self.abandon(false, hands, acc).await;
        } else if rotation.ends_with(unit) {
            let went = |hop: &Hop| (hop.unit.seq, hop.result.on_the_original());
            write_down(rotation.hops.iter().map(went), &hands);
        }
    }

    /// Books `unit`'s result: at once outside a rotation, with its last hop inside one.
    /// `last_seq` is [`last_hop_of`]'s answer: an item that went onto its private name opens a
    /// rotation.
    pub(super) async fn settle(
        &mut self,
        unit: RollbackUnit,
        result: ItemResult,
        last_seq: Option<i64>,
        hands: Hands<'_, '_, '_>,
        acc: &mut RunAcc,
    ) {
        if self.open.is_none()
            && let Some(last_seq) = last_seq
            && went_home(&result)
        {
            self.open = Some(Rotation {
                temporary: unit.source_path.clone(),
                last_seq,
                hops: Vec::new(),
            });
        }
        let Some(rotation) = &mut self.open else {
            acc.record(&unit, result);
            return;
        };
        if !rotation.ends_with(&unit) {
            // ❗ Written down at once, as outside a rotation: once the next item took its name, a
            // quit would leave nothing to tell the two apart by.
            write_down([(unit.seq, so_far(&result))], &hands);
            rotation.hops.push(Hop {
                unit,
                result,
                returned: false,
            });
        } else if let Some(rotation) = self.open.take() {
            rotation.close(&unit, result, hands, acc).await;
        }
    }

    /// Ends a rotation whose last hop never came: the undo `stopped`, or the selection left
    /// that row out.
    pub(super) async fn abandon(&mut self, stopped: bool, hands: Hands<'_, '_, '_>, acc: &mut RunAcc) {
        if let Some(rotation) = self.open.take() {
            let refused = (!stopped).then_some(SkipReason::RestoreTargetOccupied);
            rotation.give_up(refused, hands, acc).await;
        }
    }
}

impl Rotation {
    /// Whether `unit` is the hop that went onto the private name, which the undo meets last.
    fn ends_with(&self, unit: &RollbackUnit) -> bool {
        unit.dest_path.as_ref() == Some(&self.temporary)
    }

    /// The last hop, `last`, came to `result`.
    async fn close(self, last: &RollbackUnit, result: ItemResult, hands: Hands<'_, '_, '_>, acc: &mut RunAcc) {
        let gone = matches!(result, ItemResult::Skipped(SkipReason::Vanished));
        if let ItemResult::Skipped(reason) = result
            && !gone
            && !went_home(&result)
        {
            self.give_up(Some(reason), hands, acc).await;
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
        acc.record_uncounted(last, result);
    }

    /// Does every undone hop again the other way round, newest first, and books why each item
    /// stayed: the first one for `refused`, or nothing when the undo stopped, as for any item
    /// it never got to. The last hop's row stays as it is, so the next undo has the whole
    /// rotation again.
    async fn give_up(mut self, refused: Option<SkipReason>, mut hands: Hands<'_, '_, '_>, acc: &mut RunAcc) {
        // ❗ A quit on the way back must find every row waiting again, each saying where its item
        // is: back until right before it moves.
        write_down(self.hops.iter().map(|hop| (hop.unit.seq, so_far(&hop.result))), &hands);
        for hop in self.hops.iter_mut().rev().filter(|hop| hop.is_home()) {
            write_down([(hop.unit.seq, (ItemOutcome::Done, None))], &hands);
            if !go_forward_again(&hop.unit, &mut hands).await {
                // The name it would take is still held, so nothing older can move either.
                break;
            }
            hop.returned = true;
        }
        for (index, mut hop) in self.hops.into_iter().enumerate() {
            let first = index == 0;
            if first && !hop.returned {
                // Still on the private name, which the report has to say. The next undo finds
                // it there ([`already_away`]).
                hop.unit.dest_path = Some(self.temporary.clone());
                let reason = refused.unwrap_or(SkipReason::RestoreTargetOccupied);
                acc.record(&hop.unit, ItemResult::Skipped(reason));
            } else if !hop.returned {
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
    }
}

/// `result` of undoing `unit`, corrected for a rotation's first hop: an undo that a quit cut
/// short left its item on the private name already, whoever sits at its new name by now.
/// Nothing else can hold a name with that random part.
pub(super) async fn already_away(unit: &RollbackUnit, result: ItemResult, volumes: &dyn VolumeLookup) -> ItemResult {
    if !went_home(&result)
        && let Some(volume) = volumes.get(&unit.source_volume_id)
        && volume.get_metadata(&unit.source_path).await.is_ok()
    {
        return ItemResult::Skipped(SkipReason::AlreadyGone);
    }
    result
}

/// What a row says while its rotation is under way. One that went back still waits, with
/// `AlreadyGone` as its reason: it's back, but the rotation isn't over (`names::is_given_back`).
fn so_far(result: &ItemResult) -> (ItemOutcome, Option<SkipReason>) {
    match went_home(result) {
        true => (ItemOutcome::Skipped, Some(SkipReason::AlreadyGone)),
        false => result.on_the_original(),
    }
}

/// Writes these rows' outcomes down, by `seq`, right now.
fn write_down(rows: impl IntoIterator<Item = (i64, (ItemOutcome, Option<SkipReason>))>, hands: &Hands<'_, '_, '_>) {
    let updates = rows.into_iter().map(|(seq, (outcome, skip_reason))| ItemOutcomeUpdate {
        seq,
        outcome,
        skip_reason,
        came_home: None,
    });
    if let Err(e) = hands.writer.set_item_outcomes(hands.original_op_id, updates.collect()) {
        log::warn!(target: "operation_log", "rollback: writing a rotation's hops down failed: {e}");
    }
}

/// Where a rotation ends whose first hop is `unit`, the row that left the private name: the
/// `seq` of the row that went onto it. Without one on record, `unit` is a rotation of its own,
/// which goes back where it was. `None` for every other row.
pub(super) fn last_hop_of(conn: &Connection, kind: OpKind, unit: &RollbackUnit, op_id: &OperationId) -> Option<i64> {
    if kind != OpKind::Rename || !is_temporary(&unit.source_path) {
        return None;
    }
    let private = unit.source_path.file_name()?.wire().into_owned();
    let row = row_leading_to(conn, op_id.as_str(), &private).unwrap_or_else(|e| {
        log::warn!(target: "operation_log", "rollback: reading a rotation's rows failed: {e}");
        None
    });
    Some(row.unwrap_or(unit.seq))
}

/// Where the item of a rotation belongs whose first hop is `unit`: its old name, off the row at
/// `last_seq` ([`last_hop_of`]'s answer). A row that doesn't read leaves the name it has now.
/// `None` for a unit that hides nothing.
pub(super) fn home_of(
    conn: &Connection,
    reader: &UnitReader<'_>,
    live_roots: &mut LiveRoots<'_>,
    op_id: &OperationId,
    unit: &RollbackUnit,
    last_seq: Option<i64>,
) -> Option<AppPathBuf> {
    let last_seq = last_seq?;
    let before = unit.dest_path.clone()?;
    if last_seq == unit.seq {
        return Some(before);
    }
    let row = read_item_row(conn, op_id.as_str(), last_seq).ok().flatten();
    let reading = row.and_then(|row| reader.unit_of(conn, &row).ok());
    match reading.map(|reading| live_roots.rebase(reading)) {
        Some(UnitReading::Read(last)) => Some(last.source_path),
        _ => Some(before),
    }
}

/// Whether `unit`'s item may go onto its private name: it isn't about to (`home` is `None`), or
/// `runner` wrote down that `home` is where it belongs.
pub(super) async fn may_hide(
    volumes: &dyn VolumeLookup,
    runner: &dyn RollbackRunner,
    unit: &RollbackUnit,
    home: Option<&AppPath>,
) -> bool {
    let (Some(home), Some(before)) = (home, &unit.dest_path) else {
        return true;
    };
    // Without its volume nothing moves, and the act says so itself.
    let Some(volume) = volumes.get(&unit.source_volume_id) else {
        return true;
    };
    let item = HiddenItem {
        volume_id: &unit.source_volume_id,
        volume: &volume,
        private: &unit.source_path,
        before,
        home,
    };
    runner.about_to_hide(item).await
}

/// Makes a rotation of `op_id` that version 0.65 or older left half undone wait again as a
/// whole. It undid each hop on its own, so one end can be done without the other: an item
/// stuck on the private name, or a last hop called done because another item was at its old name.
pub(super) fn rejoin_halves(conn: &Connection, writer: &OperationLogWriter, op_id: &OperationId) {
    let waiting = |seq| ItemOutcomeUpdate {
        seq,
        outcome: ItemOutcome::Done,
        skip_reason: None,
        came_home: None,
    };
    let rejoined = half_undone_pairs(conn, op_id.as_str(), BULK_RENAME_TEMP_PREFIX).and_then(|pairs| {
        if pairs.is_empty() {
            return Ok(());
        }
        writer.set_item_outcomes(op_id, pairs.into_iter().flatten().map(waiting).collect())
    });
    if let Err(e) = rejoined {
        log::warn!(target: "operation_log", "rollback: a half undone rotation stays so: {e}");
    }
}

/// Moves `unit`'s item from its old name to the one the batch gave it. The undo of the
/// undo, through every check an undo makes: it's still the same item, and the name is free.
/// ❗ A stop or a pause doesn't cut its waits short: they're what keeps the item from staying
/// hidden, and they're bounded.
async fn go_forward_again(unit: &RollbackUnit, hands: &mut Hands<'_, '_, '_>) -> bool {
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
        let again = hands
            .waits
            .again(
                WaitPhase::WayBack,
                || known_name(&flipped).unwrap_or_default(),
                &result,
                &mut retries,
                &|| false,
            )
            .await;
        if !again {
            log::warn!(target: "operation_log", "rollback: a rotation's hop couldn't be put back where it was");
            return false;
        }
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

fn is_temporary(path: &AppPath) -> bool {
    path.file_name()
        .is_some_and(|name| name.wire().starts_with(BULK_RENAME_TEMP_PREFIX))
}
