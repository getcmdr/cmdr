//! The login item's arms (`docs/guides/platform-seams.md`).

use super::LoginItemState;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

// The command line Windows' Run value and Linux's `Exec=` start. Pure text, so its tests run on
// every OS.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
mod command_line;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() -> LoginItemState = state;
    let _: fn(bool) -> Result<(), String> = set_enabled;
}

/// Registers (`true`) or unregisters (`false`) Cmdr with this OS's login mechanism.
pub(super) use imp::set_enabled;
/// Whether Cmdr starts at login, as this OS's login mechanism reports it.
pub(super) use imp::state;
