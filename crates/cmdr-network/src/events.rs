//! What the network tells the app about: hosts coming and going, the discovery state, the
//! "still on the macOS connection" notice, and the refusals that point at tampering. The app answers with its frontend events
//! (`cmdr_lib::events::network_mapping`); nothing here knows how they travel.

use super::smb_connect_failure::{CredentialsNeededReason, UpgradeFailure};
use super::{DiscoveryState, NetworkHost};
use cmdr_fs::volume::host::events::SecurityRefusal;

/// Where the network's news goes, one method per event. Called from any thread, a discovery
/// thread with no runtime included, and ❌ never waited for.
pub trait NetworkEvents: Send + Sync {
    /// A host joined the list, or changed in it.
    fn host_found(&self, host: NetworkHost);
    /// A host's hostname or IP address is known.
    fn host_resolved(&self, host: NetworkHost);
    /// The host `id` left the list.
    fn host_lost(&self, id: String);
    /// Discovery started, settled, or stopped.
    fn discovery_state_changed(&self, state: DiscoveryState);
    /// A share stays on the macOS kernel mount, and someone should hear why.
    fn fell_back_to_os_mount(&self, fallback: OsMountFallback);
    /// The notice naming `volume_id` has nothing left to offer.
    fn os_mount_notice_withdrawn(&self, volume_id: &str);
    /// The share listing of the host `host_id` was refused as a tampering signal. No share is open
    /// yet, so there's no volume to name.
    fn share_listing_refused(&self, host_id: &str, refusal: SecurityRefusal);
    /// A direct connection to the share `volume_id` was refused as a tampering signal. The share
    /// has no session of Cmdr's own, so nothing about it may offer a reconnect.
    fn direct_connection_refused(&self, volume_id: &str, refusal: SecurityRefusal);
}

/// A share Cmdr couldn't take over with its own session, as the notice about it needs it. What
/// each field means to the notice: `cmdr_lib::events::network_mapping::SmbFellBackToOsMount`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsMountFallback {
    /// The volume that stayed on the kernel mount.
    pub volume_id: String,
    /// The share's name.
    pub share: String,
    /// Why the direct connection didn't happen.
    pub reason: UpgradeFailure,
    /// The server's friendly name.
    pub display_name: String,
    /// Whether the update this launch follows is the likely cause.
    pub after_update: bool,
    /// Set when the server turned the dial away.
    pub sign_in: Option<CredentialsNeededReason>,
}
