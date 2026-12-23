//! Trying again when something else holds the item an undo wants: another app has it
//! open, a server is still closing it, a scanner is reading it. Most of those let go
//! within a second, so giving up on the first refusal leaves a file behind for nothing.
//!
//! Both reversal families use the same waits ([`InUseWaits`]): the
//! journal-driven one through [`reverse_with_retries`] and [`HeldBack`], the in-flight one
//! a cancel runs in `cmdr_operations::reversal`. Two chances per item: a few tries on the
//! spot, then one more once every other file is done, before the folders go.
//!
//! ❗ **A retry is the whole item again**, recheck first, ❌ never the bare act: someone who
//! held the file a moment ago is exactly who may have saved over it. So [`SkipReason::InUse`]
//! is an answer of the whole item, and only the whole item is ever run again. Two things an
//! item's own checks can't see over a wait: a link made during it, so the links on the way
//! are looked up again (`LinksSinceCopy::forget`), and a save at the same size where the
//! journal recorded no date, so a retry also needs the file as the last try saw it
//! ([`LastTry`]).
//!
//! **Bounded over the RUN, not only per item**: a folder of 10,000 held files costs the same
//! few seconds of waiting as one of ten, then each is tried without a wait.

use std::time::Duration;

use super::super::store::RollbackUnit;
use super::super::types::{EntryType, OpKind, SkipReason};
use super::action_table::InverseAction;
use super::inverse::reverse_item;
use super::last_try::LastTry;
use super::originals::OriginalChecks;
use super::{ItemResult, RollbackRunner, VolumeLookup, is_created_in_place, item_action};

/// The waits before an item's second, third, and fourth try.
const WAITS: [Duration; 3] = [
    Duration::from_millis(50),
    Duration::from_millis(150),
    Duration::from_millis(300),
];

/// All the waiting one phase of a run (its files, or its folders) may do on the spot.
const WAIT_ALLOWANCE: Duration = Duration::from_secs(3);

/// The one wait before the last try of everything held back.
const SETTLE: Duration = Duration::from_secs(1);

/// How often a wait looks whether the person stopped the undo.
const STOP_CHECK: Duration = Duration::from_millis(25);

/// How many items a run holds back for a last try. Past it, an item is reported right away,
/// so an operation of a million rows on a drive that calls everything busy stays bounded.
const HELD_BACK_CAP: usize = 10_000;

/// The waiting one phase of a reversal still has left.
#[derive(Debug)]
pub struct InUseWaits {
    left: Duration,
    /// Whether a pause parks the run between two tries. ❗ Not while a rotation's item sits on its
    /// private name, which a pause would hide for as long as it lasts.
    parks: bool,
}

impl Default for InUseWaits {
    fn default() -> Self {
        Self {
            left: WAIT_ALLOWANCE,
            parks: true,
        }
    }
}

impl InUseWaits {
    /// Whether a pause may park the tries that follow.
    pub(super) fn set_parks(&mut self, parks: bool) {
        self.parks = parks;
    }

    /// How long to wait before trying an item again that came to `result` after `retries`
    /// retries. `None` when nothing holds it (it's decided), and once the item had its tries
    /// or the phase its waiting.
    pub fn before_retry(&mut self, result: &ItemResult, retries: usize) -> Option<Duration> {
        if !is_in_use(result) {
            return None;
        }
        let wait = *WAITS.get(retries)?;
        self.left = self.left.checked_sub(wait)?;
        Some(wait)
    }

    /// How long to wait before trying again to put back what Cmdr itself set aside, which
    /// something still holds after `retries` retries. It has no later turn at the end of a
    /// run, so the last wait of an item is the long one. `None` once it had its tries, or the
    /// operation its waiting.
    pub fn before_put_back(&mut self, retries: usize) -> Option<Duration> {
        let wait = *WAITS.iter().chain([&SETTLE]).nth(retries)?;
        self.left = self.left.checked_sub(wait)?;
        Some(wait)
    }

    /// Wait `wait` out, or until `stop` answers `true`. Whether it was waited out.
    ///
    /// ❗ By the clock, ❌ never by adding up the naps: the OS stretches a short sleep in a
    /// low-priority or background process (25 ms took 160 ms on macOS 27, 2026-12-23), and
    /// forty of those make one second six.
    pub async fn wait(wait: Duration, stop: &(dyn Fn() -> bool + Sync)) -> bool {
        let until = crate::rt::time::now() + wait;
        loop {
            if stop() {
                return false;
            }
            let left = until.saturating_duration_since(crate::rt::time::now());
            if left.is_zero() {
                return true;
            }
            crate::rt::time::sleep(left.min(STOP_CHECK)).await;
        }
    }

    /// [`Self::wait`] on a blocking thread, where the local engine's reversals run.
    pub fn block(wait: Duration, stop: &dyn Fn() -> bool) -> bool {
        let until = crate::rt::now() + wait;
        loop {
            if stop() {
                return false;
            }
            let left = until.saturating_duration_since(crate::rt::now());
            if left.is_zero() {
                return true;
            }
            std::thread::sleep(left.min(STOP_CHECK));
        }
    }

    /// The one wait before the last try of what was held back.
    pub async fn settle(stop: &(dyn Fn() -> bool + Sync)) -> bool {
        Self::wait(SETTLE, stop).await
    }

    /// [`Self::settle`] on a blocking thread.
    pub fn block_to_settle(stop: &dyn Fn() -> bool) -> bool {
        Self::block(SETTLE, stop)
    }
}

fn is_in_use(result: &ItemResult) -> bool {
    matches!(result, ItemResult::Skipped(SkipReason::InUse))
}

/// When an item something else holds is tried again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retries {
    /// On the spot, and once more at the end.
    NowAndLast,
    /// On the spot only: its neighbours' undo depends on its place in the order.
    Now,
    /// At the end only: one try costs minutes.
    Last,
    /// Not at all.
    Never,
}

impl Retries {
    fn of(kind: OpKind, unit: &RollbackUnit) -> Self {
        match item_action(kind, unit.entry_type, is_created_in_place(unit)) {
            // Every try checks every original the archive packed again.
            Some(InverseAction::RemoveArchiveIfOriginalsStay) => Self::Last,
            // Copies the bytes home, then removes what they were copied from. When that
            // removal is what met the holder, a second run would find the file it had
            // brought home itself and report its place as taken.
            Some(InverseAction::RestoreMove)
                if unit.dest_volume_id.as_deref() != Some(unit.source_volume_id.as_str()) =>
            {
                Self::Never
            }
            _ => match kind {
                // A rename may wait for the name another one frees, and an attributes
                // change goes back in access order (`sweeps_folders_last`).
                OpKind::Rename | OpKind::Attributes => Self::Now,
                // Folders go after the files, deepest first, so there's no later turn.
                _ if unit.entry_type == EntryType::Dir => Self::Now,
                _ => Self::NowAndLast,
            },
        }
    }
}

/// [`reverse_item`], tried again on the spot while something else holds the item.
///
/// A pause parks between the tries, BEFORE the item is checked again (unless
/// [`InUseWaits::set_parks`] says it can't), and a stop ends them at once, answering [`SkipReason::InUse`] with the stop still readable off the runner.
pub(super) async fn reverse_with_retries(
    volumes: &dyn VolumeLookup,
    runner: &dyn RollbackRunner,
    kind: OpKind,
    unit: &RollbackUnit,
    originals: &mut OriginalChecks<'_>,
    last_try: &mut LastTry,
    waits: &mut InUseWaits,
) -> ItemResult {
    let on_the_spot = matches!(Retries::of(kind, unit), Retries::NowAndLast | Retries::Now);
    let mut retries = 0;
    loop {
        let result = reverse_item(volumes, runner, kind, unit, originals, last_try).await;
        if !on_the_spot {
            return result;
        }
        let Some(wait) = waits.before_retry(&result, retries) else {
            return result;
        };
        retries += 1;
        if !InUseWaits::wait(wait, &|| runner.should_stop()).await {
            return result;
        }
        if waits.parks {
            runner.wait_while_paused().await;
        }
        if runner.should_stop() {
            return result;
        }
        originals.links.forget();
    }
}

/// The items still in use after their tries on the spot, waiting for the last one.
#[derive(Default)]
pub(super) struct HeldBack {
    units: Vec<(RollbackUnit, LastTry)>,
}

impl HeldBack {
    /// Keep `unit` for a last try when `result` says something holds it; hand it back when
    /// it's decided already.
    pub(super) fn keep(
        &mut self,
        kind: OpKind,
        unit: RollbackUnit,
        last_try: LastTry,
        result: &ItemResult,
    ) -> Option<RollbackUnit> {
        let waits = is_in_use(result)
            && self.units.len() < HELD_BACK_CAP
            && matches!(Retries::of(kind, &unit), Retries::NowAndLast | Retries::Last);
        if !waits {
            return Some(unit);
        }
        self.units.push((unit, last_try));
        None
    }

    pub(super) fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    pub(super) fn into_units(self) -> Vec<(RollbackUnit, LastTry)> {
        self.units
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_gets_three_retries_each_after_a_longer_wait() {
        let mut waits = InUseWaits::default();
        let given: Vec<_> = (0..5)
            .map_while(|retries| waits.before_retry(&ItemResult::Skipped(SkipReason::InUse), retries))
            .collect();
        assert_eq!(given, WAITS);
    }

    /// Thousands of held files share one allowance, so the undo stays about as fast as
    /// without a retry.
    #[test]
    fn a_whole_phase_waits_no_longer_than_its_allowance() {
        let mut waits = InUseWaits::default();
        let mut waited = Duration::ZERO;
        for _item in 0..10_000 {
            let mut retries = 0;
            while let Some(wait) = waits.before_retry(&ItemResult::Skipped(SkipReason::InUse), retries) {
                waited += wait;
                retries += 1;
            }
        }
        assert!(waited > Duration::ZERO && waited <= WAIT_ALLOWANCE, "waited {waited:?}");
    }

    /// One file gets about 1.5 seconds, and a whole operation's files share one allowance.
    #[test]
    fn a_put_back_gets_a_longer_last_wait_and_shares_the_allowance() {
        let mut waits = InUseWaits::default();
        let one: Duration = (0..).map_while(|retries| waits.before_put_back(retries)).sum();
        assert_eq!(one, WAITS.iter().sum::<Duration>() + SETTLE);
        let rest: Duration = (0..10_000)
            .flat_map(|_| 0..4)
            .filter_map(|retries| waits.before_put_back(retries))
            .sum();
        assert!(one + rest <= WAIT_ALLOWANCE, "waited {:?}", one + rest);
    }

    #[test]
    fn a_stop_ends_a_wait_at_once() {
        let looks = std::cell::Cell::new(0);
        let stopped_at_the_third_look = || {
            looks.set(looks.get() + 1);
            looks.get() == 3
        };
        assert!(!InUseWaits::block(
            Duration::from_secs(3_600),
            &stopped_at_the_third_look
        ));
        assert_eq!(looks.get(), 3);
        assert!(InUseWaits::block(Duration::from_millis(1), &|| false));
    }
}
