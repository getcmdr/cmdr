//! Start at login ("Open Cmdr at login"), one arm per OS (`platform/`):
//!
//! - **macOS**: a real login item through `SMAppService.mainAppService`, listed as Cmdr in
//!   System Settings > General > Login Items. The launch is told apart by its Apple event
//!   (`../platform/macos.rs`).
//! - **Windows**: the `HKCU\…\CurrentVersion\Run` value `Cmdr`, which starts the exe with
//!   `--background`.
//! - **Linux**: an XDG autostart entry, `$XDG_CONFIG_HOME/autostart/com.veszelovszki.cmdr.desktop`,
//!   with `--background` (the AppImage's own path when Cmdr runs from one).
//!
//! The value lives in the OS, so the settings row reads it through on every mount and owns no
//! store key (`apps/desktop/src/lib/settings/DETAILS.md` § OS-backed rows).

mod platform;

/// Whether Cmdr starts at login, as the OS says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LoginItemState {
    On,
    Off,
    /// Registered, and waiting for the person to allow it in System Settings > General > Login
    /// Items (macOS).
    NeedsApproval,
    /// This copy of Cmdr can't start at login: a dev build that isn't an app bundle, or no way
    /// to name the program to start.
    Unavailable,
}

/// The state, from the OS.
pub(crate) fn state() -> LoginItemState {
    platform::state()
}

/// Registers or unregisters. Turning off something that's already off is fine.
pub(crate) fn set_enabled(enabled: bool) -> Result<(), String> {
    platform::set_enabled(enabled)
}
