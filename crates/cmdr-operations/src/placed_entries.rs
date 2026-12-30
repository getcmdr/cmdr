//! The destination entries ONE operation has put there itself: every file,
//! link, and folder it landed, created, or renamed in.
//!
//! An Overwrite consents to replacing what was at the destination BEFORE the
//! operation, ❌ never an item the same batch just placed. Two items of one
//! batch meet at one name when their names differ only in Unicode form (a
//! byte-exact share or phone holds `café` composed and decomposed side by side,
//! and the destination takes the second as a look-alike of the first) or when
//! one name is selected from two folders. A move had already swept the first
//! item's source by then, so replacing its landing lost it outright (#1691).
//! Both conflict resolvers ask [`PlacedEntries::holds`] (or `matches_on_volume`) before any policy or
//! prompt, and `crate::conflict::resolution_onto_own_landing` answers.
//! `transfer/DETAILS.md` § "An item the batch itself placed".
//!
//! Two key spaces, one per engine: the local engine names a destination by its
//! `std::path`, the volume engine by its app path. An operation runs on one
//! engine, so the two never meet.
//!
//! ❗ A clash can come in the incoming item's spelling (`x.txt` for the `X.TXT` that just landed on a
//! drive that ignores case), so names match folded, and a match that isn't exact is proven, as for
//! [`super::picked_items`]: by node here, by the folder's listing on a volume
//! (`transfer/volume/item_identity.rs`).

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;

use crate::picked_items::{Pair, PickedPath, is_one_entry};
use crate::types::Brought;
use crate::wire_paths::engine_app;

/// What this operation placed at its destination, for its own conflict
/// resolvers. Lives on the op state (`WriteOperationState::placed`).
// DEFAULT-OK: an empty set is the truth about a fresh operation, which has placed
// nothing yet.
#[derive(Debug, Default)]
pub(crate) struct PlacedEntries {
    paths: Mutex<Landings<PathBuf>>,
    apps: Mutex<Landings<AppPathBuf>>,
    /// Its files by where each came from, for the run that takes the rest.
    brought: Mutex<Brought>,
    /// What the stopped job this one repeats landed (`brought_before.rs`).
    pub(crate) before: OnceLock<Arc<Brought>>,
}

impl PlacedEntries {
    /// Records that this operation put an entry at `path` (a landed file or
    /// link, a folder it created, an item it renamed in).
    pub(crate) fn note(&self, path: &Path) {
        self.paths.lock_ignore_poison().insert(path.to_path_buf());
    }

    /// [`Self::note`] for a file that came from `source`.
    pub(crate) fn note_from(&self, source: &Path, path: &Path) {
        self.note(path);
        self.brought.lock_ignore_poison().note(source, path);
    }

    /// Whether the entry at `path` is this operation's own: it placed `path`
    /// itself, or a folder above it. A folder it created held nothing of the
    /// user's, so everything under it came from this operation too.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        let matches = self.paths.lock_ignore_poison().matches(&path.to_path_buf());
        matches.iter().any(|pair| is_one_entry(&pair.picked, &pair.met))
    }

    /// [`Self::note`] for a volume path.
    pub(crate) fn note_app(&self, path: &AppPath) {
        self.apps.lock_ignore_poison().insert(path.to_owned());
    }

    /// [`Self::note_from`] for a volume's paths.
    pub(crate) fn note_app_from(&self, source: &AppPath, path: &AppPath) {
        self.note_app(path);
        self.brought.lock_ignore_poison().note_app(source, path);
    }

    /// Whether this operation placed something under the very name `path`, or a folder above it. It
    /// asks no volume, so it's for a report, ❌ not for what may be replaced.
    pub(crate) fn named_app(&self, path: &AppPath) -> bool {
        self.matches_on_volume(path).iter().any(|pair| pair.picked == pair.met)
    }

    /// Where this operation may have placed the entry at `path`, or a folder above it: it did as
    /// soon as one pair is one entry, which only the volume can say.
    pub(crate) fn matches_on_volume(&self, path: &AppPath) -> Vec<Pair<AppPathBuf>> {
        self.apps.lock_ignore_poison().matches(&path.to_owned())
    }
}

impl PlacedEntries {
    /// Everything this operation landed, and the runs before it, for the one that takes the rest.
    pub(crate) fn all_so_far(&self) -> Arc<Brought> {
        let before = self.before.get().map(|before| (**before).clone());
        Arc::new(before.unwrap_or_default().and(&self.brought.lock_ignore_poison()))
    }

    /// Every entry this operation placed at one of `places` or in it, in whatever spelling, for a Retry
    /// headed there.
    pub(crate) fn at_or_in(&self, places: &[AppPathBuf]) -> Vec<AppPathBuf> {
        if places.is_empty() {
            return Vec::new();
        }
        let places: HashSet<String> = places.iter().map(PickedPath::folded).collect();
        let is_there = |placed: &AppPathBuf| {
            std::iter::successors(Some(placed.clone()), PickedPath::folder).any(|at| places.contains(&at.folded()))
        };
        let mut found: Vec<AppPathBuf> = {
            let apps = self.apps.lock_ignore_poison();
            apps.0
                .values()
                .flatten()
                .filter(|placed| is_there(placed))
                .cloned()
                .collect()
        };
        let paths = self.paths.lock_ignore_poison();
        let native = paths.0.values().flatten().filter_map(|placed| engine_app(placed).ok());
        found.extend(native.filter(is_there));
        found
    }
}

/// One key space's landings, by the hash of their folded text, so a run of millions keeps each path
/// once.
#[derive(Debug)]
struct Landings<P>(HashMap<u64, Vec<P>>);

/// No landing yet, which holds nothing back.
impl<P> Default for Landings<P> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<P: PickedPath> Landings<P> {
    fn insert(&mut self, path: P) {
        let spellings = self.0.entry(folded_key(&path)).or_default();
        if !spellings.contains(&path) {
            spellings.push(path);
        }
    }

    /// The landings that `path` or a folder above it may be, the exact ones alone when there are any.
    fn matches(&self, path: &P) -> Vec<Pair<P>> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let mut found = Vec::new();
        for met in std::iter::successors(Some(path.clone()), P::folder) {
            for placed in self.0.get(&folded_key(&met)).into_iter().flatten() {
                let pair = Pair {
                    picked: placed.clone(),
                    met: met.clone(),
                };
                if pair.picked == pair.met {
                    return vec![pair];
                }
                // Two paths can share a hash and nothing else.
                if pair.picked.folded() == pair.met.folded() {
                    found.push(pair);
                }
            }
        }
        found
    }
}

/// Equal for every spelling of `path` that some drive takes for one entry.
fn folded_key<P: PickedPath>(path: &P) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.folded().hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::TestDir;

    /// Two spellings are one landing only where the drive says so.
    #[test]
    fn holds_another_spelling_of_what_it_placed_where_the_drive_takes_them_for_one() {
        let dir = TestDir::new("placed-entries-case");
        std::fs::create_dir(dir.join("Album")).unwrap();
        std::fs::write(dir.join("Album").join("X.TXT"), "one").unwrap();
        let folds = std::fs::symlink_metadata(dir.join("album")).is_ok();
        if !folds {
            std::fs::create_dir(dir.join("album")).unwrap();
            std::fs::write(dir.join("album").join("x.txt"), "another").unwrap();
        }
        let placed = PlacedEntries::default();
        placed.note(&dir.join("Album").join("X.TXT"));
        assert_eq!(placed.holds(&dir.join("album").join("x.txt")), folds);
        let folder = PlacedEntries::default();
        folder.note(&dir.join("Album"));
        assert_eq!(
            folder.holds(&dir.join("album").join("x.txt")),
            folds,
            "in a placed folder"
        );
    }

    #[test]
    fn holds_what_it_placed_and_everything_under_a_placed_folder() {
        let placed = PlacedEntries::default();
        placed.note(Path::new("/inbox/album"));
        placed.note(Path::new("/inbox/a.txt"));
        assert!(placed.holds(Path::new("/inbox/a.txt")));
        assert!(placed.holds(Path::new("/inbox/album")));
        assert!(placed.holds(Path::new("/inbox/album/deep/x.txt")));
        assert!(!placed.holds(Path::new("/inbox/b.txt")), "a sibling is the user's");
        assert!(!placed.holds(Path::new("/inbox")), "a folder above is the user's");
        assert!(!placed.holds(Path::new("/inbox/albums")), "a name it only prefixes");
    }

    #[test]
    fn matches_app_paths_the_same_way() {
        fn app(text: &str) -> &AppPath {
            AppPath::from_normalized(text).expect("a canonical path")
        }
        let placed = PlacedEntries::default();
        placed.note_app(app("/inbox/Album"));
        let matched = |path: &str| -> Vec<(String, String)> {
            let pairs = placed.matches_on_volume(app(path));
            let text = |path: &AppPathBuf| path.wire().into_owned();
            pairs.iter().map(|pair| (text(&pair.picked), text(&pair.met))).collect()
        };
        let pair = |met: &str| vec![("/inbox/Album".to_owned(), met.to_owned())];
        assert_eq!(matched("/inbox/Album"), pair("/inbox/Album"));
        assert_eq!(matched("/inbox/Album/deep/x.txt"), pair("/inbox/Album"));
        assert_eq!(
            matched("/inbox/album/x.txt"),
            pair("/inbox/album"),
            "for the volume to tell apart"
        );
        assert_eq!(matched("/inbox/Albums"), []);
        assert_eq!(matched("/inbox"), []);
        assert!(
            !placed.holds(Path::new("/inbox/Album")),
            "the two key spaces never meet"
        );
    }
}
