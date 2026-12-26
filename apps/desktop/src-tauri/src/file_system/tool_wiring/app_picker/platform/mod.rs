//! Which OS shows Cmdr's own app panel: macOS, through AppKit. The open rules are off elsewhere, and
//! Windows' "Open with" shows the Shell's own dialog.

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(any(target_os = "linux", target_os = "windows"), path = "none.rs")]
mod imp;

/// Every arm answers with this signature (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&tauri::AppHandle) -> Option<crate::file_system::open_rules::RuleApp> = pick_rule_app;
}

pub(crate) use imp::pick_rule_app;
#[cfg(target_os = "macos")]
pub(crate) use imp::{OpenPanelFor, pick_app_via_open_panel};
