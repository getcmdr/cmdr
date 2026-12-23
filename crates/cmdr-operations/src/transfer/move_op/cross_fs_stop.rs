//! How a staged move ends when it stops before its originals go: which event says so, and what
//! its history keeps. A child of `cross_fs.rs`, which calls it from Phases 2 and 3.
//!
//! Everything is journaled and counted while it sits in the staging folder, so a stop before the
//! rename into place leaves rows and counts for items that never arrived. ❌ Never end one of
//! these by hand: the history then says "366 of 2,401 items moved" over a move that threw all 366
//! away, and offers to undo it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_operation_log::types::NotRollbackableReason;

use super::super::super::named_destination::Landings;
use super::holds_a_staged_file;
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

/// The most sources a stop takes out of the history one by one, each a pass over all its rows. A
/// stop is answered at once, so past this the rows stay and the undo is ruled out instead.
const MAX_SINGLE_RETRACTIONS: usize = 200;

/// How far a staged move got when it stopped.
pub(super) enum Reached<'a> {
    /// Still copying into the staging folder: nothing is at the destination.
    Staging,
    /// Moving the staged tree into place: none of these sources got there, and every other did, or
    /// began to.
    Landing { unlanded: &'a HashSet<PathBuf> },
}

/// A staged move, as its Phases 2 and 3 hold it when they stop.
pub(super) struct StagedMove<'a> {
    pub(super) events: &'a dyn OperationEventSink,
    pub(super) operation_id: &'a str,
    pub(super) state: &'a Arc<WriteOperationState>,
    pub(super) sources: &'a [PathBuf],
    pub(super) scan: &'a ScanResult,
    pub(super) staging_dir: &'a Path,
    pub(super) staged_at: &'a Landings,
    pub(super) destination: &'a Path,
}

impl StagedMove<'_> {
    /// The sources of which nothing is at the destination, when Phase 3 had taken up `taken_up` of
    /// them: the `skipped` ones, every one after those, and the one it stopped at, unless that's a
    /// folder with some of its children `merged` there already.
    pub(super) fn unlanded(
        &self,
        taken_up: usize,
        merged: &HashSet<PathBuf>,
        mut skipped: HashSet<PathBuf>,
    ) -> HashSet<PathBuf> {
        let (at, after) = self.sources[taken_up.saturating_sub(1)..].split_at(1);
        let still_staged = |source: &&PathBuf| {
            let staged = self.staged_at.root_of(source);
            staged.is_some_and(|at| !merged.contains(at) && path_exists_or_is_symlink(at))
        };
        skipped.extend(at.iter().filter(still_staged).chain(after).cloned());
        skipped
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
            Reached::Staging => 0,
            Reached::Landing { unlanded } => {
                let stayed = count_left_behind(&self.scan.files, self.sources, unlanded).files;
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
            Reached::Staging => false,
            Reached::Landing { unlanded } => self.sources.iter().any(|source| !unlanded.contains(source)),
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
        let take =
            |item: &Path, staged: bool| journal::retract_source(self.state.scope(), item, self.destination, staged);
        match reached {
            // Every row there is, so by the folders the items were picked in, ❌ never one by one.
            Reached::Staging => {
                let staged = holds_a_staged_file(self.staging_dir);
                let folders: HashSet<&Path> = self.sources.iter().filter_map(|source| source.parent()).collect();
                folders.into_iter().all(|folder| take(folder, staged))
            }
            Reached::Landing { unlanded } => {
                unlanded.len() <= MAX_SINGLE_RETRACTIONS
                    && (unlanded.iter())
                        .all(|source| take(source, self.staged_at.root_of(source).is_some_and(holds_a_staged_file)))
            }
        }
    }
}
