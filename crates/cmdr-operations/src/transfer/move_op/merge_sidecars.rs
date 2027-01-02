//! The `._name` files of a folder a local merge moves out of, on a drive whose kernel keeps
//! `name`'s tags there (`cmdr_fs::apple_double`): FAT, exFAT, and a share without named streams.
//!
//! Renaming or removing `name` takes its `._name` along, so such a file is no item of the merge:
//! it ends wherever its item does. ❗ And it never goes first. The kernel drops the `._name` at
//! the new name when the item renamed there has none beside it, so one moved ahead of its item is
//! lost. Pinned on real drives by `fat_merge_hand_run_tests.rs`.

use cmdr_fs::apple_double::is_sidecar_name;
use cmdr_fs::disk as fs;
use cmdr_fs::name_fold::fold_name;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const PREFIX: &str = "._";

/// Whether `path` is named like one.
pub(super) fn is_dotted(path: &Path) -> bool {
    (path.file_name()).is_some_and(|name| name.as_encoded_bytes().starts_with(PREFIX.as_bytes()))
}

/// One thing left to move out of a folder.
pub(super) struct Row {
    /// As the listing gave it: a failed row fails the merge where it sits.
    pub(super) listed: std::io::Result<PathBuf>,
    /// The name to move it to, for a `._name` that has to follow an item landed aside.
    pub(super) lands_as: Option<OsString>,
}

impl Row {
    pub(super) fn of(path: PathBuf) -> Self {
        Self {
            listed: Ok(path),
            lands_as: None,
        }
    }
}

/// The `._name` files of one folder, each by the item it belongs to.
// DEFAULT-OK: none, which is every folder on a disk that keeps tags itself.
#[derive(Default)]
pub(super) struct Sidecars(HashMap<PathBuf, PathBuf>);

impl Sidecars {
    /// Takes them out of `rows`. `keeps_sidecars` says whether the folder's drive has any, and is
    /// asked only where a `._` name is listed.
    ///
    /// A `._name` with no `name` in the listing stays a row: it's a file of its own. So does a
    /// folder of such a name, and a `._._name`, which the kernel moves along with nothing.
    pub(super) fn take_out_of(rows: &mut VecDeque<Row>, keeps_sidecars: impl FnOnce() -> bool) -> Self {
        let name_of = |row: &Row| Some(row.listed.as_ref().ok()?.file_name()?.to_owned());
        let is_listed_dotted = |row: &Row| row.listed.as_ref().is_ok_and(|path| is_dotted(path));
        if !rows.iter().any(is_listed_dotted) || !keeps_sidecars() {
            return Self::default();
        }
        // Exactly named first. Such a drive compares names folded, so `._A` is `a`'s too.
        let mut exact: HashMap<OsString, PathBuf> = HashMap::new();
        let mut folded: HashMap<String, PathBuf> = HashMap::new();
        for row in rows.iter() {
            if let (Ok(path), Some(name)) = (&row.listed, name_of(row))
                && !is_dotted(path)
            {
                folded.insert(fold_name(&name.to_string_lossy()).into_owned(), path.clone());
                exact.insert(name, path.clone());
            }
        }
        let mut of_item = HashMap::new();
        rows.retain(|row| {
            let (Ok(path), Some(name)) = (&row.listed, name_of(row)) else {
                return true;
            };
            let mut item = None;
            is_sidecar_name(&name, true, |sibling| {
                item = (exact.get(sibling)).or_else(|| folded.get(fold_name(&sibling.to_string_lossy()).as_ref()));
                item.is_some()
            });
            let Some(item) = item.filter(|item| !of_item.contains_key(*item)) else {
                return true;
            };
            if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
                return true;
            }
            of_item.insert(item.clone(), path.clone());
            false
        });
        Self(of_item)
    }

    /// The one of `item`, which is settled by whoever asks.
    pub(super) fn take(&mut self, item: &Path) -> Option<PathBuf> {
        self.0.remove(item)
    }
}

/// What became of a `._name` once its item landed.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Followed {
    /// It's beside its item, at this path.
    Along(PathBuf),
    /// It isn't, so it's a row like any other now: one still there moves to this name, and one
    /// that's nowhere is missing.
    No(OsString),
}

/// Looks where `sidecar` went, its item having landed at `landed`. ❗ Both halves: gone from where it
/// was AND there beside the item, or a file somebody took away would pass for one that arrived.
pub(super) fn followed(sidecar: &Path, landed: &Path) -> Followed {
    let mut name = OsString::from(PREFIX);
    name.push(landed.file_name().unwrap_or_default());
    // allowed-std-join: the local move engine's native paths
    let beside = landed.with_file_name(&name);
    let left = fs::symlink_metadata(sidecar).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    match left && fs::symlink_metadata(&beside).is_ok() {
        true => Followed::Along(beside),
        false => Followed::No(name),
    }
}

/// Whether the drive under `folder` has such files at all.
pub(super) fn drive_keeps_sidecars(folder: &Path) -> bool {
    #[cfg(test)]
    if played::PLAYS_FAT.get() {
        return true;
    }
    cmdr_fs::apple_double::volume_keeps_sidecars(folder)
}

/// Any disk as a drive with such files, for the moves of one test's thread.
#[cfg(test)]
pub(super) mod played {
    use std::cell::Cell;

    thread_local!(pub(super) static PLAYS_FAT: Cell<bool> = const { Cell::new(false) });

    pub(in super::super) struct Played;

    pub(in super::super) fn on_a_fat_drive() -> Played {
        PLAYS_FAT.set(true);
        Played
    }

    impl Drop for Played {
        fn drop(&mut self) {
            PLAYS_FAT.set(false);
        }
    }
}
