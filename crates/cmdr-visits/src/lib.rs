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
//! (`cmdr_index::importance::scheduler::VisitCounts`).
//!
//! ❗ [`VisitStore::forget_drive`] is the only thing here that deletes visits, and
//! only a person's own request may call it.
//!
//! Depth: `DETAILS.md`.

mod file;
mod older_builds;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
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
/// Each call opens the drive's file, does its work, and closes it: visits come at the
/// pace a person opens folders, and nothing held open means nothing to let go of
/// before a delete (or, on Windows, before "Delete all Cmdr data" moves the folder).
pub struct VisitStore {
    data_dir: PathBuf,
    /// Held for each call's work, so a delete never meets an open connection of ours.
    turn: Mutex<()>,
    /// Whether an older build's visits are moving over right now.
    moving: Mutex<bool>,
    moved: Condvar,
}

impl VisitStore {
    /// The visits kept in `data_dir`. Opens and creates nothing yet.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            turn: Mutex::new(()),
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

    /// Record that the person opened `path` on `volume_id` at `at_secs` (Unix
    /// seconds). `path` is in the drive's index path space, which is where the scorer
    /// looks it up. `Ok` means the visit is on disk. Blocking.
    pub fn record(&self, volume_id: &VolumeId, path: &str, at_secs: u64) -> Result<(), VisitStoreError> {
        self.wait_until_settled();
        let _turn = self.turn.lock_ignore_poison();
        let conn = file::open_for_writing(&file::path_of(&self.data_dir, volume_id))?;
        file::bump(&conn, path, at_secs)
    }

    /// How often each folder of `volume_id` was opened. Empty for a drive with no
    /// visits, and for a file that can't be read right now (which only logs: a missing
    /// signal, not a failure). Creates nothing. Blocking.
    pub fn counts(&self, volume_id: &VolumeId) -> HashMap<String, u32> {
        self.wait_until_settled();
        let _turn = self.turn.lock_ignore_poison();
        file::read_counts(&file::path_of(&self.data_dir, volume_id)).unwrap_or_else(|e| {
            log::warn!(target: "visits", "the visits of '{volume_id}' can't be read: {e}");
            HashMap::new()
        })
    }

    /// Delete everything kept about which folders of `volume_id` the person opened: the
    /// file, an older build's combined one, and any damaged copy set aside.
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
        let older = older_builds::delete_combined_store(&self.data_dir, volume_id);
        let own = file::delete_all_of(&self.data_dir, volume_id);
        older.and(own)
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
