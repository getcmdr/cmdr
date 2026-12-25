//! What an operation left out, as its completion counts it: how many items per
//! typed reason (`WriteCompleteEvent::skip_reasons`), and which of the top-level
//! items landed nothing (`top_level_skipped`).
//!
//! `files_skipped` is one number, and a summary built on it alone called every
//! skip a file that "already existed", a link with nothing to copy included
//! (#2287, #2289). [`skip_list`](super::skip_list) names items for an agent; this
//! counts them for the person. A skip without a reason of its own (a clash that
//! resolved to Skip) is counted here by nobody: it's the remainder.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::SkipReason;

use super::types::{SkipReasonCount, TopLevelSkipped};

/// Items per typed reason, in the order each reason first came up.
// DEFAULT-OK: nothing counted yet, which is every operation's start.
#[derive(Debug, Clone, Default)]
pub(crate) struct ReasonCounts(Vec<SkipReasonCount>);

impl ReasonCounts {
    /// Counts `items` more left out for `reason`. Nothing for a skip that has none.
    pub(crate) fn add(&mut self, reason: Option<SkipReason>, items: usize) {
        let Some(reason) = reason.filter(|_| items > 0) else {
            return;
        };
        match self.0.iter_mut().find(|counted| counted.reason == reason) {
            Some(counted) => counted.count += items,
            None => self.0.push(SkipReasonCount { reason, count: items }),
        }
    }

    /// How many items `reason` counts so far.
    pub(crate) fn of(&self, reason: SkipReason) -> usize {
        self.0
            .iter()
            .find(|counted| counted.reason == reason)
            .map_or(0, |counted| counted.count)
    }

    pub(crate) fn into_counts(self) -> Vec<SkipReasonCount> {
        self.0
    }
}

/// The collector one operation counts its skips into, read once as it completes.
///
/// Taking empties it: a synchronize run hands one part's state to copy call after
/// copy call, and each completion says only what its own call left out.
// DEFAULT-OK: an operation that has skipped nothing yet.
#[derive(Debug, Default)]
pub(crate) struct SkipCounts {
    reasons: Mutex<ReasonCounts>,
    /// The top-level sources that landed nothing. A set, since a source may be
    /// spoken of twice.
    sources: Mutex<HashSet<AppPathBuf>>,
    /// Why a clash kept both sides though the answer was Overwrite, by source.
    kept_both: Mutex<HashMap<AppPathBuf, SkipReason>>,
}

impl SkipCounts {
    /// `items` left out for `reason`, where the engine knows one.
    pub(crate) fn note(&self, reason: Option<SkipReason>, items: usize) {
        self.reasons.lock_ignore_poison().add(reason, items);
    }

    /// An Overwrite by `source` kept both sides for `reason`: one item left out, whose driver only
    /// hears that it was skipped ([`Self::why_kept_both`]).
    pub(crate) fn note_kept_both(&self, source: &AppPath, reason: SkipReason) {
        self.note(Some(reason), 1);
        self.kept_both.lock_ignore_poison().insert(source.to_owned(), reason);
    }

    /// Why an Overwrite by `source` kept both sides, already counted. `None` when none did.
    pub(crate) fn why_kept_both(&self, source: &AppPath) -> Option<SkipReason> {
        self.kept_both.lock_ignore_poison().get(source).copied()
    }

    /// The top-level `source` landed nothing at all.
    pub(crate) fn note_source(&self, source: &AppPath) {
        self.sources.lock_ignore_poison().insert(source.to_owned());
    }

    /// The counts so far, for the completion event.
    pub(crate) fn take_reasons(&self) -> Vec<SkipReasonCount> {
        std::mem::take(&mut *self.reasons.lock_ignore_poison()).into_counts()
    }

    /// The top-level sources that landed nothing, split as the selection is: `folders` is every
    /// source that is one.
    pub(crate) fn take_top_level(&self, folders: &HashSet<AppPathBuf>) -> TopLevelSkipped {
        let sources = std::mem::take(&mut *self.sources.lock_ignore_poison());
        let folders = sources.iter().filter(|source| folders.contains(*source)).count();
        TopLevelSkipped {
            files: sources.len() - folders,
            folders,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_reason_counts_its_items_and_a_skip_without_one_counts_nowhere() {
        let counts = SkipCounts::default();
        counts.note(Some(SkipReason::NoContent), 1);
        counts.note(None, 5);
        counts.note(Some(SkipReason::NameRefused), 3);
        counts.note(Some(SkipReason::NoContent), 2);
        counts.note(Some(SkipReason::Drift), 0);
        let count = |reason, count| SkipReasonCount { reason, count };
        assert_eq!(
            counts.take_reasons(),
            [count(SkipReason::NoContent, 3), count(SkipReason::NameRefused, 3)]
        );
        assert!(counts.take_reasons().is_empty(), "read once");
    }
}
