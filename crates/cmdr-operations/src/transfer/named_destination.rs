//! Where each path of a native transfer lands: under its top-level source's
//! landing, `<destination>/<the leaf that source lands as>`, keyed on the SOURCE
//! path. Two sources sharing an original name but named apart therefore never
//! meet: each walks into its own landing (#1380).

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
pub(in crate::transfer) struct Landings {
    roots: Vec<(PathBuf, PathBuf)>,
}

impl Landings {
    /// `destination` joined with each source's leaf ([`TransferLeaves::leaf_of`]).
    /// A source with no final component lands nowhere, as no route transfers it by name.
    pub(in crate::transfer) fn new(sources: &[PathBuf], destination: &Path, leaves: &TransferLeaves) -> Self {
        let roots = sources
            .iter()
            .filter_map(|source| {
                let leaf = leaves.leaf_of(source)?;
                // allowed-std-join: a native transfer's landing
                Some((source.clone(), destination.join(leaf)))
            })
            .collect();
        Self { roots }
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
        let mut taken: Vec<String> = Vec::new();
        let mut apart = Vec::new();
        let roots = sources
            .iter()
            .filter_map(|source| {
                let leaf = leaves.leaf_of(source)?;
                let key = cmdr_fs::name_fold::fold_name(&leaf.to_string_lossy()).into_owned();
                let root = if taken.contains(&key) {
                    // allowed-std-join: the local cross-FS move's own staging folder, a native path on its disk.
                    let folder = staging.join(format!("{APART_PREFIX}{}", apart.len() + 1));
                    apart.push(folder.clone());
                    // allowed-std-join: the local cross-FS move's own staging folder, a native path on its disk.
                    folder.join(leaf)
                } else {
                    taken.push(key);
                    // allowed-std-join: the local cross-FS move's own staging folder, a native path on its disk.
                    staging.join(leaf)
                };
                Some((source.clone(), root))
            })
            .collect();
        (Self { roots }, apart)
    }

    /// The folder `path`'s top-level source lands in: the destination (or the
    /// staging folder) itself, or the apart folder [`Self::apart`] gave it.
    pub(in crate::transfer) fn folder_of(&self, path: &Path) -> Option<&Path> {
        self.roots
            .iter()
            .filter(|(source, _)| path.starts_with(source))
            .max_by_key(|(source, _)| source.as_os_str().len())
            .and_then(|(_, landing)| landing.parent())
    }

    /// Where the top-level `source` itself lands.
    pub(in crate::transfer) fn root_of(&self, source: &Path) -> Option<&Path> {
        self.roots
            .iter()
            .find(|(candidate, _)| candidate == source)
            .map(|(_, landing)| landing.as_path())
    }

    /// Where `path` (a source, or anything the scan found under one) lands: the
    /// deepest source holding it, rebased onto that source's landing. `None` when
    /// no source holds it, which the scan over these sources never produces.
    pub(in crate::transfer) fn of(&self, path: &Path) -> Option<PathBuf> {
        let (source, landing) = self
            .roots
            .iter()
            .filter(|(source, _)| path.starts_with(source))
            .max_by_key(|(source, _)| source.as_os_str().len())?;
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
