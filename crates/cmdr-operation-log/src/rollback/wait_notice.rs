//! What a person reads while a reversal waits for an item in use, so a bar that stands still
//! for a few seconds doesn't look frozen: which item it is, or how many.
//!
//! **Counted over the whole run.** One item's own waits add up to exactly [`SHOW_AFTER`], so
//! a count per item would say something only at the very end, and a short hold says nothing.
//!
//! **Only while it waits.** The line goes with each wait, ❌ never stays up through the try
//! after it: a try can take long on a slow server, and a pause parks there, and neither waits
//! for the item. The window bridges the short gaps (`activityDisplay` in the operation session).
//!
//! **Calm over many items.** The line names an item only while it's the one item the run has
//! spoken of. From the second on it says how many are in use, for the rest of the run, so
//! names never flicker past.

use std::time::Duration;

/// How long a run has waited in all before it says so.
const SHOW_AFTER: Duration = Duration::from_millis(500);

/// What an undo is waiting for: something else has these items open.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ItemsInUse {
    /// The one item's name, or `None` once there was more than one: then only `count` is
    /// worth showing, since the names would flicker past.
    pub name: Option<String>,
    /// How many items are in use right now, as far as the undo has found out.
    pub count: u32,
}

/// What one wait is for.
pub(super) struct Held {
    pub(super) name: String,
    pub(super) count: u32,
}

/// The one line a reversal shows about its waits.
pub(super) struct WaitNotice<'a> {
    tell: Box<dyn Fn(Option<ItemsInUse>) + Send + Sync + 'a>,
    /// The waits of this run that are over.
    waited: Duration,
    /// Items still in use that were put off until the last try.
    pub(super) set_aside: u32,
    /// The first item the line named.
    named: Option<String>,
    /// The line has had more than one item to tell of.
    several: bool,
    shown: Option<ItemsInUse>,
}

impl<'a> WaitNotice<'a> {
    pub(super) fn new(tell: impl Fn(Option<ItemsInUse>) + Send + Sync + 'a) -> Self {
        Self {
            tell: Box::new(tell),
            waited: Duration::ZERO,
            set_aside: 0,
            named: None,
            several: false,
            shown: None,
        }
    }

    /// A wait for the item called `name`, on top of what was set aside.
    pub(super) fn one_more(&self, name: String) -> Held {
        Held {
            name,
            count: self.set_aside + 1,
        }
    }

    /// The wait for everything set aside, whose last try comes next.
    pub(super) fn all_set_aside(&mut self, name: String) -> Held {
        Held {
            name,
            count: std::mem::take(&mut self.set_aside),
        }
    }

    /// `elapsed` into a wait for `held`: says so once the run has waited long enough.
    pub(super) fn waiting(&mut self, elapsed: Duration, held: &Held) {
        if self.waited + elapsed < SHOW_AFTER {
            return;
        }
        let named = self.named.get_or_insert_with(|| held.name.clone());
        self.several |= held.count > 1 || *named != held.name;
        let line = ItemsInUse {
            name: (!self.several).then(|| held.name.clone()),
            count: held.count,
        };
        if self.shown.as_ref() != Some(&line) {
            (self.tell)(Some(line.clone()));
            self.shown = Some(line);
        }
    }

    /// A wait of `wait` ran to its end, and its line goes. ❗ Counted as planned, ❌ never as
    /// measured: a late wakeup would show the line for the last moment of a hold too short to
    /// mention.
    pub(super) fn waited_out(&mut self, wait: Duration) {
        self.waited += wait;
        self.over();
    }

    /// Nothing is waited for any more: the line goes.
    pub(super) fn over(&mut self) {
        if self.shown.take().is_some() {
            (self.tell)(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Everything `run` made the notice say, in order: a name, a count, or `-` for "gone".
    fn said(run: impl FnOnce(&mut WaitNotice<'_>)) -> Vec<String> {
        let lines = Mutex::new(Vec::new());
        run(&mut WaitNotice::new(|line| {
            lines.lock().unwrap().push(match line {
                None => "-".to_string(),
                Some(ItemsInUse { name: Some(name), .. }) => name,
                Some(ItemsInUse { count, .. }) => count.to_string(),
            });
        }));
        lines.into_inner().unwrap()
    }

    /// An item's three waits on the spot, looked at every 25 ms, with a try after each.
    fn on_the_spot(notice: &mut WaitNotice<'_>, name: &str) {
        for wait in [50, 150, 300] {
            let held = notice.one_more(name.to_string());
            for elapsed in (0..wait).step_by(25) {
                notice.waiting(Duration::from_millis(elapsed), &held);
            }
            notice.waited_out(Duration::from_millis(wait));
        }
    }

    fn settle(notice: &mut WaitNotice<'_>, name: &str) {
        let held = notice.all_set_aside(name.to_string());
        for elapsed in (0..1_000).step_by(25) {
            notice.waiting(Duration::from_millis(elapsed), &held);
        }
        notice.waited_out(Duration::from_secs(1));
    }

    #[test]
    fn one_items_waits_on_the_spot_say_nothing() {
        assert_eq!(said(|notice| on_the_spot(notice, "a")), Vec::<String>::new());
    }

    #[test]
    fn one_item_held_longer_is_named_until_the_wait_is_over() {
        let lines = said(|notice| {
            on_the_spot(notice, "a");
            notice.set_aside += 1;
            settle(notice, "a");
        });
        assert_eq!(lines, ["a", "-"]);
    }

    /// The half second is the run's: the first wait for the second item already shows.
    #[test]
    fn a_second_item_is_told_of_from_its_first_wait() {
        let lines = said(|notice| {
            on_the_spot(notice, "a");
            notice.waiting(Duration::ZERO, &notice.one_more("b".to_string()));
        });
        assert_eq!(lines, ["b"]);
    }

    #[test]
    fn many_items_are_counted_and_no_two_are_named() {
        let held_for_good = said(|notice| {
            for name in ["a", "b", "c"] {
                on_the_spot(notice, name);
                notice.set_aside += 1;
            }
            settle(notice, "a");
        });
        let waits_on_the_spot = |line: &'static str| [line, "-"].repeat(3);
        assert_eq!(
            held_for_good,
            [waits_on_the_spot("2"), waits_on_the_spot("3"), vec!["3", "-"]].concat()
        );

        // Each let go in time, so there's one at a time, and still no second name.
        let one_after_the_other = said(|notice| {
            for name in ["a", "b", "c", "d"] {
                on_the_spot(notice, name);
            }
        });
        assert_eq!(
            one_after_the_other,
            [waits_on_the_spot("b"), waits_on_the_spot("1"), waits_on_the_spot("1")].concat()
        );
    }
}
