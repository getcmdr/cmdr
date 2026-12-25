//! Trying again when something else holds the item an undo wants: another app has it
//! open, a server is still closing it, a scanner is reading it. Most of those let go
//! within a second, so giving up on the first refusal leaves a file behind for nothing.
//!
//! Both reversal families use the same waits ([`InUseWaits`]): the
//! journal-driven one through [`reverse_with_retries`] and [`HeldBack`], the in-flight one
//! a cancel runs in `cmdr_operations::reversal`. What a person reads during them is
//! [`WaitNotice`]'s. Two chances per item: a few tries on the
//! spot, then one more once every other file is done, before the folders go.
//!
//! ❗ **A retry is the whole item again**, recheck first, ❌ never the bare act: someone who
//! held the file a moment ago is exactly who may have saved over it. So [`SkipReason::InUse`]
//! is an answer of the whole item, and only the whole item is ever run again. Two things an
//! item's own checks can't see over a wait: a link made during it, so the links on the way
//! are looked up again (`LinksSinceCopy::forget`), and a save at the same size where the
//! journal recorded no date, so a retry also needs the file as the last try saw it
//! ([`LastTry`]). A move back that copied its file home before it met the holder remembers
//! that there too, so the next try only removes the copy (`came_home.rs`).
//!
//! **Bounded over the RUN, not only per item**: a folder of 10,000 held files costs the same
//! few seconds of waiting as one of ten, then each is tried without a wait.

use std::time::Duration;

use super::super::store::RollbackUnit;
use super::super::types::{EntryType, OpKind, OperationId, SkipReason};
use super::super::writer::OperationLogWriter;
use super::action_table::InverseAction;
use super::inverse::reverse_item;
use super::last_try::LastTry;
use super::originals::OriginalChecks;
use super::runner::{RollbackRunner, VolumeLookup};
use super::target::known_name;
use super::wait_notice::{Held, ItemsInUse, WaitNotice};
use super::{ItemResult, is_created_in_place, item_action, sweeps_folders_last};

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

/// Which of its three allowances a wait comes off, so files that were all in use can't leave the
/// others without a second try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitPhase {
    /// The files, and whatever else is undone in its own place in the order.
    Files,
    /// The folders, swept once the files are done.
    Folders,
    /// A rotation's items, on their way back out of a private name. ❗ Never the files' waiting: an
    /// undo that waited that out would give up on a hidden item at once.
    WayBack,
}

/// The waiting of one whole reversal: how much of it is left, and what a person reads
/// meanwhile ([`WaitNotice`]).
pub struct InUseWaits<'a> {
    files_left: Duration,
    folders_left: Duration,
    way_back_left: Duration,
    /// Whether a pause parks the run between two tries. ❗ Not while a rotation's item sits on its
    /// private name, which a pause would hide for as long as it lasts.
    parks: bool,
    notice: WaitNotice<'a>,
}

impl<'a> InUseWaits<'a> {
    /// A run that hasn't waited yet. `tell` hears what it waits for once that's worth
    /// saying, and `None` when that wait is over.
    pub fn telling(tell: impl Fn(Option<ItemsInUse>) + Send + Sync + 'a) -> Self {
        Self {
            files_left: WAIT_ALLOWANCE,
            folders_left: WAIT_ALLOWANCE,
            way_back_left: WAIT_ALLOWANCE,
            parks: true,
            notice: WaitNotice::new(tell),
        }
    }

    /// Whether a pause may park the tries that follow.
    pub(super) fn set_parks(&mut self, parks: bool) {
        self.parks = parks;
    }

    /// How long to wait before trying an item again that came to `result` after `retries`
    /// retries. `None` when nothing holds it (it's decided), and once the item had its tries
    /// or the phase its waiting.
    fn before_retry(&mut self, phase: WaitPhase, result: &ItemResult, retries: usize) -> Option<Duration> {
        if !is_in_use(result) {
            return None;
        }
        let wait = *WAITS.get(retries)?;
        let left = match phase {
            WaitPhase::Files => &mut self.files_left,
            WaitPhase::Folders => &mut self.folders_left,
            WaitPhase::WayBack => &mut self.way_back_left,
        };
        *left = left.checked_sub(wait)?;
        Some(wait)
    }

    /// How long to wait before trying again to put back what Cmdr itself set aside, which
    /// something still holds after `retries` retries. It has no later turn at the end of a
    /// run, so the last wait of an item is the long one. `None` once it had its tries, or the
    /// operation its waiting.
    pub fn before_put_back(&mut self, retries: usize) -> Option<Duration> {
        let wait = *WAITS.iter().chain([&SETTLE]).nth(retries)?;
        self.files_left = self.files_left.checked_sub(wait)?;
        Some(wait)
    }

    /// Whether the item called `name`, which came to `result`, gets another try on the spot,
    /// answered once the wait before it is over. `retries` counts them. `false` ends the
    /// item's turn: it's decided, its tries or the waiting are used up, or `stop` said so.
    ///
    /// ❗ The caller's next try is the WHOLE item, its recheck included.
    pub async fn again(
        &mut self,
        phase: WaitPhase,
        name: impl FnOnce() -> String,
        result: &ItemResult,
        retries: &mut usize,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> bool {
        let Some(wait) = self.before_retry(phase, result, *retries) else {
            return false;
        };
        *retries += 1;
        self.wait(wait, self.notice.one_more(name()), stop).await
    }

    /// [`Self::again`] on a blocking thread, where the local engine's reversals run.
    pub fn block_again(
        &mut self,
        phase: WaitPhase,
        name: impl FnOnce() -> String,
        result: &ItemResult,
        retries: &mut usize,
        stop: &dyn Fn() -> bool,
    ) -> bool {
        let Some(wait) = self.before_retry(phase, result, *retries) else {
            return false;
        };
        *retries += 1;
        self.block(wait, self.notice.one_more(name()), stop)
    }

    /// An item that's still in use was put off until the last try.
    pub fn set_aside(&mut self) {
        self.notice.set_aside += 1;
    }

    /// The one wait before the last try of everything set aside, `name` being the first of
    /// it. Whether it was waited out.
    pub async fn settle(&mut self, name: String, stop: &(dyn Fn() -> bool + Sync)) -> bool {
        let held = self.notice.all_set_aside(name);
        self.wait(SETTLE, held, stop).await
    }

    /// [`Self::settle`] on a blocking thread.
    pub fn block_to_settle(&mut self, name: String, stop: &dyn Fn() -> bool) -> bool {
        let held = self.notice.all_set_aside(name);
        self.block(SETTLE, held, stop)
    }

    /// Wait `wait` out for `held`, or until `stop` answers `true`. Whether it was waited out.
    ///
    /// The line is down again once this returns, whichever way: what follows is a try, a
    /// pause, or the end, and none of them waits for the item.
    async fn wait(&mut self, wait: Duration, held: Held, stop: &(dyn Fn() -> bool + Sync)) -> bool {
        let waited_out = Self::nap(wait, |elapsed| self.notice.waiting(elapsed, &held), stop).await;
        if waited_out {
            self.notice.waited_out(wait);
        } else {
            self.notice.over();
        }
        waited_out
    }

    /// [`Self::wait`] on a blocking thread.
    fn block(&mut self, wait: Duration, held: Held, stop: &dyn Fn() -> bool) -> bool {
        let waited_out = Self::block_nap(wait, |elapsed| self.notice.waiting(elapsed, &held), stop);
        if waited_out {
            self.notice.waited_out(wait);
        } else {
            self.notice.over();
        }
        waited_out
    }

    /// Wait `wait` out with no word to the person, or until `stop` answers `true`. Whether it
    /// was waited out. For what [`Self::before_put_back`] allows.
    pub async fn wait_quietly(wait: Duration, stop: &(dyn Fn() -> bool + Sync)) -> bool {
        Self::nap(wait, |_| {}, stop).await
    }

    /// [`Self::wait_quietly`] on a blocking thread.
    pub fn block_quietly(wait: Duration, stop: &dyn Fn() -> bool) -> bool {
        Self::block_nap(wait, |_| {}, stop)
    }

    /// `look` hears how far into the wait it is, each time it looks for a stop.
    ///
    /// ❗ By the clock, ❌ never by adding up the naps: the OS stretches a short sleep in a
    /// low-priority or background process (25 ms took 160 ms on macOS 27, 2026-12-23), and
    /// forty of those make one second six.
    async fn nap(wait: Duration, mut look: impl FnMut(Duration), stop: &(dyn Fn() -> bool + Sync)) -> bool {
        let until = crate::rt::time::now() + wait;
        while !stop() {
            let left = until.saturating_duration_since(crate::rt::time::now());
            if left.is_zero() {
                return true;
            }
            look(wait.saturating_sub(left));
            crate::rt::time::sleep(left.min(STOP_CHECK)).await;
        }
        false
    }

    /// [`Self::nap`] on a blocking thread.
    fn block_nap(wait: Duration, mut look: impl FnMut(Duration), stop: &dyn Fn() -> bool) -> bool {
        let until = crate::rt::now() + wait;
        while !stop() {
            let left = until.saturating_duration_since(crate::rt::now());
            if left.is_zero() {
                return true;
            }
            look(wait.saturating_sub(left));
            std::thread::sleep(left.min(STOP_CHECK));
        }
        false
    }
}

/// Waits nobody is told about: an original on its way back to its name.
impl Default for InUseWaits<'_> {
    fn default() -> Self {
        Self::telling(|_| {})
    }
}

fn is_in_use(result: &ItemResult) -> bool {
    matches!(result, ItemResult::Skipped(reason) if reason.is_in_use())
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
}

impl Retries {
    fn of(kind: OpKind, unit: &RollbackUnit) -> Self {
        match item_action(kind, unit.entry_type, is_created_in_place(unit)) {
            // Every try checks every original the archive packed again.
            Some(InverseAction::RemoveArchiveIfOriginalsStay) => Self::Last,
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

/// What undoing an item takes, and the journal it's written down in.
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

/// [`reverse_item`], tried again on the spot while something else holds the item.
///
/// A pause parks between the tries, BEFORE the item is checked again (unless
/// [`InUseWaits::set_parks`] says it can't), and a stop ends them at once, answering that it's
/// in use with the stop still readable off the runner.
pub(super) async fn reverse_with_retries(
    kind: OpKind,
    unit: &RollbackUnit,
    last_try: &mut LastTry,
    hands: Hands<'_, '_, '_>,
) -> ItemResult {
    let result = reverse_item(hands.volumes, hands.runner, kind, unit, hands.originals, last_try).await;
    try_again_while_in_use(kind, unit, result, last_try, hands).await
}

/// What becomes of `unit` after its first try came to `result`: the rest of
/// [`reverse_with_retries`].
pub(super) async fn try_again_while_in_use(
    kind: OpKind,
    unit: &RollbackUnit,
    mut result: ItemResult,
    last_try: &mut LastTry,
    hands: Hands<'_, '_, '_>,
) -> ItemResult {
    let Hands {
        volumes,
        runner,
        originals,
        waits,
        ..
    } = hands;
    let on_the_spot = matches!(Retries::of(kind, unit), Retries::NowAndLast | Retries::Now);
    let phase = match unit.entry_type {
        EntryType::Dir if sweeps_folders_last(kind) => WaitPhase::Folders,
        _ => WaitPhase::Files,
    };
    let stop = || runner.should_stop();
    let mut retries = 0;
    loop {
        if !on_the_spot
            || !waits
                .again(
                    phase,
                    || known_name(unit).unwrap_or_default(),
                    &result,
                    &mut retries,
                    &stop,
                )
                .await
        {
            return result;
        }
        if waits.parks {
            runner.wait_while_paused().await;
        }
        if runner.should_stop() {
            return result;
        }
        originals.links.forget();
        result = reverse_item(volumes, runner, kind, unit, originals, last_try).await;
    }
}

/// The items still in use after their tries on the spot, waiting for the last one.
#[derive(Default)]
pub(super) struct HeldBack {
    units: Vec<(RollbackUnit, LastTry, SkipReason)>,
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
        run_waits: &mut InUseWaits<'_>,
    ) -> Option<RollbackUnit> {
        let waits =
            self.units.len() < HELD_BACK_CAP && matches!(Retries::of(kind, &unit), Retries::NowAndLast | Retries::Last);
        match result {
            ItemResult::Skipped(reason) if waits && reason.is_in_use() => {
                self.units.push((unit, last_try, *reason));
                run_waits.set_aside();
                None
            }
            _ => Some(unit),
        }
    }

    /// The first of them by name, or `None` when nothing is held back.
    pub(super) fn first_name(&self) -> Option<String> {
        self.units
            .first()
            .map(|(unit, ..)| known_name(unit).unwrap_or_default())
    }

    /// Each with what it was held back for.
    pub(super) fn into_units(self) -> Vec<(RollbackUnit, LastTry, SkipReason)> {
        self.units
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN_USE: ItemResult = ItemResult::Skipped(SkipReason::InUse);

    #[test]
    fn an_item_gets_three_retries_each_after_a_longer_wait() {
        let mut waits = InUseWaits::telling(|_| {});
        let given: Vec<_> = (0..5)
            .map_while(|retries| waits.before_retry(WaitPhase::Files, &IN_USE, retries))
            .collect();
        assert_eq!(given, WAITS);
    }

    /// Thousands of held files share one allowance, so the undo stays about as fast as
    /// without a retry. The folders after them still have theirs.
    #[test]
    fn a_whole_phase_waits_no_longer_than_its_allowance() {
        let mut waits = InUseWaits::telling(|_| {});
        for phase in [WaitPhase::Files, WaitPhase::Folders] {
            let mut waited = Duration::ZERO;
            for _item in 0..10_000 {
                let mut retries = 0;
                while let Some(wait) = waits.before_retry(phase, &IN_USE, retries) {
                    waited += wait;
                    retries += 1;
                }
            }
            assert!(waited > Duration::ZERO && waited <= WAIT_ALLOWANCE, "waited {waited:?}");
        }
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
        let mut waits = InUseWaits::telling(|_| {});
        let held = || Held {
            name: "a.jpg".into(),
            count: 1,
        };
        assert!(!waits.block(Duration::from_secs(3_600), held(), &stopped_at_the_third_look));
        assert_eq!(looks.get(), 3);
        assert!(waits.block(Duration::from_millis(1), held(), &|| false));
    }
}
