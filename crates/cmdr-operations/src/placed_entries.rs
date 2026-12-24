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
//! Both conflict resolvers ask before any policy or prompt, and `crate::conflict::resolution_onto_own_landing` answers.
//! `transfer/DETAILS.md` § "An item the batch itself placed".
//!
//! Two key spaces, one per engine: the local engine names a destination by its
//! `std::path`, the volume engine by its app path. An operation runs on one
//! engine, so the two never meet. A look-alike clash reaches the resolver as the
//! STORED entry's path, so an exact match finds it. Any other spelling is one entry
//! with ours only where the drive says so: by node for the local engine
//! ([`PlacedEntries::holds`]), by the folder's listing for the volume engine
//! (`transfer/volume/item_identity.rs::is_the_operations_own`, over
//! [`PlacedEntries::folding_onto_app`]).

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::file_identity::{FileId, Follow};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::fold_name;

use super::unique_name::volume_key;

/// What this operation placed at its destination, for its own conflict
/// resolvers. Lives on the op state (`WriteOperationState::placed`).
// DEFAULT-OK: an empty set is the truth about a fresh operation, which has placed
// nothing yet.
#[derive(Debug, Default)]
pub(crate) struct PlacedEntries {
    paths: Mutex<ByFold<PathBuf>>,
    apps: Mutex<ByFold<AppPathBuf>>,
}

/// Paths by the hash of their folded text, which keeps a big copy's ledger to one path per entry.
type ByFold<P> = HashMap<u64, Vec<P>>;

impl PlacedEntries {
    /// Records that this operation put an entry at `path` (a landed file or
    /// link, a folder it created, an item it renamed in).
    pub(crate) fn note(&self, path: &Path) {
        let mut paths = self.paths.lock_ignore_poison();
        let noted = paths.entry(native_fold_hash(path)).or_default();
        if !noted.iter().any(|placed| placed == path) {
            noted.push(path.to_path_buf());
        }
    }

    /// Whether the entry at `path` is this operation's own: it placed `path`
    /// itself, or a folder above it. A folder it created held nothing of the
    /// user's, so everything under it came from this operation too. A spelling that
    /// differs in capitals or Unicode form counts where both are one node.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        let folding: Vec<(PathBuf, &Path)> = {
            let paths = self.paths.lock_ignore_poison();
            if paths.is_empty() {
                return false;
            }
            path.ancestors()
                .filter_map(|met| Some((met, paths.get(&native_fold_hash(met))?)))
                .flat_map(|(met, placed)| placed.iter().map(move |placed| (placed.clone(), met)))
                .collect()
        };
        folding.iter().any(|(placed, met)| placed == met)
            || folding.iter().any(|(placed, met)| is_one_node(placed, met))
    }

    /// [`Self::note`] for a volume path.
    pub(crate) fn note_app(&self, path: &AppPath) {
        let mut apps = self.apps.lock_ignore_poison();
        let noted = apps.entry(app_fold_hash(path)).or_default();
        if !noted.iter().any(|placed| **placed == *path) {
            noted.push(path.to_owned());
        }
    }

    /// [`Self::holds`] for a volume path, as far as names alone say: every placed path that is one
    /// entry with `path`, or with a folder above it, unless the volume tells their capitals or
    /// Unicode forms apart. Each comes beside the spelling it was met by; an equal pair is settled.
    pub(crate) fn folding_onto_app(&self, path: &AppPath) -> Vec<(AppPathBuf, AppPathBuf)> {
        let apps = self.apps.lock_ignore_poison();
        if apps.is_empty() {
            return Vec::new();
        }
        std::iter::successors(Some(path), |path| path.parent())
            .filter_map(|met| Some((met, apps.get(&app_fold_hash(met))?)))
            .flat_map(|(met, placed)| placed.iter().map(|placed| (placed.clone(), met.to_owned())))
            .collect()
    }
}

fn app_fold_hash(path: &AppPath) -> u64 {
    let mut hasher = DefaultHasher::new();
    volume_key(path).hash(&mut hasher);
    hasher.finish()
}

/// Part by part, as `Path` compares: Windows reads two separators as one.
fn native_fold_hash(path: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    for part in path.components() {
        fold_name(&part.as_os_str().to_string_lossy()).hash(&mut hasher);
    }
    hasher.finish()
}

/// Whether two spellings are one entry on this disk, a link read as itself. Where the drive gives
/// no ids nobody can say, and they count as one: an item skipped is still at its source, a replaced
/// one may be nowhere.
fn is_one_node(placed: &Path, met: &Path) -> bool {
    let id = |path| FileId::read_at(path, Follow::NotLinks);
    match (id(placed), id(met)) {
        (Ok(Some(placed)), Ok(Some(met))) => placed == met,
        (Err(e), _) | (_, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// The disk under the test says which: two spellings that both stand there are two entries.
    #[test]
    fn another_spelling_of_what_it_placed_is_held_where_the_disk_says_its_one() {
        let dir = cmdr_fs::testing::TestDir::new("placed-entries-spelling");
        std::fs::create_dir(dir.join("album")).unwrap();
        std::fs::write(dir.join("album").join("a.txt"), "ours").unwrap();
        let placed = PlacedEntries::default();
        placed.note(&dir.join("album").join("a.txt"));
        let other_file = dir.join("album").join("A.TXT");
        let one_name = other_file.exists();
        assert_eq!(placed.holds(&other_file), one_name);

        placed.note(&dir.join("album"));
        assert_eq!(placed.holds(&dir.join("Album").join("new.txt")), one_name);
        if !one_name {
            std::fs::write(&other_file, "theirs").unwrap();
            std::fs::create_dir(dir.join("Album")).unwrap();
            let placed = PlacedEntries::default();
            placed.note(&dir.join("album").join("a.txt"));
            assert!(!placed.holds(&other_file), "a second file");
            placed.note(&dir.join("album"));
            assert!(!placed.holds(&dir.join("Album").join("x")), "a second folder");
        }
    }

    #[test]
    fn holds_app_paths_the_same_way() {
        fn app(text: &str) -> &AppPath {
            AppPath::from_normalized(text).expect("a canonical path")
        }
        let placed = PlacedEntries::default();
        placed.note_app(app("/inbox/album"));
        placed.note_app(app("/inbox/album"));
        let met = |path| placed.folding_onto_app(app(path));
        let pair = |placed, met| vec![(app(placed).to_owned(), app(met).to_owned())];
        assert_eq!(met("/inbox/album"), pair("/inbox/album", "/inbox/album"));
        assert_eq!(met("/inbox/album/deep/x.txt"), pair("/inbox/album", "/inbox/album"));
        assert_eq!(met("/inbox/albums"), []);
        assert_eq!(met("/inbox"), []);
        assert_eq!(
            met("/inbox/Album/x.txt"),
            pair("/inbox/album", "/inbox/Album"),
            "the volume says whether they're one"
        );
        assert!(
            !placed.holds(Path::new("/inbox/album")),
            "the two key spaces never meet"
        );
    }
}
