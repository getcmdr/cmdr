//! What the person opens in Cmdr, as IPC: a visit to a folder. Pass-throughs to `visits_host`.
//!
//! The frontend's navigation-commit point tells of each visit when a pane settles on a folder. It
//! becomes a count and a last-visit time in the person's visit store (crate `cmdr-visits`):
//! nothing of what's inside, and nothing leaves this device (`docs/security.md` § "Folder-importance
//! visit signal"). "Go to folder" finds the folder by it, and the folder scorer reads the counts
//! of the drives it scores.
//!
//! Which folders count, and under what path: `visits_host/which_folders.rs`.

use cmdr_fs::volume::VolumeId;

use crate::location::Location;
use crate::visits_host::which_folders;

/// Record that the person opened `location`. Fire-and-forget: a visit that can't be recorded
/// never blocks or breaks navigation, so nothing is answered, only logged.
///
/// ❗ Reads what's in memory alone: the drive isn't asked, woken, or listed.
#[tauri::command]
#[specta::specta]
pub async fn record_visit(location: Location) {
    let Some(visits) = crate::visits_host::visits() else {
        return;
    };
    let Location { volume_id, path } = location;
    let Some(volume) = crate::volume_registry::get_volume_manager().get(&volume_id) else {
        return;
    };
    let usb_port = usb_port_of(&volume_id).await;
    let Some(path) = which_folders::kept_path(&volume_id, volume.root(), &path, usb_port) else {
        log::debug!(target: "visits", "a visit on '{volume_id}' doesn't count");
        return;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    // Noted before anything else can happen, so quitting finds it (`app_lifecycle.rs`). One
    // save writes a whole burst; whoever told a visit while one was due has nothing to do.
    if !visits.note(&volume_id, &path, now) {
        return;
    }
    // Off the IPC thread: it writes to disk.
    match tauri::async_runtime::spawn_blocking(move || visits.save()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::warn!(target: "visits", "visits not saved yet, trying again with the next one: {e}"),
        Err(e) => log::warn!(target: "visits", "the task saving visits panicked: {e}"),
    }
}

/// The USB location of the phone `volume_id` is on over MTP, from the open sessions' own list.
async fn usb_port_of(volume_id: &VolumeId) -> Option<u64> {
    let device_id = cmdr_fs::volume::mtp_ids::device_id_of_volume(volume_id.as_str())?;
    let info = crate::mtp::connection_manager().get_device_info(device_id).await?;
    Some(info.device.location_id)
}

/// Turns counting opened folders on or off, pushed from the frontend whenever
/// `folderVisits.enabled` changes. The organization's policy can hold it off. Once this answers an
/// "off", nothing is written any more, also not a folder opened a moment before.
#[tauri::command]
#[specta::specta]
pub async fn set_folder_visits_enabled(value: bool) {
    // Off the IPC thread: off waits for a save under way.
    if let Err(e) = tauri::async_runtime::spawn_blocking(move || crate::visits_host::apply_switch(value)).await {
        log::warn!(target: "visits", "the task switching visits panicked: {e}");
    }
}

/// Why the visits weren't all deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DeleteVisitsError {
    /// A file couldn't be deleted, or an older build's visits were still moving over. Asking again
    /// deletes what's left.
    NotAllDeleted,
}

/// Deletes everything kept about which folders the person opened, on every drive.
///
/// ❗ Only for the person's own confirmed click in Settings. No agent's tool reaches it.
#[tauri::command]
#[specta::specta]
pub async fn delete_all_folder_visits() -> Result<(), DeleteVisitsError> {
    let Some(visits) = crate::visits_host::visits() else {
        return Ok(());
    };
    match tauri::async_runtime::spawn_blocking(move || visits.forget_everything()).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            log::warn!(target: "visits", "not every visit was deleted: {e}");
            Err(DeleteVisitsError::NotAllDeleted)
        }
        Err(e) => {
            log::warn!(target: "visits", "the task deleting every visit panicked: {e}");
            Err(DeleteVisitsError::NotAllDeleted)
        }
    }
}
