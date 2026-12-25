//! Reading and writing a backend's saved-server list.
//!
//! ❗ **A saved-server list is a convenience, ❌ never access to anything.** No
//! secret lives in one (those go to the Keychain, keyed by the backend's own
//! service string). But it holds what a person built up over time (accounts,
//! bucket places, pins, names, auto-reconnect switches), so a file that's there
//! but doesn't read is never saved over: `crate::state_recovery::read_state_file`
//! sets it aside first, and a list whose entries are `lenient_entries` keeps every
//! entry that reads and a copy of the whole file. A startup still never refuses to
//! run over a broken list.
//!
//! Each backend keeps its own in-memory mirror and its own `OnceLock<PathBuf>`;
//! what lives here is only the file handling they have in common.

use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

use crate::state_recovery::StateFile;
pub use crate::state_recovery::person_list::{PersonEntry, PersonList};
pub use crate::state_recovery::unsaved::{SavedList, UnsavedReason};

/// Reads `file_name` out of the app data dir into `T`, and hands back the path
/// to write it to.
///
/// `None` only when the app data dir can't be resolved, which means there is
/// nowhere to persist to at all. See [`read`] for the rest.
pub fn load<R: tauri::Runtime, T: Default + DeserializeOwned>(
    app: &tauri::AppHandle<R>,
    file_name: &str,
    file: StateFile,
) -> Option<(T, PathBuf)> {
    let dir = crate::config::resolved_app_data_dir(app).ok()?;
    let path = dir.join(file_name);
    let store = read(&path, file);
    Some((store, path))
}

/// Reads the list at `path` into `T`. A missing file is `T::default()`; so is one
/// that can't be read or parsed, which is set aside first (`file` names it in the
/// notice). When the set-aside can't happen, [`save`] refuses to write over it for
/// the session.
///
/// ❗ Touches nothing beside the file: a save may be running, and its `.json.tmp`
/// is its own until the rename. Launch sweeps leftovers
/// (`crate::state_recovery::sweep_leftover_temps`).
pub fn read<T: Default + DeserializeOwned>(path: &Path, file: StateFile) -> T {
    crate::state_recovery::read_state_file(path, file, |bytes| {
        serde_json::from_slice(bytes).map_err(|e| e.to_string())
    })
    .into_value()
    .unwrap_or_default()
}

/// Writes `store` back to `path` as `list`, durably (temp + rename).
///
/// A write that doesn't land reaches the person when it holds a change they made:
/// it's kept as `list`'s pending save and the main window shows the notice with "Try again"
/// (`crate::state_recovery::unsaved`). The answer is for a caller whose own
/// logic depends on the write; ❌ never show it to the person a second time.
pub fn save<T: PersonList>(path: &Path, list: SavedList, store: &T) -> Result<(), UnsavedReason> {
    crate::state_recovery::unsaved::save_list(path, list, store)
}

#[cfg(test)]
#[path = "server_list_file_test.rs"]
mod server_list_file_test;
