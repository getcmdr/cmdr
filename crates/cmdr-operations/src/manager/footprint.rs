//! Which places an operation reads, changes, and writes: what tells "Start now"
//! whether two operations depend on their order (`start_now.rs`). Text only, no
//! I/O: a link that leads into the other operation's folder isn't seen.
//! `../../DETAILS.md` § "Starting one now".

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::Volume;

/// The places one operation touches, each as whole-path wire text. Cheap to clone.
#[derive(Debug, Clone)]
pub(crate) struct Footprint {
    /// What it reads: its top-level sources.
    reads: Arc<[String]>,
    /// The sources don't stay as they are: it moves, removes, renames, or rewrites them.
    changes_reads: bool,
    /// Where it writes: a transfer's folder, or the very files it makes.
    writes: Arc<[String]>,
    /// `writes` is a folder that each source lands in under its own name.
    lands_inside: bool,
}

impl Footprint {
    /// Nothing to compare, so it never counts as sharing files: an instant change
    /// (never in line), and a reversal, whose places only its journal rows know.
    pub(crate) fn untold() -> Self {
        Self::new(Vec::new(), false, Vec::new(), false)
    }

    /// `sources` land in the folder `into`. `moves` when they don't stay.
    pub(crate) fn transfer(sources: Vec<String>, moves: bool, into: String) -> Self {
        Self::new(sources, moves, vec![into], true)
    }

    /// `sources` go into, or become, the one file `makes`.
    pub(crate) fn making(sources: Vec<String>, moves: bool, makes: String) -> Self {
        Self::new(sources, moves, vec![makes], false)
    }

    /// `sources` on one volume are packed into a new archive on another.
    pub(crate) fn of_compress(from: &dyn Volume, sources: &[AppPathBuf], to: &dyn Volume, archive: &AppPath) -> Self {
        Self::making(places_on(from, sources), false, place_on(to, archive))
    }

    /// `items` are changed where they are: removed, or rewritten.
    pub(crate) fn changing(items: Vec<String>) -> Self {
        Self::new(items, true, Vec::new(), false)
    }

    /// Each of `sources` becomes the file at the same place in `names`.
    pub(crate) fn renaming(sources: Vec<String>, names: Vec<String>) -> Self {
        Self::new(sources, true, names, false)
    }

    fn new(reads: Vec<String>, changes_reads: bool, writes: Vec<String>, lands_inside: bool) -> Self {
        Self {
            reads: reads.into(),
            changes_reads,
            writes: writes.into(),
            lands_inside,
        }
    }

    /// Whether the two could end differently depending on which goes first: one
    /// writes where the other reads, both write to one place, or one changes
    /// what the other reads. Two that only read the same files don't.
    pub(crate) fn depends_on_order_with(&self, other: &Self) -> bool {
        touch(&self.reads, &other.writes)
            || touch(&self.writes, &other.reads)
            || ((self.changes_reads || other.changes_reads) && touch(&self.reads, &other.reads))
            || self.writes_where(other)
    }

    /// The same folder or file, or one inside what the other lands. A folder
    /// merely somewhere inside the other's isn't one place: `~/a` and `~`.
    fn writes_where(&self, other: &Self) -> bool {
        let (mine, theirs) = (keys(&self.writes), keys(&other.writes));
        !mine.is_disjoint(&theirs)
            || lies_in(&self.writes, &other.landings())
            || lies_in(&other.writes, &self.landings())
    }

    /// The items it leaves at its destination, by name.
    fn landings(&self) -> HashSet<String> {
        match (&*self.writes, self.lands_inside) {
            ([folder], true) => {
                let folder = key(folder);
                self.reads
                    .iter()
                    .map(|source| {
                        let source = key(source);
                        let name = source.rsplit('/').next().unwrap_or_default();
                        format!("{folder}/{name}")
                    })
                    .collect()
            }
            _ => keys(&self.writes),
        }
    }
}

/// One of `a` is, holds, or lies in one of `b`. As long as the two lists
/// together, ❌ never one times the other: a search's selection is thousands of paths.
fn touch(a: &[String], b: &[String]) -> bool {
    lies_in(a, &keys(b)) || lies_in(b, &keys(a))
}

/// One of `places` is one of `holders`, or lies in one.
fn lies_in(places: &[String], holders: &HashSet<String>) -> bool {
    !holders.is_empty()
        && places.iter().any(|place| {
            let place = key(place);
            std::iter::successors(Some(place.as_str()), |inner| inner.rfind('/').map(|at| &inner[..at]))
                .any(|holder| holders.contains(holder))
        })
}

fn keys(places: &[String]) -> HashSet<String> {
    places.iter().map(|place| key(place)).collect()
}

/// The place as most drives compare it (case and Unicode form aside). On one that
/// tells them apart, two names count as one here: a question too many, no harm.
fn key(place: &str) -> String {
    fold_name(place.trim_end_matches('/')).into_owned()
}

/// `path` on `volume`, whole: a path given relative to the root is anchored on it.
pub(crate) fn place_on(volume: &dyn Volume, path: &AppPath) -> String {
    let root = volume.root();
    if path.is_on_volume(root) {
        return path.wire().into_owned();
    }
    format!(
        "{}/{}",
        root.wire().trim_end_matches('/'),
        path.wire().trim_start_matches('/')
    )
}

/// [`place_on`] for each of `paths`.
pub(crate) fn places_on(volume: &dyn Volume, paths: &[AppPathBuf]) -> Vec<String> {
    paths.iter().map(|path| place_on(volume, path)).collect()
}

/// A native path of the local engines, as the app path spells it.
pub(crate) fn local_place(path: &Path) -> String {
    crate::summary::app_of_native(path)
        .map_or_else(|| path.to_string_lossy().into_owned(), |app| app.wire().into_owned())
}

/// [`local_place`] for each of `paths`.
pub(crate) fn local_places(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|path| local_place(path)).collect()
}

#[cfg(test)]
mod tests {
    use super::Footprint;

    fn texts(paths: &[&str]) -> Vec<String> {
        paths.iter().map(ToString::to_string).collect()
    }
    fn copy(sources: &[&str], into: &str) -> Footprint {
        Footprint::transfer(texts(sources), false, into.to_string())
    }
    fn moving(sources: &[&str], into: &str) -> Footprint {
        Footprint::transfer(texts(sources), true, into.to_string())
    }
    fn delete(items: &[&str]) -> Footprint {
        Footprint::changing(texts(items))
    }
    /// The answer, which is the same from both sides.
    #[track_caller]
    fn depends(a: &Footprint, b: &Footprint) -> bool {
        let answer = a.depends_on_order_with(b);
        assert_eq!(answer, b.depends_on_order_with(a), "order doesn't change the answer");
        answer
    }

    #[test]
    fn a_source_in_the_others_destination_depends_on_it() {
        let earlier = copy(&["/src/album"], "/dst");
        assert!(depends(&earlier, &copy(&["/dst/album"], "/other")));
        assert!(depends(&earlier, &copy(&["/dst/album/a.jpg"], "/other")));
        assert!(depends(&earlier, &copy(&["/dst"], "/other")), "the folder around it");
        assert!(depends(&earlier, &delete(&["/dst/album"])));
    }

    #[test]
    fn two_that_write_to_one_place_depend_on_each_other() {
        let earlier = copy(&["/src/album"], "/dst");
        assert!(depends(&earlier, &copy(&["/else/b"], "/dst")));
        assert!(
            depends(&earlier, &copy(&["/else/b"], "/dst/album/inner")),
            "inside the folder it makes"
        );
        assert!(!depends(&earlier, &copy(&["/else/b"], "/dst/another")));
        let zip = Footprint::making(texts(&["/else/c"]), false, "/dst/album".to_string());
        assert!(depends(&earlier, &zip), "a file by the name it lands");
    }

    #[test]
    fn a_source_the_other_moves_or_removes_depends_on_it() {
        let later = copy(&["/src/album/a.jpg"], "/dst");
        assert!(depends(&moving(&["/src/album"], "/away"), &later));
        assert!(depends(&delete(&["/src/album"]), &later));
        assert!(depends(&delete(&["/dst"]), &later), "it removes where the copy goes");
        let renamed = Footprint::renaming(texts(&["/src/album/a.jpg"]), texts(&["/src/album/b.jpg"]));
        assert!(depends(&renamed, &later));
    }

    #[test]
    fn writing_over_what_the_other_still_reads_depends_on_it() {
        assert!(depends(&copy(&["/docs"], "/backup"), &copy(&["/new/a.txt"], "/docs")));
    }

    #[test]
    fn two_that_only_read_the_same_files_do_not_depend_on_each_other() {
        assert!(!depends(&copy(&["/src/a"], "/x"), &copy(&["/src/a"], "/y")));
    }

    #[test]
    fn unrelated_places_and_lookalike_prefixes_do_not_depend_on_each_other() {
        assert!(!depends(&moving(&["/src/a"], "/x"), &moving(&["/src/ab"], "/xy")));
        assert!(!depends(&Footprint::untold(), &delete(&["/"])));
        assert!(!depends(&Footprint::untold(), &Footprint::untold()));
    }

    #[test]
    fn case_unicode_form_and_a_trailing_slash_name_one_place() {
        let earlier = copy(&["/s/a"], "/Dst/Caf\u{e9}/");
        assert!(depends(&earlier, &copy(&["/dst/cafe\u{301}/a"], "/other")));
    }

    #[test]
    fn the_root_holds_everything_on_its_own_server_only() {
        let into_root = copy(&["/local/a"], "sftp://one/");
        assert!(depends(&into_root, &copy(&["sftp://one/x/y"], "/other")));
        assert!(!depends(&into_root, &copy(&["sftp://two/x/y"], "/other")));
        assert!(depends(&copy(&["mtp://p/a"], "/"), &copy(&["/x/y"], "mtp://p/b")));
    }
}
