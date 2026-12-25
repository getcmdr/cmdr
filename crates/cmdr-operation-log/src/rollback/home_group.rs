//! ❗ Many files of a move back share one flush. `DETAILS.md` § "Many files share one flush".
//!
//! A flush costs as much for a hundred small files as for one, so a file that came home lets its
//! moved copy wait here. When the group is full, or something is about to come in between, the home
//! drive flushes once, every row learns what came home, and only then the moved copies go, one by
//! one, each after a look at both files.
//!
//! **Data-safety-critical.** No moved copy goes before a flush that began after its file was home
//! succeeded, nor while anything but that file is at home. A refused one keeps both of every file in
//! the group, for good.
//!
//! ❗ **Nothing else flushes that drive while a group waits**: a drive tells of a write it lost once,
//! to whichever flush asks next, and the group's own would then hear that all is well. So whatever
//! can't join comes after a [`HomeGroup::settle`].

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::log_error::LogError;
use cmdr_fs::volume::Volume;

use super::super::store::{CameHome, FileLook, RollbackUnit};
use super::super::types::{OpKind, SkipReason};
use super::bookkeeping::{RunAcc, write_down_now};
use super::came_home::home_with_its_copy;
use super::in_use::{Hands, HeldBack, try_again_while_in_use};
use super::last_try::{LastTry, WaitingCopy};
use super::runner::{ProgressStand, RollbackRunner, bytes_of, credits_progress};
use super::target::removal_target;
use super::{ActRefusal, InverseAct, ItemResult};
use crate::rt::time;

/// The most files one flush covers. They're all at both places if Cmdr stops before it, and the
/// next undo then leaves them so. At 10 ms a flush, this makes it 0.05 ms a file.
const MOST_FILES: usize = 200;

/// The most bytes one flush covers. A bigger file has its own: next to its copy, a flush is
/// nothing, and nobody should wait for that copy.
const MOST_BYTES: u64 = 32 * 1024 * 1024;

/// How long the first file of a group waits while more come home.
const LONGEST_WAIT: Duration = Duration::from_secs(1);

/// The files that are home while their moved copies wait.
#[derive(Default)]
pub(super) struct HomeGroup {
    waiting: Vec<(RollbackUnit, WaitingCopy)>,
    /// Where the moved copies stand, for a look per item with no walk of `waiting`.
    standing: HashSet<AppPathBuf>,
    bytes: u64,
    since: Option<time::Instant>,
}

impl HomeGroup {
    /// Whether an undo of `kind` lets moved copies wait at all. A rename's rows go one by one,
    /// each before the next takes the name it freed.
    pub(super) fn takes(kind: OpKind) -> bool {
        kind == OpKind::Move
    }

    pub(super) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Adds `unit`, whose file just came home.
    pub(super) fn hold(&mut self, unit: RollbackUnit, copy: WaitingCopy) {
        self.since.get_or_insert_with(time::now);
        self.bytes = self.bytes.saturating_add(bytes_of(&unit));
        self.standing.insert(removal_target(&unit).1.clone());
        self.waiting.push((unit, copy));
    }

    /// Whether the group has waited for enough.
    pub(super) fn is_full(&self) -> bool {
        self.waiting.len() >= MOST_FILES
            || self.bytes >= MOST_BYTES
            || self
                .since
                .is_some_and(|since| time::now().duration_since(since) >= LONGEST_WAIT)
    }

    /// Whether the group has to be settled before `unit` has its turn.
    pub(super) fn is_in_the_way_of(&self, unit: &RollbackUnit) -> bool {
        if self.waiting.is_empty() {
            return false;
        }
        // A row that's half done already compares two files, which can take minutes.
        unit.came_home.is_some()
            || self.bytes.saturating_add(bytes_of(unit)) > MOST_BYTES
            || self.stands_on_the_way_to(&unit.source_path)
    }

    /// Whether a waiting copy stands at `home` or above it: names that depend on each other
    /// (`a → b, b → c`) go home one after the other.
    fn stands_on_the_way_to(&self, home: &AppPath) -> bool {
        std::iter::successors(Some(home), |path| path.parent()).any(|path| self.standing.contains(path))
    }

    /// Whether `result` may only say that a waiting copy stands on the item's old name, under
    /// another spelling or through a link. Then it's worth another try once the group is settled.
    pub(super) fn may_have_blocked(&self, result: &ItemResult) -> bool {
        !self.waiting.is_empty() && matches!(result, ItemResult::Skipped(SkipReason::RestoreTargetOccupied))
    }

    /// Flushes the home drive once, then removes each moved copy, or books why it stays. Runs to
    /// its end when the undo is stopped: these files are home, and half of them at both places is
    /// nobody's wish. Only the tries at one that's in use end then.
    pub(super) async fn settle(
        &mut self,
        kind: OpKind,
        mut hands: Hands<'_, '_, '_>,
        acc: &mut RunAcc,
        stand: &mut ProgressStand,
        held_back: &mut HeldBack,
    ) {
        let mut waiting = std::mem::take(self).waiting;
        if waiting.is_empty() {
            return;
        }
        stand.none_waits();
        let mut proven = flush_homes(hands.runner, &waiting).await;
        // ❗ The rows learn what's home before the first moved copy goes, so that the next undo can
        // finish what a stop of the app cuts off. After a refused flush they say nothing of the
        // file at home: comparing the two would hear from memory that they match. Nor do they
        // where something else is at home by now, which no flush was for.
        for ((unit, copy), proven) in waiting.iter_mut().zip(&mut proven) {
            let now = copy.half.look_at_home(copy.home.as_ref(), &unit.source_path).await;
            *proven = *proven && copy.half.is_still_home(&now);
            let home = if *proven { now } else { FileLook::default() };
            unit.came_home = Some(CameHome {
                home,
                moved: copy.half.source,
                at: super::super::now_secs(),
            });
        }
        let as_it_stands = |proven: bool| {
            ItemResult::Skipped(match proven {
                true => SkipReason::MovedCopyStays,
                false => SkipReason::BothKept,
            })
        };
        let rows = waiting.iter().zip(&proven);
        let rows = rows.map(|((unit, _), proven)| (unit, as_it_stands(*proven)));
        write_down_now(hands.writer, hands.original_op_id, rows);

        for ((mut unit, copy), proven) in waiting.into_iter().zip(proven) {
            let mut last_try = LastTry::default();
            let result = match proven {
                true => remove(kind, &unit, &copy, &mut last_try, hands.lent()).await,
                false => as_it_stands(false),
            };
            unit.came_home = last_try.came_home.or(unit.came_home);
            // Something else still holds it: it goes to the end of the line.
            let Some(unit) = held_back.keep(kind, unit, last_try, &result, hands.waits) else {
                continue;
            };
            if credits_progress(kind, &unit) {
                stand.credit(&unit);
            }
            acc.record(&unit, result);
        }
    }
}

/// Whether each of `waiting` is proven to be on its drive at home, by one flush per home. ❗ Per
/// volume as it was when the file landed: one that was connected again since speaks only for what
/// landed through it. ❗ A file whose bytes the drive refused isn't, whatever the flush says:
/// another operation on that drive may have heard of it first.
async fn flush_homes(runner: &dyn RollbackRunner, waiting: &[(RollbackUnit, WaitingCopy)]) -> Vec<bool> {
    let mut flushed: Vec<(&Arc<dyn Volume>, bool)> = Vec::new();
    let mut proven = Vec::with_capacity(waiting.len());
    for (_, copy) in waiting {
        let known = flushed.iter().find(|(home, _)| Arc::ptr_eq(home, &copy.home));
        let works = match known {
            Some((_, works)) => *works,
            None => {
                let answer = runner.flush_home(&copy.home).await;
                if let Err(refused) = &answer {
                    log::warn!(
                        target: "write_durability",
                        "undo of a move: {} moved copies stay, what came home isn't proven durable: {}",
                        waiting.iter().filter(|(_, other)| Arc::ptr_eq(&other.home, &copy.home)).count(),
                        LogError(refused)
                    );
                }
                flushed.push((&copy.home, answer.is_ok()));
                answer.is_ok()
            }
        };
        proven.push(works && !copy.half.unsynced);
    }
    proven
}

/// Removes the moved copy of `unit`, whose file a flush covered, trying again while something
/// holds it.
async fn remove(
    kind: OpKind,
    unit: &RollbackUnit,
    copy: &WaitingCopy,
    last_try: &mut LastTry,
    hands: Hands<'_, '_, '_>,
) -> ItemResult {
    let removed = hands
        .runner
        .perform(InverseAct::RemoveWaitingCopy {
            from: &copy.from,
            from_path: removal_target(unit).1,
            home: &copy.home,
            home_path: &unit.source_path,
            half: &copy.half,
        })
        .await;
    let result = match removed {
        Ok(()) => return ItemResult::Reversed,
        Err(ActRefusal::MovedCopyStays(half)) => home_with_its_copy(last_try, &half),
        Err(_) => ItemResult::Skipped(SkipReason::MovedCopyStays),
    };
    try_again_while_in_use(kind, unit, result, last_try, hands).await
}
