// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! Which folders the person opened in Cmdr, how often, and when: one small
//! `visits-{volume_id}.db` per drive in the app data dir.
//!
//! This is the person's own data. No scan can bring it back, so it lives apart from
//! every index and nothing that throws a cache away can name it. [`VisitStore`] owns,
//! opens, and deletes the files; the drive index is handed the counts and no more
//! (`cmdr_index::importance::VisitCounts`).
//!
//! ❗ [`VisitStore::forget_folder`], [`VisitStore::forget_drive`], and
//! [`VisitStore::forget_everything`] are the only things here that delete visits, and only a
//! person's own request may call them.
//!
//! ❗ [`VisitStore::set_counting`] is the person's (or their organization's) switch. Off, no
//! visit is written, whatever was told before.
//!
//! Depth: `DETAILS.md`.

mod file;
mod older_builds;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::normalize_for_comparison;
use cmdr_fs::volume::VolumeId;

/// Why a visit couldn't be kept, or a drive's visits couldn't be deleted.
#[derive(Debug, thiserror::Error)]
pub enum VisitStoreError {
    /// SQLite refused the statement or the file.
    #[error("visit store sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A file or folder couldn't be read, written, or removed.
    #[error("visit store io error: {0}")]
    Io(#[from] std::io::Error),
    /// An older build's visits were still moving over when the wait for them ran
    /// out, so deleting now could let the move bring them back. Asking again works.
    #[error("an older build's visits are still moving over")]
    StillMoving,
}

impl VisitStoreError {
    /// Whether SQLite says the file isn't a sound database (not one at all, or a
    /// corrupt one). Typed on the result code, never the message.
    fn is_corruption(&self) -> bool {
        matches!(
            self,
            VisitStoreError::Sqlite(rusqlite::Error::SqliteFailure(e, _))
                if matches!(e.code, rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)
        )
    }
}

/// How long a caller waits for an older build's visits to move over before going
/// ahead: far more than the move takes (about 100 KB per drive), short enough that a
/// stuck disk can't hold a scoring pass forever.
const MOVE_WAIT_CAP: Duration = Duration::from_secs(30);

/// Every drive's visits in one data dir. One per process, shared.
///
/// A visit is told ([`note`](Self::note), instant) and then written
/// ([`save`](Self::save), blocking). Between the two it waits in memory, where a save
/// the disk refuses leaves it for the next one, and where quitting picks it up
/// ([`save_before_quitting`](Self::save_before_quitting)).
///
/// Each call opens the drive's file, does its work, and closes it: visits come at the
/// pace a person opens folders, and nothing held open means nothing to let go of
/// before a delete (or, on Windows, before "Delete all Cmdr data" moves the folder).
pub struct VisitStore {
    data_dir: PathBuf,
    /// Held for each call's work, so a delete never meets an open connection of ours.
    turn: Mutex<()>,
    /// Visits told and not on disk yet. Held only to look or change, never over disk work.
    waiting: Mutex<Waiting>,
    /// Whether an older build's visits are moving over right now.
    moving: Mutex<bool>,
    moved: Condvar,
}

impl VisitStore {
    /// The visits kept in `data_dir`, counting from the start. Opens and creates nothing yet.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            turn: Mutex::new(()),
            waiting: Mutex::new(Waiting::default()),
            moving: Mutex::new(false),
            moved: Condvar::new(),
        }
    }

    /// Move the visits older builds kept inside an `importance-{id}.db` in the data
    /// dir into each drive's own file, on a thread of its own (`older_builds.rs`).
    /// `index_dir` is where this build's index keeps its caches, which tells an older
    /// build's file from this build's own when a host keeps both in one folder.
    ///
    /// Marked as moving before it returns, and everything else here waits for it.
    ///
    /// ⚠️ Safe only while the host holds the data dir's instance lock: no other process
    /// may have these files open.
    pub fn move_older_builds_visits_in(self: &Arc<Self>, index_dir: &Path) {
        *self.moving.lock_ignore_poison() = true;
        let done = MoveDone(Arc::clone(self));
        let index_shares_the_dir = index_dir == self.data_dir;
        let spawned = std::thread::Builder::new().name("visits-move".into()).spawn(move || {
            older_builds::move_visits(&done.0.data_dir, index_shares_the_dir).log();
        });
        // A failed spawn drops the closure, and `MoveDone` with it.
        if let Err(e) = spawned {
            log::warn!(target: "visits", "couldn't start moving older visits over; the next launch does it: {e}");
        }
    }

    /// Block until older visits have finished moving over, at most 30 s. Instant when
    /// none are. Blocking threads only.
    pub fn wait_until_settled(&self) {
        if !self.settled() {
            log::warn!(target: "visits", "older visits still moving over after {MOVE_WAIT_CAP:?}; going ahead");
        }
    }

    /// Wait for a move; false when the cap ran out first.
    fn settled(&self) -> bool {
        let moving = self.moving.lock_ignore_poison();
        let (still_moving, _) = self
            .moved
            .wait_timeout_while(moving, MOVE_WAIT_CAP, |moving| *moving)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !*still_moving
    }

    /// Whether visits are counted from now on.
    ///
    /// ❗ Off means no visit is written once this returns: those still waiting are dropped, and
    /// a save under way has stopped. What's on disk stays, and still reads. Blocking for as long
    /// as that save's drive takes.
    pub fn set_counting(&self, counting: bool) {
        {
            let mut waiting = self.waiting.lock_ignore_poison();
            waiting.off = !counting;
            if counting {
                return;
            }
            waiting.visits.clear();
        }
        // Whoever holds the turn may be writing visits it took before; it stops at the next drive.
        drop(self.turn.lock_ignore_poison());
    }

    /// Whether visits are counted now.
    pub fn is_counting(&self) -> bool {
        !self.waiting.lock_ignore_poison().off
    }

    /// Take note that the person opened `path` on `volume_id` at `at_secs` (Unix
    /// seconds), in memory: instant, any thread. `path` is in the drive's index path
    /// space, which is where the scorer looks it up.
    ///
    /// True when nobody has been asked to [`save`](Self::save) yet, so the caller has to.
    /// Always false while visits aren't counted ([`set_counting`](Self::set_counting)). A burst answers true once, which is what keeps a slow disk from holding a thread
    /// per visit.
    #[must_use = "true means this caller has to save"]
    pub fn note(&self, volume_id: &VolumeId, path: &str, at_secs: u64) -> bool {
        let mut waiting = self.waiting.lock_ignore_poison();
        if waiting.off {
            return false;
        }
        waiting
            .visits
            .entry(volume_id.clone())
            .or_default()
            .entry(path.to_string())
            .or_default()
            .and_then(Visits { count: 1, at_secs });
        !std::mem::replace(&mut waiting.save_asked, true)
    }

    /// Write every visit still waiting. `Ok` means they're on disk. Blocking.
    ///
    /// Every drive is attempted; the first refusal comes back. A refused drive's visits
    /// go on waiting, for the next visit's save or for quitting.
    pub fn save(&self) -> Result<(), VisitStoreError> {
        self.wait_until_settled();
        let _turn = self.turn.lock_ignore_poison();
        let due = {
            let mut waiting = self.waiting.lock_ignore_poison();
            waiting.save_asked = false;
            std::mem::take(&mut waiting.visits)
        };
        let mut outcome = Ok(());
        for (volume_id, visits) in due {
            if !self.is_counting() {
                break;
            }
            if let Err(e) = file::add(&file::path_of(&self.data_dir, &volume_id), &visits) {
                self.wait_again(volume_id, visits);
                outcome = outcome.and(Err(e));
            }
        }
        outcome
    }

    /// Put `visits` back among the waiting ones, behind any told since.
    fn wait_again(&self, volume_id: VolumeId, visits: HashMap<String, Visits>) {
        let mut waiting = self.waiting.lock_ignore_poison();
        if waiting.off {
            return;
        }
        let since = waiting.visits.insert(volume_id.clone(), visits).unwrap_or_default();
        let all = waiting.visits.entry(volume_id).or_default();
        for (path, later) in since {
            all.entry(path).or_default().and_then(later);
        }
    }

    /// Write what's still waiting, and let a save under way finish, for at most `cap`:
    /// a stuck disk must not hold up quitting. False when the time ran out or a file
    /// refused, so visits may be lost.
    pub fn save_before_quitting(self: &Arc<Self>, cap: Duration) -> bool {
        let (done, saved) = std::sync::mpsc::channel();
        let store = Arc::clone(self);
        let spawned = std::thread::Builder::new().name("visits-quit".into()).spawn(move || {
            let outcome = store.save();
            if let Err(e) = &outcome {
                log::warn!(target: "visits", "visits not saved before quitting: {e}");
            }
            // The one listening may have run out of time.
            let _ = done.send(outcome.is_ok());
        });
        spawned.is_ok() && saved.recv_timeout(cap).unwrap_or(false)
    }

    /// [`note`](Self::note) and [`save`](Self::save) in one.
    #[cfg(test)]
    pub(crate) fn record(&self, volume_id: &VolumeId, path: &str, at_secs: u64) -> Result<(), VisitStoreError> {
        let _asked = self.note(volume_id, path, at_secs);
        self.save()
    }

    /// How often each folder of `volume_id` was opened, and when last (Unix seconds), by
    /// its path in the drive's index path space. Empty for a drive with no visits, and for a
    /// file that can't be read right now (which only logs: a missing signal, not a failure).
    /// Creates nothing. Blocking.
    pub fn visits(&self, volume_id: &VolumeId) -> HashMap<String, (u32, u64)> {
        self.wait_until_settled();
        let _turn = self.turn.lock_ignore_poison();
        file::read_visits(&file::path_of(&self.data_dir, volume_id)).unwrap_or_else(|e| {
            log::warn!(target: "visits", "the visits of '{volume_id}' can't be read: {e}");
            HashMap::new()
        })
    }

    /// [`visits`](Self::visits) without the times.
    #[cfg(test)]
    pub(crate) fn counts(&self, volume_id: &VolumeId) -> HashMap<String, u32> {
        let visits = self.visits(volume_id).into_iter();
        visits.map(|(path, (count, _))| (path, count)).collect()
    }

    /// Delete everything kept about how often `path` on `volume_id` was opened: its row, its
    /// row in an older build's combined store that hasn't moved yet, and visits still waiting
    /// to be written. `path` is as [`note`](Self::note) takes it. The folders below it keep
    /// theirs, and the next visit counts from one.
    ///
    /// ❗ Only for a person who asked to forget this folder. ❌ Never for an agent's request.
    ///
    /// `Ok` means it's gone from the disk. Nothing to forget is `Ok` too. Blocking.
    pub fn forget_folder(&self, volume_id: &VolumeId, path: &str) -> Result<(), VisitStoreError> {
        if !self.settled() {
            return Err(VisitStoreError::StillMoving);
        }
        let _turn = self.turn.lock_ignore_poison();
        let key = normalize_for_comparison(path);
        if let Some(waiting) = self.waiting.lock_ignore_poison().visits.get_mut(volume_id) {
            waiting.retain(|path, _| normalize_for_comparison(path) != key);
        }
        // The older store first: were it to refuse after the row went, its next move would
        // bring the row back.
        older_builds::forget_in_combined_store(&self.data_dir, volume_id, &key)?;
        file::forget(&file::path_of(&self.data_dir, volume_id), &key)
    }

    /// Delete everything kept about which folders of `volume_id` the person opened: the
    /// file, an older build's combined one, any damaged copy set aside, and visits still
    /// waiting to be written.
    ///
    /// ❗ Only for a person who asked to forget this drive. ❌ Never for clearing,
    /// rebuilding, or evicting an index, and ❌ never for an agent's request.
    ///
    /// Every file is attempted even when one refuses; the first refusal comes back. Blocking.
    pub fn forget_drive(&self, volume_id: &VolumeId) -> Result<(), VisitStoreError> {
        if !self.settled() {
            return Err(VisitStoreError::StillMoving);
        }
        let _turn = self.turn.lock_ignore_poison();
        self.waiting.lock_ignore_poison().visits.remove(volume_id);
        let older = older_builds::delete_combined_store(&self.data_dir, volume_id);
        let own = file::delete_all_of(&self.data_dir, volume_id);
        older.and(own)
    }

    /// Delete everything kept about which folders the person opened, on every drive, connected
    /// or not: what [`forget_drive`](Self::forget_drive) deletes, for each.
    ///
    /// ❗ Only for a person who asked to delete it all. ❌ Never because an organization turned
    /// counting off, and ❌ never for an agent's request.
    ///
    /// Every file is attempted even when one refuses; the first refusal comes back. Blocking.
    pub fn forget_everything(&self) -> Result<(), VisitStoreError> {
        if !self.settled() {
            return Err(VisitStoreError::StillMoving);
        }
        let _turn = self.turn.lock_ignore_poison();
        self.waiting.lock_ignore_poison().visits.clear();
        let mut outcome = Ok(());
        for volume_id in older_builds::drives_to_forget(&self.data_dir)? {
            outcome = outcome.and(older_builds::delete_combined_store(&self.data_dir, &volume_id));
        }
        for volume_id in file::drives_in(&self.data_dir)? {
            outcome = outcome.and(file::delete_all_of(&self.data_dir, &volume_id));
        }
        outcome
    }

    /// Give `from`'s visits to `to`: a saved server moved to a new address, which is a new id.
    /// Left behind, they'd be out of reach of a later [`forget_drive`](Self::forget_drive).
    /// Visits `to` already has are added to.
    ///
    /// No visit is counted here, so this works while counting is off too. A damaged copy set
    /// aside is deleted with the file it came from. Blocking.
    pub fn follow_moved_drive(&self, from: &VolumeId, to: &VolumeId) -> Result<(), VisitStoreError> {
        if from == to {
            return Ok(());
        }
        if !self.settled() {
            return Err(VisitStoreError::StillMoving);
        }
        let _turn = self.turn.lock_ignore_poison();
        let waited = self.waiting.lock_ignore_poison().visits.remove(from);
        if let Some(visits) = waited {
            self.wait_again(to.clone(), visits);
        }
        file::hand_over(&self.data_dir, from, to)
    }
}

/// Visits told and not on disk yet, by drive and then by folder, so what waits on a
/// disk that refuses stays as small as the folders the person opened meanwhile.
#[derive(Default)]
struct Waiting {
    visits: HashMap<VolumeId, HashMap<String, Visits>>,
    /// Whether somebody already has a [`VisitStore::save`] to make for these.
    save_asked: bool,
    /// Whether the person or their organization turned counting off.
    off: bool,
}

/// How often a folder was opened, and when last.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Visits {
    pub(crate) count: u32,
    pub(crate) at_secs: u64,
}

impl Visits {
    /// Add `later` ones.
    fn and_then(&mut self, later: Self) {
        self.count = self.count.saturating_add(later.count);
        self.at_secs = later.at_secs;
    }
}

/// Ends the move when dropped, a panic included.
struct MoveDone(Arc<VisitStore>);

impl Drop for MoveDone {
    fn drop(&mut self) {
        *self.0.moving.lock_ignore_poison() = false;
        self.0.moved.notify_all();
    }
}

#[cfg(test)]
mod tests;
