//! Which `._name` belongs to which item. A delete of `name` takes its `._name` along on a disk
//! that keeps no tags itself (macOS does it on FAT and exFAT, `cmdr_fs::apple_double`) and on a
//! share that keeps resource forks there (`cmdr-smb`'s `apple_double.rs`), so a delete that may
//! only take what it can vouch for looks at both (`delete/packed_sweep.rs`).
//!
//! Names pair folded ([`fold_name`]), as such a disk compares them: Windows renames `photo.JPG`
//! to `photo.jpg` and leaves `._photo.JPG`, which macOS still reads as its tags. On a disk that
//! tells the two apart, this only keeps more.

use std::collections::{HashMap, HashSet};

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, ListedFolder, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::name_fold::fold_name;

const PREFIX: &str = "._";

/// The folded name of `path`.
fn key_of(path: &AppPath) -> Option<String> {
    Some(fold_name(&path.file_name()?.wire()).into_owned())
}

/// The folded name of the item a `._name` at `path` would belong to, there or not. `None` for
/// any other name.
fn key_of_item(path: &AppPath) -> Option<String> {
    let name = path.file_name()?.wire();
    let item = name.strip_prefix(PREFIX).filter(|item| !item.is_empty())?;
    Some(fold_name(item).into_owned())
}

/// Where the `._name` of the item at `path` would be. `None` for a `._name` itself.
pub(crate) fn sidecar_of(path: &AppPath) -> Option<AppPathBuf> {
    let listed = path.file_name()?.wire();
    if listed.starts_with(PREFIX) {
        return None;
    }
    let text = format!("{PREFIX}{listed}");
    let name = AppName::from_listed_text(&text).ok()?;
    ListedFolder::new(path.parent()?).join(&name).ok()
}

/// A folder's listed rows, or one file's own, and how they pair.
// DEFAULT-OK: no rows is what a folder that's gone, or not read yet, has to show
#[derive(Default)]
pub(crate) struct Rows {
    pub(crate) by_path: HashMap<AppPathBuf, FileEntry>,
    /// The `._name` files, by the folded name of their item.
    sidecars: HashMap<String, Vec<AppPathBuf>>,
    /// Every row's folded name. Empty in a folder with no `._name`, which so pays nothing.
    names: HashSet<String>,
}

impl Rows {
    pub(crate) fn new(by_path: HashMap<AppPathBuf, FileEntry>) -> Self {
        let mut sidecars: HashMap<String, Vec<AppPathBuf>> = HashMap::new();
        for (path, entry) in &by_path {
            if !entry.is_directory
                && let Some(item) = key_of_item(path)
            {
                sidecars.entry(item).or_default().push(path.clone());
            }
        }
        let names = if sidecars.is_empty() {
            HashSet::new()
        } else {
            by_path.keys().filter_map(|path| key_of(path)).collect()
        };
        Self {
            by_path,
            sidecars,
            names,
        }
    }

    /// Whether `path` is a `._name` whose item is listed too.
    pub(crate) fn hold_item_of(&self, path: &AppPath) -> bool {
        !self.names.is_empty() && key_of_item(path).is_some_and(|item| self.names.contains(&item))
    }

    /// The listed `._name` files of the item at `path`.
    pub(crate) fn sidecars_of(&self, path: &AppPath) -> impl Iterator<Item = (&AppPathBuf, &FileEntry)> {
        let key = if self.sidecars.is_empty() { None } else { key_of(path) };
        key.and_then(|key| self.sidecars.get(&key))
            .into_iter()
            .flatten()
            .filter_map(|sidecar| self.by_path.get_key_value(sidecar))
    }
}

/// `sources` in the order a delete takes them, each `._name` after every other item, beside the
/// source it belongs to when that's among them.
pub(crate) fn items_first(sources: &[AppPathBuf]) -> Vec<(&AppPathBuf, Option<&AppPathBuf>)> {
    let picked: HashMap<(Option<&AppPath>, String), &AppPathBuf> = sources
        .iter()
        .filter_map(|source| Some(((source.parent(), key_of(source)?), source)))
        .collect();
    let (sidecars, items): (Vec<_>, Vec<_>) = sources
        .iter()
        .map(|source| {
            let item = key_of_item(source).and_then(|item| picked.get(&(source.parent(), item)).copied());
            (source, item)
        })
        .partition(|(_, item)| item.is_some());
    items.into_iter().chain(sidecars).collect()
}
