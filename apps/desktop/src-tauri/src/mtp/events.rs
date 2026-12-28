//! The MTP events the frontend subscribes to, and the adapter that produces
//! them.
//!
//! Every `tauri_specta::Event` payload MTP has lives here, one per device event the
//! frontend hears from `connection::events::MtpDeviceEvents`. The session layer speaks
//! typed values; this is the one place that turns them into wire events, which
//! is what keeps `specta` derives and English words out of the code that talks
//! to the device.
//!
//! ❗ A struct name kebab-cases to its wire event name, so renaming one here
//! silently renames the event the frontend listens for. `ipc.rs` registers all
//! four in `collect_events!`.

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_specta::Event;

use cmdr_mtp::{MtpDeviceEvent, MtpDeviceEvents, MtpDisconnectReason, MtpStorageInfo};

/// Emitted when an MTP device connects, or when a late-arriving storage is
/// registered on an already-connected device (in which case `device_name` is
/// empty and `storages` carries only the new storage).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct MtpDeviceConnected {
    pub device_id: String,
    pub device_name: String,
    pub storages: Vec<MtpStorageInfo>,
}

/// Emitted when an MTP device disconnects (user toggle or USB removal).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct MtpDeviceDisconnected {
    pub device_id: String,
    pub reason: MtpDisconnectReason,
}

/// Emitted when opening a device fails because another process holds exclusive
/// access: `ptpcamerad` on macOS, the desktop's own MTP mount on Linux. The
/// frontend's device-in-use dialog says what frees it on this OS, with
/// `blocking_process` (the claiming process name, from `ioreg`; macOS only).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct MtpExclusiveAccessError {
    pub device_id: String,
    pub blocking_process: Option<String>,
}

/// Emitted when opening a device fails for lack of USB permission (Linux:
/// missing udev rules). The frontend shows a copyable udev install command.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct MtpPermissionError {
    pub device_id: String,
}

/// Turns the session layer's typed device events into the frontend's.
///
/// One match, in one place. An emit failure is logged by Tauri and dropped here:
/// a device's lifecycle can't be held up because a window went away mid-event.
pub struct TauriMtpDeviceEvents {
    app: AppHandle,
}

impl TauriMtpDeviceEvents {
    /// An events sink that emits into `app`.
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl MtpDeviceEvents for TauriMtpDeviceEvents {
    fn device_event(&self, event: MtpDeviceEvent) {
        let emitted = match event {
            MtpDeviceEvent::Connected {
                device_id,
                device_name,
                storages,
            } => MtpDeviceConnected {
                device_id,
                device_name,
                storages,
            }
            .emit(&self.app),
            MtpDeviceEvent::Disconnected { device_id, reason } => {
                MtpDeviceDisconnected { device_id, reason }.emit(&self.app)
            }
            // Detaching its volume already told every window the list changed (`volume_wiring.rs`).
            MtpDeviceEvent::StorageRemoved { .. } => return,
            MtpDeviceEvent::ExclusiveAccess {
                device_id,
                blocking_process,
            } => MtpExclusiveAccessError {
                device_id,
                blocking_process,
            }
            .emit(&self.app),
            MtpDeviceEvent::PermissionDenied { device_id } => MtpPermissionError { device_id }.emit(&self.app),
        };
        if let Err(e) = emitted {
            log::debug!(target: "mtp", "couldn't emit an MTP device event: {e}");
        }
    }
}
