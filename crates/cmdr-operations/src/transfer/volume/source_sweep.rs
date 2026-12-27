//! The cross-volume move's source sweep: removing a top-level source once its
//! copy has landed.
//!
//! The sweep deletes a LEDGER, never a tree, the same rule the local
//! cross-filesystem sweep follows (`move_op/source_sweep.rs`). The copy walk
//! records every source file it carried, with what the source listing said about
//! it at the time (`crate::removal::Stamp`), and every source folder it walked. The sweep
//! lists each walked folder once more and removes only the files that are in the
//! ledger AND still match their stamp; a folder goes only once it's empty
//! (`Volume::delete_directory`, empty-only and never the file of its name).
//!
//! Everything else stays, because the source holds the only copy of it:
//!
//! - **Appeared**: an entry the walk never saw, a download or a sync landing
//!   while the folder copied. Counted once per unknown subtree.
//! - **Changed**: a carried file whose listing no longer matches its stamp, an
//!   app saving over it after the walk listed it. The destination has the old
//!   bytes.
//! - **Unproven**: a carried file whose volume gives no size or no date, so nothing
//!   would show such a save, or that didn't answer for it.
//! - **Skipped**: a child a merge conflict resolved to Skip, or one with nothing to
//!   copy (a broken link). Either was reported as skipped, so it's not counted as
//!   news. A link to a folder stays with what was skipped behind it.
//! - **Not held** (a move into a zip only, [`HeldByArchive`]): an original that wears
//!   something the zip lacks, asked right before it goes. A folder's own tags keep
//!   the folder, ❌ never what's in it.
//!
//! ❗ Each file is asked about once more right before its own delete
//! (`source_sweep/last_look.rs`): the listing is old by then. On a server the
//! files of one folder go a few side by side (`crate::removal::going_together`),
//! each on its own answer, and all of them are through before the folder's turn.
//!
//! ❌ Never go back to a recursive delete of the source (`remove_tree`): it acts
//! on what is on disk NOW rather than on what this move carried. For the same
//! reason a share that drops under the sweep re-runs it whole once it's back
//! ([`sweep_carried_source`]), ❌ never one delete blind.
//!
//! **A Cancel stops it at the next request that removes a file**, however deep
//! (#2277): each one asks first ([`Sweep::halts`]), and what's left stays, its
//! folders included. Only a folder the sweep had emptied by then still goes: it
//! holds nobody's data, and left standing it would count as an original still in
//! place, which on an object store is a folder that isn't there. A Pause unwinds
//! to the same place and sweeps again from the top on the Resume, since what it
//! had listed may be hours old by then.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use super::super::super::held_by_archive::HeldByArchive;
use super::super::super::locked_sources::{LockedPlan, Unlocked};
use super::super::super::state::WriteOperationState;
use super::super::left_in_source::junk_volume_delete_refused;
use super::super::volume_outage::{OutageFailure, through_outages};
use super::listed_name::{label_of, listed_path};
use super::removals::Removals;
use super::source_ledger::{CarriedSource, SourceLedger, kind_of};
use super::transfer_error::{AtPath, PathRole, PathedVolumeError, failed_path_text};
use super::undated_originals::{LOOKED_AT_TOGETHER, UndatedCheck};
use super::unreached_rows::take_out_unreached;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use crate::removal::{ListingAge, Stamp, StillThe, ends_the_sweep, going_together};

mod last_look;

use last_look::{FileNow, FolderRows, LinkNow, Notes, look_at_file};

/// What the sweep left in one source folder.
// DEFAULT-OK: zero is "the sweep has left nothing here yet", true of a sweep
// that hasn't run and of one that took everything.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FolderLeftovers {
    pub(crate) appeared: u32,
    pub(crate) changed: u32,
    /// Originals nothing can vouch for: no size or no date to show a save, or no answer.
    pub(crate) unproven: u32,
    /// Items no path reaches: they stay, and so do the folders holding them.
    pub(crate) unreached: u32,
    /// Originals the zip they went into doesn't hold all of. Always 0 for a move
    /// between drives.
    pub(crate) not_held: u32,
    /// Of the `unproven` ones, those that only lack a date (`undated_originals.rs`).
    pub(super) undated: Vec<AppPathBuf>,
    /// Some reading took a `NotFound` as "already gone". A drive that left
    /// answers exactly that way, so a caller that can ask the mount table asks
    /// it before reporting the source removed (`held_sweeps.rs`).
    pub(crate) read_gone: bool,
}

/// How the sweep of one top-level source ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Swept {
    /// It went through all of it: whatever still stands had to stay.
    Through(FolderLeftovers),
    /// A Cancel (or a Rollback) stopped it: the item is still in place, or part
    /// of it is ([`Removals`] says which files went).
    Stopped,
}

/// How one run over a source ended.
enum SweepRun {
    Through(FolderLeftovers),
    /// A Cancel or a Pause came: the caller asks which.
    Halted,
}

/// Why a folder's sweep ended early.
enum Cut {
    Halted,
    Failed(PathedVolumeError),
}

impl From<PathedVolumeError> for Cut {
    fn from(failure: PathedVolumeError) -> Self {
        Self::Failed(failure)
    }
}

/// What deciding a folder's entries came to next.
enum Advanced {
    /// A folder the walk listed, which the sweep takes next.
    Into(SweptFolder),
    Decided,
    Halted,
}

/// Removes a moved source folder from the ledger its copy walk kept, sparing
/// `skipped` (the merge's Skips) and whatever appeared or changed.
///
/// What the person agreed to unlock (`locked`, the move's answer about Locked
/// items) is unlocked right before it goes: a folder before anything leaves it
/// (locked again if it stays), a file right before its delete. Its copy already
/// landed Locked, so nothing goes back on at the destination. Only a local
/// source has anything to unlock; every other plan is empty.
///
/// `held`: for a move into a zip, what the zip holds of the originals. Each is asked
/// about right before it goes.
///
/// A child that refuses to go keeps its folder alive, and the FIRST such failure
/// comes out with the child's own path: the leaf is the diagnosis, the folder's
/// `ENOTEMPTY` would only be its symptom. The sweep keeps going past a failure,
/// so it clears what it can.
async fn sweep_moved_folder(
    sweep: &Sweep<'_>,
    folder: &AppPath,
    ledger: &SourceLedger,
) -> Result<SweepRun, PathedVolumeError> {
    let mut left = FolderLeftovers::default();
    // The folders the sweep is inside, outermost first: a tree's depth lives
    // here, on the heap, ❌ never in nested futures, which overflowed a copy
    // worker's stack on a deep enough tree (#1541).
    let mut inside: Vec<SweepLevel> = Vec::new();
    // Every folder below it is its listing row's own path, typed.
    let mut opening = Some(SweptFolder {
        dir_app: folder.to_owned(),
    });
    loop {
        // Before a listing is taken, so a Pause here holds nothing that ages. ❌ Not on
        // the way back up, where a folder may be empty by now (`Sweep::finish`).
        if opening.is_some() && sweep.halts() {
            return Ok(SweepRun::Halted);
        }
        // `Ok(true)`: something stays under the folder that just ended, so the
        // folder above keeps it.
        let ended = match opening.take() {
            Some(folder) => match sweep.open(folder, &mut left).await {
                Ok(Some(level)) => {
                    inside.push(level);
                    continue;
                }
                // Gone already: nothing of it is left to protect.
                Ok(None) => Ok(false),
                Err(e) => Err(e),
            },
            None => {
                let level = inside
                    .last_mut()
                    .expect("the sweep returns once its root folder ends, so it is always inside one");
                match sweep.advance(ledger, level, &mut left).await {
                    Advanced::Into(child) => {
                        opening = Some(child);
                        continue;
                    }
                    Advanced::Halted => return Ok(SweepRun::Halted),
                    Advanced::Decided => {}
                }
                let level = inside.pop().expect("the folder that ended is on top");
                match sweep.finish(ledger, level, &mut left).await {
                    Ok(stays) => Ok(stays),
                    Err(Cut::Failed(e)) => Err(e),
                    Err(Cut::Halted) => return Ok(SweepRun::Halted),
                }
            }
        };
        match inside.last_mut() {
            Some(parent) => note_outcome(ended, &mut parent.remains, &mut parent.first_failure),
            None => return ended.map(|_| SweepRun::Through(left)),
        }
    }
}

/// What every folder of one sweep reads.
struct Sweep<'s> {
    state: &'s WriteOperationState,
    volume: &'s Arc<dyn Volume>,
    held: Option<&'s HeldByArchive<'s>>,
    undated: Option<&'s UndatedCheck<'s>>,
    removals: &'s Removals<'s>,
    skipped: &'s HashSet<AppPathBuf>,
    locked: &'s LockedPlan,
}

/// A folder the sweep is about to open.
struct SweptFolder {
    dir_app: AppPathBuf,
}

/// One folder the sweep is inside: its listing, how far through it the sweep
/// is, and what it has decided about the entries so far.
struct SweepLevel {
    dir_app: AppPathBuf,
    /// Back on (by `Drop`) unless the folder empties and goes.
    opened: Unlocked,
    entries: Vec<FileEntry>,
    rows: FolderRows,
    next: usize,
    /// Something under the folder stays, so the folder does too.
    remains: bool,
    first_failure: Option<PathedVolumeError>,
    /// The files this level clears, deleted once the level is read: a few side by
    /// side, or one request per thousand on an object store (`Volume::delete_files`).
    doomed_app: Vec<AppPathBuf>,
    /// OS junk files the move left out: removed only once everything else here
    /// went, so a folder that stays keeps the metadata describing it.
    husk_app: Vec<AppPathBuf>,
}

impl Sweep<'_> {
    /// Whether a Cancel or a Pause is waiting. ❗ Asked right before every request
    /// that removes a file or a link, so none goes after a Cancel. ❌ Never park here:
    /// what the sweep has listed and compared would age while it's parked.
    fn halts(&self) -> bool {
        self.state.is_stopping_or_paused()
    }

    /// Asks the volume to remove `files` in one request, and notes what it took.
    async fn remove_files(&self, files: &[AppPathBuf]) -> Vec<Result<(), VolumeError>> {
        self.removals.asked_for(files);
        let answers = self.volume.delete_files(files).await;
        for (file, answer) in files.iter().zip(&answers) {
            self.removals.answered(file, answer);
        }
        self.removals.tell(files);
        answers
    }

    /// [`Self::remove_files`] for one entry, by its own delete (a link goes as the
    /// link, a picked file as itself).
    async fn remove_entry(&self, path: &AppPath) -> Result<(), VolumeError> {
        let entry = [path.to_owned()];
        self.removals.asked_for(&entry);
        let answer = self.volume.delete(path).await;
        self.removals.answered(path, &answer);
        self.removals.tell(&entry);
        answer
    }

    /// Whether the walk left out anything it reached THROUGH `link`, a link to a folder: the
    /// destination hasn't got it, and the link is the person's way to it. An item no path reaches
    /// is on no list of skipped paths (its path names another file), so the operation is asked,
    /// and `left` counts it: the source stays.
    fn left_out_behind(&self, link: &AppPath, left: &mut FolderLeftovers) -> bool {
        let unreached = self.state.stays_unreached_under(&failed_path_text(link));
        left.unreached += u32::from(unreached);
        unreached || self.skipped.iter().any(|path| path.starts_with(link))
    }

    /// How many junk files go in one request.
    fn batch(&self) -> usize {
        self.volume.delete_batch_size().map_or(1, std::num::NonZeroUsize::get)
    }

    /// Unlocks and lists `dir`. `None`: it's gone already (whoever removed it).
    async fn open(
        &self,
        folder: SweptFolder,
        left: &mut FolderLeftovers,
    ) -> Result<Option<SweepLevel>, PathedVolumeError> {
        let SweptFolder { dir_app } = folder;
        let opened = self.locked.unlock_at(&dir_app);
        // As the copy walk listed it: a sidecar it left behind travels with its
        // owner, which the kernel removes with the owner.
        let age = ListingAge::asking_now();
        let mut entries = match self.volume.list_directory_as_source(&dir_app).await {
            Ok(entries) => entries,
            Err(VolumeError::NotFound(_)) => {
                left.read_gone = true;
                return Ok(None);
            }
            Err(e) => return Err(e).at_source(&*dir_app),
        };
        let age = age.answered();
        let unreached = take_out_unreached(self.state, self.volume, &mut entries).await;
        unreached.note(self.state);
        left.unreached += u32::try_from(unreached.len()).unwrap_or(u32::MAX);
        Ok(Some(SweepLevel {
            dir_app,
            opened,
            entries,
            rows: FolderRows::cleared_by(age),
            next: 0,
            remains: !unreached.is_empty(),
            first_failure: None,
            doomed_app: Vec::new(),
            husk_app: Vec::new(),
        }))
    }

    /// Decides `level`'s entries from where it left off, up to the first folder
    /// the walk listed, which the sweep takes next.
    async fn advance(&self, ledger: &SourceLedger, level: &mut SweepLevel, left: &mut FolderLeftovers) -> Advanced {
        let SweepLevel {
            dir_app: dir,
            entries,
            next,
            remains,
            first_failure,
            doomed_app,
            husk_app,
            rows,
            ..
        } = level;
        while let Some(entry) = entries.get(*next) {
            *next += 1;
            // The entry as its listing row names it, typed, made once for its stat,
            // its delete, and the batch delete (a borrow until a batch keeps it). A
            // row holding a `..` name (a hostile `../x`) is never
            // deleted: it stays, like anything the sweep can't vouch for.
            let path_app = match listed_path(entry) {
                Ok(path_app) => path_app,
                Err(e) => {
                    log::warn!(
                        "move sweep: kept a listed entry whose path climbs, under {}: {}",
                        LogPrivate::path(&*dir),
                        LogError(&e)
                    );
                    *remains = true;
                    continue;
                }
            };
            // It's listed, so a delete an earlier run asked for never happened.
            self.removals.still_there(&path_app);
            let outcome = if self.skipped.contains(&*path_app) {
                Ok(true)
            } else {
                match kind_of(self.volume, entry, &path_app).await {
                    // Somebody took it since the listing, so it keeps nothing.
                    Err(e) if matches!(e.volume_error(), VolumeError::NotFound(_)) => {
                        if ledger.carried(&path_app) {
                            self.removals.asked_for(std::slice::from_ref(&path_app.into_owned()));
                        }
                        left.read_gone = true;
                        Ok(false)
                    }
                    Err(e) => Err(e),
                    Ok(EntryKind::Directory) if ledger.walked_dirs.contains(&*path_app) => {
                        return Advanced::Into(SweptFolder {
                            dir_app: path_app.into_owned(),
                        });
                    }
                    // A link the move carried goes as the link, ❌ never through it:
                    // on a backend whose listing follows links the walk copied what
                    // it points at, and that target is not the user's selection.
                    // It stays while something it leads to was left out, or once someone
                    // pointed it elsewhere.
                    Ok(EntryKind::Symlink) if ledger.carried(&path_app) => {
                        if self.left_out_behind(&path_app, left) {
                            note_outcome(Ok(true), remains, first_failure);
                            continue;
                        }
                        let look = self.link_as_carried(ledger, dir, &path_app, entry, rows).await;
                        // A stop cuts the look short, so its answer says nothing then.
                        if self.halts() {
                            return Advanced::Halted;
                        }
                        match look {
                            Err(e) => Err(e),
                            Ok(LinkNow::Gone) => {
                                self.removals.asked_for(std::slice::from_ref(&path_app.into_owned()));
                                left.read_gone = true;
                                Ok(false)
                            }
                            Ok(LinkNow::There(StillThe::Changed)) => {
                                left.changed += 1;
                                Ok(true)
                            }
                            Ok(LinkNow::There(StillThe::CantTell)) => {
                                left.unproven += 1;
                                Ok(true)
                            }
                            Ok(LinkNow::There(StillThe::Same)) => {
                                self.remove_entry(&path_app).await.at_source(&*path_app).map(|()| false)
                            }
                        }
                    }
                    Ok(EntryKind::Directory | EntryKind::Symlink) => {
                        left.appeared += 1;
                        Ok(true)
                    }
                    Ok(EntryKind::File) => match ledger.files.get(&*path_app) {
                        // An OS junk file the move left out (#314, #1305): this folder's
                        // own metadata, so it goes if the folder does.
                        None if ledger.os_junk.leaves_out_str(&entry.name.wire(), false) => {
                            husk_app.push(path_app.into_owned());
                            Ok(false)
                        }
                        None => {
                            left.appeared += 1;
                            Ok(true)
                        }
                        // By the row alone: the last look asks the disk too.
                        Some(before) => match before
                            .compare_with_a_row(&Stamp::of_source_since(before, &**self.volume, &path_app, entry).await)
                        {
                            StillThe::Changed => {
                                left.changed += 1;
                                Ok(true)
                            }
                            StillThe::CantTell if before.knows_all_but_its_date() => {
                                if self.undated.is_some() {
                                    // Its last look asks about its copy too (`last_look.rs`).
                                    doomed_app.push(path_app.into_owned());
                                    Ok(false)
                                } else {
                                    left.unproven += 1;
                                    left.undated.push(path_app.into_owned());
                                    Ok(true)
                                }
                            }
                            StillThe::CantTell => {
                                left.unproven += 1;
                                Ok(true)
                            }
                            StillThe::Same
                                if self
                                    .held
                                    .is_some_and(|held| !held.holds_listed_flags(&**self.volume, entry)) =>
                            {
                                left.not_held += 1;
                                Ok(true)
                            }
                            StillThe::Same => {
                                doomed_app.push(path_app.into_owned());
                                Ok(false)
                            }
                        },
                    },
                }
            };
            note_outcome(outcome, remains, first_failure);
        }
        Advanced::Decided
    }

    /// Every entry of `level` is decided: deletes what it cleared, then the
    /// folder itself if nothing stays. `Ok(true)` means something stays under
    /// it, so the folder above keeps it.
    async fn finish(&self, ledger: &SourceLedger, level: SweepLevel, left: &mut FolderLeftovers) -> Result<bool, Cut> {
        let SweepLevel {
            dir_app,
            opened,
            mut rows,
            mut remains,
            mut first_failure,
            doomed_app,
            husk_app,
            ..
        } = level;
        let volume = self.volume;
        let together = match self.undated {
            // Their copies are looked at first, and that look may not get old.
            Some(_) => going_together(&**volume).min(LOOKED_AT_TOGETHER),
            None => going_together(&**volume),
        };
        for (nth, group) in doomed_app.chunks(together).enumerate() {
            if self.halts() {
                return Err(Cut::Halted);
            }
            let later = &doomed_app[nth * together + group.len()..];
            let held = self.held_among(group, later, left).await?;
            remains |= held.len() < group.len();
            let mut notes = Notes {
                left: &mut *left,
                remains: &mut remains,
                first_failure: &mut first_failure,
            };
            self.take_group(ledger, &dir_app, &held, &mut rows, &mut notes).await?;
        }

        if remains {
            return match first_failure {
                Some(failure) => Err(failure.into()),
                None => Ok(true),
            };
        }
        // Asked only now: what's in the folder doesn't depend on it, and its own tags can change
        // while the files go.
        if let Some(held) = self.held
            && !held.holds_folder(&**volume, &dir_app).await.at_source(&*dir_app)?
        {
            left.not_held += 1;
            return Ok(true);
        }
        // Everything the move carried is gone, so the folder goes too, and the
        // OS junk files it held with it: ❌ never a husk folder in the source.
        // A junk file the source won't let go of (`junk_volume_delete_refused`:
        // Explorer holding `Thumbs.db`, an open `.nfs*`, a share's sharing
        // violation) stays, and so does its folder, with no error (#1305).
        let mut held = false;
        for request in husk_app.chunks(self.batch()) {
            if self.halts() {
                return Err(Cut::Halted);
            }
            for (path, result) in request.iter().zip(volume.delete_files(request).await) {
                match result {
                    Ok(()) => {}
                    Err(VolumeError::NotFound(_)) => left.read_gone = true,
                    Err(e) if junk_volume_delete_refused(&e) => {
                        log::info!(
                            "move sweep: the source kept a skipped junk file, so its folder stays ({error})",
                            error = LogError(&e)
                        );
                        held = true;
                    }
                    Err(e) => return Err(PathedVolumeError::new(PathRole::Source, path, e).into()),
                }
            }
        }
        if held {
            return Ok(true);
        }
        if self.undated.is_some() && !self.is_empty_now(&dir_app).await? {
            return Ok(true);
        }
        // Nothing asks about a Cancel here: the folder is empty, so all of it moved, and
        // the count of what's still in place has to say so (the module doc).
        //
        // ❗ As a folder, never `delete`: once such a folder's last file goes, a
        // plain delete finds only a file of its name, which the move never copied.
        self.removals.asked_for(std::slice::from_ref(&dir_app));
        let answer = volume.delete_directory(&dir_app, None).await;
        self.removals.answered(&dir_app, &answer);
        match answer {
            // A folder that only existed through what was in it (an object
            // store's prefix with no marker) went with its last file.
            Ok(()) => {
                opened.gone();
                Ok(false)
            }
            // A prefix-only folder legitimately reads so; a local one that left
            // does too, and only the mount table tells them apart.
            Err(VolumeError::NotFound(_)) => {
                left.read_gone = true;
                opened.gone();
                Ok(false)
            }
            Err(e) => Err(PathedVolumeError::new(PathRole::Source, &dir_app, e).into()),
        }
    }
}

impl Sweep<'_> {
    /// Whether `dir` lists nothing at all right now, sidecars and OS junk included. Some servers delete
    /// a folder with whatever it holds.
    async fn is_empty_now(&self, dir: &AppPath) -> Result<bool, PathedVolumeError> {
        match self.volume.list_directory(dir, None).await {
            Ok(rows) => Ok(rows.is_empty() && self.may_still_take()),
            // Gone, which its delete finds out.
            Err(VolumeError::NotFound(_)) => Ok(true),
            Err(e) => Err(e).at_source(dir),
        }
    }

    /// Whether nothing speaks against a delete here that no file's own look would show: undated
    /// originals go only over the connection their move had. Asked right before each request.
    fn may_still_take(&self) -> bool {
        self.undated.is_none_or(UndatedCheck::is_on_the_same_connection)
    }
}

/// Folds one entry's outcome into its level's: something that stays keeps the
/// folder, and the FIRST failure is the one reported, with its own path.
fn note_outcome(
    outcome: Result<bool, PathedVolumeError>,
    remains: &mut bool,
    first_failure: &mut Option<PathedVolumeError>,
) {
    match outcome {
        Ok(stays) => *remains |= stays,
        Err(e) => {
            log::warn!(
                target: "move",
                "source sweep: couldn't remove {}: {}",
                LogPrivate::path(&e.path),
                LogError(&e.error)
            );
            *remains = true;
            first_failure.get_or_insert(e);
        }
    }
}

/// What a move into a zip asks before anything goes.
impl Sweep<'_> {
    /// The ones among `files` that may go; the others are counted in `left`. `later`: the files
    /// whose turn comes after them.
    async fn held_among<'f>(
        &self,
        files: &'f [AppPathBuf],
        later: &[AppPathBuf],
        left: &mut FolderLeftovers,
    ) -> Result<Cow<'f, [AppPathBuf]>, PathedVolumeError> {
        let Some(held) = self.held else {
            return Ok(Cow::Borrowed(files));
        };
        let mut going = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            let next = files[index + 1..].iter().chain(later);
            if held.holds_file(&**self.volume, file, next).await.at_source(file)? {
                going.push(file.clone());
            } else {
                left.not_held += 1;
            }
        }
        Ok(Cow::Owned(going))
    }
}

/// What one move's sweeps ask about an original before it goes.
#[derive(Clone, Copy)]
pub(crate) struct Sparing<'s> {
    /// What the zip holds, for a move into one; `None` for a move between drives.
    pub(crate) held: Option<&'s HeldByArchive<'s>>,
    /// For the delete a person asked for after a move: what may go without a date.
    pub(crate) undated: Option<&'s UndatedCheck<'s>>,
    /// A merge's Skips, which stay.
    pub(crate) skipped: &'s HashSet<AppPathBuf>,
    /// What the person agreed to unlock.
    pub(crate) locked: &'s LockedPlan,
}

/// Removes one moved top-level source from what the move carried, but for what
/// `sparing` keeps and whatever appeared or changed since. Answers what stayed.
///
/// A share that drops under the sweep is waited for, and the sweep runs again
/// from the top (`../volume_outage.rs::through_outages`). That's safe because
/// every run re-lists and re-stamps what it's about to delete: a file saved
/// over while the share was out no longer matches the ledger and stays, and
/// one already deleted isn't listed. The one delete a re-run can't re-check by
/// listing, the top-level item's own, reads a `NotFound` after a wait as the
/// delete the drop swallowed (the server performed it), so done.
///
/// Each run stops at a Cancel, and a Pause ends one too: the next starts from the
/// top on the Resume. `removals` collects what went, for a move that stops here.
pub(crate) async fn sweep_carried_source(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    carried: &CarriedSource,
    sparing: Sparing<'_>,
    removals: &Removals<'_>,
) -> Result<Swept, PathedVolumeError> {
    let Sparing {
        held,
        undated,
        skipped,
        locked,
    } = sparing;
    // The copies' volume too: a file goes only once its copy answered.
    let volumes: Vec<&Arc<dyn Volume>> = std::iter::once(volume)
        .chain(undated.map(|check| check.copies_on))
        .collect();
    let sweep = Sweep {
        state,
        volume,
        held,
        undated,
        removals,
        skipped,
        locked,
    };
    // Whether an earlier run met an outage, across every Pause since.
    let mut met_an_outage = false;
    let mut swept_before = false;
    loop {
        if state.stop_or_park_async().await {
            return Ok(Swept::Stopped);
        }
        let mut runs = 0_u32;
        let ended = through_outages(state, &volumes, || {
            met_an_outage |= runs > 0;
            // An answer from before a wait or a Pause says nothing about now.
            if let Some(held) = held.filter(|_| swept_before || runs > 0) {
                held.forget_answers();
            }
            runs += 1;
            // On the heap: a move's future has a size cap (`worker_stack_tests.rs`).
            Box::pin(sweep_once(&sweep, source, carried, met_an_outage))
        })
        .await;
        match ended {
            Ok(SweepRun::Through(left)) => return Ok(Swept::Through(left)),
            Ok(SweepRun::Halted) => swept_before = true,
            // The Cancel that ended an outage wait.
            Err(e) if state.work_stopped() && matches!(e.volume_error(), VolumeError::Cancelled(_)) => {
                return Ok(Swept::Stopped);
            }
            Err(e) => return Err(e),
        }
    }
}

/// One run of [`sweep_carried_source`]. `after_a_wait`: an earlier run met an
/// outage, so a top-level item already gone may be that run's own delete.
async fn sweep_once(
    sweep: &Sweep<'_>,
    source: &AppPath,
    carried: &CarriedSource,
    after_a_wait: bool,
) -> Result<SweepRun, PathedVolumeError> {
    let volume = sweep.volume;
    let delete_top_level = || async {
        if sweep.halts() {
            return Ok(SweepRun::Halted);
        }
        match sweep.remove_entry(source).await {
            Err(VolumeError::NotFound(_)) if after_a_wait => Ok(SweepRun::Through(FolderLeftovers {
                read_gone: true,
                ..FolderLeftovers::default()
            })),
            result => result
                .at_source(source)
                .map(|()| SweepRun::Through(FolderLeftovers::default())),
        }
    };
    match carried {
        CarriedSource::Folder(ledger) => match volume.entry_kind(source).await {
            // A selected link the walk followed: the link goes, its target stays. The
            // link stays too while something it leads to was left out.
            Ok(EntryKind::Symlink) => {
                let mut left = FolderLeftovers::default();
                if sweep.left_out_behind(source, &mut left) {
                    return Ok(SweepRun::Through(left));
                }
                delete_top_level().await
            }
            Ok(_) | Err(VolumeError::NotFound(_)) => sweep_moved_folder(sweep, source, ledger).await,
            Err(e) => Err(e).at_source(source),
        },
        CarriedSource::File(before) if let Some(check) = sweep.undated => {
            let kept = |undated| {
                Ok(SweepRun::Through(FolderLeftovers {
                    unproven: undated,
                    read_gone: undated == 0,
                    ..FolderLeftovers::default()
                }))
            };
            if !check.copy_stands(source).await.at_source(source)? {
                return kept(1);
            }
            let look = look_at_file(sweep, source, *before).await;
            if sweep.halts() {
                return Ok(SweepRun::Halted);
            }
            match look {
                Ok(FileNow::Undated) if sweep.may_still_take() => delete_top_level().await,
                // ❌ Not deleted by its name: what turns up there by then is nobody's to take.
                Ok(FileNow::Gone) if sweep.may_still_take() => {
                    sweep.removals.asked_for(std::slice::from_ref(&source.to_owned()));
                    kept(0)
                }
                Err(e) if ends_the_sweep(e.volume_error()) => Err(e),
                _ => kept(1),
            }
        }
        CarriedSource::File(before) => {
            let mut look = look_at_file(sweep, source, *before).await?;
            if let (Some(held), FileNow::Unchanged) = (sweep.held, &look) {
                if !held
                    .holds_file(&**volume, source, std::iter::empty())
                    .await
                    .at_source(source)?
                {
                    look = FileNow::NotHeld;
                } else {
                    // Asking took a while, and someone may have saved it meanwhile.
                    look = look_at_file(sweep, source, *before).await?;
                }
            }
            // A stop cuts a look short, so its answer says nothing then.
            if sweep.state.work_stopped() {
                return Ok(SweepRun::Halted);
            }
            let mut left = FolderLeftovers::default();
            match look {
                FileNow::Unchanged | FileNow::Gone => {}
                FileNow::Changed => left.changed = 1,
                FileNow::Unproven => left.unproven = 1,
                FileNow::Undated => {
                    left.unproven = 1;
                    left.undated.push(source.to_owned());
                }
                FileNow::NotHeld => left.not_held = 1,
            }
            if left != FolderLeftovers::default() {
                return Ok(SweepRun::Through(left));
            }
            let unlocked = sweep.locked.unlock_at(source);
            let ended = delete_top_level().await?;
            // A run that was halted leaves it, so its lock goes back on.
            if matches!(ended, SweepRun::Through(_)) {
                unlocked.gone();
            }
            Ok(ended)
        }
    }
}

/// The name of the folder a moved source's leftovers sit in, for the completion sentence
/// (`LeftInSource::note_named`): the source itself when it's a folder, the folder holding it
/// when it's a file, by its last name as a progress row shows it, or its whole text at a
/// root with none (`/`), as `Path::file_name` and `display` read them.
pub(crate) fn leftover_folder_name(source: &AppPath, source_is_dir: bool) -> String {
    let folder = if source_is_dir {
        source
    } else {
        source.parent().unwrap_or(source)
    };
    label_of(folder).unwrap_or_else(|| failed_path_text(folder))
}
