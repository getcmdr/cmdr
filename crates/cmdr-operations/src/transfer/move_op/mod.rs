//! Local move: what both move engines share.
//!
//! A move takes one of two shapes, decided by whether every source sits on the
//! destination's filesystem (`dispatch::move_gathered`, off the start's one read of
//! each source): `same_fs` renames each item into place (no bytes travel),
//! `cross_fs` stages a full copy and only then deletes the originals. This module
//! owns what both need: `MoveTransaction` (the rename ledger a cancel reverses) and
//! `move_resolved_into_place` (landing an item on a conflict resolution). The recursive
//! dir-into-dir merge they also share is `local_merge.rs`.

use cmdr_fs::disk as fs;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::error_classification::{IoResultExt, classify_io_error};
use super::super::host::Announced;
use super::super::ledger::WrittenFile;
use super::super::node_id::NodeId;
use super::super::overwrite::{NotMade, rename_no_replace, safe_overwrite_dir};
use super::super::reversal::{LocalRetries, Recheck, ReversalTally, recheck_local, refusal_reason};
use super::super::state::{WindDown, WriteOperationState};
use super::super::types::WriteOperationError;
// The suites below `use super::*` for these.
#[cfg(test)]
use super::super::types::{SourceItemOutcome, WriteOperationType, WriteSourceItemDoneEvent};
use super::super::unanswered_rename::{asked_to_land, is_landing_in_doubt};
use super::super::validation::{is_real_directory, refuse_if_cant_tell};
use crate::conflict::Onto;
use cmdr_fs::log_private::LogPrivate;
use cmdr_operation_log::rollback::{ItemResult, ItemsInUse, WaitPhase};
use cmdr_operation_log::types::SkipReason;

mod both_places;
mod cross_fs;
mod dispatch;
mod local_merge;
mod merge_sidecars;
mod preflight;
mod read_as;
mod same_fs;
mod source_sweep;

#[cfg(test)]
pub(crate) use dispatch::move_files_with_progress_inner;
pub(crate) use dispatch::move_gathered;
use local_merge::{StagedTree, merge_move_directory};
pub(crate) use preflight::{MoveSource, gather as gather_move_sources};

// ============================================================================
// Move rollback tracking
// ============================================================================

/// One item this move renamed into place.
struct MovedItem {
    /// Where it was before the rename — where a reversal puts it back.
    original_source: PathBuf,
    /// Where it sits now, with the identity a reversal rechecks before touching
    /// it. A rename carries the node id across untouched, so a snapshot taken of
    /// the SOURCE just before the rename describes the landed item exactly.
    landed: WrittenFile,
}

/// One thing a move did that a reversal has to undo.
enum MoveStep {
    /// An item renamed into place.
    Renamed(MovedItem),
    /// A source directory a merge emptied and then removed.
    ///
    /// Recorded so a reversal can put it back: without it, every child that used
    /// to live here fails its rename with `ENOENT` against a parent that no
    /// longer exists, the move stays merged into the destination, and the person
    /// who clicked "put it back" is told it was undone.
    RemovedSourceDir(PathBuf),
}

/// Tracks what a same-FS move did, for rollback on cancellation.
///
/// A **stack**: [`MoveTransaction::pop`] takes the newest step off as it's
/// reversed, so the ledger claims exactly what this operation currently has
/// sitting at the destination.
///
/// **The order carries the merge's shape.** `merge_move_directory` records a
/// level's children first and the removal of the emptied directory last, and its
/// recursion unwinds deepest-first, so popping newest-first recreates the
/// OUTERMOST directory before the inner one, and both before anything has to
/// land inside them. Nothing else has to know about the nesting.
struct MoveTransaction {
    steps: Vec<MoveStep>,
}

impl MoveTransaction {
    fn new() -> Self {
        Self { steps: Vec::new() }
    }

    fn record(&mut self, source: PathBuf, landed: WrittenFile) {
        self.steps.push(MoveStep::Renamed(MovedItem {
            original_source: source,
            landed,
        }));
    }

    /// Note that a merge removed `dir` after emptying it. See
    /// [`MoveStep::RemovedSourceDir`].
    fn record_removed_source_dir(&mut self, dir: PathBuf) {
        self.steps.push(MoveStep::RemovedSourceDir(dir));
    }

    /// Take the newest step off the ledger, to reverse it.
    fn pop(&mut self) -> Option<MoveStep> {
        self.steps.pop()
    }

    /// How many items were renamed into place since the ledger held `steps` steps.
    fn renamed_since(&self, steps: usize) -> usize {
        let since = self.steps.iter().skip(steps);
        since.filter(|step| matches!(step, MoveStep::Renamed(_))).count()
    }

    /// Every item this move renamed into place, oldest first.
    fn renamed_items(&self) -> impl Iterator<Item = &MovedItem> {
        self.steps.iter().filter_map(|step| match step {
            MoveStep::Renamed(item) => Some(item),
            MoveStep::RemovedSourceDir(_) => None,
        })
    }

    /// The distinct directories whose entries this move changed, in first-seen
    /// order: every directory an item left, every directory one landed in, and
    /// the parent of every directory a merge removed. This is the whole
    /// durability job of a same-FS move.
    ///
    /// A `rename(2)` moves a directory ENTRY — it takes one out of the source
    /// directory and puts one into the destination directory, touching neither
    /// the file's data blocks nor its inode. So both sides need an `fsync`, and
    /// the moved file itself needs nothing: syncing it would buy a device-level
    /// barrier (`fcntl(F_FULLFSYNC)` on macOS) per file for a write that never
    /// happened. A merge's `remove_dir` is an entry change too, in the removed
    /// directory's PARENT, which no child's rename names. Measurements:
    /// `transfer/DETAILS.md` § Durability.
    fn touched_directories(&self) -> Vec<PathBuf> {
        let mut seen: HashSet<&Path> = HashSet::new();
        let mut dirs: Vec<PathBuf> = Vec::new();
        for step in &self.steps {
            let touched: [Option<&Path>; 2] = match step {
                MoveStep::Renamed(item) => [item.original_source.parent(), item.landed.path.parent()],
                MoveStep::RemovedSourceDir(dir) => [dir.parent(), None],
            };
            for parent in touched.into_iter().flatten() {
                if seen.insert(parent) {
                    dirs.push(parent.to_path_buf());
                }
            }
        }
        dirs
    }

    /// Reverses all recorded renames (dest → source) in reverse order, and
    /// reports what it left alone. Same-FS rename is instant, so this runs
    /// synchronously.
    ///
    /// Intentional: this reverses the moves THIS op made; it does NOT restore a
    /// destination that an Overwrite-with-rename replaced (no per-file backup is
    /// kept — see `overwrite::safe_overwrite_file` step 4). Keeping backups for the
    /// whole operation risks unexpectedly filling the user's drive on a large
    /// Overwrite. Revisit if users complain. See transfer/volume/DETAILS.md
    /// § "Overwrite isn't reversible".
    ///
    /// An item something else holds is tried again on the spot, then once more after the
    /// others, each time with both guards ([`restore_moved_item`]). A stop ends the waiting;
    /// the renames left are instant, so they still run.
    ///
    /// `tell` hears what it waits for meanwhile ([`LocalRetries::telling`]).
    fn rollback(
        &mut self,
        wind_down: &WindDown,
        tell: impl Fn(Option<ItemsInUse>) + Send + Sync,
    ) -> ReversalTally<PathBuf> {
        self.rollback_through(wind_down, tell, &rename_back)
    }

    /// [`Self::rollback`] with its rename as a seam: no portable test can make the OS call a
    /// file busy.
    fn rollback_through(
        &mut self,
        wind_down: &WindDown,
        tell: impl Fn(Option<ItemsInUse>) + Send + Sync,
        rename: &RenameBack<'_>,
    ) -> ReversalTally<PathBuf> {
        let mut tally = ReversalTally::default();
        let mut retries = LocalRetries::telling(wind_down, tell);
        let mut held = Vec::new();
        while let Some(step) = self.pop() {
            match step {
                MoveStep::Renamed(item) => {
                    let result = retries.run(WaitPhase::Files, &item.landed.path, || {
                        restore_moved_item(&item, rename)
                    });
                    if matches!(result, ItemResult::Skipped(SkipReason::InUse)) {
                        held.push(item);
                        retries.set_aside();
                    } else {
                        tally.record(result, item.landed.path);
                    }
                }
                MoveStep::RemovedSourceDir(dir) => recreate_removed_source_dir(&dir),
            }
        }
        retries.last_tries(
            held,
            |item| &item.landed.path,
            |item| restore_moved_item(item, rename),
            |result, item| tally.record(result, item.landed.path.clone()),
        );
        tally
    }
}

/// Put back a source directory a merge removed once it had emptied it, so the
/// children this reversal is about to rename back have somewhere to land.
///
/// **Deliberately not tallied.** It's plumbing for the entries under it, and
/// those carry the honest report on their own: a directory that can't be
/// recreated makes every child beneath it report `Skipped`, which is exactly the
/// partial rollback the user needs to hear about. Counting the parent as well
/// would say the same thing twice, and counting a successful recreation would
/// inflate "put back N items" with a folder the user never counted as an item.
///
/// `create_dir`, ❌ never `create_dir_all`: the stack recreates outermost-first,
/// so a missing parent means the ledger's order is wrong rather than that a
/// deeper path needs conjuring, and a silent `create_dir_all` would hide it.
fn recreate_removed_source_dir(dir: &Path) {
    match fs::create_dir(dir) {
        Ok(()) => {}
        // Somebody (or an earlier step) already put it back. The end state a
        // recreation wanted holds.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => log::warn!(
            "move rollback: couldn't recreate the source folder {}, its children stay where they landed: {}",
            LogPrivate::dir_path(dir),
            e
        ),
    }
}

/// The rename a move back makes: from, to, and whether it may land on what's there.
type RenameBack<'a> = dyn Fn(RenameBackCall<'_>) -> std::io::Result<()> + 'a;

/// One [`RenameBack`].
struct RenameBackCall<'a> {
    landed: &'a Path,
    original_source: &'a Path,
    force: bool,
}

/// The real [`RenameBack`]: it refuses an occupied `original_source` unless forced.
fn rename_back(call: RenameBackCall<'_>) -> std::io::Result<()> {
    if call.force {
        fs::rename(call.landed, call.original_source)
    } else {
        rename_no_replace(call.landed, call.original_source)
    }
}

/// Put one moved item back where it came from — if what sits at the landed path
/// is still the item this move put there, AND nothing new has taken its original
/// place.
///
/// **Two guards, the pair the history engine pins.** The recheck stops the move
/// back from carrying off a file something else replaced at the destination. The
/// non-destructive restore stops the rename from silently destroying whatever the
/// user has since created at the original source — `rename(2)` replaces its target
/// without a word, and there is no backup to put back afterwards. Either refusal
/// leaves the item where it landed, which is recoverable; the alternative isn't.
fn restore_moved_item(item: &MovedItem, rename: &RenameBack<'_>) -> ItemResult {
    match recheck_local(&item.landed) {
        // Something took the moved item away. The end state a restore wanted
        // (nothing of ours at the destination) holds, so this is idempotent.
        Recheck::AlreadyGone => return ItemResult::Skipped(SkipReason::AlreadyGone),
        Recheck::Skip(reason) => return ItemResult::Skipped(reason),
        Recheck::Act => {}
    }
    // Advisory: this stat names the ordinary case with a log line, and it's the
    // only thing that can tell a real collision from a case-only self-collision.
    // The refusal itself lives in `restore_rename`, which is what makes the guard
    // hold against an entry that appears after this stat.
    let mut force = false;
    if let Ok(occupant) = fs::symlink_metadata(&item.original_source) {
        if occupant_is_the_item_itself(item, &item.original_source, &occupant) {
            force = true;
        } else {
            log::info!(
                "move rollback: leaving {} where it is, something else now sits at {}",
                LogPrivate::path(&item.landed.path),
                LogPrivate::path(&item.original_source)
            );
            return ItemResult::Skipped(SkipReason::RestoreTargetOccupied);
        }
    }
    restore_rename(&item.landed.path, &item.original_source, force, rename)
}

/// The restore's own rename, which refuses to replace whatever is at
/// `original_source` unless `force` says the entry there IS the item coming back.
///
/// This is where the non-destructive guarantee actually lives. The caller's stat
/// only reports what was there when it looked; an entry created in the window
/// between that stat and this rename would still be in the way, and a plain
/// `rename(2)` would carry it off without a word. `rename_no_replace` closes the
/// window with the kernel's atomic no-replace flag.
///
/// `force` is the case-only self-collision, where the entry the target reports IS
/// the item being restored, so the rename has to be allowed to land on it.
fn restore_rename(landed: &Path, original_source: &Path, force: bool, rename: &RenameBack<'_>) -> ItemResult {
    let renamed = rename(RenameBackCall {
        landed,
        original_source,
        force,
    });
    match renamed {
        Ok(()) => ItemResult::Reversed,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            log::info!(
                "move rollback: leaving {} where it is, something took {} while the reversal ran",
                LogPrivate::path(landed),
                LogPrivate::path(original_source)
            );
            ItemResult::Skipped(SkipReason::RestoreTargetOccupied)
        }
        Err(e) => {
            log::warn!(
                "move rollback: couldn't rename {} back to {}: {}",
                LogPrivate::path(landed),
                LogPrivate::path(original_source),
                e
            );
            ItemResult::Skipped(refusal_reason(&e))
        }
    }
}

/// Is the entry occupying the original source actually the item being restored,
/// rather than a real collision?
///
/// A case-insensitive filesystem folds `dog.jpg` and `dog.JPG` onto one entry, so
/// a move that only changed a name's case finds its own destination sitting at the
/// source. Same node id ⇒ same entry, and the rename back is then a case
/// correction, not an overwrite. This is one local filesystem, so `(dev, ino)`
/// settles it exactly and no path folding is needed.
///
/// The recorded node id is the right side to compare: the recheck above just
/// proved the entry still at the landed path carries it.
fn occupant_is_the_item_itself(item: &MovedItem, at: &Path, occupant: &fs::Metadata) -> bool {
    match (item.landed.identity.node(), NodeId::of_stat(at, occupant)) {
        (Some(recorded), Some(live)) => recorded == live,
        // Nothing to compare, so nothing is proven — and an unproven restore that
        // might overwrite is one we don't make.
        _ => false,
    }
}

/// Lands a move's item on a destination the engine has just found free.
///
/// Every engine here decides "is this name taken?" with a stat and then renames,
/// and the two aren't one operation: a file another process creates in that
/// window is in the way by the time the syscall runs. A plain POSIX `rename`
/// replaces its target without a word, so that file would be destroyed with no
/// prompt, no conflict, and no backup to put back — the one outcome the conflict
/// machinery exists to prevent, reached by skipping it. Refusing instead fails
/// the item and leaves both copies on disk, which the user can still sort out.
///
/// The three no-conflict landings (`same_fs`'s top level, `merge_move_directory`
/// per child, `cross_fs`'s staging-to-final) all come through here.
fn rename_onto_free_name(state: &WriteOperationState, source: &Path, dest: Announced<'_>) -> std::io::Result<()> {
    asked_to_land(state, source, dest.path(), || {
        #[cfg(test)]
        dest.refusal()?;
        #[cfg(test)]
        dest.renamed_unanswered(source)?;
        rename_no_replace(source, dest.path())
    })
}

/// Lands a move source at the path a `resolve_conflict` result chose, honoring
/// cmdr's Rename / Overwrite semantics including the type-mismatch directions.
///
/// `resolve_conflict` tells its non-skip outcomes apart by `Onto`:
/// - **An Overwrite whose item went meanwhile** returns the name as free: one rename, which refuses
///   whatever came back to it.
/// - **Overwrite** returns the taken name itself (replace in place). A
///   plain `rename(2)` from a file source onto a directory dest (or vice versa)
///   fails, so type-mismatch Overwrite routes through `safe_overwrite_dir`: the
///   dest is set aside, the source is renamed into place inside the closure, and
///   the aside is removed on success / rolled back on failure. Same-type
///   Overwrite renames directly (atomic replace).
/// - **Rename** returns `hold_unique_name`'s pick, a fresh `name (N)` it reserved
///   with a 0-byte placeholder file.
///   The existing dest is kept untouched; the source lands at the reserved name.
///   The placeholder is cleared first (`removal/placeholder.rs`: only while it's
///   still Cmdr's empty file), and the rename refuses a name that's taken.
fn move_resolved_into_place(
    state: &Arc<WriteOperationState>,
    source: &Path,
    // Where `resolve_conflict` chose to land it: the taken name to overwrite, a
    // reserved fresh one to keep both, and what holds that.
    announced: Announced<'_>,
    onto: Onto,
    // The source's own metadata, stat'd before the rename. The rename carries the
    // node id across, so this IS the landed item's identity; `None` (the stat
    // failed) leaves the ledger entry unverifiable.
    source_stat: Option<&fs::Metadata>,
    move_tx: &mut MoveTransaction,
) -> Result<(), WriteOperationError> {
    let landing = announced.path();
    // A symlink counts as a leaf on both sides, whatever it points at: it lands
    // by one rename, and a link facing a real directory is the type mismatch the
    // `safe_overwrite_dir` branch below is for.
    let source_is_dir = is_real_directory(source);

    if let Onto::HeldName { .. } = onto {
        // Rename: keep the existing dest, land the source at the reserved name.
        onto.make_way(landing);
        rename_onto_free_name(state, source, announced).with_path(source)?;
    } else if onto == Onto::FreeName {
        // What was there went while the person was asked, so there's nothing to set aside.
        rename_onto_free_name(state, source, announced).with_path(source)?;
    } else if source_is_dir != is_real_directory(landing) {
        // Type-mismatch overwrite: set the dest aside,
        // move the source in. ❗ Onto a name that's free by then, so what another app put
        // there meanwhile stays, and the dest goes beside it.
        let source_path = source.to_path_buf();
        safe_overwrite_dir(state, landing, |target| {
            asked_to_land(state, &source_path, target, || rename_no_replace(&source_path, target)).map_err(|e| {
                let path = crate::wire_paths::engine_text(&source_path);
                // ❗ What's at the name now can be the only copy of the moved item.
                if is_landing_in_doubt(state, &e, &source_path, target) {
                    return NotMade::CantTell(classify_io_error(&e, path));
                }
                NotMade::Refused(match e.kind() {
                    std::io::ErrorKind::AlreadyExists => WriteOperationError::DestinationExists {
                        path: crate::wire_paths::engine_text(target),
                    },
                    _ => WriteOperationError::IoError {
                        path,
                        message: format!("Failed to rename across types: {}", e).into(),
                    },
                })
            })
        })?;
    } else {
        // Same-type overwrite: one atomic replace, refused first when the OS can't
        // tell the two apart, since they might be one file (a folder and a file never
        // are, so the branch above needs no check).
        refuse_if_cant_tell(source, landing)?;
        asked_to_land(state, source, landing, || {
            #[cfg(test)]
            announced.refusal()?;
            fs::rename(source, landing)
        })
        .with_path(source)?;
    }
    move_tx.record(
        source.to_path_buf(),
        WrittenFile::local_stat(landing.to_path_buf(), source_stat),
    );
    // This operation's own from here: no later item of it replaces it
    // (`placed_entries.rs`).
    state.placed.note(landing);
    state.endings.an_original_went();
    Ok(())
}

/// Removes what this move staged at `staged_path` and won't land, a folder with all it holds.
/// ❗ Only ever a copy of the move's own, whose original still stands.
fn remove_staged_copy(staged_path: &Path) {
    let removed = if fs::is_dir(staged_path) {
        cmdr_fs::dir_read::remove_dir_all(staged_path)
    } else {
        fs::remove_file(staged_path)
    };
    if let Err(e) = removed {
        // The staging folder stays with it, and its record, which the sweep reads.
        log::debug!(target: "copy", "move_with_staging: couldn't remove a skipped staged item: {e}");
    }
}

/// The move to another disk, for a cell that runs it on one.
#[cfg(test)]
pub(in crate::transfer) use cross_fs::move_with_staging as move_to_another_disk;

/// The rig both local-move suites share (engine call-throughs, operation state).
#[cfg(test)]
#[path = "test_support.rs"]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "move_op_tests.rs"]
mod tests;

/// What the cross-FS move's source sweep may remove: the staged set, and
/// nothing that appeared alongside it.
#[cfg(test)]
#[path = "move_source_sweep_tests.rs"]
mod move_source_sweep_tests;

/// A copy and a cross-FS move that leave OS junk files out (#314, #1305).
#[cfg(test)]
#[path = "move_os_junk_tests.rs"]
mod move_os_junk_tests;

/// What the sweep does with an original someone saved over after its copy.
#[cfg(test)]
#[path = "move_source_drift_tests.rs"]
mod move_source_drift_tests;

/// What a move REPORTS while it runs: the phases it announces and the counts
/// under them. Its sibling above owns what a move does to the files.
#[cfg(test)]
#[path = "move_progress_tests.rs"]
mod move_progress_tests;

/// What a paused, rolled-back, or cancelled move does.
#[cfg(test)]
#[path = "move_interruption_tests.rs"]
mod move_interruption_tests;

/// What each ledger entry records about the rename it stands for.
#[cfg(test)]
#[path = "move_reversal_tests.rs"]
mod move_reversal_tests;

#[cfg(test)]
#[path = "move_ledger_tests.rs"]
mod move_ledger_tests;

#[cfg(test)]
#[path = "batch_landing_tests.rs"]
mod batch_landing_tests;
/// One data-safety invariant swept across both engines and every resolution.
#[cfg(test)]
#[path = "safety_matrix_tests.rs"]
mod safety_matrix_tests;

/// A symlink is an opaque leaf: renamed, never walked through.
#[cfg(test)]
#[cfg(unix)]
#[path = "move_symlink_tests.rs"]
mod move_symlink_tests;

/// A mounted share's link is never removed through as the folder it's listed as.
#[cfg(test)]
#[path = "move_hidden_link_tests.rs"]
mod move_hidden_link_tests;

/// What a landing does with a destination that appeared after the check.
#[cfg(test)]
#[path = "move_race_tests.rs"]
mod move_race_tests;

/// What a rename without an answer leaves, on a share whose connection drops.
#[cfg(test)]
mod move_unanswered_tests;

/// What a cross-FS move makes durable before it deletes a source, and what it
/// keeps when it can't.
#[cfg(test)]
#[path = "move_durability_tests.rs"]
mod move_durability_tests;

/// Which engine a move with a link in it takes.
#[cfg(test)]
#[cfg(unix)] // Inodes, and a second filesystem without a drive.
mod move_link_engine_tests;

/// The staging folder of a staged move goes, however the move ends.
#[cfg(test)]
mod move_staging_folder_tests;

// What Phase 4 does when a drive leaves mid-move: the destination-listed gate,
// and the sweep refusing to read a vanished mount as "already carried".
#[cfg(test)]
#[path = "move_vanished_tests.rs"]
mod move_vanished_tests;

#[cfg(test)]
#[path = "move_journal_tests.rs"]
mod journal_tests;
/// The rest of a stopped move, which finishes what's in both places (#261).
#[cfg(test)]
mod move_both_places_tests;
#[cfg(test)]
mod move_empty_folder_tests;
/// The undo of a file a stopped move left in both places (#2547).
#[cfg(test)]
mod move_left_in_both_tests;
#[cfg(test)]
mod move_stopped_count_tests;

/// An agent's local move: a rename refuses to carry protected entries, a staged move leaves them out (#1993 M8b1).
#[cfg(test)]
mod agent_move_tests;
#[cfg(test)]
#[path = "move_agent_tests.rs"]
mod agent_tests;

#[cfg(test)]
mod named_move_tests;

/// The merge on the deepest tree macOS can name, on its thread's real stack.
#[cfg(test)]
#[path = "move_deep_tree_tests.rs"]
mod move_deep_tree_tests;

/// A delete of tagged folders on the same two, beside the merge whose rig it shares. Hand-run.
#[cfg(all(test, target_os = "macos"))]
#[path = "fat_delete_hand_run_tests.rs"]
mod fat_delete_hand_run;
/// A folder merge on a real FAT32 and exFAT image, whose `._name` files the kernel moves along (macOS). Hand-run.
#[cfg(all(test, target_os = "macos"))]
#[path = "fat_merge_hand_run_tests.rs"]
mod fat_merge_hand_run;
/// What the same merge does with them, as far as a disk without such files can show.
#[cfg(test)]
mod merge_sidecars_tests;
