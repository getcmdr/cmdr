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

use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::ignore_poison::RwLockIgnorePoison;
use cmdr_fs::name_fold::{composed, differ_only_in_form, has_other_forms};
use cmdr_fs::volume::UnicodeForms;

use crate::rt::time::Instant;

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
    /// It's there, and this node when its volume names them.
    Present { node: Option<ListedNode> },
    /// It's gone, so there's no node to compare.
    Gone,
}

/// Whether a row and an entry whose names differ only in form are one file, given what the
/// volume says about the two forms. `false` means "not proven", ❌ never "two files".
///
/// `FileEntry::node_id` is the server's own number for the file, so only a mounted share's rows
/// name one; ❌ never `inode`, which only a hard-linked file carries, and a share hides those.
/// It counts only where a lookup finds a file by either form: elsewhere two hard links share one
/// and are still two names.
pub(crate) fn proves_one_file(forms: UnicodeForms, row: Option<ListedNode>, incoming: Option<ListedNode>) -> bool {
    match forms {
        UnicodeForms::OneName => true,
        // 0 is what a server with no file numbers answers for every file.
        UnicodeForms::FoundByEither => row.is_some_and(|node| node != ListedNode::InFolder(0)) && row == incoming,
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
        let mut proven = None;
        for (index, entry) in entries.iter().enumerate() {
            if !differ_only_in_form(&entry.listed_name(), name) {
                continue;
            }
            found = true;
            let node = match incoming {
                Incoming::Present { node } => node,
                Incoming::Gone => None,
            };
            // Two rows of a server's look-alikes name one node, the one a lookup reaches: which
            // of them the change is about, only the folder says.
            if proves_one_file(forms, entry.node_id, node) && proven.replace(index).is_some() {
                return LookAlike::Unsure;
            }
        }
        match (proven, found) {
            (Some(index), _) => LookAlike::SameFile(index),
            (None, true) => LookAlike::Unsure,
            (None, false) => LookAlike::None,
        }
    }
}

/// How long a listing's first re-read waits, so the changes of one burst share it.
const GATHER: Duration = Duration::from_millis(100);

/// The longest rest between two re-reads.
const LONGEST_REST: Duration = Duration::from_secs(30);

/// Paces the re-reads that [`LookAlike::Unsure`] calls for: one at a time, waiting or reading, and
/// after each a rest four times as long as it took. Copying thousands of accented files over a slow
/// share can ask for one per file, and a folder read back to back, or twice at once, would take the
/// share from the copy. On the timers' clock, so a `start_paused` test sees the real rests.
#[derive(Debug, Default)]
pub(crate) struct RereadPace {
    stage: Stage,
    not_before: Option<Instant>,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Idle,
    /// One is on its way, and will read after every change until it starts.
    Waiting,
    /// One is reading. `again`: a change came meanwhile, which it may have missed.
    Reading { again: bool },
}

impl RereadPace {
    /// How long the re-read a change just called for waits, or `None` when the one under way
    /// answers for this change too: it hasn't started, or it runs again once it's done.
    pub(crate) fn claim(&mut self, now: Instant) -> Option<Duration> {
        match &mut self.stage {
            Stage::Idle => {
                self.stage = Stage::Waiting;
                Some(self.wait(now))
            }
            Stage::Waiting => None,
            Stage::Reading { again } => {
                *again = true;
                None
            }
        }
    }

    /// The waiting re-read is about to start: a change from here on needs another.
    pub(crate) fn start(&mut self) {
        self.stage = Stage::Reading { again: false };
    }

    /// The re-read that took `took` just ended. How long the next one waits, when a change came
    /// meanwhile.
    pub(crate) fn finish(&mut self, now: Instant, took: Duration) -> Option<Duration> {
        self.not_before = Some(now + (took * 4).min(LONGEST_REST));
        let again = self.stage == Stage::Reading { again: true };
        self.stage = if again { Stage::Waiting } else { Stage::Idle };
        again.then(|| self.wait(now))
    }

    fn wait(&self, now: Instant) -> Duration {
        let rest = (self.not_before).map_or(Duration::ZERO, |at| at.saturating_duration_since(now));
        rest.max(GATHER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rereads_take_at_most_a_fifth_of_the_time_and_one_runs() {
        let mut pace = RereadPace::default();
        let start = crate::rt::time::now();
        assert_eq!(pace.claim(start), Some(GATHER));
        assert_eq!(pace.claim(start), None, "the waiting one covers it");
        pace.start();
        assert_eq!(pace.claim(start), None, "a change during the read waits for its end");
        assert_eq!(
            pace.finish(start, Duration::from_secs(2)),
            Some(Duration::from_secs(8)),
            "and gets a read of its own after the rest"
        );
        assert_eq!(pace.claim(start), None, "which later changes share");
        pace.start();
        assert_eq!(
            pace.finish(start, Duration::from_secs(600)),
            None,
            "nothing came meanwhile"
        );
        assert_eq!(pace.claim(start), Some(LONGEST_REST));
        pace.start();
        assert_eq!(pace.finish(start, Duration::from_secs(2)), None);
        assert_eq!(
            pace.claim(start + Duration::from_secs(1)),
            Some(Duration::from_secs(7)),
            "the rest counts from the read's end"
        );
    }

    #[test]
    fn a_node_proves_one_file_only_where_lookups_find_either_form() {
        use UnicodeForms::{CantTell, FoundByEither, OneName, TwoNames};
        let proves = |forms, row: Option<u64>, incoming: Option<u64>| {
            proves_one_file(forms, row.map(ListedNode::InFolder), incoming.map(ListedNode::InFolder))
        };
        assert!(proves(OneName, Some(1), Some(2)), "APFS can't hold both");
        assert!(proves(FoundByEither, Some(1), Some(1)));
        for (row, incoming) in [(Some(1), Some(2)), (None, None), (None, Some(1)), (Some(0), Some(0))] {
            assert!(!proves(FoundByEither, row, incoming), "{row:?} {incoming:?}");
        }
        assert!(!proves(TwoNames, Some(1), Some(1)));
        assert!(!proves(CantTell, Some(1), Some(1)));
    }
}
