//! A live search folded into one answer, for a caller that can't listen.
//!
//! The dialog subscribes to `search-progress` and watches an answer assemble
//! itself. An MCP tool call is one request and one reply: there is no channel to
//! push a batch down, and nothing on the other end that could render it if there
//! were. So the same run, the same walk, and the same events go through
//! [`CollectingSink`], which folds them into a [`LiveAnswer`] the caller takes
//! when it's ready.
//!
//! **The fold is what streaming becomes over a one-shot transport.** Two things
//! survive the flattening and both matter:
//!
//! - **The rows are whatever had arrived**, not "nothing until it's all done".
//!   A caller that waits 20 seconds on a 4-minute walk gets 20 seconds of
//!   results with the walk's own progress attached, rather than an empty list.
//! - **The walk carries on** ([`AnswerEnding::StillWalking`]). Handing back an
//!   answer is not a cancel, exactly as superseding a dialog run isn't (Decision
//!   11): what the walk finds is kept for a while (`search/ground.rs`), and the
//!   same search run again picks up from where this one left off. Only the app
//!   quitting stops it.
//!
//! Memory is bounded by the query's own row cap: `ResultStream` emits at most
//! `limit` rows for the whole run, so a fold that outlives its reader can't grow
//! past one result page.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

use crate::ignore_poison::IgnorePoison;
use crate::search::types::SearchResultEntry;

use cmdr_search::run::{AnswerEnding, LiveAnswer, RunEnded, RunFailed, RunProgress, RunSink};

/// What the sink has heard so far.
#[derive(Default)]
struct Fold {
    entries: Vec<SearchResultEntry>,
    match_count: u32,
    dirs_found: u64,
    ending: Option<AnswerEnding>,
}

/// Collects a live run's events into one answer, and wakes whoever is waiting
/// the moment the run reaches a terminal state.
#[derive(Default)]
pub(crate) struct CollectingSink {
    fold: Mutex<Fold>,
    settled: Condvar,
}

impl CollectingSink {
    /// Take the answer, waiting up to `budget` for the run to settle.
    ///
    /// Returns as soon as the run reaches a terminal state, or the moment the
    /// budget runs out with the run still going. Either way the caller gets
    /// every row that had arrived.
    ///
    /// TAKES the rows, so call it once per run: a second call would report the
    /// ones that arrived since, not the answer.
    pub(crate) fn answer_within(&self, budget: Duration, target_volume_id: String) -> LiveAnswer {
        let fold = self.fold.lock_ignore_poison();
        let (mut fold, _) = self
            .settled
            .wait_timeout_while(fold, budget, |fold| fold.ending.is_none())
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        LiveAnswer {
            target_volume_id,
            entries: std::mem::take(&mut fold.entries),
            match_count: fold.match_count,
            dirs_found: fold.dirs_found,
            ending: fold.ending.clone().unwrap_or(AnswerEnding::StillWalking),
        }
    }

    /// Record a terminal state and wake the waiter.
    fn settle(&self, ending: AnswerEnding) {
        self.fold.lock_ignore_poison().ending = Some(ending);
        self.settled.notify_all();
    }
}

impl RunSink for CollectingSink {
    fn progress(&self, event: RunProgress) {
        let mut fold = self.fold.lock_ignore_poison();
        fold.entries.extend(event.entries);
        fold.match_count = event.match_count;
        fold.dirs_found = event.dirs_found;
    }

    fn complete(&self, event: RunEnded) {
        self.fold.lock_ignore_poison().match_count = event.match_count;
        self.settle(AnswerEnding::Settled(Box::new(event.coverage)));
    }

    fn cancelled(&self, event: RunEnded) {
        // Settled, not still-walking: a cancelled run has stopped, and its
        // coverage says `Cancelled` so the caller knows the list is short. For an
        // agent's run the only thing that cancels is the app quitting.
        self.fold.lock_ignore_poison().match_count = event.match_count;
        self.settle(AnswerEnding::Settled(Box::new(event.coverage)));
    }

    fn failed(&self, event: RunFailed) {
        self.settle(AnswerEnding::Failed {
            error: event.error,
            message: event.message,
        });
    }
}
