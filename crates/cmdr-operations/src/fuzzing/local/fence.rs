//! ❗ What keeps a program inside its own scratch folder. A program names real
//! paths, and the engine deletes and overwrites what they name, so nothing here
//! rests on the generator being right:
//!
//! - **No link leads out** ([`assert_links_stay_inside`], before every step):
//!   every link in the scratch folder holds a relative target with no `..`, so
//!   wherever a step carries it, it leads to something at or under the folder it
//!   sits in.
//! - **No operand is outside** ([`Fence::assert_holds`]): every path a step hands
//!   the engine sits in the scratch folder, through the links on its way too.
//! - **No write is outside** ([`Fence`] as the engine's `OwnWrites`): the engine
//!   announces a path BEFORE it writes there, and one outside the folder panics
//!   there and then, so the write never runs. The step then fails on
//!   [`Fence::assert_unbroken`].
//! - **No call on the volume is outside** (`fenced_volume.rs`): every path the
//!   engine's one volume is called with is checked before the call runs, so an
//!   undo, which acts through it, stays in, its removals included.
//! - **The neighbors are still there** (`world.rs::Disk::assert_neighbors_untouched`,
//!   after every step, before it's judged).

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use cmdr_fs::disk as fs;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::run::Moments;
use crate::host::OwnWrites;

/// What a breach's message starts with.
pub(super) const OUT_OF_BOUNDS: &str = "a program reached outside its scratch folder";

/// The scratch folder's edge, as the engine's `OwnWrites`, which is also where a step's fault comes in.
pub(super) struct Fence {
    root: PathBuf,
    /// `root` through every link on the way to it, what a resolved path is held to.
    real_root: PathBuf,
    /// The first path outside it the engine was about to write.
    broken: Mutex<Option<PathBuf>>,
    moments: Arc<Moments>,
}

impl Fence {
    /// A fence around `root`, telling `moments` of every write.
    pub(super) fn around(root: &Path, moments: Arc<Moments>) -> Self {
        Self {
            root: root.to_path_buf(),
            real_root: fs::canonicalize(root).expect("the scratch folder is there"),
            broken: Mutex::default(),
            moments,
        }
    }

    /// The scratch folder.
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// Whether `path` is inside, by its text and through every link on the way
    /// to it. The last name itself may be a link: an act on it is an act on the link.
    pub(super) fn holds(&self, path: &Path) -> bool {
        let Ok(under) = path.strip_prefix(&self.root) else {
            return false;
        };
        let plain = under.components().all(|part| matches!(part, Component::Normal(_)));
        // The nearest folder on the way that's there: what the rest is made in.
        let on_the_way = path
            .ancestors()
            .skip(1)
            .find_map(|folder| fs::canonicalize(folder).ok());
        plain && on_the_way.is_some_and(|folder| folder.starts_with(&self.real_root))
    }

    /// Panics unless `path` is inside: a step's operand, before the engine sees it.
    pub(super) fn assert_holds(&self, path: &Path) {
        assert!(
            path == self.root || self.holds(path),
            "{OUT_OF_BOUNDS}: a step names {}",
            path.display()
        );
    }

    /// Panics unless `path`, which the volume's `method` is called with, is inside.
    /// The scratch folder itself may be looked at, never removed or renamed.
    pub(super) fn hold_call(&self, method: &str, path: &Path) {
        let takes_it_away = method.starts_with("delete") || method == "rename";
        if !(self.holds(path) || (path == self.root && !takes_it_away)) {
            self.stop(path, method);
        }
    }

    /// Panics before the call that would act on `path`, on the thread about to
    /// make it: it never runs. The step then fails on [`Self::assert_unbroken`],
    /// also where the engine catches the panic.
    fn stop(&self, path: &Path, act: &str) -> ! {
        self.broken
            .lock_ignore_poison()
            .get_or_insert_with(|| path.to_path_buf());
        panic!("{OUT_OF_BOUNDS}: the engine was about to {act} {}", path.display());
    }

    /// Panics when the engine announced a write outside, or called the volume with a path there.
    pub(super) fn assert_unbroken(&self) {
        let broken = self.broken.lock_ignore_poison();
        assert!(
            broken.is_none(),
            "{OUT_OF_BOUNDS}: the engine was about to act on {broken:?}"
        );
    }
}

impl OwnWrites for Fence {
    fn announce(&self, path: &Path) {
        if !self.holds(path) {
            self.stop(path, "write");
        }
        let shown = path.strip_prefix(&self.root).unwrap_or(path);
        self.moments.pass(&format!("write {}", shown.display()));
        self.moments.take_the_name(path, shown);
    }

    fn refuses(&self, _path: &Path) -> bool {
        self.moments.refuse()
    }

    fn bad_spot(&self, source: &Path) -> Option<(u64, i32)> {
        self.moments.cant_read(source).then_some((0, crate::host::BAD_SPOT))
    }

    fn loses_the_answer(&self, _to: &Path) -> Option<bool> {
        self.moments.lose_the_answer()
    }
}

/// Whether a link holding `target` leads to something at or under its own
/// folder from wherever it's carried: a relative path that never climbs.
pub(super) fn stays_under_its_folder(target: &Path) -> bool {
    target
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

/// Panics unless every link under `root` [`stays_under_its_folder`]. By
/// induction over the links a path crosses, no path under `root` then leads out.
pub(super) fn assert_links_stay_inside(root: &Path) {
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in cmdr_fs::dir_read::read_dir(&folder).expect("a scratch folder lists") {
            let path = entry.expect("a scratch entry reads").path();
            let kind = fs::symlink_metadata(&path).expect("a scratch entry stats").file_type();
            if kind.is_symlink() {
                let target = fs::read_link(&path).expect("a scratch link reads");
                assert!(
                    stays_under_its_folder(&target),
                    "{OUT_OF_BOUNDS}: the link {} leads to {}",
                    path.display(),
                    target.display()
                );
            } else if kind.is_dir() {
                folders.push(path);
            }
        }
    }
}

#[cfg(test)]
#[path = "fence_tests.rs"]
mod tests;
