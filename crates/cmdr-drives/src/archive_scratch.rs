//! The host's answer to `VolumeHost::scratch`: where an archive inside an archive
//! is unpacked before it parses (`cmdr-archive`'s `volume_local_copy.rs`), where a
//! phone's file waits on its way back to the same phone (`cmdr-mtp`'s
//! `volume/through_scratch.rs`), and how much either may take.
//!
//! - **Per instance**: under `<app data dir>/nested-archives/`, so side-by-side
//!   dev, prod, and worktree instances never reap each other's live copies. Before
//!   [`init_archive_scratch_dir`] (a test binary) it falls back to the temp folder it's made with.
//! - **One budget for every live copy**, the viewer's kept-copies rule
//!   (`cmdr_local::space::budget_at`: the smaller of 1% of the drive and 10%
//!   of its free space), measured at each reservation. A stack of nested archives
//!   and a zip bomb one level down share it, so neither can fill the disk.
//! - **A phone's copy has a budget of its own**: all the drive's free space but
//!   [`KEPT_FREE_BY_COPIES`]. A person asked for it, and a video is easily past 1%
//!   of a small drive. It never takes from the archives' budget, nor they from it.
//! - **Each copy's folder goes when its archive volume drops** (the archive LRU),
//!   and the startup reaper removes any `.cmdr-nested-*` folder a crash left.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use cmdr_fs::volume::host::scratch::{ScratchDir, ScratchRefusal, ScratchSpace};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;

/// Every copy's folder starts with this, so the reaper can only ever touch ours.
const COPY_DIR_PREFIX: &str = ".cmdr-nested-";

/// What a phone's copy leaves free on the drive, so passing a big video through
/// never fills the disk the person is working on.
const KEPT_FREE_BY_COPIES: u64 = 1024 * 1024 * 1024;

/// What the drive `dir` is on can spare for copies passing through: its free
/// space, purgeable space counted as Finder does, less [`KEPT_FREE_BY_COPIES`].
/// Zero when the drive can't be asked.
fn spare_at(dir: &std::path::Path) -> u64 {
    cmdr_local::space::get_space_info_for_path(dir)
        .ok()
        .and_then(|space| space.available_bytes())
        .unwrap_or(0)
        .saturating_sub(KEPT_FREE_BY_COPIES)
}

/// The OS-temp fallback's folder name, before [`init_archive_scratch_dir`] runs.
const DEFAULT_DIRNAME: &str = "cmdr-nested-archives";

static SCRATCH_DIR: LazyLock<RwLock<Option<PathBuf>>> = LazyLock::new(|| RwLock::new(None));

/// Records the per-instance scratch dir and reaps any copy a crash left in it.
/// Called once at startup from `lib.rs` with `<app_data_dir>/nested-archives`.
pub fn init_archive_scratch_dir(dir: PathBuf) {
    reap_orphan_copies(&dir);
    *SCRATCH_DIR.write_ignore_poison() = Some(dir);
}

fn scratch_dir(fallback: &std::path::Path) -> PathBuf {
    SCRATCH_DIR
        .read_ignore_poison()
        .clone()
        .unwrap_or_else(|| fallback.join(DEFAULT_DIRNAME))
}

/// Removes every `.cmdr-nested-*` folder in `dir`. Best-effort: an unreadable dir
/// or a failed remove is logged and skipped, never fatal.
pub(crate) fn reap_orphan_copies(dir: &std::path::Path) {
    let Ok(entries) = cmdr_fs::dir_read::read_dir(dir) else {
        return; // Not made yet (first run): nothing to reap.
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(COPY_DIR_PREFIX)
            && let Err(e) = cmdr_fs::dir_read::remove_dir_all(entry.path())
        {
            log::debug!(
                target: "cmdr_lib::archive_scratch",
                "could not reap {}: {e}",
                cmdr_fs::log_private::LogPrivate::dir_path(&entry.path())
            );
        }
    }
}

/// One kind of reservation's limit and what's held against it.
struct Budget {
    /// Bytes held by reservations still alive.
    reserved: Arc<Mutex<u64>>,
    /// The budget for a scratch dir, by drive; a seam so a test can set it.
    at: fn(&std::path::Path) -> u64,
}

impl Budget {
    fn new(at: fn(&std::path::Path) -> u64) -> Self {
        Self {
            reserved: Arc::new(Mutex::new(0)),
            at,
        }
    }
}

/// The app's [`ScratchSpace`]: for each kind of copy, one budget across every live reservation.
pub struct AppArchiveScratch {
    /// What nested archives may take, and hold now.
    archives: Budget,
    /// What copies passing through may take, and hold now. The bytes a running
    /// copy already wrote count twice (as held, and as gone from the drive's free
    /// space), so a second one alongside may be refused early, ❌ never late.
    copies: Budget,
    /// The temp folder the copies go under before [`init_archive_scratch_dir`].
    fallback: PathBuf,
}

impl AppArchiveScratch {
    /// With nothing reserved yet. `fallback` is the temp folder copies go under until
    /// [`init_archive_scratch_dir`].
    pub fn new(fallback: PathBuf) -> Self {
        Self::with_budgets(cmdr_local::space::budget_at, spare_at, fallback)
    }

    fn with_budgets(
        archives: fn(&std::path::Path) -> u64,
        copies: fn(&std::path::Path) -> u64,
        fallback: PathBuf,
    ) -> Self {
        Self {
            archives: Budget::new(archives),
            copies: Budget::new(copies),
            fallback,
        }
    }

    fn reserve_in(&self, from: &Budget, root: PathBuf, size: Option<u64>) -> Result<ScratchDir, ScratchRefusal> {
        std::fs::create_dir_all(&root).map_err(|e| {
            log::warn!(target: "cmdr_lib::archive_scratch", "no scratch dir: {e}");
            ScratchRefusal::Unavailable
        })?;
        let budget = (from.at)(&root);
        let bytes = {
            let mut reserved = from.reserved.lock_ignore_poison();
            let left = budget.saturating_sub(*reserved);
            if let Some(size) = size
                && size > left
            {
                return Err(ScratchRefusal::TooLarge { size, cap: left });
            }
            let bytes = size.unwrap_or(left);
            *reserved += bytes;
            bytes
        };
        let hold = Hold {
            reserved: Arc::clone(&from.reserved),
            bytes,
        };
        let path = root.join(format!("{COPY_DIR_PREFIX}{}", uuid::Uuid::new_v4().simple()));
        if let Err(e) = std::fs::create_dir(&path) {
            log::warn!(target: "cmdr_lib::archive_scratch", "no folder for a scratch copy: {e}");
            return Err(ScratchRefusal::Unavailable);
        }
        Ok(ScratchDir::new(path, bytes, Some(Box::new(hold))))
    }
}

impl ScratchSpace for AppArchiveScratch {
    fn reserve(&self, size: Option<u64>) -> Result<ScratchDir, ScratchRefusal> {
        self.reserve_in(&self.archives, scratch_dir(&self.fallback), size)
    }

    fn reserve_for_copy(&self, size: u64) -> Result<ScratchDir, ScratchRefusal> {
        self.reserve_in(&self.copies, scratch_dir(&self.fallback), Some(size))
    }
}

/// Gives a reservation's bytes back to the budget when its folder is gone.
struct Hold {
    reserved: Arc<Mutex<u64>>,
    bytes: u64,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut reserved = self.reserved.lock_ignore_poison();
        *reserved = reserved.saturating_sub(self.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::TestDir;

    fn budget_of_100(_: &std::path::Path) -> u64 {
        100
    }

    #[test]
    fn reservations_share_one_budget_and_give_it_back() {
        let dir = TestDir::new("archive-scratch");
        let scratch = AppArchiveScratch::with_budgets(budget_of_100, |_| 1_000, dir.to_path_buf());
        let first = scratch
            .reserve_in(&scratch.archives, dir.to_path_buf(), Some(60))
            .expect("fits");
        assert!(first.path().is_dir());
        assert_eq!(first.cap(), 60);

        let refused = scratch.reserve_in(&scratch.archives, dir.to_path_buf(), Some(50));
        assert!(matches!(refused, Err(ScratchRefusal::TooLarge { size: 50, cap: 40 })));

        // An unknown size gets what's left, so the writer's cap still holds it.
        let unknown = scratch
            .reserve_in(&scratch.archives, dir.to_path_buf(), None)
            .expect("the rest");
        assert_eq!(unknown.cap(), 40);

        let first_path = first.path().to_path_buf();
        drop(first);
        drop(unknown);
        assert!(!first_path.exists(), "the folder goes with its guard");
        assert_eq!(*scratch.archives.reserved.lock_ignore_poison(), 0);
    }

    /// A phone's video is past what an archive may take, and neither eats the other's room.
    #[test]
    fn a_copy_passing_through_has_its_own_budget() {
        let dir = TestDir::new("archive-scratch");
        let scratch = AppArchiveScratch::with_budgets(budget_of_100, |_| 1_000, dir.to_path_buf());
        let copy = scratch
            .reserve_in(&scratch.copies, dir.to_path_buf(), Some(900))
            .expect("the drive has room");
        assert_eq!(copy.cap(), 900);
        scratch
            .reserve_in(&scratch.archives, dir.to_path_buf(), Some(100))
            .expect("an archive still has all of its own");
        let refused = scratch.reserve_in(&scratch.copies, dir.to_path_buf(), Some(200));
        assert!(matches!(refused, Err(ScratchRefusal::TooLarge { size: 200, cap: 100 })));

        drop(copy);
        assert_eq!(*scratch.copies.reserved.lock_ignore_poison(), 0);
    }

    #[test]
    fn the_reaper_removes_only_our_folders() {
        let dir = TestDir::new("archive-scratch");
        let ours = dir.join(".cmdr-nested-abc");
        let theirs = dir.join("keep-me");
        std::fs::create_dir(&ours).expect("mkdir");
        std::fs::create_dir(&theirs).expect("mkdir");

        reap_orphan_copies(&dir);

        assert!(!ours.exists());
        assert!(theirs.exists());
    }
}
