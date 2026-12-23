//! The startup installers' platform seam (`docs/guides/platform-seams.md`).

use tauri::AppHandle;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with this signature (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&AppHandle) = install;
}

/// Starts this OS's installers (`super::install`).
pub(crate) use imp::install;
