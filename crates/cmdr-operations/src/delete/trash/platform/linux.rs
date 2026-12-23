//! Linux: the `trash` crate's XDG trash, with the in-trash location read back from the
//! layout it writes (`super::xdg`), since the crate doesn't report it.

use cmdr_fs::disk as fs;
use std::path::{Path, PathBuf};

use super::super::super::super::mutation_error::MutationError;
use super::super::super::super::types::TrashRefusalKind;
use super::xdg::{self, Slot};
use crate::trash_landing::TrashLanding;

/// The XDG trash doesn't say where an item landed; `xdg.rs` reads it back from the
/// layout, which can be ambiguous, so whether undo can find an item is known only
/// after it's trashed (`reversibility.rs`).
pub(crate) const REPORTS_WHERE_IT_LANDS: bool = false;

/// [`move_to_trash_sync`]: there's no Finder to ask here.
pub(crate) fn move_to_trash_with(
    path: &Path,
    _finder: super::super::FinderFallback,
    _person: &dyn super::PersonWait,
) -> Result<TrashLanding, MutationError> {
    move_to_trash_sync(path).map(TrashLanding::reported)
}

/// Moves `path` to the trash via the `trash` crate, and returns where it landed
/// (`<trash>/files/<name>`) when the XDG layout shows it unambiguously. `None` means it's
/// trashed but the location is unknown, which the journal turns into an honest "can't
/// roll back" (`TrashLocationUnknown`).
pub fn move_to_trash_sync(path: &Path) -> Result<Option<PathBuf>, MutationError> {
    if fs::symlink_metadata(path).is_err() {
        return Err(MutationError::NotFound {
            path: crate::wire_paths::engine_text(path),
        });
    }

    // Read before the move: the slot each candidate trash would give the item now.
    let expected = Expected::of(path);

    // Linux has no NSError to classify, and the `trash` crate's own error kinds don't
    // map onto the macOS permission question the UI asks. `Other` keeps the offer off.
    trash::delete(path).map_err(|e| MutationError::TrashRefused {
        reason: TrashRefusalKind::Other,
        detail: e.to_string(),
        codes: None,
    })?;
    let landed = expected.and_then(|expected| expected.landed());
    if landed.is_none() {
        log::warn!(target: "trash", "trashed, but couldn't tell where in the trash it landed; it can't be rolled back");
    }
    Ok(landed)
}

/// Where a trash of one item could land: each candidate trash folder's next free slot, and
/// the path its record will name.
struct Expected {
    original: PathBuf,
    slots: Vec<Slot>,
}

impl Expected {
    fn of(path: &Path) -> Option<Self> {
        // The crate records the canonical parent plus the item's own name (`trash` 5.4
        // `canonicalize_paths`), so a symlink in the item's place is named, not followed.
        let name = path.file_name()?;
        let original = fs::canonicalize(path.parent()?).ok()?.join(name); // allowed-std-join: a local native path
        let slots = candidate_trashes(&original)
            .iter()
            .filter_map(|trash| xdg::next_free_slot(trash, name))
            .collect();
        Some(Self { original, slots })
    }

    /// The one slot that now holds the item. Two (only a race with another trash of the
    /// same path could do that) or none answer `None`.
    fn landed(self) -> Option<PathBuf> {
        let mut holding = self.slots.into_iter().filter(|slot| xdg::holds(slot, &self.original));
        let slot = holding.next()?;
        holding.next().is_none().then_some(slot.item)
    }
}

/// Every trash folder the crate may pick for `original`: the home trash, and each
/// ancestor's `.Trash/<uid>` and `.Trash-<uid>`. The crate picks by the mount table (the
/// mount holding the item, falling back to the home trash); asking every ancestor instead
/// costs a few `lstat`s and can't disagree with it about which mount that is.
fn candidate_trashes(original: &Path) -> Vec<PathBuf> {
    // SAFETY: `getuid` takes no arguments, touches no memory of ours, and can't fail.
    let uid = unsafe { libc::getuid() };
    let home = home_trash();
    let per_mount = original.ancestors().skip(1).flat_map(|ancestor| {
        let shared = ancestor.join(".Trash").join(uid.to_string()); // allowed-std-join: a local native path
        let own = ancestor.join(format!(".Trash-{uid}")); // allowed-std-join: a local native path
        [shared, own]
    });
    home.into_iter().chain(per_mount).collect()
}

/// `$XDG_DATA_HOME/Trash`, else `$HOME/.local/share/Trash`, as the crate reads them.
fn home_trash() -> Option<PathBuf> {
    let set = |name: &str| {
        let value = std::env::var_os(name).filter(|value| !value.is_empty());
        value.map(PathBuf::from) // allowed-native-text: the environment's own native paths
    };
    let data_home = set("XDG_DATA_HOME");
    // allowed-std-join: a local native path
    let home_trash = data_home.map(|data| data.join("Trash"));
    // allowed-std-join: a local native path
    home_trash.or_else(|| set("HOME").map(|home| home.join(".local/share/Trash")))
}

/// Never reached: [`trash_dir_for_path`] names no folder here.
pub(in super::super) fn trash_folder_facts(_trash: &Path) -> String {
    "no trash folder to read".to_string()
}

/// Always `None`: the XDG layout has no single answer for a path before its item is
/// trashed (the crate picks the mount's own trash or falls back to the home one).
pub fn trash_dir_for_path(_path: &Path) -> Option<PathBuf> {
    None
}

/// Drops the `.trashinfo` record of an item a restore took back out of `files/`, or the
/// desktop's trash would list an item that's gone. A no-op for any path that isn't an
/// entry in a trash folder (`xdg::record_of`).
pub(crate) fn forget_restored(in_trash: &Path) {
    if let Some(record) = xdg::record_of(in_trash)
        && let Err(e) = fs::remove_file(&record)
    {
        log::warn!(target: "trash", "couldn't remove a restored item's trash record: {}", e.kind());
    }
}

#[cfg(test)]
#[path = "linux_tests.rs"]
mod tests;
