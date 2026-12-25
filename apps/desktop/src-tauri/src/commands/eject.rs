//! Eject commands: thin delegates to the volume-teardown logic in
//! [`crate::file_system::volume::eject`]. `EjectError` IS the wire type, so
//! these pass the typed refusal straight through.

use crate::file_system::volume::eject::{self, EjectError, EjectOutcome};

/// Ejects a volume. Picks the right teardown for the volume's kind.
///
/// Answers which teardown ran once the unmount or disconnect is initiated. The
/// frontend shouldn't wait for the volume to fully disappear: `volume-unmounted`
/// (for disk volumes) or `mtp-device-disconnected` (for MTP) will fire shortly
/// after and panes rooted at the volume redirect to root. It reads the outcome
/// to say when a drive stays attached.
///
/// `shown_root` is the root of the volume as the control pressed shows it: a share on
/// Windows gives up that drive letter and no other.
#[tauri::command]
#[specta::specta]
pub async fn eject_volume(volume_id: String, shown_root: Option<String>) -> Result<EjectOutcome, EjectError> {
    eject::eject_shown(&volume_id, shown_root).await
}

/// Ejects every volume on `volume_id`'s physical disk, and the disk: the volume menu's "Eject all".
#[tauri::command]
#[specta::specta]
pub async fn eject_all_on_disk(volume_id: String) -> Result<EjectOutcome, EjectError> {
    eject::eject_all(&volume_id).await
}

/// Returns the IDs of volumes that currently have a write op (copy / move /
/// delete) reading from or writing to them. The volume picker bootstraps its
/// busy set from this once on startup, then keeps it live via the
/// `volumes-busy-changed` event. Used to disable Eject for a busy device.
#[tauri::command]
#[specta::specta]
pub fn get_busy_volume_ids() -> Vec<String> {
    crate::operations_host::operations()
        .map(cmdr_operations::Operations::busy_volume_ids)
        .unwrap_or_default()
}

/// Returns the IDs of volumes whose eject is still running. The volume picker
/// bootstraps its ejecting set from this once on startup, then keeps it live via
/// the `volumes-ejecting-changed` event, to show those Eject controls as in
/// progress.
#[tauri::command]
#[specta::specta]
pub fn get_ejecting_volume_ids() -> Vec<String> {
    eject::ejecting_volume_ids()
}
