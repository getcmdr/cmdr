//! How a staged move ends when it stops before its originals go: which event says so, and what
//! its history keeps, also of one source it leaves out ([`leave_staged_source`]). A child of
//! `cross_fs.rs`, which calls it from Phases 2 and 3.
//!
//! Everything is journaled and counted while it sits in the staging folder, so a stop before the
//! rename into place leaves rows and counts for items that never arrived. ❌ Never end one of
//! these by hand: the history then says "366 of 2,401 items moved" over a move that threw all 366
//! away, and offers to undo it.

use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::dir_read::remove_empty_dir;
use cmdr_fs::disk as fs;
use cmdr_fs::log_private::LogPrivate;
use cmdr_operation_log::types::NotRollbackableReason;

use super::super::super::named_destination::Landings;
use super::super::super::recovered_name::take_kept_originals;
use super::super::remove_staged_copy;
use super::super::source_sweep::LandedOriginal;
use crate::cancellable::remove_staging_tree_in_background;
use crate::conflict::note_clash_skip;
use crate::endings::{ItemEnding, NotLanded, Stayed};
use crate::event_sinks::OperationEventSink;
use crate::in_flight_temps::{self, TrackedRecord};
use crate::journal;
use crate::ledger::CopyTransaction;
use crate::scan_cache::ScanResult;
use crate::scan_source_tracker::count_left_behind;
use crate::state::{OperationIntent, WriteOperationState};
use crate::transfer_sides::transfer_stop_event;
use crate::types::{
    CancelRollback, CancelRollbackOutcome, OriginalsStillInPlace, WriteCancelledEvent, WriteOperationError,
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

/// Phase 3 leaves `source` where it is: its staged copy goes (Phase 4 then keeps the original,
/// which the caller arranges), and the rows phase 2 wrote for it come back out of the journal.
///
/// They name a destination that now holds a file this move chose to keep, and reversing them
/// would carry THAT file to the source. An op that must stay rollbackable
/// (`requires_rollbackable`) takes them back and stays eligible; any other voids the undo
/// (`StagedConflictResolved`), as does one whose log can't confirm the rows are gone.
pub(super) fn leave_staged_source(state: &WriteOperationState, source: &Path, staged_path: &Path, final_path: &Path) {
    // Whether phase 2 wrote a file for it: only then must the journal hold rows to take back.
    let staged_rows = holds_a_staged_file(staged_path);
    remove_staged_copy(staged_path);
    let unlanded = [journal::Unlanded { source, staged_rows }];
    if state.requires_rollbackable() && journal::retract_sources(state.scope(), &unlanded, final_path) {
        return;
    }
    journal::note_not_rollbackable(state.scope(), NotRollbackableReason::StagedConflictResolved);
}

/// [`leave_staged_source`] for a source that failed to land, in a move that goes on: nothing at its
/// place changed, so with its rows gone the rest can still be undone.
pub(super) fn leave_failed_source(state: &WriteOperationState, source: &Path, staged_path: &Path, destination: &Path) {
    let staged_rows = holds_a_staged_file(staged_path);
    remove_staged_copy(staged_path);
    take_back_rows(state, journal::Unlanded { source, staged_rows }, destination);
}

/// [`leave_staged_source`] for a `._name` whose staged copy gave way to the tags of `name`
/// (`merge_sidecars::take_overtaken`). ❌ Nothing staged goes: what's at its name is `name`'s now.
pub(super) fn leave_overtaken_original(state: &WriteOperationState, original: &LandedOriginal, destination: &Path) {
    note_clash_skip(state, &original.path, &original.staged);
    let unlanded = journal::Unlanded {
        source: &original.path,
        staged_rows: true,
    };
    take_back_rows(state, unlanded, destination);
}

fn take_back_rows(state: &WriteOperationState, unlanded: journal::Unlanded<'_>, destination: &Path) {
    if !journal::retract_sources(state.scope(), &[unlanded], destination) {
        journal::note_not_rollbackable(state.scope(), NotRollbackableReason::StagedConflictResolved);
    }
}

/// Takes back the rows of an item that failed to land in a folder that merged. Best effort: no undo is
/// left for a merge either way.
pub(super) fn take_back_rows_of_failed(state: &WriteOperationState, original: &Path, destination: &Path) {
    let unlanded = [journal::Unlanded {
        source: original,
        staged_rows: false,
    }];
    // allowed-discarded-outcome: the merge voided the undo already.
    let _ = journal::retract_sources(state.scope(), &unlanded, destination);
}

/// The staging folder of a move, as its end finds it.
pub(super) struct StagingFolder<'a> {
    pub(super) dir: &'a Path,
    /// The folders the move made in it to stage below, deepest first: what stands in for the destination
    /// (`Landings::apart`), and what stands in for a folder there (`Landings::folders_between`).
    pub(super) inner_folders: &'a [PathBuf],
    pub(super) record: TrackedRecord,
}

/// Takes the staging folder away once Phase 3 has emptied it, on every way out from there: a stray
/// `.cmdr-staging-<op>` would stay in the person's folder for good.
///
/// ❌ Never more than `remove_empty_dir`, which refuses a folder with something in it, a `._` file of a
/// FAT drive too: a surprise keeps its contents, and then the record too, so the sweep meets it at the
/// next launch or the drive's return rather than nothing ever looking at it again.
pub(super) fn retire_staging_folder(
    state: &WriteOperationState,
    operation_id: &OperationId,
    staging: StagingFolder<'_>,
) {
    // These go first, or the staging folder isn't empty.
    for folder in staging.inner_folders {
        drop(remove_empty_dir(folder));
    }
    match remove_empty_dir(staging.dir) {
        Ok(()) => in_flight_temps::retire(state, &staging.record),
        Err(e) => {
            log::warn!(
                "move_with_staging: op={operation_id} left {} in place: {e}",
                LogPrivate::dir_path(staging.dir)
            );
            in_flight_temps::keep_for_arrival(state, staging.record);
        }
    }
}

/// Whether `path` is a staged file or link, or a folder with one somewhere below it.
fn holds_a_staged_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_dir() {
        return true;
    }
    cmdr_fs::dir_read::read_dir(path)
        .map(|entries| entries.flatten().any(|entry| holds_a_staged_file(&entry.path())))
        .unwrap_or(true)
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
    pub(super) skipped: HashMap<PathBuf, NotLanded>,
}

/// The items that aren't at the destination: whole sources, and single files of a folder that
/// stopped halfway through its merge.
pub(super) struct Unlanded {
    paths: HashMap<PathBuf, NotLanded>,
    /// Those of `paths` whose rows have to be in the history: staged, and not skipped since
    /// (`leave_staged_source` answered for those).
    recorded: HashSet<PathBuf>,
}

impl Unlanded {
    /// Whether `original` is one of them, or in one.
    pub(super) fn holds(&self, original: &Path) -> bool {
        original.ancestors().any(|above| self.paths.contains_key(above))
    }
}

/// A staged move, as its Phases 2 and 3 hold it when they stop.
pub(super) struct StagedMove<'a> {
    pub(super) events: &'a dyn OperationEventSink,
    pub(super) operation_id: &'a OperationId,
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
            .filter(|path| recorded.contains(path.as_path()) && !skipped.contains_key(*path));
        Unlanded {
            recorded: recorded.cloned().collect(),
            // The stop kept these, which no count tells apart from a skip: only how many landed is said.
            paths: (still_staged.into_iter().map(|path| (path, NotLanded::ALREADY_THERE)))
                .chain(skipped)
                .collect(),
        }
    }

    /// Ends the move on `error`, with every original in place, and answers what to hand back: the
    /// rows of what never arrived come out of the history, and it says that nothing moved. Call it
    /// while the staged tree still stands.
    ///
    /// A cancel is a cancel, ❌ never a `write-error`: the person asked for it.
    pub(super) fn end(&self, error: WriteOperationError, reached: &Reached<'_>) -> WriteOperationError {
        if !self.take_rows_back(reached) {
            // They may still be there, naming what never arrived.
            journal::note_not_rollbackable(self.state.scope(), NotRollbackableReason::StagedConflictResolved);
        }
        match reached {
            Reached::Staging { .. } => {}
            Reached::Landing(unlanded) => {
                let stayed = count_left_behind(&self.scan.files, self.sources, &unlanded.paths);
                let landed = self.scan.file_count.saturating_sub(stayed.files);
                let bytes = self.scan.total_bytes.saturating_sub(stayed.bytes());
                let stayed = Stayed::Original;
                self.state.settle(ItemEnding::Landed { bytes, stayed }, landed);
            }
        }

        // A cancel says where an original it set aside had to stay. ❗ Taken before the event is made:
        // that wraps what's left around the error, and the cancel would end as a failure.
        let kept = if matches!(error, WriteOperationError::Cancelled { .. }) {
            take_kept_originals(self.state)
        } else {
            Vec::new()
        };
        let event = transfer_stop_event(self.operation_id, WriteOperationType::Move, self.state, error, None);
        let error = event.error.clone();
        if matches!(error, WriteOperationError::Cancelled { .. }) {
            let account = self.account(reached);
            if account.outcome == CancelRollbackOutcome::RolledBack {
                // The rows of what was staged came out above, so there's no item to name.
                journal::record_own_rollback(self.state.scope(), account.outcome, Vec::new());
            }
            self.events.emit_cancelled(WriteCancelledEvent {
                operation_id: self.operation_id.to_string(),
                operation_type: WriteOperationType::Move,
                not_transferred: self.state.carry_on.not_transferred(),
                files_processed: self.state.endings.moved(),
                rollback: account.with_recovered(kept),
            });
        } else {
            self.events.emit_error(event);
        }
        error
    }

    /// Where the person's files are. With nothing at the destination, a Rollback got all it asked
    /// for and a Cancel has nothing to tell; otherwise what landed is in both places.
    fn account(&self, reached: &Reached<'_>) -> CancelRollback {
        let mut account = CancelRollback::none();
        let landed_any = match reached {
            Reached::Staging { .. } => false,
            Reached::Landing(unlanded) => self.sources.iter().any(|source| !unlanded.paths.contains_key(source)),
        };
        if landed_any {
            return account.with_originals_still_in_place(OriginalsStillInPlace::counted(
                self.sources.len(),
                self.state.endings.moved(),
                self.state.endings.files_still_in_place(),
            ));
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
                let items = unlanded.paths.keys().map(|path| journal::Unlanded {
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
