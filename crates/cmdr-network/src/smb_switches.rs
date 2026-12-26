//! What a person set for every SMB share at once: "Connect directly to SMB shares" and "Keep SMB
//! shares inside Cmdr only". The app hands both over at launch and on each change.

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether to auto-upgrade SMB mounts to direct smb2 connections.
/// Set from the `network.directSmbConnection` setting at startup.
static DIRECT_SMB_ENABLED: AtomicBool = AtomicBool::new(true);

/// Sets the direct SMB connection preference. Call from app setup after loading settings.
///
/// ❗ Only stores it. A person's flip goes through `smb_direct_switch::set_direct_connections_enabled`,
/// which also closes the direct connections there are.
pub fn set_direct_smb_enabled(enabled: bool) {
    DIRECT_SMB_ENABLED.store(enabled, Ordering::Relaxed);
}

/// [`set_direct_smb_enabled`], answering what the preference was.
pub(crate) fn replace_direct_smb_enabled(enabled: bool) -> bool {
    DIRECT_SMB_ENABLED.swap(enabled, Ordering::Relaxed)
}

/// Returns whether direct SMB connection is enabled.
pub fn is_direct_smb_enabled() -> bool {
    DIRECT_SMB_ENABLED.load(Ordering::Relaxed)
}

/// Whether Cmdr's own SMB connects stay inside Cmdr: no system mount is made,
/// and the share is served by its direct smb2 session alone (the setting
/// `network.smbInAppOnly`, off by default). Set from the frontend at startup
/// and live, like [`set_direct_smb_enabled`]. Mounts the OS made on its own
/// (Finder, login items) are untouched: this only governs connects Cmdr starts.
static SMB_IN_APP_ONLY: AtomicBool = AtomicBool::new(false);

/// Sets the in-app-only SMB preference. Call from app setup after loading settings.
pub fn set_smb_in_app_only(enabled: bool) {
    SMB_IN_APP_ONLY.store(enabled, Ordering::Relaxed);
}

/// Returns whether SMB shares Cmdr connects to are kept inside Cmdr only.
pub(crate) fn smb_in_app_only() -> bool {
    SMB_IN_APP_ONLY.load(Ordering::Relaxed)
}
