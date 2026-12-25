//! The top-level items a person picked for the run in hand, none of which another of them may
//! replace: an Overwrite consents to replacing what's at the destination, ❌ never an item the
//! person asked to carry. Copy a folder `sel` and the file `x.txt` beside it up into another
//! `sel`, and the inner folder merges onto the very folder the file waits in.
//!
//! Both conflict resolvers ask before any policy or prompt, right where they ask
//! [`super::placed_entries`], and `crate::conflict::resolution_onto_own_landing` answers. An
//! entry is held when it IS a picked item, lies inside a picked folder, or is a folder with one
//! in it. `transfer/DETAILS.md` § "An item the batch itself placed".
//!
//! Two key spaces, one per engine, as there. Local items are kept under the REAL path of their
//! folder plus their own name, so an item is itself by any route and a link is never followed. A
//! volume's are kept only while it's both sides of the run; elsewhere nothing can meet them.
//!
//! Names match folded, as a drive that ignores case would, and a match that isn't exact is
//! proven: by node here, by the folder's listing on a volume (`transfer/volume/item_identity.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::disk as fs;
use cmdr_fs::file_identity::{FileId, Follow};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::fold_name;

/// The run's picked items. Lives on the op state (`WriteOperationState::picked`).
// DEFAULT-OK: nothing picked yet, which is every operation before its run starts.
#[derive(Debug, Default)]
pub(crate) struct PickedItems {
    local: Mutex<Picks<PathBuf>>,
    on_volume: Mutex<Picks<AppPathBuf>>,
}

impl PickedItems {
    /// A local run over `sources` starts. Whatever an earlier run of this state picked is over (a
    /// synchronize run copies call after call on one state). Each folder is resolved once,
    /// however many items share it: items out of thousands of folders (a search result) are as many
    /// trips to a network drive, so it ends early once `stopped`, and that run replaces nothing.
    pub(crate) fn start_local<'a>(&self, sources: impl IntoIterator<Item = &'a PathBuf>, stopped: impl Fn() -> bool) {
        let mut folders: HashMap<&Path, PathBuf> = HashMap::new();
        let real = sources.into_iter().take_while(|_| !stopped()).filter_map(|source| {
            let (folder, name) = (source.parent()?, source.file_name()?);
            let real = folders.entry(folder).or_insert_with(|| real_folder(folder));
            Some(real.join(name)) // allowed-std-join: a local engine's native paths
        });
        *self.local.lock_ignore_poison() = Picks::of(real.collect());
        *self.on_volume.lock_ignore_poison() = Picks::default();
    }

    /// A volume run starts, over `sources` when they're on the volume it writes to, and over none
    /// when they're elsewhere.
    pub(crate) fn start_on_volume(&self, sources: &[AppPathBuf]) {
        *self.on_volume.lock_ignore_poison() = Picks::of(sources.to_vec());
        *self.local.lock_ignore_poison() = Picks::default();
    }

    /// Whether replacing the entry at `place` with `incoming` would take a picked item.
    pub(crate) fn holds(&self, place: &Path, incoming: &Path) -> bool {
        let mut local = self.local.lock_ignore_poison();
        if local.paths.is_empty() {
            return false;
        }
        let matches = local.matches(&real_entry(place), &real_entry(incoming));
        matches.iter().any(|pair| is_one_entry(&pair.picked, &pair.met))
    }

    /// Where a picked item may stand in the way of replacing the entry at `place` with `incoming`:
    /// it does as soon as one pair is one entry, which only the volume can say.
    pub(crate) fn matches_on_volume(&self, place: &AppPath, incoming: &AppPath) -> Vec<Pair<AppPathBuf>> {
        let mut on_volume = self.on_volume.lock_ignore_poison();
        on_volume.matches(&place.to_owned(), &incoming.to_owned())
    }
}

/// Two paths that name one entry unless the drive tells their capitals or Unicode forms apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pair<P> {
    /// As the picked item, or the landing ([`super::placed_entries`]), spells it.
    pub(crate) picked: P,
    /// As the clash does.
    pub(crate) met: P,
}

/// One key space's picked items.
#[derive(Debug)]
struct Picks<P> {
    paths: Vec<P>,
    /// Built at the first clash: most runs never have one.
    index: Option<Index<P>>,
}

/// Paths by their folded text.
#[derive(Debug)]
struct Index<P> {
    items: HashMap<String, Vec<P>>,
    /// Every folder with a picked item somewhere in it.
    around: HashMap<String, Vec<P>>,
}

/// No picked items, which holds nothing back.
impl<P> Default for Picks<P> {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            index: None,
        }
    }
}

impl<P: PickedPath> Picks<P> {
    fn of(paths: Vec<P>) -> Self {
        Self { paths, index: None }
    }

    fn matches(&mut self, place: &P, incoming: &P) -> Vec<Pair<P>> {
        if self.paths.is_empty() {
            return Vec::new();
        }
        let Self { paths, index } = self;
        let index = index.get_or_insert_with(|| Index::of(paths));
        let mut found = Vec::new();
        // A picked item, or something inside a picked folder.
        for met in std::iter::successors(Some(place.clone()), P::folder) {
            for picked in index.items.get(&met.folded()).into_iter().flatten() {
                found.push(Pair {
                    picked: picked.clone(),
                    met: met.clone(),
                });
            }
        }
        // A folder with a picked item in it. ❗ Not one that holds `incoming` alone: a file taken
        // out of a folder of its own name replaces no OTHER item, so the person decides.
        for folder in index.around.get(&place.folded()).into_iter().flatten() {
            let holds_another = paths.iter().any(|path| {
                path != incoming && std::iter::successors(path.folder(), P::folder).any(|at| at == *folder)
            });
            if holds_another {
                found.push(Pair {
                    picked: folder.clone(),
                    met: place.clone(),
                });
            }
        }
        found
    }
}

impl<P: PickedPath> Index<P> {
    fn of(paths: &[P]) -> Self {
        let mut index = Self {
            items: HashMap::with_capacity(paths.len()),
            around: HashMap::new(),
        };
        for path in paths {
            index.items.entry(path.folded()).or_default().push(path.clone());
            for folder in std::iter::successors(path.folder(), P::folder) {
                let known = index.around.entry(folder.folded()).or_default();
                if known.contains(&folder) {
                    break;
                }
                known.push(folder);
            }
        }
        index
    }
}

/// A path of either key space.
pub(crate) trait PickedPath: Clone + Eq {
    fn folder(&self) -> Option<Self>;
    fn folded(&self) -> String;
}

impl PickedPath for PathBuf {
    fn folder(&self) -> Option<Self> {
        self.parent().map(Path::to_path_buf)
    }

    fn folded(&self) -> String {
        fold_name(&self.to_string_lossy()).into_owned()
    }
}

impl PickedPath for AppPathBuf {
    fn folder(&self) -> Option<Self> {
        self.parent().map(AppPath::to_owned)
    }

    fn folded(&self) -> String {
        fold_name(&self.wire()).into_owned()
    }
}

/// `folder` with every link on the way followed, or as it is where that can't be read.
fn real_folder(folder: &Path) -> PathBuf {
    fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

/// The entry at `path`, itself never followed.
fn real_entry(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => real_folder(folder).join(name), // allowed-std-join: a local engine's native paths
        _ => path.to_path_buf(),
    }
}

/// Whether two spellings are one entry. ❌ Never through a link, whose own node says which one it
/// is, a broken one's too. Where a drive gives no ids nobody can say, and they count as one: an
/// item held back stays where it is, a missed one is gone.
pub(crate) fn is_one_entry(picked: &Path, met: &Path) -> bool {
    if picked == met {
        return true;
    }
    let id = |path| FileId::read_at(path, Follow::NotLinks);
    match (id(picked), id(met)) {
        (Ok(Some(picked)), Ok(Some(met))) => picked == met,
        // It moved on, so it can't be what stands there.
        (Err(e), _) | (_, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::TestDir;

    fn app(text: &str) -> &AppPath {
        AppPath::from_normalized(text).expect("a canonical path")
    }

    fn held_on_volume(picked: &PickedItems, place: &str, incoming: &str) -> Vec<(String, String)> {
        let pairs = picked.matches_on_volume(app(place), app(incoming));
        let text = |path: &AppPathBuf| path.wire().into_owned();
        pairs.iter().map(|pair| (text(&pair.picked), text(&pair.met))).collect()
    }

    fn pair(picked: &str, met: &str) -> Vec<(String, String)> {
        vec![(picked.to_owned(), met.to_owned())]
    }

    #[test]
    fn a_picked_item_what_is_in_it_and_the_folders_around_it_are_held() {
        let picked = PickedItems::default();
        picked.start_on_volume(&[app("/d/sel").to_owned(), app("/d/deep/x.txt").to_owned()]);
        let other = "/e/other";
        assert_eq!(held_on_volume(&picked, "/d/sel", other), pair("/d/sel", "/d/sel"));
        assert_eq!(held_on_volume(&picked, "/d/sel/in/y", other), pair("/d/sel", "/d/sel"));
        assert_eq!(held_on_volume(&picked, "/d/deep", other), pair("/d/deep", "/d/deep"));
        for free in ["/d/selection", "/d/deep/y.txt", "/e", "/d/deep/x.txt2"] {
            assert_eq!(held_on_volume(&picked, free, other), [], "{free}");
        }
    }

    #[test]
    fn other_capitals_are_offered_for_the_volume_to_tell_apart() {
        let picked = PickedItems::default();
        picked.start_on_volume(&[app("/d/Sel/x.txt").to_owned()]);
        assert_eq!(
            held_on_volume(&picked, "/d/SEL/X.txt", "/e/x.txt"),
            pair("/d/Sel/x.txt", "/d/SEL/X.txt")
        );
        assert_eq!(held_on_volume(&picked, "/d/sel", "/e/sel"), pair("/d/Sel", "/d/sel"));
    }

    /// `foo/foo` taken up a level meets the folder it's in, which is the person's to decide, unless
    /// something else they picked waits in there.
    #[test]
    fn a_folder_that_holds_only_the_incoming_item_itself_is_not_held() {
        let picked = PickedItems::default();
        picked.start_on_volume(&[app("/foo/foo").to_owned()]);
        assert_eq!(held_on_volume(&picked, "/foo", "/foo/foo"), []);
        picked.start_on_volume(&[app("/foo/foo").to_owned(), app("/foo/readme").to_owned()]);
        assert_eq!(held_on_volume(&picked, "/foo", "/foo/foo"), pair("/foo", "/foo"));
    }

    #[test]
    fn the_next_run_starts_with_its_own_items_only() {
        let dir = TestDir::new("picked-items-runs");
        std::fs::write(dir.join("a"), "a").unwrap();
        std::fs::write(dir.join("b"), "b").unwrap();
        let elsewhere = dir.join("c");
        let picked = PickedItems::default();
        picked.start_local(&[dir.join("a")], || false);
        assert!(picked.holds(&dir.join("a"), &elsewhere));
        picked.start_local(&[dir.join("b")], || false);
        assert!(!picked.holds(&dir.join("a"), &elsewhere));
        assert!(picked.holds(&dir.join("b"), &elsewhere));
        picked.start_on_volume(&[]);
        assert!(!picked.holds(&dir.join("b"), &elsewhere));
    }

    /// A stop lands before the next folder is looked at, ❌ never after all of them.
    #[test]
    fn a_stopped_run_looks_at_no_further_folder() {
        let dir = TestDir::new("picked-items-stopped");
        let sources: Vec<PathBuf> = ["a", "b", "c"].map(|folder| dir.join(folder).join("x")).into();
        let asked = std::cell::Cell::new(0);
        let picked = PickedItems::default();
        picked.start_local(&sources, || {
            asked.set(asked.get() + 1);
            asked.get() > 1
        });
        assert_eq!(asked.get(), 2, "the second ask says stop, and nobody asks again");
        assert!(picked.holds(&sources[0], &dir.join("other")));
        assert!(!picked.holds(&sources[1], &dir.join("other")));
    }

    /// An item is itself by any route, and a link is the link, whatever it leads to.
    #[test]
    fn a_local_item_is_found_by_its_real_folder_and_a_link_is_never_followed() {
        if cmdr_fs::testing::skip_without_symlinks() {
            return;
        }
        let dir = TestDir::new("picked-items-links");
        std::fs::create_dir(dir.join("real")).unwrap();
        std::fs::write(dir.join("real").join("x.txt"), "x").unwrap();
        cmdr_fs::testing::symlink("real", dir.join("route")).unwrap();
        cmdr_fs::testing::symlink("x.txt", dir.join("real").join("link")).unwrap();
        let elsewhere = dir.join("other");
        let picked = PickedItems::default();

        picked.start_local(&[dir.join("route").join("x.txt")], || false);
        assert!(picked.holds(&dir.join("real").join("x.txt"), &elsewhere));
        assert!(
            !picked.holds(&dir.join("real").join("link"), &elsewhere),
            "a link to it"
        );
        assert!(!picked.holds(&dir.join("route"), &elsewhere), "a link to its folder");

        picked.start_local(&[dir.join("real").join("link")], || false);
        assert!(picked.holds(&dir.join("route").join("link"), &elsewhere));
        assert!(
            !picked.holds(&dir.join("real").join("x.txt"), &elsewhere),
            "what it leads to"
        );
    }

    /// Two spellings that both stand are two entries, here as on a drive that tells them apart.
    #[test]
    fn names_that_differ_in_case_are_one_item_only_where_the_drive_says_so() {
        let dir = TestDir::new("picked-items-case");
        std::fs::write(dir.join("photo.jpg"), "one").unwrap();
        let folds = std::fs::symlink_metadata(dir.join("PHOTO.JPG")).is_ok();
        if !folds {
            std::fs::write(dir.join("PHOTO.JPG"), "another").unwrap();
        }
        let picked = PickedItems::default();
        picked.start_local(&[dir.join("photo.jpg")], || false);
        assert_eq!(picked.holds(&dir.join("PHOTO.JPG"), &dir.join("other")), folds);
    }
}
