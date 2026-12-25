//! [`Landings`] answers every lookup as the search through its sources did (#2462): both run
//! over random source lists, and the search stays here as the reference.

use std::collections::HashMap;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::Instant;

use proptest::prelude::*;

use super::{APART_PREFIX, Landings};
use crate::source_list_test_support::{any_source, any_sources, assert_grows_with_the_list};
use crate::transfer::copy::apply_dir_remap;
use crate::types::TransferLeaves;

/// The landings as a list, every lookup a search through it.
struct Searched {
    roots: Vec<(PathBuf, PathBuf)>,
}

impl Searched {
    fn new(sources: &[PathBuf], destination: &Path, leaves: &TransferLeaves) -> Self {
        let roots = sources
            .iter()
            .filter_map(|source| Some((source.clone(), destination.join(leaves.leaf_of(source)?))))
            .collect();
        Self { roots }
    }

    fn apart(sources: &[PathBuf], staging: &Path, leaves: &TransferLeaves) -> (Self, Vec<PathBuf>) {
        let mut taken: Vec<String> = Vec::new();
        let mut apart = Vec::new();
        let roots = sources
            .iter()
            .filter_map(|source| {
                let leaf = leaves.leaf_of(source)?;
                let key = cmdr_fs::name_fold::fold_name(&leaf.to_string_lossy()).into_owned();
                let root = if taken.contains(&key) {
                    let folder = staging.join(format!("{APART_PREFIX}{}", apart.len() + 1));
                    apart.push(folder.clone());
                    folder.join(leaf)
                } else {
                    taken.push(key);
                    staging.join(leaf)
                };
                Some((source.clone(), root))
            })
            .collect();
        (Self { roots }, apart)
    }

    fn holding(&self, path: &Path) -> Option<&(PathBuf, PathBuf)> {
        self.roots
            .iter()
            .filter(|(source, _)| path.starts_with(source))
            .max_by_key(|(source, _)| source.as_os_str().len())
    }

    fn folder_of(&self, path: &Path) -> Option<&Path> {
        self.holding(path).and_then(|(_, landing)| landing.parent())
    }

    fn root_of(&self, source: &Path) -> Option<&Path> {
        self.roots
            .iter()
            .find(|(candidate, _)| candidate == source)
            .map(|(_, landing)| landing.as_path())
    }

    fn of(&self, path: &Path) -> Option<PathBuf> {
        let (source, landing) = self.holding(path)?;
        let rest = path.strip_prefix(source).ok()?;
        Some(if rest.as_os_str().is_empty() {
            landing.clone()
        } else {
            landing.join(rest)
        })
    }
}

/// Byte for byte: `Path` equality would pass a trailing separator, which a landing can't have.
fn assert_same(landings: &Landings, searched: &Searched, asked: &[PathBuf]) {
    for path in asked {
        let text = |landed: Option<PathBuf>| landed.map(PathBuf::into_os_string);
        let owned = |landed: Option<&Path>| text(landed.map(Path::to_path_buf));
        assert_eq!(text(landings.of(path)), text(searched.of(path)), "of {path:?}");
        assert_eq!(
            owned(landings.root_of(path)),
            owned(searched.root_of(path)),
            "root_of {path:?}"
        );
        assert_eq!(
            owned(landings.folder_of(path)),
            owned(searched.folder_of(path)),
            "folder_of {path:?}"
        );
    }
}

proptest! {
    #[test]
    fn a_landing_is_what_a_search_through_the_sources_found(
        sources in any_sources(),
        others in prop::collection::vec(any_source(), 0..12),
        renamed in prop::option::of(0..12usize),
    ) {
        let leaves = TransferLeaves::per_source(
            renamed
                .and_then(|at| sources.get(at))
                .map(|source| (crate::testing::app_path_of(source), "chosen".to_string())),
        );
        // Each source, what's below it, and paths that may be under none.
        let below = sources.iter().flat_map(|source| [source.join("a"), source.join("A/ab/x.txt")]);
        let asked: Vec<PathBuf> = sources.iter().cloned().chain(below).chain(others).collect();
        let to = Path::new("/dst");

        assert_same(&Landings::new(&sources, to, &leaves), &Searched::new(&sources, to, &leaves), &asked);

        // Here a source listed twice has two landings, so which one answers shows.
        let (staged, folders) = Landings::apart(&sources, to, &leaves);
        let (searched, searched_folders) = Searched::apart(&sources, to, &leaves);
        prop_assert_eq!(folders, searched_folders);
        assert_same(&staged, &searched, &asked);
    }
}

/// The deepest redirect above `dest`, as a search through all of them found it.
fn searched_remap(dest: &Path, dir_remap: &HashMap<PathBuf, PathBuf>) -> PathBuf {
    let above = dir_remap.iter().filter(|(from, _)| dest.starts_with(from));
    let Some((from, to)) = above.max_by_key(|(from, _)| from.as_os_str().len()) else {
        return dest.to_path_buf();
    };
    match dest.strip_prefix(from) {
        Ok(rest) if !rest.as_os_str().is_empty() => to.join(rest),
        _ => to.clone(),
    }
}

proptest! {
    #[test]
    fn a_redirect_is_what_a_search_through_them_found(
        redirected in any_sources(),
        others in prop::collection::vec(any_source(), 0..12),
    ) {
        let dir_remap: HashMap<PathBuf, PathBuf> =
            redirected.iter().enumerate().map(|(at, from)| (from.clone(), PathBuf::from(format!("/to/{at}")))).collect();
        let below = redirected.iter().map(|from| from.join("a/x.txt"));
        for dest in redirected.iter().cloned().chain(below).chain(others) {
            prop_assert_eq!(
                apply_dir_remap(&dest, &dir_remap).into_os_string(),
                searched_remap(&dest, &dir_remap).into_os_string()
            );
        }
    }
}

/// A picked folder and a picked item inside it: what's under the item lands with the item,
/// whichever came first, and the rest with the folder.
#[test]
fn a_file_lands_with_the_deepest_source_holding_it() {
    let (outer, inner) = (PathBuf::from("/src/a"), PathBuf::from("/src/a/b/c"));
    for sources in [[outer.clone(), inner.clone()], [inner, outer]] {
        let landings = Landings::new(&sources, Path::new("/dst"), &TransferLeaves::default());
        for (file, landed) in [
            ("/src/a/b/c/d/x.txt", "/dst/c/d/x.txt"),
            ("/src/a/b/c", "/dst/c"),
            ("/src/a/b/x.txt", "/dst/a/b/x.txt"),
            ("/src/a", "/dst/a"),
        ] {
            assert_eq!(landings.of(Path::new(file)), Some(PathBuf::from(landed)), "{file}");
        }
    }
}

#[test]
fn a_big_selection_costs_each_lookup_no_search() {
    let landings = |sources: &[PathBuf]| Landings::new(sources, Path::new("/dst"), &TransferLeaves::default());
    assert_grows_with_the_list("root_of", |sources| {
        let landings = landings(sources);
        let start = Instant::now();
        for source in sources {
            black_box(landings.root_of(source));
        }
        start.elapsed()
    });
    assert_grows_with_the_list("of", |sources| {
        let landings = landings(sources);
        let start = Instant::now();
        for source in sources {
            black_box(landings.of(source));
        }
        start.elapsed()
    });
    // A big selection duplicated in place: every item of it is redirected.
    assert_grows_with_the_list("apply_dir_remap", |sources| {
        let dir_remap = sources
            .iter()
            .map(|source| (source.clone(), source.join("1")))
            .collect();
        let start = Instant::now();
        for source in sources {
            black_box(apply_dir_remap(source, &dir_remap));
        }
        start.elapsed()
    });
    assert_grows_with_the_list("apart", |sources| {
        let start = Instant::now();
        black_box(Landings::apart(sources, Path::new("/dst"), &TransferLeaves::default()));
        start.elapsed()
    });
}
