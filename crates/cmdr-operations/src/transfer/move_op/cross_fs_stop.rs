//! How a staged move ends when it stops before its originals go: which event says so, and what
//! its history keeps. A child of `cross_fs.rs`, which calls it from Phases 2 and 3.
//!
//! Everything is journaled and counted while it sits in the staging folder, so a stop before the
//! rename into place leaves rows and counts for items that never arrived. ❌ Never end one of
//! these by hand: the history then says "366 of 2,401 items moved" over a move that threw all 366
//! away, and offers to undo it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_operation_log::types::NotRollbackableReason;

use super::super::super::named_destination::Landings;
use super::super::source_sweep::LandedOriginal;
use crate::cancellable::remove_staging_tree_in_background;
use crate::event_sinks::OperationEventSink;
use crate::journal;
use crate::ledger::CopyTransaction;
use crate::scan_cache::ScanResult;
use crate::scan_source_tracker::count_left_behind;
use crate::state::{OperationIntent, WriteOperationState};
use crate::transfer_sides::transfer_stop_event;
use crate::types::{
    CancelRollback, CancelRollbackOutcome, WriteCancelledEvent, WriteOperationError, WriteOperationPhase,
    WriteOperationType,
};
use crate::validation::path_exists_or_is_symlink;

/// Removes the whole staging tree, on a thread of its own since a network mount may block.
///
/// ❗ Everything `transaction` recorded is in that tree, so it's committed: its `Drop` would delete
/// the same files at the same time, and on a NAS macOS mounted the two met in one folder ("Resource
/// busy"), which left an empty `.cmdr-staging-…` standing in the person's folder.
pub(super) fn discard_staging_tree(transaction: CopyTransaction, staging_dir: PathBuf) {
    transaction.commit();
    remove_staging_tree_in_background(staging_dir);
}

/// How far a staged move got when it stopped.
pub(super) enum Reached<'a> {
    /// Still copying into the staging folder: nothing is at the destination.
    Staging {
        /// The originals staged so far.
        staged: &'a [LandedOriginal],
    },
    /// Moving the staged tree into place.
    Landing(Unlanded),
}

/// Phase 3 where it stopped, for [`StagedMove::unlanded`].
pub(super) struct StoppedLanding<'a> {
    /// How many sources it had taken up; it stopped at the last of them.
    pub(super) taken_up: usize,
    /// Every original Phase 2 staged.
    pub(super) staged: &'a [LandedOriginal],
    /// Staged folders that merge into one at the destination.
    pub(super) merged: &'a HashSet<PathBuf>,
    /// Staged path to landed path, for what a merge or a clash put in place.
    pub(super) landings: &'a HashMap<PathBuf, PathBuf>,
    /// Originals left out along the way.
    pub(super) skipped: HashSet<PathBuf>,
}

/// The items that aren't at the destination: whole sources, and single files of a folder that
/// stopped halfway through its merge.
pub(super) struct Unlanded {
    paths: HashSet<PathBuf>,
    /// Those of `paths` whose rows have to be in the history: staged, and not skipped since
    /// (`leave_staged_source` answered for those).
    recorded: HashSet<PathBuf>,
}

/// A staged move, as its Phases 2 and 3 hold it when they stop.
pub(super) struct StagedMove<'a> {
    pub(super) events: &'a dyn OperationEventSink,
    pub(super) operation_id: &'a str,
    pub(super) state: &'a Arc<WriteOperationState>,
    pub(super) sources: &'a [PathBuf],
    pub(super) scan: &'a ScanResult,
    pub(super) staged_at: &'a Landings,
    pub(super) destination: &'a Path,
}

impl StagedMove<'_> {
    /// What isn't at the destination when Phase 3 stopped: what it skipped, every source after the
    /// one it stopped at, and that one, unless it's a folder that was merging: then its files that
    /// hadn't got there. No undo is left for such a folder, as for a finished merge.
    pub(super) fn unlanded(&self, stopped: StoppedLanding<'_>) -> Unlanded {
        let StoppedLanding {
            taken_up,
            staged,
            merged,
            landings,
            skipped,
        } = stopped;
        let (at, after) = self.sources[taken_up.saturating_sub(1)..].split_at(1);
        let mut still_staged: Vec<PathBuf> = after.to_vec();
        for source in at {
            let Some(root) = self.staged_at.root_of(source) else {
                continue;
            };
            if landings
                .keys()
                .any(|landed| merged.contains(root) && landed.starts_with(root))
            {
                journal::note_not_rollbackable(self.state.scope(), NotRollbackableReason::DirectoryMerge);
                let landed = |rel: &Path| {
                    // allowed-std-join: the local move's native paths
                    let staged = root.join(rel);
                    staged.ancestors().any(|above| landings.contains_key(above))
                };
                let files = staged.iter().map(|original| &original.path);
                still_staged.extend(
                    files
                        .filter(|file| file.strip_prefix(source).is_ok_and(|rel| !landed(rel)))
                        .cloned(),
                );
            } else if path_exists_or_is_symlink(root) {
                still_staged.push(source.clone());
            }
        }
        let recorded = holding_a_staged_file(staged);
        let recorded = still_staged
            .iter()
            .filter(|path| recorded.contains(path.as_path()) && !skipped.contains(*path));
        Unlanded {
            recorded: recorded.cloned().collect(),
            paths: skipped.into_iter().chain(still_staged).collect(),
        }
    }

    /// Ends the move on `error`, with every original in place, and answers what to hand back: the
    /// rows of what never arrived come out of the history, and its count is of what did. Call it
    /// while the staged tree still stands.
    ///
    /// A cancel is a cancel, ❌ never a `write-error`: the person asked for it.
    pub(super) fn end(&self, error: WriteOperationError, reached: &Reached<'_>) -> WriteOperationError {
        if !self.take_rows_back(reached) {
            // They may still be there, naming what never arrived.
            journal::note_not_rollbackable(self.state.scope(), NotRollbackableReason::StagedConflictResolved);
        }
        let landed_files = match reached {
            Reached::Staging { .. } => 0,
            Reached::Landing(unlanded) => {
                let stayed = count_left_behind(&self.scan.files, self.sources, &unlanded.paths).files;
                self.scan.file_count.saturating_sub(stayed)
            }
        };

        let event = transfer_stop_event(self.operation_id, WriteOperationType::Move, self.state, error, None);
        let error = event.error.clone();
        if matches!(error, WriteOperationError::Cancelled { .. }) {
            self.events.emit_cancelled(WriteCancelledEvent {
                operation_id: self.operation_id.to_string(),
                operation_type: WriteOperationType::Move,
                files_processed: landed_files,
                rollback: self.account(reached),
            });
        } else {
            self.events.emit_error(event);
        }
        // After the event, which says how far the copy got: the history's header reads what moved.
        self.state.scope().status().update(
            self.operation_id,
            WriteOperationPhase::Copying,
            None,
            landed_files,
            self.scan.file_count,
            0,
            self.scan.total_bytes,
        );
        error
    }

    /// Where the person's files are. With nothing at the destination, a Rollback got all it asked
    /// for and a Cancel has nothing to tell; otherwise what landed is in both places.
    fn account(&self, reached: &Reached<'_>) -> CancelRollback {
        let mut account = CancelRollback::none();
        let landed_any = match reached {
            Reached::Staging { .. } => false,
            Reached::Landing(unlanded) => self.sources.iter().any(|source| !unlanded.paths.contains(source)),
        };
        if landed_any {
            return account.with_originals_still_in_place(u32::try_from(self.sources.len()).unwrap_or(u32::MAX));
        }
        if self.state.intent().load() == OperationIntent::RollingBack {
            account.outcome = CancelRollbackOutcome::RolledBack;
        }
        account
    }

    /// Whether the history holds no row of anything that never arrived.
    fn take_rows_back(&self, reached: &Reached<'_>) -> bool {
        let unlanded: Vec<journal::Unlanded<'_>> = match reached {
            // Every row there is, so by the folders the items were picked in.
            Reached::Staging { staged } => {
                let recorded = holding_a_staged_file(staged);
                let folders: HashSet<&Path> = self.sources.iter().filter_map(|source| source.parent()).collect();
                let folder = |source| journal::Unlanded {
                    source,
                    staged_rows: recorded.contains(source),
                };
                folders.into_iter().map(folder).collect()
            }
            Reached::Landing(unlanded) => {
                let items = unlanded.paths.iter().map(|path| journal::Unlanded {
                    source: path,
                    staged_rows: unlanded.recorded.contains(path),
                });
                items.collect()
            }
        };
        journal::retract_sources(self.state.scope(), &unlanded, self.destination)
    }
}

/// Every original in `staged`, and every folder above one: the paths with rows at or below them.
/// Read off the ledger, ❌ never off the staging folder: a stop is answered at once, and a stat
/// per item on a slow share isn't.
fn holding_a_staged_file(staged: &[LandedOriginal]) -> HashSet<&Path> {
    let mut holding = HashSet::with_capacity(staged.len());
    for original in staged {
        for path in original.path.ancestors() {
            if !holding.insert(path) {
                break;
            }
        }
    }
    holding
}
