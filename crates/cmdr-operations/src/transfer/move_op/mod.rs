//! Local move: what both move engines share.
//!
//! A move takes one of two shapes, decided by whether every source sits on the
//! destination's filesystem (`dispatch::move_gathered`, off the start's one read of
//! each source): `same_fs` renames each item into place (no bytes travel),
//! `cross_fs` stages a full copy and only then deletes the originals. This module
//! owns the three pieces both need: `MoveTransaction` (the rename ledger a cancel reverses),
//! `move_resolved_into_place` (landing an item on a conflict resolution), and
//! `merge_move_directory` (the recursive dir-into-dir merge).
//!
//! `merge_move_directory` reads differently for each caller (`cross_fs` hands it
//! the STAGED tree and collects skipped children; `same_fs` walks the originals
//! and needs no skip set), so its contract is written in terms of both.

use cmdr_fs::disk as fs;
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::conflict::{ApplyToAll, IncomingItem, resolve_conflict};
use super::super::error_classification::IoResultExt;
use super::super::event_sinks::OperationEventSink;
use super::super::host::Announced;
use super::super::ledger::{WrittenFile, WrittenIdentity};
use super::super::locked_sources::{LockedPlan, Unlocked};
use super::super::out_of_reach::note_unreached_paths;
use super::super::overwrite::{rename_no_replace, safe_overwrite_dir};
use super::super::reversal::{LocalRetries, Recheck, ReversalTally, recheck_local, refusal_reason};
use super::super::share_links::FolderRemoval;
use super::super::state::{WindDown, WriteOperationState};
use super::super::types::{WriteOperationConfig, WriteOperationError};
// The suites below `use super::*` for these.
#[cfg(test)]
use super::super::types::{SourceItemOutcome, WriteOperationType, WriteSourceItemDoneEvent};
use super::super::validation::{is_real_directory, path_exists_or_is_symlink, refuse_if_cant_tell};
use crate::removal::placeholder::{Cleared, clear_locally};
use cmdr_fs::listed_once::{ListedOnce, is_out_of_reach, still_repeated};
use cmdr_fs::log_private::LogPrivate;
use cmdr_operation_log::rollback::{ItemResult, ItemsInUse, WaitPhase};
use cmdr_operation_log::types::SkipReason;

mod cross_fs;
mod dispatch;
mod preflight;
mod same_fs;
mod source_sweep;

#[cfg(test)]
pub(crate) use dispatch::move_files_with_progress_inner;
pub(crate) use dispatch::move_gathered;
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
    match (item.landed.identity.node(), WrittenIdentity::node_of_stat(at, occupant)) {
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
fn rename_onto_free_name(source: &Path, dest: Announced<'_>) -> std::io::Result<()> {
    rename_no_replace(source, dest.path())
}

/// Lands a move source at the path a `resolve_conflict` result chose, honoring
/// cmdr's Rename / Overwrite semantics including the type-mismatch directions.
///
/// `resolve_conflict` distinguishes its two non-skip outcomes by path:
/// - **Overwrite** returns `resolved.path == dest_path` (replace in place). A
///   plain `rename(2)` from a file source onto a directory dest (or vice versa)
///   fails, so type-mismatch Overwrite routes through `safe_overwrite_dir`: the
///   dest is set aside, the source is renamed into place inside the closure, and
///   the aside is removed on success / rolled back on failure. Same-type
///   Overwrite renames directly (atomic replace).
/// - **Rename** returns `resolved.path == hold_unique_name(dest_path)` — a fresh
///   `name (N)` that `hold_unique_name` reserved with a 0-byte placeholder file.
///   The existing dest is kept untouched; the source lands at the reserved name.
///   The placeholder is cleared first (`removal/placeholder.rs`: only while it's
///   still Cmdr's empty file), and the rename refuses a name that's taken.
#[allow(
    clippy::too_many_arguments,
    reason = "both ends, what the resolver settled, and the undo's own needs"
)]
fn move_resolved_into_place(
    state: &Arc<WriteOperationState>,
    source: &Path,
    dest_path: &Path,
    // Where `resolve_conflict` chose to land it: `dest_path` to overwrite, a
    // reserved fresh name to keep both, and whether Cmdr's own empty file holds that.
    announced: Announced<'_>,
    holds_placeholder: bool,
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
    let is_rename = landing != dest_path;

    if is_rename {
        // Rename: keep the existing dest, land the source at the reserved name.
        if holds_placeholder && clear_locally(landing) != Cleared::Yes {
            log::warn!(
                target: "move",
                "the held name {} isn't Cmdr's empty file any more, so it stays",
                LogPrivate::path(landing)
            );
        }
        rename_onto_free_name(source, announced).with_path(source)?;
    } else if source_is_dir != is_real_directory(landing) {
        // Type-mismatch overwrite (`landing == dest_path`): set the dest aside,
        // move the source in.
        let source_path = source.to_path_buf();
        safe_overwrite_dir(state, landing, |target| {
            fs::rename(&source_path, target).map_err(|e| WriteOperationError::IoError {
                path: crate::wire_paths::engine_text(&source_path),
                message: format!("Failed to rename across types: {}", e).into(),
            })
        })?;
    } else {
        // Same-type overwrite: one atomic replace, refused first when the OS can't
        // tell the two apart, since they might be one file (a folder and a file never
        // are, so the branch above needs no check).
        refuse_if_cant_tell(source, landing)?;
        fs::rename(source, landing).with_path(source)?;
    }
    move_tx.record(
        source.to_path_buf(),
        WrittenFile::local_stat(landing.to_path_buf(), source_stat),
    );
    // This operation's own from here: no later item of it replaces it
    // (`placed_entries.rs`).
    state.placed.note(landing);
    Ok(())
}

/// Recursively merges a source directory into an existing destination directory
/// using rename() for individual files. Dest-only files are preserved.
/// After all contents are moved, removes the now-empty source directory.
///
/// `skipped_paths`, when `Some`, collects the `source_dir`-rooted paths of every
/// child that was skipped (conflict resolved as Skip). The cross-FS Phase-3
/// caller passes the STAGED tree as `source_dir`, so the staged child paths it
/// collects map back to the originals by swapping the staging prefix for the
/// real source prefix. Phase 4 then knows NOT to delete those originals (they
/// never landed at the destination) — without this, a skipped child would be
/// silently lost when Phase 4 deletes the source. The same-FS caller passes
/// `None`: it operates on the original tree directly and a skipped child simply
/// leaves the source dir non-empty, so the `remove_dir` below won't fire.
///
/// `staged_from` is the original folder a STAGED `source_dir` copies, so what stays behind is named
/// where the person has it; `None` when `source_dir` is the original.
///
/// `locked` is the same-FS move's answer about Locked items: a skipped child
/// stays like a conflict Skip, and one the person agreed to unlock is unlocked
/// right before its rename and locked again where it lands. A Locked
/// `source_dir` is unlocked for its children to leave it, and locked again if it
/// stays. The cross-FS caller passes [`LockedPlan::none`]: its staged tree is
/// Cmdr's own.
///
/// Note: This duplicates the recursive-merge-with-conflict-resolution pattern from `copy.rs`.
/// The two look similar in structure but differ in every detail (copy has progress tracking,
/// symlink handling, byte counting, transaction recording, strategy selection). A shared
/// abstraction would be forced and fragile. See `copy.rs` `copy_single_item` for the copy side.
#[allow(clippy::too_many_arguments, reason = "intentional; see doc comment above")]
fn merge_move_directory(
    source_dir: &Path,
    dest_dir: &Path,
    config: &WriteOperationConfig,
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
    apply_to_all_resolution: &mut ApplyToAll,
    move_tx: &mut MoveTransaction,
    files_skipped: &mut usize,
    skipped_paths: &mut Option<&mut HashSet<PathBuf>>,
    staged_from: Option<&Path>,
    locked: &LockedPlan,
) -> Result<(), WriteOperationError> {
    // Settled before the first rename. The start asked already; a folder that appeared at the
    // destination since makes a merge out of a plain rename. A staged tree is this move's own,
    // so nothing is taken from where a link leads.
    let shows_folders = match skipped_paths {
        Some(_) => FolderRemoval::OnDisk,
        None => FolderRemoval::for_a_merge(state, source_dir, dest_dir)?,
    };
    let mut merge = LocalMerge {
        config,
        events,
        operation_id,
        state,
        apply_to_all_resolution,
        move_tx,
        files_skipped,
        skipped_paths,
        staged: staged_from.map(|original| (source_dir, original)),
        locked,
        shows_folders,
    };
    // The levels the merge is inside, outermost first: ❌ never a call per level,
    // which overflowed the 2 MiB blocking-pool thread a move runs on in a debug
    // build, short of the ~511 levels a macOS path allows (#1541,
    // `transfer/volume/DETAILS.md` § "The walk keeps its depth on the heap").
    let mut inside: Vec<MergingDir> = vec![merge.open(source_dir, dest_dir)?];
    let merged = loop {
        let Some(dir) = inside.last_mut() else { break Ok(()) };
        match merge.advance(dir) {
            Ok(Some((source_child, dest_child))) => match merge.open(&source_child, &dest_child) {
                Ok(child) => inside.push(child),
                Err(e) => break Err(e),
            },
            Ok(None) => {
                let dir = inside.pop().expect("the level that ended is on top");
                merge.finish(dir);
            }
            Err(e) => break Err(e),
        }
    };
    // A failure leaves its levels to `Drop`, which locks again what each one
    // unlocked: innermost first, as a recursion unwinding did, ❌ never in the
    // `Vec`'s own front-to-back drop order.
    while inside.pop().is_some() {}
    merged
}

/// What every level of one local merge reads and records into.
struct LocalMerge<'m, 's> {
    config: &'m WriteOperationConfig,
    events: &'m dyn OperationEventSink,
    operation_id: &'m str,
    state: &'m Arc<WriteOperationState>,
    apply_to_all_resolution: &'m mut ApplyToAll,
    move_tx: &'m mut MoveTransaction,
    files_skipped: &'m mut usize,
    skipped_paths: &'m mut Option<&'s mut HashSet<PathBuf>>,
    /// The staged root and the original it copies, for a staged tree.
    staged: Option<(&'m Path, &'m Path)>,
    locked: &'m LockedPlan,
    /// Who says whether a folder the disk shows is one (`crate::share_links`).
    shows_folders: FolderRemoval,
}

/// One source folder the merge is inside, and what is left of its listing.
struct MergingDir {
    source_dir: PathBuf,
    dest_dir: PathBuf,
    /// Back on (by `Drop`) unless the folder empties and goes.
    unlocked_dir: Unlocked,
    /// Drained when the level opens, each row kept as the listing gave it (a
    /// failed row still fails the merge where it sits), so the handle closes
    /// before the merge goes deeper: ❌ never a `ReadDir` (or a Unix `DirEntry`,
    /// which holds one) per level, one file descriptor per level against a soft
    /// limit often 256. It also lists the folder once before renaming out of it.
    entries: std::vec::IntoIter<std::io::Result<PathBuf>>,
}

impl LocalMerge<'_, '_> {
    /// Where the person has `child`, an item of the tree this merge moves. A staged link leads
    /// somewhere else than the original does, so a clash is always about the original.
    fn original<'c>(&self, child: &'c Path) -> Cow<'c, Path> {
        let under = |(staged, original): (&Path, &Path)| {
            // allowed-std-join: the local move engine's native paths
            child.strip_prefix(staged).ok().map(|under| original.join(under))
        };
        self.staged.and_then(under).map_or(Cow::Borrowed(child), Cow::Owned)
    }

    fn original_text(&self, child: &Path) -> String {
        crate::wire_paths::engine_text(&self.original(child))
    }

    /// Leaves `child` where it is, as a conflict Skip does: a cross-FS Phase 4 won't delete an
    /// original that never landed. What a staged move leaves is the ORIGINAL, so the copy it made
    /// goes, before its folder is asked whether it emptied. ❌ Never `child` itself otherwise:
    /// that's the person's own.
    fn leave(&mut self, child: PathBuf) {
        if self.staged.is_some() {
            cross_fs::remove_staged_copy(&child);
        }
        if let Some(set) = self.skipped_paths.as_deref_mut() {
            set.insert(child);
        }
        *self.files_skipped += 1;
    }

    fn open(&self, source_dir: &Path, dest_dir: &Path) -> Result<MergingDir, WriteOperationError> {
        let unlocked_dir = self.locked.unlock(source_dir);
        // A row whose path is an earlier row's is an item no path reaches: it stays, and its
        // folder with it (`out_of_reach.rs`). ❌ Never in a staged tree, which holds only copies
        // this move made: leaving one there would let Phase 4 remove an original that never landed.
        let mut rows = ListedOnce::default();
        let mut repeated = Vec::new();
        let mut entries: Vec<std::io::Result<PathBuf>> = Vec::new();
        for entry in cmdr_fs::dir_read::read_dir(source_dir).with_path(source_dir)? {
            match entry {
                Ok(entry) if self.staged.is_none() && rows.repeats(entry.file_name_ref()) => {
                    repeated.push(entry.file_name());
                }
                entry => entries.push(entry.map(|entry| entry.path())),
            }
        }
        let unreached: Vec<PathBuf> = (still_repeated(source_dir, repeated).iter())
            // allowed-std-join: the local move engine's native paths
            .map(|name| source_dir.join(name))
            .collect();
        note_unreached_paths(self.state, &unreached);
        Ok(MergingDir {
            source_dir: source_dir.to_path_buf(),
            dest_dir: dest_dir.to_path_buf(),
            unlocked_dir,
            entries: entries.into_iter(),
        })
    }

    /// Moves `dir`'s children from where it left off, and answers the first
    /// pair of real folders, which the merge opens next; `None` once every
    /// child is handled.
    fn advance(&mut self, dir: &mut MergingDir) -> Result<Option<(PathBuf, PathBuf)>, WriteOperationError> {
        let state = self.state;
        let locked = self.locked;
        for entry in dir.entries.by_ref() {
            let source_child = entry.with_path(&dir.source_dir)?;
            let file_name = match source_child.file_name() {
                Some(n) => n.to_owned(),
                None => continue,
            };
            // allowed-std-join: the local move engine's native paths
            let dest_child = dir.dest_dir.join(&file_name);

            // The cooperative boundary, like every other loop in the engine. A
            // folder-into-folder move does ALL its renaming down here, so without
            // this a paused merge would keep going while the UI says it stopped.
            if state.stop_or_park_sync() {
                return Err(WriteOperationError::Cancelled {
                    message: "Operation cancelled by user".into(),
                });
            }

            // Locked and staying: like a conflict Skip, it keeps its folder too.
            if locked.skips(&source_child) {
                self.leave(source_child);
                continue;
            }

            // Snapshot the child before the rename carries it across. The rename
            // preserves the node id, so this describes what lands at `dest_child` —
            // and it's the ONLY identity a cancelled merge has to reverse from, since
            // the journal marks a directory merge unreversible.
            let child_stat = match fs::symlink_metadata(&source_child) {
                Ok(stat) => Some(stat),
                // Listed, and no lookup finds it: it stays, ❌ never the end of the merge. A staged
                // copy that can't be found is one that can't land, and ends it (`open`).
                Err(error) if self.staged.is_none() && is_out_of_reach(&source_child, &error) => {
                    state.note_unreached(self.original_text(&source_child), 1);
                    continue;
                }
                Err(_) => None,
            };

            if is_real_directory(&source_child)
                && is_real_directory(&dest_child)
                && self.shows_folders.is_folder(&source_child).with_path(&source_child)?
                && self.shows_folders.is_folder(&dest_child).with_path(&dest_child)?
            {
                // Both are real directories: merge into it next. A symlink on
                // either side is a leaf, so it falls through to the conflict
                // branch below as a type mismatch — walking through one would
                // rename entries out of (or into) a folder that isn't part of
                // this move. A share's own word counts where the disk hides links.
                return Ok(Some((source_child, dest_child)));
            } else if path_exists_or_is_symlink(&dest_child) {
                // File conflict (or type mismatch)
                match resolve_conflict(
                    &self.original(&source_child),
                    &dest_child,
                    IncomingItem::of_local_source(&source_child),
                    self.config,
                    self.events,
                    self.operation_id,
                    state,
                    self.apply_to_all_resolution,
                )? {
                    Some(resolved) => {
                        // Hook the downloads watcher's ignore set for both
                        // halves of the rename; no-ops outside ~/Downloads.
                        state.scope().host().announce(&source_child);
                        let landing = state.scope().host().announce(&resolved.path);
                        let unlocked = locked.unlock(&source_child);
                        move_resolved_into_place(
                            state,
                            &source_child,
                            &dest_child,
                            landing,
                            resolved.holds_placeholder,
                            child_stat.as_ref(),
                            self.move_tx,
                        )?;
                        unlocked.landed_at(&resolved.path);
                    }
                    None => {
                        self.leave(source_child);
                        continue;
                    }
                }
            } else if (state.out_of_reach.holds_name(&dir.dest_dir, &file_name)).with_path(&dir.dest_dir)? {
                // The lookup calls the name free, and the folder lists it for an item no path reaches.
                let into = crate::wire_paths::engine_text(&dir.dest_dir);
                state.note_name_taken_out_of_reach(self.original_text(&source_child), &into);
                // A staged tree's skips are counted by the file once it's all in place (`cross_fs.rs`).
                if self.staged.is_none() {
                    state.note_out_of_reach_skips(1);
                }
                self.leave(source_child);
                continue;
            } else {
                // No conflict, just rename
                state.scope().host().announce(&source_child);
                let landing = state.scope().host().announce(&dest_child);
                let unlocked = locked.unlock(&source_child);
                rename_onto_free_name(&source_child, landing).with_path(&source_child)?;
                state.placed.note(&dest_child);
                unlocked.landed_at(&dest_child);
                self.move_tx
                    .record(source_child, WrittenFile::local_stat(dest_child, child_stat.as_ref()));
            }
        }
        Ok(None)
    }

    /// Every child of `dir` is handled: removes the source directory if it's now
    /// empty, and tells the ledger: a reversal has to put this back before it
    /// renames the children above back into it. Recorded AFTER them and after
    /// any nested level's own removal, so the stack pops outermost-first and
    /// every parent is there in time.
    fn finish(&mut self, dir: MergingDir) {
        let MergingDir {
            source_dir,
            unlocked_dir,
            ..
        } = dir;
        if cmdr_fs::dir_read::read_dir(&source_dir)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false)
            && fs::remove_dir(&source_dir).is_ok()
        {
            self.move_tx.record_removed_source_dir(source_dir);
            unlocked_dir.gone();
        }
    }
}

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
#[cfg(test)]
mod move_empty_folder_tests;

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
