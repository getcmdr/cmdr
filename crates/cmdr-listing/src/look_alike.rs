//! Which row a change is about when it spells the name in another Unicode form.
//!
//! macOS lists a mounted share's names decomposed while a copy onto it reports them composed, so
//! one file arrives under two spellings, and a listing that matched rows by exact spelling alone
//! showed it twice (#2229). A byte-exact server holds both spellings as two files. So an exact
//! match always wins, and past it a row is taken for the change's own only on proof
//! ([`proves_one_file`]); without proof nothing is merged or added, and the folder is read again
//! (`reread.rs`). `DETAILS.md` § "One name in two Unicode forms".
//!
//! Pure data, a leaf: `cached_listing.rs` holds the index and `mutate.rs` acts on the answer.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::sync::RwLock;
use std::time::Duration;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;
use cmdr_fs::name_fold::{composed, differ_only_in_form, has_other_forms};
use cmdr_fs::volume::UnicodeForms;

use crate::rt::Instant;

/// The row a change is about, once no row has its exact spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LookAlike {
    /// No row: the change is about a file the listing doesn't hold.
    None,
    /// The row at this entry index, spelled another way.
    SameFile(usize),
    /// A row looks the same and nothing says whether it's the same file.
    Unsure,
}

/// What a change knows about its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Incoming {
    /// It's there, with this inode when the volume has them.
    Present { inode: Option<u64> },
    /// It's gone, so there's no inode to compare.
    Gone,
}

/// Whether a row and an entry whose names differ only in form are one file, given what the
/// volume says about the two forms. `false` means "not proven", ❌ never "two files".
///
/// An inode counts only where a lookup finds a file by either form: elsewhere two hard links
/// share one and are still two names.
pub(crate) fn proves_one_file(forms: UnicodeForms, row: Option<u64>, incoming: Option<u64>) -> bool {
    match forms {
        UnicodeForms::OneName => true,
        UnicodeForms::FoundByEither => row.is_some_and(|inode| inode != 0) && row == incoming,
        UnicodeForms::TwoNames | UnicodeForms::CantTell => false,
    }
}

/// Hashes of the composed names in a listing, for the names that have another form: what
/// answers "nothing here looks like this" without walking 100,000 rows.
///
/// Built on the first question, which only an unheld non-ASCII name asks, then kept up by
/// [`Self::admit`]. ❗ A row that goes leaves its hash behind: a stale one costs a walk that
/// finds nothing, where a missing one would let a duplicate row in.
#[derive(Default)]
pub(crate) struct FormIndex {
    composed: RwLock<Option<HashSet<u64>>>,
    hasher: RandomState,
}

impl FormIndex {
    /// Forgets everything, for a listing whose rows were replaced.
    pub(crate) fn invalidate(&self) {
        *self.composed.write_ignore_poison() = None;
    }

    /// Records a row the listing is about to hold.
    pub(crate) fn admit(&self, name: &str) {
        if has_other_forms(name)
            && let Some(composed) = self.composed.write_ignore_poison().as_mut()
        {
            composed.insert(self.key(name));
        }
    }

    fn key(&self, name: &str) -> u64 {
        self.hasher.hash_one(&*composed(name))
    }

    fn may_hold(&self, entries: &[FileEntry], name: &str) -> bool {
        let key = self.key(name);
        if let Some(composed) = self.composed.read_ignore_poison().as_ref() {
            return composed.contains(&key);
        }
        let built: HashSet<u64> = entries
            .iter()
            .filter_map(|entry| {
                let name = entry.listed_name();
                has_other_forms(&name).then(|| self.key(&name))
            })
            .collect();
        let held = built.contains(&key);
        *self.composed.write_ignore_poison() = Some(built);
        held
    }

    /// The row `name` is about, for a caller that found no row spelled exactly so.
    ///
    /// ⚠️ Same lock contract as `PathIndexCache::resolve`: the caller holds the listing cache
    /// lock covering `entries`.
    pub(crate) fn find(&self, entries: &[FileEntry], forms: UnicodeForms, name: &str, incoming: Incoming) -> LookAlike {
        if forms == UnicodeForms::TwoNames || !has_other_forms(name) || !self.may_hold(entries, name) {
            return LookAlike::None;
        }
        let mut found = false;
        for (index, entry) in entries.iter().enumerate() {
            if !differ_only_in_form(&entry.listed_name(), name) {
                continue;
            }
            found = true;
            let inode = match incoming {
                Incoming::Present { inode } => inode,
                Incoming::Gone => None,
            };
            if proves_one_file(forms, entry.inode, inode) {
                return LookAlike::SameFile(index);
            }
        }
        if found { LookAlike::Unsure } else { LookAlike::None }
    }
}

/// How long a listing's first re-read waits, so the changes of one burst share it.
const GATHER: Duration = Duration::from_millis(100);

/// The longest rest between two re-reads.
const LONGEST_REST: Duration = Duration::from_secs(30);

/// Paces the re-reads that [`LookAlike::Unsure`] calls for: one waiting at a time, and after
/// each a rest four times as long as it took. Copying thousands of accented files over a slow
/// share can ask for one per file, and a folder read back to back would take the share from
/// the copy.
#[derive(Debug, Default)]
pub(crate) struct RereadPace {
    waiting: bool,
    not_before: Option<Instant>,
}

impl RereadPace {
    /// How long the re-read a change just called for waits, or `None` when one is already
    /// waiting, which will read after this change too.
    pub(crate) fn claim(&mut self, now: Instant) -> Option<Duration> {
        if std::mem::replace(&mut self.waiting, true) {
            return None;
        }
        let rest = (self.not_before).map_or(Duration::ZERO, |at| at.saturating_duration_since(now));
        Some(rest.max(GATHER))
    }

    /// The waiting re-read is about to start: a change from here on needs another.
    pub(crate) fn start(&mut self) {
        self.waiting = false;
    }

    /// A re-read that took `took` just ended.
    pub(crate) fn rest(&mut self, now: Instant, took: Duration) {
        self.not_before = Some(now + (took * 4).min(LONGEST_REST));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rereads_take_at_most_a_fifth_of_the_time_and_one_waits() {
        let mut pace = RereadPace::default();
        let start = crate::rt::now();
        assert_eq!(pace.claim(start), Some(GATHER));
        assert_eq!(pace.claim(start), None, "the waiting one covers it");
        pace.start();
        assert_eq!(
            pace.claim(start),
            Some(GATHER),
            "a change during the read needs its own"
        );
        pace.start();
        pace.rest(start, Duration::from_secs(2));
        assert_eq!(pace.claim(start + Duration::from_secs(1)), Some(Duration::from_secs(7)));
        pace.start();
        pace.rest(start, Duration::from_secs(600));
        assert_eq!(pace.claim(start), Some(LONGEST_REST));
    }

    #[test]
    fn an_inode_proves_one_file_only_where_lookups_find_either_form() {
        use UnicodeForms::{CantTell, FoundByEither, OneName, TwoNames};
        assert!(proves_one_file(OneName, Some(1), Some(2)), "APFS can't hold both");
        assert!(proves_one_file(FoundByEither, Some(1), Some(1)));
        for (row, incoming) in [(Some(1), Some(2)), (None, None), (None, Some(1)), (Some(0), Some(0))] {
            assert!(!proves_one_file(FoundByEither, row, incoming), "{row:?} {incoming:?}");
        }
        assert!(!proves_one_file(TwoNames, Some(1), Some(1)));
        assert!(!proves_one_file(CantTell, Some(1), Some(1)));
    }
}
