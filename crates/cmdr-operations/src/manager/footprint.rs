//! Which places an operation reads, changes, and writes: what tells "Start now"
//! whether two operations depend on their order (`start_now.rs`). Text only, no
//! I/O: a link that leads into the other operation's folder isn't seen.
//! `../../DETAILS.md` § "Starting one now".

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::{Volume, VolumeId};

/// The places one operation touches, each as whole-path wire text. Cheap to clone.
#[derive(Debug, Clone)]
pub(crate) struct Footprint {
    /// What it reads: its top-level sources.
    reads: Arc<[String]>,
    /// The sources don't stay as they are: it moves, removes, renames, or rewrites them.
    changes_reads: bool,
    /// Where it writes: a transfer's folder, or the very files it makes.
    writes: Arc<[String]>,
    /// The names a transfer lands in its folder, in its sources' order. Empty when `writes`
    /// are the very files.
    lands: Arc<[String]>,
    /// The archive it rewrites whole, whatever it does to it ([`Self::rewriting`]).
    rewrites: Option<String>,
    /// It touches files, and only its journal rows know which.
    unknown: bool,
    /// Where each of its volumes was rooted when it joined the line ([`Self::rooted_at`]).
    roots: Arc<[(VolumeId, String)]>,
}

/// Whether two operations could end differently depending on which goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderMatters {
    No,
    /// The paths can't say.
    CannotTell,
    Yes,
}

impl Footprint {
    /// Touches nothing another operation in line could care about: an instant change.
    pub(crate) fn nothing() -> Self {
        Self::new(Vec::new(), false, Vec::new())
    }

    /// A reversal: it removes and puts back files, and only its journal rows know which.
    pub(crate) fn unknown() -> Self {
        Self {
            unknown: true,
            ..Self::nothing()
        }
    }

    /// `sources` land in the folder `into`. `moves` when they don't stay.
    pub(crate) fn transfer(sources: Vec<String>, moves: bool, into: String) -> Self {
        let lands = sources.iter().map(|source| own_name(source).to_owned()).collect();
        Self {
            lands,
            ..Self::new(sources, moves, vec![into])
        }
    }

    /// `entries` of the zip at `archive` move to the folder `into`. Taking them out rewrites
    /// the whole zip, so it depends on whatever else reads or edits any of it.
    pub(crate) fn moving_out(archive: String, entries: Vec<String>, into: String) -> Self {
        Self {
            reads: vec![archive.clone()].into(),
            ..Self::transfer(entries, true, into).rewriting(archive)
        }
    }

    /// Something inside the archive at `archive` changes: an entry goes, comes, or gets
    /// another name.
    pub(crate) fn editing(archive: String) -> Self {
        Self::changing(vec![archive.clone()]).rewriting(archive)
    }

    /// It puts a new version of the whole archive at `archive` in place of the one there.
    pub(crate) fn rewriting(mut self, archive: String) -> Self {
        self.rewrites = Some(archive);
        self
    }

    /// `sources` go into, or become, the one file `makes`.
    pub(crate) fn making(sources: Vec<String>, moves: bool, makes: String) -> Self {
        Self::new(sources, moves, vec![makes])
    }

    /// `sources` on one volume are packed into `archive` on another: a new one (`net_new`),
    /// or in place of the one there.
    pub(crate) fn of_compress(
        from: &dyn Volume,
        sources: &[AppPathBuf],
        to: &dyn Volume,
        archive: &AppPath,
        net_new: bool,
    ) -> Self {
        let archive = place_on(to, archive);
        let packs = Self::making(places_on(from, sources), false, archive.clone());
        if net_new { packs } else { packs.rewriting(archive) }
    }

    /// `items` are changed where they are: removed, or rewritten.
    pub(crate) fn changing(items: Vec<String>) -> Self {
        Self::new(items, true, Vec::new())
    }

    /// Each of `sources` becomes the file at the same place in `names`.
    pub(crate) fn renaming(sources: Vec<String>, names: Vec<String>) -> Self {
        Self::new(sources, true, names)
    }

    fn new(reads: Vec<String>, changes_reads: bool, writes: Vec<String>) -> Self {
        Self {
            reads: reads.into(),
            changes_reads,
            writes: writes.into(),
            lands: Arc::default(),
            rewrites: None,
            unknown: false,
            roots: Arc::default(),
        }
    }

    /// The name each source of a transfer lands under where somebody chose one, in the
    /// sources' order.
    pub(crate) fn landing_as<'a>(mut self, names: impl Iterator<Item = Option<&'a str>>) -> Self {
        self.lands = self
            .lands
            .iter()
            .zip(names)
            .map(|(own, chosen)| chosen.unwrap_or(own).to_owned())
            .collect();
        self
    }

    /// The operation settled for another file to make than it joined the line with: one
    /// that isn't there yet, so it rewrites none.
    pub(super) fn now_makes(&mut self, place: String) {
        self.writes = vec![place].into();
        self.rewrites = None;
    }

    /// Notes each volume's root as the operation's paths spell it. A share that got (or
    /// lost) its mount in between is one drive under two spellings, which no text compare
    /// sees through.
    pub(super) fn rooted_at(&mut self, roots: Vec<(VolumeId, String)>) {
        self.roots = roots.into();
    }

    /// Whether `other` is this very footprint, unchanged since it was cloned.
    pub(super) fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.reads, &other.reads) && Arc::ptr_eq(&self.writes, &other.writes)
    }

    /// Whether the two could end differently depending on which goes first: one
    /// writes where the other reads, both land one name or one lands inside what the
    /// other does, or one changes what the other reads. Two that only read the same
    /// files don't, nor do two that land different names in one folder.
    pub(super) fn order_matters_with(&self, other: &Self) -> OrderMatters {
        if self.touches_no_files() || other.touches_no_files() {
            return OrderMatters::No;
        }
        let (reads, writes) = (keys(&self.reads), keys(&self.writes));
        let (their_reads, their_writes) = (keys(&other.reads), keys(&other.writes));
        if touch(&reads, &their_writes)
            || touch(&writes, &their_reads)
            || ((self.changes_reads || other.changes_reads) && touch(&reads, &their_reads))
            || touch(&self.landings(), &other.landings())
        {
            return OrderMatters::Yes;
        }
        if self.unknown || other.unknown || self.spells_a_volume_unlike(other) {
            return OrderMatters::CannotTell;
        }
        OrderMatters::No
    }

    /// Whether both rewrite one archive. Run side by side, one's change could be lost, so
    /// nobody may start them that way, whatever a person says. A share spelled by its mount
    /// in one and by its address in the other is seen through: both know its root.
    pub(super) fn rewrites_the_same_archive_as(&self, other: &Self) -> bool {
        let (Some(own), Some(theirs)) = (&self.rewrites, &other.rewrites) else {
            return false;
        };
        let (own, theirs) = (key(own), key(theirs));
        own == theirs
            || self.roots.iter().any(|(id, root)| {
                other.roots.iter().any(|(their_id, their_root)| {
                    id == their_id && below(&own, root).is_some_and(|at| below(&theirs, their_root) == Some(at))
                })
            })
    }

    fn touches_no_files(&self) -> bool {
        self.reads.is_empty() && self.writes.is_empty() && !self.unknown
    }

    fn spells_a_volume_unlike(&self, other: &Self) -> bool {
        self.roots.iter().any(|(id, root)| {
            other
                .roots
                .iter()
                .any(|(theirs, at)| id == theirs && key(root) != key(at))
        })
    }

    /// The items it leaves at its destination, by name.
    fn landings(&self) -> HashSet<String> {
        let [folder] = &*self.writes else {
            return keys(&self.writes);
        };
        if self.lands.is_empty() {
            return keys(&self.writes);
        }
        let folder = key(folder);
        self.lands
            .iter()
            .map(|name| format!("{folder}/{}", key(name)))
            .collect()
    }
}

/// One of `a` is, holds, or lies in one of `b`. As long as the two together, ❌ never
/// one times the other: a search's selection is thousands of paths.
fn touch(a: &HashSet<String>, b: &HashSet<String>) -> bool {
    lies_in(a, b) || lies_in(b, a)
}

/// One of `places` is one of `holders`, or lies in one.
fn lies_in(places: &HashSet<String>, holders: &HashSet<String>) -> bool {
    !holders.is_empty()
        && places.iter().any(|place| {
            std::iter::successors(Some(place.as_str()), |inner| inner.rfind('/').map(|at| &inner[..at]))
                .any(|holder| holders.contains(holder))
        })
}

fn own_name(place: &str) -> &str {
    let place = place.trim_end_matches('/');
    place.rsplit('/').next().unwrap_or(place)
}

fn keys(places: &[String]) -> HashSet<String> {
    places.iter().map(|place| key(place)).collect()
}

/// The place as most drives compare it (case and Unicode form aside). On one that
/// tells them apart, two names count as one here: a question too many, no harm.
fn key(place: &str) -> String {
    fold_name(place.trim_end_matches('/')).into_owned()
}

/// What's left of the key `place` below `root`, or `None` when it isn't in there.
fn below<'a>(place: &'a str, root: &str) -> Option<&'a str> {
    place.strip_prefix(key(root).as_str())?.strip_prefix('/')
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

/// [`place_on`], or the path as it's spelled when its volume is gone.
pub(crate) fn place_of(volume: Option<&dyn Volume>, path: &AppPath) -> String {
    volume.map_or_else(|| path.wire().into_owned(), |volume| place_on(volume, path))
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
    use super::{Footprint, OrderMatters, VolumeId};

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
        let answer = a.order_matters_with(b);
        assert_eq!(answer, b.order_matters_with(a), "order doesn't change the answer");
        assert_ne!(answer, OrderMatters::CannotTell, "these say where they go");
        answer == OrderMatters::Yes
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
    fn two_that_land_one_name_or_inside_it_depend_on_each_other() {
        let earlier = copy(&["/src/album"], "/dst");
        assert!(depends(&earlier, &copy(&["/else/Album"], "/dst")));
        assert!(depends(&earlier, &moving(&["/else/b", "/else/album"], "/dst")));
        assert!(
            depends(&earlier, &copy(&["/else/b"], "/dst/album")),
            "into the folder it makes"
        );
        assert!(depends(&earlier, &copy(&["/else/b"], "/dst/album/inner")));
        assert!(!depends(&earlier, &copy(&["/else/b"], "/dst/another")));
        let zip = Footprint::making(texts(&["/else/c"]), false, "/dst/album".to_string());
        assert!(depends(&earlier, &zip), "a file by the name it lands");
    }

    /// The main use of "Start now": a small copy into the folder the big one fills.
    #[test]
    fn two_that_land_different_names_in_one_folder_do_not_depend_on_each_other() {
        let earlier = copy(&["/src/album"], "/dst");
        assert!(!depends(&earlier, &copy(&["/else/b", "/else/albums"], "/dst/")));
        assert!(!depends(&earlier, &moving(&["/else/b"], "/dst")));
        assert!(!depends(&moving(&["/src/a"], "/dst"), &moving(&["/src/b"], "/dst")));
    }

    #[test]
    fn a_source_lands_under_the_name_chosen_for_it() {
        let earlier = copy(&["/src/a", "/src/b"], "/dst").landing_as([None, Some("New.txt")].into_iter());
        assert!(depends(&earlier, &copy(&["/else/new.txt"], "/dst")));
        assert!(
            !depends(&earlier, &copy(&["/else/b"], "/dst")),
            "its own name isn't taken"
        );
        assert!(
            depends(&earlier, &copy(&["/else/a"], "/dst")),
            "the other keeps its own"
        );
    }

    #[test]
    fn a_move_out_of_a_zip_depends_on_whatever_else_uses_that_zip() {
        let out =
            |entry: &str, into: &str| Footprint::moving_out("/z/a.zip".to_string(), texts(&[entry]), into.to_string());
        let earlier = out("/z/a.zip/x", "/dst");
        assert!(depends(&earlier, &out("/z/a.zip/y", "/other")), "both rewrite it");
        assert!(depends(&earlier, &copy(&["/z/a.zip/y"], "/other")));
        assert!(depends(&earlier, &copy(&["/else/x"], "/dst")), "by the name it lands");
        assert!(!depends(&earlier, &copy(&["/z/b.zip/y"], "/dst")));
    }

    /// Both answers, which have to be the same.
    #[track_caller]
    fn one_archive(a: &Footprint, b: &Footprint) -> bool {
        let answer = a.rewrites_the_same_archive_as(b);
        assert_eq!(
            answer,
            b.rewrites_the_same_archive_as(a),
            "order doesn't change the answer"
        );
        answer
    }

    #[test]
    fn only_two_that_rewrite_one_archive_are_told_so() {
        let edit = |archive: &str| Footprint::editing(archive.to_string());
        let out = Footprint::moving_out("/z/a.zip".to_string(), texts(&["/z/a.zip/x"]), "/dst".to_string());
        let into = Footprint::making(texts(&["/s/x"]), true, "/z/a.zip".to_string()).rewriting("/z/a.zip".to_string());
        assert!(one_archive(&edit("/z/a.zip"), &edit("/Z/A.zip")));
        assert!(one_archive(&out, &edit("/z/a.zip")) && one_archive(&out, &into));
        assert!(!one_archive(&edit("/z/a.zip"), &edit("/z/b.zip")));
        assert!(
            !one_archive(&edit("/z/a.zip"), &copy(&["/z/a.zip/x"], "/dst")),
            "reads it"
        );
        assert!(!one_archive(&edit("/z/a.zip"), &delete(&["/z/a.zip"])), "removes it");
        assert!(!one_archive(&Footprint::unknown(), &edit("/z/a.zip")));
        assert!(
            !one_archive(&copy(&["/a"], "/b"), &copy(&["/a"], "/b")),
            "neither has one"
        );
    }

    #[test]
    fn a_compress_that_settles_for_a_new_file_rewrites_none() {
        let mut packs =
            Footprint::making(texts(&["/s/x"]), false, "/z/a.7z".to_string()).rewriting("/z/a.7z".to_string());
        packs.now_makes("/z/a.zip".to_string());
        assert!(!one_archive(&packs, &Footprint::editing("/z/a.7z".to_string())));
    }

    #[test]
    fn one_archive_on_a_share_spelled_two_ways_is_one() {
        let edit = |id: &str, root: &str, archive: &str| {
            let mut footprint = Footprint::editing(archive.to_string());
            footprint.rooted_at(vec![(VolumeId::from_wire(id), root.to_string())]);
            footprint
        };
        let direct = edit("share", "smb-in-app://nas/x", "smb-in-app://nas/x/docs/a.zip");
        assert!(one_archive(
            &direct,
            &edit("share", "/Volumes/x", "/Volumes/x/docs/a.zip")
        ));
        assert!(!one_archive(&direct, &edit("share", "/Volumes/x", "/Volumes/x/a.zip")));
        assert!(!one_archive(
            &direct,
            &edit("share", "/Volumes/x", "/Volumes/xy/docs/a.zip")
        ));
        assert!(!one_archive(
            &direct,
            &edit("other", "/Volumes/x", "/Volumes/x/docs/a.zip")
        ));
    }

    #[test]
    fn an_undo_cannot_tell_beside_anything_that_touches_files() {
        let undo = Footprint::unknown();
        for other in [&copy(&["/a"], "/b"), &delete(&["/a"]), &undo] {
            assert_eq!(undo.order_matters_with(other), OrderMatters::CannotTell);
            assert_eq!(other.order_matters_with(&undo), OrderMatters::CannotTell);
        }
        assert!(!depends(&undo, &Footprint::nothing()));
    }

    /// A share opened without a mount, and mounted before the second one joined the line.
    #[test]
    fn one_volume_under_two_roots_cannot_tell() {
        let rooted = |mut footprint: Footprint, root: &str| {
            footprint.rooted_at(vec![(VolumeId::from_wire("share"), root.to_string())]);
            footprint
        };
        let direct = rooted(copy(&["/a"], "smb-in-app://nas/x/docs"), "smb-in-app://nas/x");
        let mounted = rooted(delete(&["/Volumes/x/docs"]), "/Volumes/x");
        assert_eq!(direct.order_matters_with(&mounted), OrderMatters::CannotTell);
        let beside = rooted(delete(&["/Volumes/x/other"]), "/Volumes/x");
        assert!(!depends(&mounted, &beside));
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
        assert!(!depends(&Footprint::nothing(), &delete(&["/"])));
        assert!(!depends(&Footprint::nothing(), &Footprint::nothing()));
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
