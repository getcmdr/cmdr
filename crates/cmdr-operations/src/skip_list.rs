//! An operation's per-item skip list: which items it left out, and why.
//!
//! `files_skipped` counts; this names. A copy that skipped three files deep
//! inside a folder said "3 skipped" and nothing an agent could act on. Each
//! place that DECIDES a skip (a clash resolving to Skip, a Locked item left in
//! place, a source that left while queued, a refused name, a protected entry
//! left out) records it here, and the transfer's settle guard carries the list
//! on `write-settled` (`state/settled_guard.rs`).
//!
//! Capped at [`SKIP_LIST_CAP`] named items with a count past it, so a million
//! clashes cost a counter each, ❌ never a list.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use cmdr_fs::ignore_poison::IgnorePoison;

use super::types::{SKIP_LIST_CAP, SkipCause, SkippedItem, SkippedItems};

/// The collector one operation records its skips into.
// DEFAULT-OK: the zero value is a list that has met no skip, which is every
// operation's start.
#[derive(Debug, Default)]
pub(crate) struct SkipList {
    named: Mutex<Vec<SkippedItem>>,
    total: AtomicU64,
}

impl SkipList {
    /// Records that the operation left `path` out, for `reason`. Named while
    /// under the cap, counted always.
    pub(crate) fn record(&self, path: String, reason: SkipCause) {
        self.push(SkippedItem {
            path,
            reason,
            whole_folder: false,
            files_inside: None,
        });
    }

    /// [`Self::record`] for a folder left out with everything in it: `files` of them, where counted.
    pub(crate) fn record_folder(&self, path: String, reason: SkipCause, files: Option<u64>) {
        self.push(SkippedItem {
            path,
            reason,
            whole_folder: true,
            files_inside: files,
        });
    }

    fn push(&self, item: SkippedItem) {
        let mut named = self.named.lock_ignore_poison();
        self.total.fetch_add(1, Ordering::Relaxed);
        if named.len() < SKIP_LIST_CAP {
            named.push(item);
        }
    }

    /// Takes back [`Self::record`] for `path`, which the operation went on to carry out after all.
    pub(crate) fn forget(&self, path: &str) {
        let mut named = self.named.lock_ignore_poison();
        if let Some(at) = named.iter().position(|item| item.path == path) {
            named.remove(at);
        }
        // Every writer holds the lock above.
        let total = self.total.load(Ordering::Relaxed);
        self.total.store(total.saturating_sub(1), Ordering::Relaxed);
    }

    /// What it has recorded so far.
    pub(crate) fn snapshot(&self) -> SkippedItems {
        let named = self.named.lock_ignore_poison();
        SkippedItems {
            items: named.clone(),
            total: self.total.load(Ordering::Relaxed),
            ..SkippedItems::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_names_up_to_its_cap_and_counts_every_skip() {
        let list = SkipList::default();
        for index in 0..SKIP_LIST_CAP + 5 {
            list.record(format!("/src/f{index}"), SkipCause::Protected);
        }
        let skipped = list.snapshot();
        assert_eq!(skipped.items.len(), SKIP_LIST_CAP);
        assert_eq!(skipped.total, (SKIP_LIST_CAP + 5) as u64);
        assert_eq!(skipped.items[0].path, "/src/f0", "kept in the order skipped");
    }

    #[test]
    fn a_list_that_met_no_skip_says_zero_not_nothing() {
        let skipped = SkipList::default().snapshot();
        assert_eq!(skipped, SkippedItems::default());
        assert_eq!(skipped.total, 0);
    }
}
