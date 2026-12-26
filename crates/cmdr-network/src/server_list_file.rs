//! Reading and writing a backend's saved-server list.
//!
//! ❗ **A saved-server list is a convenience, ❌ never access to anything.** No
//! secret lives in one (those go to the Keychain, keyed by the backend's own
//! service string). But it holds what a person built up over time (accounts,
//! bucket places, pins, names, auto-reconnect switches), so a file that's there
//! but doesn't read is never saved over: `cmdr_state_recovery::read_state_file`
//! sets it aside first, and a list whose entries are `lenient_entries` keeps every
//! entry that reads and a copy of the whole file. A startup still never refuses to
//! run over a broken list.
//!
//! Each backend keeps its own in-memory mirror and its own `OnceLock<PathBuf>`;
//! what lives here is only the file handling they have in common.

use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

use cmdr_state_recovery::StateFile;
pub(crate) use cmdr_state_recovery::person_list::{PersonEntry, PersonList};
pub(crate) use cmdr_state_recovery::unsaved::{SavedList, UnsavedReason};

/// Reads `file_name` out of `data_dir` into `T`, and hands back the path to write it
/// to. See [`read`] for the rest.
pub(crate) fn load<T: Default + DeserializeOwned>(data_dir: &Path, file_name: &str, file: StateFile) -> (T, PathBuf) {
    let path = data_dir.join(file_name);
    let store = read(&path, file);
    (store, path)
}

/// Reads the list at `path` into `T`. A missing file is `T::default()`; so is one
/// that can't be read or parsed, which is set aside first (`file` names it in the
/// notice). When the set-aside can't happen, [`save`] refuses to write over it for
/// the session.
///
/// ❗ Touches nothing beside the file: a save may be running, and its `.json.tmp`
/// is its own until the rename. Launch sweeps leftovers
/// (`cmdr_state_recovery::sweep_leftover_temps`).
pub(crate) fn read<T: Default + DeserializeOwned>(path: &Path, file: StateFile) -> T {
    cmdr_state_recovery::read_state_file(path, file, |bytes| {
        serde_json::from_slice(bytes).map_err(|e| e.to_string())
    })
    .into_value()
    .unwrap_or_default()
}

/// Writes `store` back to `path` as `list`, durably (temp + rename).
///
/// A write that doesn't land reaches the person when it holds a change they made:
/// it's kept as `list`'s pending save and the main window shows the notice with "Try again"
/// (`cmdr_state_recovery::unsaved`). The answer is for a caller whose own
/// logic depends on the write; ❌ never show it to the person a second time.
pub(crate) fn save<T: PersonList>(path: &Path, list: SavedList, store: &T) -> Result<(), UnsavedReason> {
    cmdr_state_recovery::unsaved::save_list(path, list, store)
}

#[cfg(test)]
#[path = "server_list_file_test.rs"]
mod server_list_file_test;
