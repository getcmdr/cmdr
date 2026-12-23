//! The cross-volume move's source sweep: removing a top-level source once its
//! copy has landed.
//!
//! The sweep deletes a LEDGER, never a tree, the same rule the local
//! cross-filesystem sweep follows (`move_op/source_sweep.rs`). The copy walk
//! records every source file it carried, with what the source listing said about
//! it at the time ([`SourceStamp`]), and every source folder it walked. The sweep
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
//! - **Skipped**: a child a merge conflict resolved to Skip. The user asked for
//!   that, so it's not counted as news.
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
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::super::super::locked_sources::{LockedPlan, Unlocked};
use super::super::super::state::WriteOperationState;
use super::super::left_in_source::junk_volume_delete_refused;
use super::super::volume_outage::{OutageFailure, through_outages};
use super::listed_name::{label_of, listed_path};
use super::transfer_error::{AtPath, PathRole, PathedVolumeError, failed_path_text};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

/// What a source entry looked like to the move: its size, its mtime, and its
/// inode where the backend has one. Compared field by field, so a field a backend
/// never reports (an MTP device with no mtime, every non-local inode) drops out
/// of the comparison rather than failing it.
///
/// An mtime is sound here though the in-flight ledgers refuse one
/// (`../DETAILS.md` § "What the in-flight ledgers record"): both reads ask the
/// SAME backend about the SAME file the same way, so a coarse clock truncates
/// both alike and can't invent a change. What it can hide is a same-size save
/// inside one tick (the listing's clock is whole seconds); a local source's
/// inode covers the save-by-rename case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceStamp {
    size: Option<u64>,
    modified_at: Option<u64>,
    inode: Option<u64>,
}

impl SourceStamp {
    pub(super) fn of(entry: &FileEntry) -> Self {
        Self {
            size: entry.size,
            modified_at: entry.modified_at,
            inode: entry.inode,
        }
    }
}

/// What one top-level source's copy walk carried: the source files it copied
/// (with their stamps) and the source folders it listed.
// DEFAULT-OK: an empty ledger is a walk that has carried nothing yet, and a sweep
// over it removes nothing.
#[derive(Default)]
pub(crate) struct SourceLedger {
    /// Keyed by app path, compared as text: on Windows a `std::path` key reads
    /// a POSIX server's `a\b` as the file `b` in a folder `a`, and would vouch
    /// for that other file.
    files: HashMap<AppPathBuf, SourceStamp>,
    walked_dirs: HashSet<AppPathBuf>,
    /// What the walk left out (`WriteOperationState::os_junk`): a folder that
    /// holds nothing else once its carried files are gone goes WITH them.
    os_junk: OsJunkFiles,
}

impl SourceLedger {
    /// An empty ledger for a walk that leaves out `os_junk`.
    pub(crate) fn leaving_out(os_junk: OsJunkFiles) -> Self {
        Self {
            os_junk,
            ..Self::default()
        }
    }

    pub(super) fn record_walked_dir(&mut self, dir: AppPathBuf) {
        self.walked_dirs.insert(dir);
    }

    pub(super) fn record_carried_file(&mut self, file: AppPathBuf, stamp: SourceStamp) {
        self.files.insert(file, stamp);
    }

    /// Takes back a file the walk recorded as carried but never landed.
    pub(super) fn forget_carried_file(&mut self, file: &AppPath) {
        self.files.remove(file);
    }

    /// Whether the move carried this path, as a file or as a folder it walked.
    fn carried(&self, path: &AppPath) -> bool {
        self.files.contains_key(path) || self.walked_dirs.contains(path)
    }
}

/// What the sweep left in one source folder.
// DEFAULT-OK: zero is "the sweep has left nothing here yet", true of a sweep
// that hasn't run and of one that took everything.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FolderLeftovers {
    pub(crate) appeared: u32,
    pub(crate) changed: u32,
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

/// The originals a sweep asked its volume to remove, for the history of a move
/// that stopped partway: they're the ones an undo has to bring home.
///
/// ❗ Noted BEFORE each request and taken back only on a plain refusal or a
/// listing that still shows the file. A delete whose answer was lost with the
/// share, or was a server's own fault, may have happened, and a file someone else removed first has its only
/// copy at the destination. Missing either would leave the undo without that
/// file, while one listed here that never went is skipped by the undo's own check
/// (its old place is taken).
// DEFAULT-OK: no removals is a sweep that hasn't asked for any.
#[derive(Debug, Default)]
pub(crate) struct Removals(Mutex<HashSet<AppPathBuf>>);

impl Removals {
    fn asked_for(&self, files: &[AppPathBuf]) {
        self.0.lock_ignore_poison().extend(files.iter().cloned());
    }

    fn still_there(&self, file: &AppPath) {
        self.0.lock_ignore_poison().remove(file);
    }

    /// Whether `file` is gone from the source, as far as anyone can tell.
    pub(super) fn took(&self, file: &AppPath) -> bool {
        self.0.lock_ignore_poison().contains(file)
    }

    /// Reads the answer to a request for `file`.
    fn answered(&self, file: &AppPath, answer: &Result<(), VolumeError>) {
        // Gone, or nobody knows: a server's own fault (S3's 500) names no errno.
        let may_be_gone = |e: &VolumeError| {
            e.transport_fault().is_some()
                || matches!(
                    e,
                    VolumeError::NotFound(_)
                        | VolumeError::DeletePending(_)
                        | VolumeError::IoError { raw_os_error: None, .. }
                )
        };
        if answer.as_ref().is_err_and(|e| !may_be_gone(e)) {
            self.still_there(file);
        }
    }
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
                match sweep.finish(level, &mut left).await {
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
    removals: &'s Removals,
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
    next: usize,
    /// Something under the folder stays, so the folder does too.
    remains: bool,
    first_failure: Option<PathedVolumeError>,
    /// The files this level clears, deleted together once the level is read:
    /// one request per thousand on an object store (`Volume::delete_files`).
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
        answers
    }

    /// [`Self::remove_files`] for one entry, by its own delete (a link goes as the
    /// link, a picked file as itself).
    async fn remove_entry(&self, path: &AppPath) -> Result<(), VolumeError> {
        self.removals.asked_for(std::slice::from_ref(&path.to_owned()));
        let answer = self.volume.delete(path).await;
        self.removals.answered(path, &answer);
        answer
    }

    /// How many files go in one request: a Cancel waits for one request at most.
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
        let entries = match self.volume.list_directory_as_source(&dir_app).await {
            Ok(entries) => entries,
            Err(VolumeError::NotFound(_)) => {
                left.read_gone = true;
                return Ok(None);
            }
            Err(e) => return Err(e).at_source(&*dir_app),
        };
        Ok(Some(SweepLevel {
            dir_app,
            opened,
            entries,
            next: 0,
            remains: false,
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
                    Err(e) => Err(e),
                    Ok(EntryKind::Directory) if ledger.walked_dirs.contains(&*path_app) => {
                        return Advanced::Into(SweptFolder {
                            dir_app: path_app.into_owned(),
                        });
                    }
                    // A link the move carried goes as the link, ❌ never through it:
                    // on a backend whose listing follows links the walk copied what
                    // it points at, and that target is not the user's selection.
                    Ok(EntryKind::Symlink) if ledger.carried(&path_app) => {
                        if self.halts() {
                            return Advanced::Halted;
                        }
                        self.remove_entry(&path_app).await.at_source(&*path_app).map(|()| false)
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
                        Some(stamp) if *stamp != SourceStamp::of(entry) => {
                            left.changed += 1;
                            Ok(true)
                        }
                        Some(_) => {
                            doomed_app.push(path_app.into_owned());
                            Ok(false)
                        }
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
    async fn finish(&self, level: SweepLevel, left: &mut FolderLeftovers) -> Result<bool, Cut> {
        let SweepLevel {
            dir_app,
            opened,
            mut remains,
            mut first_failure,
            doomed_app,
            husk_app,
            ..
        } = level;
        let volume = self.volume;
        for request in doomed_app.chunks(self.batch()) {
            if self.halts() {
                return Err(Cut::Halted);
            }
            let unlocked: Vec<Unlocked> = request.iter().map(|path| self.locked.unlock_at(path)).collect();
            let results = self.remove_files(request).await;
            for ((path, result), unlocked) in request.iter().zip(results).zip(unlocked) {
                if result.is_ok() {
                    unlocked.gone();
                }
                note_outcome(result.at_source(path).map(|()| false), &mut remains, &mut first_failure);
            }
        }

        if remains {
            return match first_failure {
                Some(failure) => Err(failure.into()),
                None => Ok(true),
            };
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
        // Nothing asks about a Cancel here: the folder is empty, so all of it moved, and
        // the count of what's still in place has to say so (the module doc).
        //
        // ❗ As a folder, never `delete`: once such a folder's last file goes, a
        // plain delete finds only a file of its name, which the move never copied.
        match volume.delete_directory(&dir_app, None).await {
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

/// What a move carried out of one top-level source, for the sweep that removes
/// it once the destination is safe.
pub(crate) enum CarriedSource {
    /// A file, with its stamp from before its bytes were read. `None` when that
    /// stat failed, which proves nothing, so the sweep keeps the file.
    File(Option<SourceStamp>),
    /// A folder, with the ledger of what its walk listed and carried.
    Folder(SourceLedger),
}

/// Stamps one top-level source BEFORE a move reads it, for a caller whose copy
/// doesn't run through the merge walk (which records its own ledger as it
/// lists): an into-zip move reads its sources straight off the disk or through a
/// scratch pull. A folder is walked the way the sweep will list it, one
/// `list_directory` per folder.
///
/// Anything that turns up between this walk and the read goes into the move but
/// not into the ledger, so it stays in the source too: a duplicate, never a
/// loss.
pub(crate) async fn stamp_source(
    volume: &Arc<dyn Volume>,
    source: &AppPath,
) -> Result<CarriedSource, PathedVolumeError> {
    // Every folder below it is walked typed, each child as its own listing row names it.
    if volume.entry_kind(source).await.at_source(source)? != EntryKind::Directory {
        return Ok(CarriedSource::File(stamp_file(volume, source).await));
    }
    let mut ledger = SourceLedger::default();
    let mut pending: Vec<AppPathBuf> = vec![source.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in volume.list_directory_as_source(&dir).await.at_source(&*dir)? {
            let path = listed_path(&entry).at_source(&*dir)?.into_owned();
            match kind_of(volume, &entry, &path).await? {
                EntryKind::Directory => pending.push(path),
                EntryKind::File => ledger.record_carried_file(path, SourceStamp::of(&entry)),
                // A link is never walked through (it could loop, and a move
                // carries a link as itself); unrecorded, it stays in the source.
                EntryKind::Symlink => {}
            }
        }
        ledger.record_walked_dir(dir);
    }
    Ok(CarriedSource::Folder(ledger))
}

/// Removes one moved top-level source from what the move carried, sparing
/// `skipped` (a merge's Skips) and whatever appeared or changed since, and
/// unlocking what `locked` says the person agreed to. Answers what stayed.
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
    skipped: &HashSet<AppPathBuf>,
    locked: &LockedPlan,
    removals: &Removals,
) -> Result<Swept, PathedVolumeError> {
    let sweep = Sweep {
        state,
        volume,
        removals,
        skipped,
        locked,
    };
    // Whether an earlier run met an outage, across every Pause since.
    let mut met_an_outage = false;
    loop {
        if state.stop_or_park_async().await {
            return Ok(Swept::Stopped);
        }
        let mut runs = 0_u32;
        let ended = through_outages(state, &[volume], || {
            met_an_outage |= runs > 0;
            runs += 1;
            sweep_once(&sweep, source, carried, met_an_outage)
        })
        .await;
        match ended {
            Ok(SweepRun::Through(left)) => return Ok(Swept::Through(left)),
            Ok(SweepRun::Halted) => {}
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
            // A selected link the walk followed: the link goes, its target stays.
            Ok(EntryKind::Symlink) => delete_top_level().await,
            Ok(_) | Err(VolumeError::NotFound(_)) => sweep_moved_folder(sweep, source, ledger).await,
            Err(e) => Err(e).at_source(source),
        },
        CarriedSource::File(before) => {
            if file_is_unchanged(volume, source, *before).await? {
                let unlocked = sweep.locked.unlock_at(source);
                let ended = delete_top_level().await?;
                // A run that was halted leaves it, so its lock goes back on.
                if matches!(ended, SweepRun::Through(_)) {
                    unlocked.gone();
                }
                Ok(ended)
            } else {
                Ok(SweepRun::Through(FolderLeftovers {
                    changed: 1,
                    ..FolderLeftovers::default()
                }))
            }
        }
    }
}

/// The stamp of one top-level source FILE, read right before its copy so a save
/// during the copy counts as a change too. `None` when the stat fails.
pub(super) async fn stamp_file(volume: &Arc<dyn Volume>, file: &AppPath) -> Option<SourceStamp> {
    volume
        .get_metadata(file)
        .await
        .ok()
        .map(|entry| SourceStamp::of(&entry))
}

/// Whether a top-level source file still looks the way it did before its copy.
/// A stamp that couldn't be taken proves nothing and keeps the file. A file
/// already gone answers `true` and leaves the verdict to the delete.
async fn file_is_unchanged(
    volume: &Arc<dyn Volume>,
    file: &AppPath,
    before: Option<SourceStamp>,
) -> Result<bool, PathedVolumeError> {
    match volume.get_metadata(file).await {
        Ok(now) => Ok(before == Some(SourceStamp::of(&now))),
        Err(VolumeError::NotFound(_)) => Ok(true),
        Err(e) => Err(e).at_source(file),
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

/// What a listed entry is. A plain file is taken at the listing's word; anything
/// that might be a directory or a link asks `Volume::entry_kind`, because on some
/// backends a listing's `is_directory` is true for a link to a folder
/// (`../DETAILS.md` § "Symlinks are opaque to a move").
async fn kind_of(volume: &Arc<dyn Volume>, entry: &FileEntry, path: &AppPath) -> Result<EntryKind, PathedVolumeError> {
    if entry.is_directory || entry.is_symlink {
        volume.entry_kind(path).await.at_source(path)
    } else {
        Ok(EntryKind::File)
    }
}
