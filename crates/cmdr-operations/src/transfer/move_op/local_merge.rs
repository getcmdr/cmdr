//! A folder moved onto a folder: `merge_move_directory`, the recursive merge both move engines
//! share.
//!
//! It reads differently for each caller (`cross_fs` hands it the STAGED tree and collects
//! skipped children; `same_fs` walks the originals and needs no skip set), so its contract is
//! written in terms of both.

use cmdr_fs::disk as fs;
use cmdr_operation_log::types::OperationId;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::merge_sidecars::{Followed, Row, Sidecars, drive_keeps_sidecars, followed, is_dotted as is_dotted_sidecar};
use super::{MoveTransaction, move_resolved_into_place, remove_staged_copy, rename_onto_free_name};
use crate::conflict::{ApplyToAll, ClashOutcome, IncomingItem, resolve_conflict};
use crate::endings::NotLanded;
use crate::error_classification::IoResultExt;
use crate::event_sinks::OperationEventSink;
use crate::ledger::WrittenFile;
use crate::locked_sources::{LockedPlan, Unlocked};
use crate::not_sure::list_local;
use crate::out_of_reach::note_unreached_paths;
use crate::share_links::FolderRemoval;
use crate::state::WriteOperationState;
use crate::transfer::failed_local::{FailedLocal, Place};
use crate::types::{WriteOperationConfig, WriteOperationError};
use crate::validation::{is_real_directory, path_exists_or_is_symlink};
use cmdr_fs::listed_once::{ListedOnce, is_out_of_reach, still_repeated};
use cmdr_operation_log::types::SkipReason;

/// The staged tree a merge moves, for a move from another disk.
#[derive(Clone, Copy)]
pub(super) struct StagedTree<'a> {
    /// The original folder it copies.
    pub(super) original: &'a Path,
    /// The `._name` files in it that copy an original of that name. Any other one there is the
    /// kernel's, which keeps the tags of the item beside it in it (`merge_sidecars.rs`).
    pub(super) copied_sidecars: &'a HashSet<PathBuf>,
}

/// Recursively merges a source directory into an existing destination directory
/// using rename() for individual files. Dest-only files are preserved.
/// After all contents are moved, removes the now-empty source directory.
///
/// `skipped_paths`, when `Some`, collects the `source_dir`-rooted paths of every
/// child that was skipped (a conflict resolved as Skip, say), and why. The cross-FS Phase-3
/// caller passes the STAGED tree as `source_dir`, so the staged child paths it
/// collects map back to the originals by swapping the staging prefix for the
/// real source prefix. Phase 4 then knows NOT to delete those originals (they
/// never landed at the destination) — without this, a skipped child would be
/// silently lost when Phase 4 deletes the source. The same-FS caller passes
/// `None`: it operates on the original tree directly and a skipped child simply
/// leaves the source dir non-empty, so the `remove_dir` below won't fire. Its skips go straight
/// into the operation's record (`endings.rs`); a staged tree's are counted once all of it is in
/// place, by the file (`count_left_behind`).
///
/// `staged` is about a STAGED `source_dir`: the original folder it copies, so what stays behind is
/// named where the person has it. `None` when `source_dir` is the original.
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
pub(super) fn merge_move_directory(
    source_dir: &Path,
    dest_dir: &Path,
    config: &WriteOperationConfig,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    apply_to_all_resolution: &mut ApplyToAll,
    move_tx: &mut MoveTransaction,
    files_skipped: &mut usize,
    skipped_paths: &mut Option<&mut HashMap<PathBuf, NotLanded>>,
    staged: Option<StagedTree<'_>>,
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
        staged: staged.map(|tree| (source_dir, tree)),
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
                // Nothing in it was moved yet, so it stays whole, and the folders above it.
                Err(e) => {
                    let place = Place::At {
                        path: dest_child,
                        was_taken: true,
                        ends_up: None,
                        is_staged: false,
                    };
                    // Its `._name` is off the list already, and goes or stays with it.
                    if !merge.leaves_out(source_child, None, true, place, &e) {
                        break Err(e);
                    }
                }
            },
            Ok(None) => {
                let dir = inside.pop().expect("the level that ended is on top");
                merge.finish(dir);
            }
            Err(e) => {
                let is_left_out = dir.at_hand.take().is_some_and(|(child, is_folder, place)| {
                    let sidecar = dir.sidecars.take(&child);
                    merge.leaves_out(child, sidecar, is_folder, place, &e)
                });
                if !is_left_out {
                    break Err(e);
                }
            }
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
    operation_id: &'m OperationId,
    state: &'m Arc<WriteOperationState>,
    apply_to_all_resolution: &'m mut ApplyToAll,
    move_tx: &'m mut MoveTransaction,
    files_skipped: &'m mut usize,
    skipped_paths: &'m mut Option<&'s mut HashMap<PathBuf, NotLanded>>,
    /// The staged root and what's known of it, for a staged tree.
    staged: Option<(&'m Path, StagedTree<'m>)>,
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
    entries: VecDeque<Row>,
    /// Those of its items still to come, which are no rows of their own.
    sidecars: Sidecars,
    /// The child being moved, whether it's a folder, and its place, for a merge that carries on past one
    /// that fails. ❗ Asked before the rename: one that got no answer may have taken the child away.
    at_hand: Option<(PathBuf, bool, Place)>,
}

impl LocalMerge<'_, '_> {
    /// Where the person has `child`, an item of the tree this merge moves. A staged link leads
    /// somewhere else than the original does, so a clash is always about the original.
    fn original<'c>(&self, child: &'c Path) -> Cow<'c, Path> {
        let under = |(staged, tree): (&Path, StagedTree<'_>)| {
            // allowed-std-join: the local move engine's native paths
            child.strip_prefix(staged).ok().map(|under| tree.original.join(under))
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
    ///
    /// `sidecar`, its `._name`, stays with it, and is no item to count. Of a staged one only the
    /// original that it copied is there to keep, if it copied one.
    fn leave(&mut self, child: PathBuf, sidecar: Option<PathBuf>, why: NotLanded) {
        if let Some((_, tree)) = self.staged {
            remove_staged_copy(&child);
            if let Some(sidecar) = sidecar {
                if path_exists_or_is_symlink(&sidecar) {
                    remove_staged_copy(&sidecar);
                }
                if let Some(set) = self.skipped_paths.as_deref_mut()
                    && tree.copied_sidecars.contains(&sidecar)
                {
                    set.insert(sidecar, why);
                }
            }
        } else {
            self.state.settle(why.ending(0), 1);
        }
        if let Some(set) = self.skipped_paths.as_deref_mut() {
            set.insert(child, why);
        }
        *self.files_skipped += 1;
    }

    /// `item` landed at `landed`, and the kernel took its `._name` along. Where it didn't, the
    /// `._name` is the next row, to land beside its item or to fail as the missing file it is.
    fn sidecar_follows(&mut self, dir: &mut MergingDir, item: &Path, landed: &Path) {
        let Some(sidecar) = dir.sidecars.take(item) else { return };
        match followed(&sidecar, landed) {
            Followed::Along(beside) => {
                self.state.placed.note(&beside);
                // ❗ Only a staged one goes on record, for the original it may have copied. Undoing the
                // item's own rename brings it home, and done by itself before that, it would be lost.
                if self.staged.is_some() {
                    let stat = fs::symlink_metadata(&beside).ok();
                    let landed = WrittenFile::local_stat(beside, stat.as_ref());
                    self.move_tx.record(sidecar, landed);
                }
            }
            Followed::No(lands_as) => dir.entries.push_front(Row {
                lands_as: Some(lands_as),
                ..Row::of(sidecar)
            }),
        }
    }

    /// Whether the merge goes on without a child that failed, nothing of which moved: it stays, like a
    /// Skip, and its folders with it (`crate::carry_on`).
    fn leaves_out(
        &mut self,
        child: PathBuf,
        sidecar: Option<PathBuf>,
        is_folder: bool,
        place: Place,
        error: &WriteOperationError,
    ) -> bool {
        list_local(&self.state.carry_on.not_sure, &self.original(&child), is_folder);
        let failed = FailedLocal {
            original: &self.original(&child),
            is_folder,
            // The files of a staged tree, since that move counts files. A rename counts items.
            files: match self.staged {
                Some((_, tree)) if is_folder => files_under(&child, tree),
                _ => 1,
            },
            is_uncounted: self.staged.is_none(),
            place: &place,
        };
        if !failed.is_left_out(self.state, error) {
            return false;
        }
        self.leave(child, sidecar, NotLanded::FAILED);
        true
    }

    fn open(&self, source_dir: &Path, dest_dir: &Path) -> Result<MergingDir, WriteOperationError> {
        let unlocked_dir = self.locked.unlock(source_dir);
        // A row whose path is an earlier row's is an item no path reaches: it stays, and its
        // folder with it (`out_of_reach.rs`). ❌ Never in a staged tree, which holds only copies
        // this move made: leaving one there would let Phase 4 remove an original that never landed.
        let mut rows = ListedOnce::default();
        let mut repeated = Vec::new();
        let mut entries: VecDeque<Row> = VecDeque::new();
        for entry in cmdr_fs::dir_read::read_dir(source_dir).with_path(source_dir)? {
            match entry {
                Ok(entry) if self.staged.is_none() && rows.repeats(entry.file_name_ref()) => {
                    repeated.push(entry.file_name());
                }
                entry => entries.push_back(Row {
                    listed: entry.map(|entry| entry.path()),
                    lands_as: None,
                }),
            }
        }
        let unreached: Vec<PathBuf> = (still_repeated(source_dir, repeated).iter())
            // allowed-std-join: the local move engine's native paths
            .map(|name| source_dir.join(name))
            .collect();
        note_unreached_paths(self.state, &unreached);
        let sidecars = Sidecars::take_out_of(&mut entries, || drive_keeps_sidecars(source_dir));
        Ok(MergingDir {
            source_dir: source_dir.to_path_buf(),
            dest_dir: dest_dir.to_path_buf(),
            unlocked_dir,
            entries,
            sidecars,
            at_hand: None,
        })
    }

    /// Moves `dir`'s children from where it left off, and answers the first
    /// pair of real folders, which the merge opens next; `None` once every
    /// child is handled.
    fn advance(&mut self, dir: &mut MergingDir) -> Result<Option<(PathBuf, PathBuf)>, WriteOperationError> {
        let state = self.state;
        let locked = self.locked;
        while let Some(Row { listed, lands_as }) = dir.entries.pop_front() {
            // ❗ None from here to where the child is known: a failure in between is the folder's.
            dir.at_hand = None;
            let source_child = listed.with_path(&dir.source_dir)?;
            let file_name = match lands_as.as_deref().or(source_child.file_name()) {
                Some(n) => n.to_owned(),
                None => continue,
            };
            // allowed-std-join: the local move engine's native paths
            let dest_child = dir.dest_dir.join(&file_name);

            // The cooperative boundary, like every other loop in the engine. A
            // folder-into-folder move does ALL its renaming down here, so without
            // this a paused merge would keep going while the UI says it stopped.
            if state.stop_or_park_sync() {
                return Err(WriteOperationError::cancelled());
            }
            // ❗ Never for the tags of a staged item that landed without them: left out like a file, they'd be
            // gone with the item's original (Phase 4), so the merge ends instead, every original in place.
            let is_rest_of_landed = lands_as.is_some()
                && (self.staged).is_some_and(|(_, tree)| !tree.copied_sidecars.contains(&source_child));
            if state.carry_on.is_on() && !is_rest_of_landed {
                let place = Place::before(state, || dest_child.clone());
                dir.at_hand = Some((source_child.clone(), is_real_directory(&source_child), place));
            }

            // Locked and staying: like a conflict Skip, it keeps its folder too.
            if locked.skips(&source_child) {
                let sidecar = dir.sidecars.take(&source_child);
                self.leave(source_child, sidecar, NotLanded::because(SkipReason::Locked));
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
                //
                // A `._name` that copied an original goes ahead, as the row it is for the person: the
                // emptied staged folder would take it along, and Phase 4 the original.
                if let Some(sidecar) = dir.sidecars.take(&source_child)
                    && (self.staged).is_some_and(|(_, tree)| tree.copied_sidecars.contains(&sidecar))
                {
                    dir.entries.push_front(Row::of(source_child));
                    dir.entries.push_front(Row::of(sidecar));
                    continue;
                }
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
                    ClashOutcome::Land(resolved) => {
                        // Hook the downloads watcher's ignore set for both
                        // halves of the rename; no-ops outside ~/Downloads.
                        state.scope().host().announce(&source_child);
                        let landing = state.scope().host().announce(&resolved.path);
                        let unlocked = locked.unlock(&source_child);
                        move_resolved_into_place(
                            state,
                            &source_child,
                            landing,
                            resolved.onto,
                            child_stat.as_ref(),
                            self.move_tx,
                        )?;
                        unlocked.landed_at(&resolved.path);
                        self.sidecar_follows(dir, &source_child, &resolved.path);
                    }
                    ClashOutcome::Leave(why) => {
                        let sidecar = dir.sidecars.take(&source_child);
                        self.leave(source_child, sidecar, NotLanded::LeftOut(why));
                        continue;
                    }
                }
            } else if (state.out_of_reach.holds_name(&dir.dest_dir, &file_name)).with_path(&dir.dest_dir)? {
                // The lookup calls the name free, and the folder lists it for an item no path reaches.
                let into = crate::wire_paths::engine_text(&dir.dest_dir);
                state.note_name_taken_out_of_reach(self.original_text(&source_child), &into);
                let sidecar = dir.sidecars.take(&source_child);
                self.leave(source_child, sidecar, NotLanded::OutOfReach);
                continue;
            } else {
                // No conflict, just rename
                state.scope().host().announce(&source_child);
                let landing = state.scope().host().announce(&dest_child);
                let unlocked = locked.unlock(&source_child);
                rename_onto_free_name(state, &source_child, landing).with_path(&source_child)?;
                state.placed.note(&dest_child);
                state.endings.an_original_went();
                unlocked.landed_at(&dest_child);
                let landed = WrittenFile::local_stat(dest_child.clone(), child_stat.as_ref());
                self.move_tx.record(source_child.clone(), landed);
                self.sidecar_follows(dir, &source_child, &dest_child);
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

/// How many files and links `folder`, one this move staged, holds, as the move counted them: a `._name`
/// only where it copied one. What can't be listed counts none.
fn files_under(folder: &Path, tree: StagedTree<'_>) -> usize {
    let is_the_drives = |path: &Path| !tree.copied_sidecars.contains(path) && is_dotted_sidecar(path);
    let mut files = 0;
    let mut inside = vec![folder.to_path_buf()];
    while let Some(folder) = inside.pop() {
        for entry in cmdr_fs::dir_read::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match is_real_directory(&path) {
                true => inside.push(path),
                false => files += usize::from(!is_the_drives(&path)),
            }
        }
    }
    files
}
