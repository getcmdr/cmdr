//! Who hears that a pane started listing a folder: the engine's ledger, through the
//! app's volume answers (`host_wiring/operations/volumes.rs`), told by the listing
//! command.

use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;

/// One `on_folder_listed` listener.
pub(crate) type FolderListener = Arc<dyn Fn(&str, &AppPath) + Send + Sync>;

/// The engine's `on_folder_listed` listeners: its ledger, once it holds an
/// original aside (`crates/cmdr-operations/src/in_flight_listeners.rs`).
static FOLDER_LISTENERS: Mutex<Vec<FolderListener>> = Mutex::new(Vec::new());

/// A pane started listing `folder` on `volume_id` (`list_directory_start_streaming`).
/// Each listener returns at once; empty, which is nearly always, it's one lock.
pub(crate) fn announce_folder_listed(volume_id: &str, folder: &AppPath) {
    // Outside the lock, so a listener may register another.
    let listeners = FOLDER_LISTENERS.lock_ignore_poison().clone();
    for listener in listeners {
        listener(volume_id, folder);
    }
}

/// Adds `listener` to the ones [`announce_folder_listed`] tells.
pub(crate) fn on_folder_listed(listener: FolderListener) {
    FOLDER_LISTENERS.lock_ignore_poison().push(listener);
}
