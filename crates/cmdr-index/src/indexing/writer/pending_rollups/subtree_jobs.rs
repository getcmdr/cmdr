//! A subtree aggregate too big for one message, done a step at a time at the
//! writer's caught-up point (#1499).
//!
//! `ComputeSubtreeAggregates` recomputes a walked subtree in one go when it's
//! small. A whole-volume walk's frontier root can hold most of the drive (237,830
//! directories on a Windows `C:`), and in one message that held the writer for
//! 42 s while live changes and flushes waited. Past [`INLINE_DIRS`] the handler
//! queues a [`SubtreeJob`] instead, and the ledger settle runs it in bounded steps
//! inside its slice, giving the writer back to a waiting message between two:
//!
//! 1. **Listing**: the directory tree, breadth-first, [`STEP_DIRS`] parents a step.
//! 2. **Computing**: every listed directory, deepest first, [`STEP_DIRS`] a step,
//!    each from the committed rows (`aggregator/sliced.rs`).
//! 3. The root's parent, read fresh, joins the ancestor roll-up like an inline
//!    aggregate's does.
//!
//! **Why live work between steps can't skew it**: every value is recomputed from
//! committed rows, children before parents, so whatever lands between two steps is
//! either seen by a later step or lands as a delta on a row an earlier step
//! finished. A directory something MOVED after the listing is recomputed where the
//! listing saw it, so the job owes its fresh parent a roll-up: the move credited
//! the new parent with the stale row it had then. A deleted directory is skipped.
//!
//! **A step that doesn't commit is done again**: the settle runs the steps in its
//! transaction, so a failed commit rewinds every job to its checkpoint, including
//! the ones it finished. Listing writes nothing, so only computing rewinds.

use std::collections::{HashSet, VecDeque};

use crate::indexing::aggregator::sliced::{read_child_dirs, recompute_dirs};
use crate::indexing::store::IndexStoreError;

/// Directories one step lists or recomputes: about a tenth of the 42 s case's
/// rate on the slowest supported machine per 250 ms slice, so a step never runs
/// far past a slice.
pub(in crate::indexing::writer) const STEP_DIRS: usize = 1_000;

/// The most directories a `ComputeSubtreeAggregates` recomputes inline. Bigger
/// subtrees become a [`SubtreeJob`]. Small enough that an inline aggregate stays
/// near one slice on slow hardware, big enough that a navigation's verifier pass
/// (which a pane waits on through a flush) almost never defers.
pub(in crate::indexing::writer) const INLINE_DIRS: usize = 2_000;

/// Deeper than any real tree; the same bound the subtree CTE has.
const MAX_DEPTH: u32 = 4096;

/// One sliced subtree aggregate.
pub(super) struct SubtreeJob {
    root_id: i64,
    stage: Stage,
}

enum Stage {
    Listing {
        /// Directories whose children haven't been read yet, with their depth.
        frontier: VecDeque<(i64, u32)>,
        /// Every directory found so far, with its depth and the parent it was found under.
        found: Vec<(u32, i64, i64)>,
        /// Guards a corrupted `parent_id` cycle from listing forever.
        seen: HashSet<i64>,
    },
    Computing {
        /// `(id, the parent the listing found it under)`, deepest first.
        order: Vec<(i64, i64)>,
        next: usize,
        /// Where a failed commit rewinds `next` to.
        checkpoint: usize,
    },
}

/// What one [`SubtreeJob::step`] did.
#[derive(Debug, Default)]
pub(super) struct StepOutcome {
    /// Directories that owe an ancestor roll-up now: a moved directory's new parent,
    /// and the root's parent once the job is done.
    pub(super) owe: Vec<i64>,
    /// Whether a `dir_stats` row changed.
    pub(super) moved: bool,
    /// The job has nothing left to do.
    pub(super) finished: bool,
}

impl SubtreeJob {
    pub(super) fn new(root_id: i64) -> Self {
        let mut seen = HashSet::new();
        seen.insert(root_id);
        Self {
            root_id,
            stage: Stage::Listing {
                frontier: VecDeque::from([(root_id, 0)]),
                // The root's listed parent never counts as a move: its fresh parent
                // is owed a roll-up whatever it is.
                found: vec![(0, root_id, root_id)],
                seen,
            },
        }
    }

    pub(super) fn root_id(&self) -> i64 {
        self.root_id
    }

    /// Roughly how many directories this job still owes work, for the heartbeat.
    pub(super) fn dirs_left(&self) -> usize {
        match &self.stage {
            Stage::Listing { found, .. } => found.len(),
            Stage::Computing { order, next, .. } => order.len() - next,
        }
    }

    /// Remember where a failed commit should rewind to: called as a settle's
    /// transaction opens.
    pub(super) fn checkpoint(&mut self) {
        if let Stage::Computing { next, checkpoint, .. } = &mut self.stage {
            *checkpoint = *next;
        }
    }

    /// The settle's transaction didn't commit: what this job computed since the
    /// checkpoint never landed.
    pub(super) fn rewind(&mut self) {
        if let Stage::Computing { next, checkpoint, .. } = &mut self.stage {
            *next = *checkpoint;
        }
    }

    /// One bounded step. On an error nothing advances, so the step runs again.
    pub(super) fn step(&mut self, conn: &rusqlite::Connection) -> Result<StepOutcome, IndexStoreError> {
        match &mut self.stage {
            Stage::Listing { frontier, found, seen } => {
                let batch: Vec<(i64, u32)> = frontier.iter().take(STEP_DIRS).copied().collect();
                let parents: Vec<i64> = batch.iter().map(|&(id, _)| id).collect();
                let children = read_child_dirs(conn, &parents)?;
                frontier.drain(..batch.len());
                let depth_of: std::collections::HashMap<i64, u32> = batch.into_iter().collect();
                for (parent, child) in children {
                    let depth = depth_of.get(&parent).copied().unwrap_or(0) + 1;
                    if depth <= MAX_DEPTH && seen.insert(child) {
                        found.push((depth, child, parent));
                        frontier.push_back((child, depth));
                    }
                }
                if frontier.is_empty() {
                    let mut found = std::mem::take(found);
                    // Deepest first; ids break ties so the order is deterministic.
                    found.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                    let order = found.into_iter().map(|(_, id, parent)| (id, parent)).collect();
                    self.stage = Stage::Computing {
                        order,
                        next: 0,
                        checkpoint: 0,
                    };
                }
                Ok(StepOutcome::default())
            }
            Stage::Computing { order, next, .. } => {
                let end = (*next + STEP_DIRS).min(order.len());
                let slice = &order[*next..end];
                let ids: Vec<i64> = slice.iter().map(|&(id, _)| id).collect();
                let done = recompute_dirs(conn, &ids)?;
                let listed_parent: std::collections::HashMap<i64, i64> = slice.iter().copied().collect();
                let mut outcome = StepOutcome {
                    moved: done.rows_written > 0,
                    ..StepOutcome::default()
                };
                for (id, parent) in done.parents {
                    let is_root = id == self.root_id;
                    let moved_away = listed_parent.get(&id) != Some(&parent);
                    if parent != 0 && (is_root || moved_away) {
                        outcome.owe.push(parent);
                    }
                }
                *next = end;
                outcome.finished = *next == order.len();
                Ok(outcome)
            }
        }
    }
}
