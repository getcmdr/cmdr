//! Where each path of a native transfer lands: under its top-level source's
//! landing, `<destination>/<the leaf that source lands as>`, keyed on the SOURCE
//! path. Two sources sharing an original name but named apart therefore never
//! meet: each walks into its own landing (#1380).

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::state::FileInfo;
use crate::types::TransferLeaves;

/// The name of a staging folder's own subfolder that keeps a later source
/// sharing an earlier one's leaf apart ([`Landings::apart`]).
const APART_PREFIX: &str = ".cmdr-apart-";

/// Each top-level source paired with where it lands. Built once per run, before
/// the walk, so every per-file and per-folder path below a source is born at its
/// final name: staging, the journal, durability, and rollback all see the
/// requested paths, and the conflict and self-collision checks meet the renamed
/// path, ❌ never a bystander holding the source's own name.
///
/// Every lookup is hashed: each is asked once per source or per file, so one that
/// searched the sources would cost the square of a big selection (#2462).
pub(in crate::transfer) struct Landings {
    /// The landings, in the order their sources were given, each with how many names below the folder the
    /// run writes under it is: one, but for a Retry's (`TransferLeaves::headed`).
    roots: Vec<(PathBuf, usize)>,
    /// Where each source stands in `roots`.
    listed: HashMap<PathBuf, Listed>,
    /// How many components the shallowest and the deepest source have, so a path asks
    /// only about its ancestors in between: one, for sources picked in one folder.
    depths: (usize, usize),
}

/// A source's places in the list, which differ only for one listed twice.
struct Listed {
    /// Its first, which [`Landings::root_of`] answers.
    first: usize,
    /// The one a path under it lands by: its longest spelling (`/a/` over `/a`), the
    /// last of equals.
    holding: usize,
    /// How long that spelling is.
    spelled: usize,
}

impl Landings {
    /// `destination` joined with each source's leaf ([`TransferLeaves::leaf_of`]).
    /// A source with no final component lands nowhere, as no route transfers it by name.
    pub(in crate::transfer) fn new(sources: &[PathBuf], destination: &Path, leaves: &TransferLeaves) -> Self {
        Self::listing(sources.iter().filter_map(|source| {
            let leaf = leaves.leaf_of(source)?;
            // allowed-std-join: a native transfer's landing
            Some((source, destination.join(leaf), names_in(leaf)))
        }))
    }

    /// Each source with its landing, in the order given.
    fn listing<'a>(landed: impl Iterator<Item = (&'a PathBuf, PathBuf, usize)>) -> Self {
        let mut roots = Vec::with_capacity(landed.size_hint().1.unwrap_or(0));
        let mut listed: HashMap<PathBuf, Listed> = HashMap::with_capacity(roots.capacity());
        let mut depths = (usize::MAX, 0);
        for (at, (source, landing, names)) in landed.enumerate() {
            roots.push((landing, names));
            let spelled = source.as_os_str().len();
            if let Some(twin) = listed.get_mut(source) {
                if spelled >= twin.spelled {
                    (twin.holding, twin.spelled) = (at, spelled);
                }
                continue;
            }
            let depth = source.components().count();
            depths = (depths.0.min(depth), depths.1.max(depth));
            listed.insert(
                source.clone(),
                Listed {
                    first: at,
                    holding: at,
                    spelled,
                },
            );
        }
        Self { roots, listed, depths }
    }

    /// [`Self::new`] for a STAGING folder, where every top-level source must
    /// have a staged root of its own: a later source whose leaf an earlier one
    /// already takes (one name picked from two folders, or two that read as one
    /// name on a case- or form-insensitive disk) stages under
    /// `<staging>/.cmdr-apart-<n>/<leaf>` instead, so each staged copy is where
    /// its source's landing looks and meets the final destination's conflict
    /// step like any other clash (#1692). Answers the apart folders too, which
    /// the caller creates before the copy and removes once the staged items left.
    pub(in crate::transfer) fn apart(
        sources: &[PathBuf],
        staging: &Path,
        leaves: &TransferLeaves,
    ) -> (Self, Vec<PathBuf>) {
        let mut taken: HashSet<String> = HashSet::new();
        let mut apart = Vec::new();
        let landings = Self::listing(sources.iter().filter_map(|source| {
            let leaf = leaves.leaf_of(source)?;
            let key = cmdr_fs::name_fold::fold_name(&leaf.to_string_lossy()).into_owned();
            let root = if taken.insert(key) {
                // allowed-std-join: the local cross-FS move's own staging folder, a native path on its disk.
                staging.join(leaf)
            } else {
                // allowed-std-join: the local cross-FS move's own staging folder, a native path on its disk.
                let folder = staging.join(format!("{APART_PREFIX}{}", apart.len() + 1));
                apart.push(folder.clone());
                // allowed-std-join: the local cross-FS move's own staging folder, a native path on its disk.
                folder.join(leaf)
            };
            Some((source, root, names_in(leaf)))
        }));
        (landings, apart)
    }

    /// The folder `path`'s top-level source lands in: the destination (or the
    /// staging folder) itself, or the apart folder [`Self::apart`] gave it.
    pub(in crate::transfer) fn folder_of(&self, path: &Path) -> Option<&Path> {
        let (_, (landing, names)) = self.holding(path)?;
        landing.ancestors().nth(*names)
    }

    /// The folders between a staging folder (or an apart one) and what a Retry stages below it, deepest
    /// first. The person has each already, so the caller makes them before the copy, ❌ never as folders
    /// this move made, and takes them away with the staging folder.
    pub(in crate::transfer) fn folders_between(&self) -> Vec<PathBuf> {
        let above = self
            .roots
            .iter()
            .flat_map(|(root, names)| root.ancestors().skip(1).take(names - 1));
        let distinct: HashSet<&Path> = above.collect();
        let mut folders: Vec<PathBuf> = distinct.into_iter().map(Path::to_path_buf).collect();
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));
        folders
    }

    /// The deepest source holding `path` (itself included), as `path` spells it, and its
    /// landing.
    fn holding<'p>(&self, path: &'p Path) -> Option<(&'p Path, &(PathBuf, usize))> {
        let (shallowest, deepest) = self.depths;
        // `ancestors` drops one component a step, `path` itself first.
        path.ancestors()
            .skip(path.components().count().saturating_sub(deepest))
            .take(deepest.checked_sub(shallowest)? + 1)
            .find_map(|above| Some((above, &self.roots[self.listed.get(above)?.holding])))
    }

    /// Where the top-level `source` itself lands.
    pub(in crate::transfer) fn root_of(&self, source: &Path) -> Option<&Path> {
        self.listed
            .get(source)
            .map(|listed| self.roots[listed.first].0.as_path())
    }

    /// Where `path` (a source, or anything the scan found under one) lands: the
    /// deepest source holding it, rebased onto that source's landing. `None` when
    /// no source holds it, which the scan over these sources never produces.
    pub(in crate::transfer) fn of(&self, path: &Path) -> Option<PathBuf> {
        let (source, (landing, _)) = self.holding(path)?;
        let rest = path.strip_prefix(source).ok()?;
        // `join("")` would add a trailing separator to a file's own landing.
        Some(if rest.as_os_str().is_empty() {
            landing.clone()
        } else {
            // allowed-std-join: a native transfer's landing
            landing.join(rest)
        })
    }

    /// Where a scanned file lands: [`Self::of`], else the scan's own layout under
    /// `destination` (a cached file list that isn't under these sources, which the
    /// walk then meets as the failure it is).
    pub(in crate::transfer) fn file(&self, file: &FileInfo, destination: &Path) -> PathBuf {
        self.of(&file.path).unwrap_or_else(|| file.dest_path(destination))
    }
}

/// How many names `leaf` is: one, or a Retry's folders and then its name.
fn names_in(leaf: &OsStr) -> usize {
    Path::new(leaf).components().count().max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_sharing_a_name_land_under_their_own_leaves() {
        let (one, two) = (PathBuf::from("/src/one/scans"), PathBuf::from("/src/two/scans"));
        let leaves = TransferLeaves::per_source([(crate::testing::app_path_of(&one), "2026-01 scans".to_string())]);
        let landings = Landings::new(&[one.clone(), two.clone()], Path::new("/dst"), &leaves);

        assert_eq!(landings.of(&one), Some(PathBuf::from("/dst/2026-01 scans")));
        assert_eq!(
            landings.of(&one.join("sub/page.png")),
            Some(PathBuf::from("/dst/2026-01 scans/sub/page.png"))
        );
        assert_eq!(
            landings.of(&two.join("page.png")),
            Some(PathBuf::from("/dst/scans/page.png"))
        );
        assert_eq!(landings.root_of(&two), Some(Path::new("/dst/scans")));
        assert_eq!(landings.of(Path::new("/elsewhere/page.png")), None);
    }

    /// A later source whose leaf an earlier one takes (exactly, or as one name
    /// on a case-insensitive disk) stages in an apart folder of its own (#1692).
    #[test]
    fn a_repeated_leaf_stages_apart() {
        let sources = [
            PathBuf::from("/src/a/x.txt"),
            PathBuf::from("/src/b/x.txt"),
            PathBuf::from("/src/c/X.txt"),
            PathBuf::from("/src/d/y.txt"),
        ];
        let (landings, apart) = Landings::apart(&sources, Path::new("/stage"), &TransferLeaves::default());
        assert_eq!(
            apart,
            [
                PathBuf::from("/stage/.cmdr-apart-1"),
                PathBuf::from("/stage/.cmdr-apart-2")
            ]
        );
        assert_eq!(landings.root_of(&sources[0]), Some(Path::new("/stage/x.txt")));
        assert_eq!(
            landings.root_of(&sources[1]),
            Some(Path::new("/stage/.cmdr-apart-1/x.txt"))
        );
        assert_eq!(
            landings.root_of(&sources[2]),
            Some(Path::new("/stage/.cmdr-apart-2/X.txt"))
        );
        assert_eq!(landings.root_of(&sources[3]), Some(Path::new("/stage/y.txt")));
        assert_eq!(landings.folder_of(&sources[1]), Some(Path::new("/stage/.cmdr-apart-1")));
        assert_eq!(landings.folder_of(&sources[3]), Some(Path::new("/stage")));
    }

    /// A name that merely starts like a source's isn't under it.
    #[test]
    fn a_sibling_with_a_longer_name_is_not_under_a_source() {
        let landings = Landings::new(
            &[PathBuf::from("/src/scan")],
            Path::new("/dst"),
            &TransferLeaves::default(),
        );
        assert_eq!(landings.of(Path::new("/src/scans/page.png")), None);
    }
}

#[cfg(test)]
#[path = "named_destination_lookup_tests.rs"]
mod lookup_tests;
