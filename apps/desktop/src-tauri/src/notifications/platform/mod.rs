//! Each OS's way of sending a notification and reading whether it may (a platform seam,
//! `docs/guides/platform-seams.md`).

use std::future::Future;
use std::pin::Pin;

use tauri::AppHandle;

use super::NotificationPermission;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&AppHandle, &str, &str) -> Result<(), String> = show;
    let _: fn() -> Pin<Box<dyn Future<Output = NotificationPermission> + Send>> = || Box::pin(permission());
}

/// Shows a notification with this title and body. An `Err` carries the OS's message for the log.
pub(super) use imp::show;

/// Whether the OS will show Cmdr's notifications. Never blocks the caller for long: an arm that
/// asks a slow OS service bounds the wait itself.
pub(super) use imp::permission;
