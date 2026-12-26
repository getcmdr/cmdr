//! Every `tauri_specta::Event` payload about the network, the enums only those payloads
//! carry, and the sink that emits them for `network`, which speaks no Tauri
//! ([`TauriNetworkEvents`]).
//!
//! They live in this always-compiled module, ❌ never in a macOS/Linux-only
//! backend: `collect_events!` in `ipc.rs` can't cfg-gate inline, so each type has
//! to resolve on every platform.
//!
//! ❗ A struct name kebab-cases to its wire event name, so renaming one here
//! silently renames the event the frontend listens for.

use cmdr_fs::volume::host::events::SecurityRefusal;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Listener, Runtime};
use tauri_specta::Event;

use crate::network::events::{NetworkEvents, OsMountFallback};
use crate::network::smb_connect_failure;
use crate::network::{DiscoveryState, NetworkHost};
use crate::security_log::{SmbScope, SmbSignatureSource};
use crate::volume_broadcast::VolumesChanged;

/// Whose words the notice's log lines are: past reports and filters know them by this target.
const NOTICE_LOG_TARGET: &str = "cmdr_lib::network::os_mount_notice";

/// Emits the network's news to every window of the app.
pub struct TauriNetworkEvents<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> TauriNetworkEvents<R> {
    /// Wires the sink to the app it emits through.
    pub fn new(app: AppHandle<R>) -> Self {
        Self { app }
    }
}

impl<R: Runtime> NetworkEvents for TauriNetworkEvents<R> {
    fn host_found(&self, host: NetworkHost) {
        let _ = NetworkHostFound { host }.emit(&self.app);
    }

    fn host_resolved(&self, host: NetworkHost) {
        let _ = NetworkHostResolved { host }.emit(&self.app);
    }

    fn host_lost(&self, id: String) {
        let _ = NetworkHostLost { id }.emit(&self.app);
    }

    fn discovery_state_changed(&self, state: DiscoveryState) {
        let _ = NetworkDiscoveryStateChanged { state }.emit(&self.app);
    }

    fn fell_back_to_os_mount(&self, fallback: OsMountFallback) {
        let OsMountFallback {
            volume_id,
            share,
            reason,
            display_name,
            after_update,
            sign_in,
        } = fallback;
        if let Err(e) = (SmbFellBackToOsMount {
            volume_id,
            share,
            reason,
            display_name,
            after_update,
            sign_in,
        })
        .emit(&self.app)
        {
            log::warn!(target: NOTICE_LOG_TARGET, "Failed to emit smb-fell-back-to-os-mount: {}", e);
        }
    }

    fn os_mount_notice_withdrawn(&self, volume_id: &str) {
        if let Err(e) = (SmbOsMountNoticeWithdrawn {
            volume_id: volume_id.to_string(),
        })
        .emit(&self.app)
        {
            log::warn!(target: NOTICE_LOG_TARGET, "Failed to emit smb-os-mount-notice-withdrawn: {}", e);
        }
    }

    fn share_listing_refused(&self, host_id: &str, refusal: SecurityRefusal) {
        record_share_listing_refusal(host_id, refusal);
    }

    fn direct_connection_refused(&self, volume_id: &str, refusal: SecurityRefusal) {
        record_direct_connection_refusal(volume_id, refusal);
    }
}

/// A refused share listing goes to the security log under its host: no share is open yet, so
/// there's no volume to name.
pub(crate) fn record_share_listing_refusal(host_id: &str, refusal: SecurityRefusal) {
    record_smb_refusal(
        SmbScope::Host(host_id.to_string()),
        SmbSignatureSource::ShareListing,
        refusal,
    );
}

/// A refused direct connection goes to the security log under its share, marked as one, so its
/// notice offers no Reconnect: the share stays on the kernel mount (#1007).
pub(crate) fn record_direct_connection_refusal(volume_id: &str, refusal: SecurityRefusal) {
    record_smb_refusal(
        SmbScope::Volume(volume_id.to_string()),
        SmbSignatureSource::DirectConnection,
        refusal,
    );
}

/// The one way an SMB refusal reaches the security log, coalesced per episode there.
pub(super) fn record_smb_refusal(scope: SmbScope, met_through: SmbSignatureSource, refusal: SecurityRefusal) {
    // `SecurityRefusal` is `#[non_exhaustive]`: a refusal this build doesn't know yet records nothing.
    match refusal {
        SecurityRefusal::ReplySignatureInvalid => {
            crate::security_log::note_smb_signature_rejection(scope, met_through);
        }
        SecurityRefusal::NegotiationInvalid => crate::security_log::note_smb_negotiation_rejection(scope),
        _ => {}
    }
}

/// Has `relist` run on every event that changes a Servers row's input: discovery
/// (found, lost, resolved) and the volume list, which every mount, unmount, saved-store
/// write, and remembered mounted server republishes (`volume_broadcast.rs`).
///
/// ❗ By the typed event's NAME with an untyped listener: the re-list needs only "it
/// changed", so it never parses the payload, and a payload it can't read still re-lists.
/// tauri-specta's typed listeners are banned in `clippy.toml` (`src-tauri/DETAILS.md`
/// § "Typed events from Rust").
pub fn relist_servers_on_changes(app: &AppHandle, relist: impl Fn() + Clone + Send + 'static) {
    for name in [
        NetworkHostFound::NAME,
        NetworkHostLost::NAME,
        NetworkHostResolved::NAME,
        VolumesChanged::NAME,
    ] {
        let relist = relist.clone();
        app.listen_any(name, move |_| relist());
    }
}

/// Typed `network-host-found` Tauri event. The payload is the bare `NetworkHost`
/// object (flattened), matching the historic `emit("network-host-found", &host)`
/// wire shape. Struct name kebab-cases to `network-host-found`.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct NetworkHostFound {
    #[serde(flatten)]
    pub host: NetworkHost,
}

/// Typed `network-host-resolved` Tauri event. Same flattened-host payload as
/// `network-host-found`, emitted when a host's hostname / IP is resolved.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct NetworkHostResolved {
    #[serde(flatten)]
    pub host: NetworkHost,
}

/// Typed `network-host-lost` Tauri event. Carries the gone host's id.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct NetworkHostLost {
    pub id: String,
}

/// Typed `network-discovery-state-changed` Tauri event.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct NetworkDiscoveryStateChanged {
    pub state: DiscoveryState,
}

/// How a connecting volume's session looks to the frontend, as carried by
/// `volume-connection-changed`.
///
/// Deliberately wider than any backend's internal state machine. SMB's
/// `ConnectionState` (`crates/cmdr-smb/src/volume/state.rs`) is binary,
/// `Direct ⇄ Disconnected`, and widens into `Connected` / `Disconnected` through a
/// `From` impl there. `NeedsCredentials` has no counterpart in it: no backend ever
/// rests in that state, it rides alongside a failed reconnect attempt. The OS-mount
/// fallback likewise lives only at the outer `ConnectionState` layer (driven by
/// `enrich_from_volume_registry`), never here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum VolumeConnection {
    /// The backend holds a live session; operations take the fast path.
    Connected,
    /// The session dropped. The frontend runs the per-volume backoff cycle.
    Disconnected,
    /// A reconnect gave up because the saved credentials no longer work (the password
    /// changed on the server), so the reconnect manager shows a "Sign in" prompt
    /// instead of the generic "unreachable" banner. Transient: it accompanies a failed
    /// attempt rather than describing a state the volume settles in.
    NeedsCredentials,
    /// The server's SSH host key isn't the one this machine trusts for it, so the
    /// backend stopped rather than reconnecting. ❗ Never collapsed into
    /// [`NeedsCredentials`](Self::NeedsCredentials): a changed key is the shape a
    /// man-in-the-middle takes, and a sign-in prompt in front of one is how a password
    /// gets typed into it. Recovery is the user opening the server again, where the
    /// connect command's (`connectServer` / `connectSavedPlace`) typed outcome
    /// carries the fingerprint to look at.
    ///
    /// ❗ Payload-free, and it stays that way: this enum is `Copy` on both sides of
    /// `events::volume_mapping::wire_state`.
    NeedsHostKeyApproval,
    /// SMB: a reconnect signed in with a named login and the server answered with a guest
    /// session, so the backend refused it. The pane says so and offers another password.
    /// ❗ Not [`NeedsCredentials`](Self::NeedsCredentials), whose prompt doesn't say what
    /// happened: usually a wrong password, rarely something tampering with the connection.
    GuestSessionRefused,
    /// SMB: "Always require SMB encryption" is on and a reconnect's session can't encrypt, so
    /// the backend refused it. The reconnect manager stops its backoff (the server answers the
    /// same until it or the setting changes), and the pane says why and offers the setting.
    EncryptionRequired,
    /// SMB: a reconnect's server didn't confirm the security settings it agreed on, so the
    /// backend closed the session (a misbehaving server, or someone tampering with the
    /// connection). The reconnect manager stops its backoff and the pane says why.
    NegotiationInvalid,
    /// SMB: the share only accepts encrypted connections, and a reconnect's session agreed on no
    /// way to encrypt. The reconnect manager stops its backoff and the pane says why.
    EncryptionUnavailable,
}

/// Typed `volume-connection-changed` Tauri event. The frontend reconnect manager
/// listens for this and runs the per-volume backoff cycle.
///
/// Backend-neutral on purpose: SMB is the only emitter today, and the next connecting
/// backend (FTP, S3, SFTP) reuses this channel instead of adding a parallel one.
/// The backend emit site builds and emits it.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct VolumeConnectionChanged {
    pub volume_id: String,
    pub state: VolumeConnection,
}

/// Typed `volume-reconnect-requested` Tauri event: the backend asks the frontend's
/// reconnect manager to take a registered volume whose session dropped, the move
/// `servers/connect-flow.ts`'s arm 1 makes for a pane. Ask Cmdr's `connect_volume`
/// emits it, so recovery keeps its one owner and the banner, the switcher dot,
/// and the backoff agree. ❌ Never a second reconnect loop in the backend.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct VolumeReconnectRequested {
    pub volume_id: String,
}

/// Typed `smb-fell-back-to-os-mount` Tauri event: a share Cmdr tried to take over
/// with its own smb2 session is staying on the macOS kernel mount instead.
///
/// This is the one moment nothing else in the app announces. The yellow
/// `connectionState` dot shows the resulting STATE, but a fallback that happens
/// while the user is elsewhere (the startup pass, an auto-remount) is otherwise
/// silent, and the share keeps working at a fraction of the speed. The frontend
/// raises a notice with a retry button.
///
/// Emitted at most once per server per app run (`network::os_mount_notice`), so a
/// NAS whose password went stale speaks once rather than once per mounted share.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct SmbFellBackToOsMount {
    /// The volume that stayed on the kernel mount. This is what the notice's retry
    /// button hands to `upgrade_to_smb_volume`.
    pub volume_id: String,
    /// The share's name, which is what the notice names (`archive`, not `//nas/archive`).
    pub share: String,
    /// Why the direct connection didn't happen, so the notice can tell a
    /// condition that may pass from one that won't. Only
    /// `ShareNotOnServer` can't be fixed by pressing the button again, and the
    /// notice drops the button for it rather than offering a retry that is
    /// certain to land on the same answer.
    pub reason: smb_connect_failure::UpgradeFailure,
    /// The server's friendly name (mDNS hostname, else the address), for the
    /// sentence that names the server: `BlockedByThisMac` says what Cmdr couldn't
    /// connect to.
    pub display_name: String,
    /// `BlockedByThisMac` on the first launch after an update, when the cause is
    /// almost always macOS's Local Network permission still pinned to the old
    /// binary (#1019), so the notice names the update and the switch. `false`
    /// for every other reason, and always on an OS without that permission.
    pub after_update: bool,
    /// Set when the server turned the dial away (`Refusal`), so an account is what
    /// gets the direct connection: `NoCredential` when it went out as a guest (no
    /// account yet), `CredentialRejected` / `AccountNotPermitted` when a saved one was
    /// refused. `reason` keeps its own reading beside it (a refusal reads as
    /// `Unexpected` there, since `UpgradeFailure` has no refusal variant: the manual
    /// flow answers refusals as `CredentialsNeeded`), so the frontend reads this first.
    /// `None` for every dial the server gave no verdict on.
    pub sign_in: Option<smb_connect_failure::CredentialsNeededReason>,
}

/// Typed `smb-os-mount-notice-withdrawn` Tauri event: the notice a
/// [`SmbFellBackToOsMount`] raised for this volume has nothing left to offer, so
/// the frontend takes it down.
///
/// Emitted when the share's "Use Cmdr's fast direct connection" switch goes off
/// (`smb_direct_switch`): the notice's button would do exactly what the user just
/// opted out of. The other two ways a notice goes moot (the share goes direct, or
/// leaves the list) already ride `volumes-changed`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct SmbOsMountNoticeWithdrawn {
    /// The volume the withdrawn notice named, matching its `SmbFellBackToOsMount::volume_id`.
    pub volume_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_log::{SecurityEvent, testing};

    /// The two refusals `network` tells of, each under its own scope and source: the source decides
    /// whether the notice may offer a reconnect (#1000, #1007). Repeats are one episode.
    #[test]
    fn a_refused_signature_reaches_the_security_log_by_where_it_was_met() {
        let capture = testing::capture_events();
        for _ in 0..2 {
            record_share_listing_refusal("testnas", SecurityRefusal::ReplySignatureInvalid);
            record_direct_connection_refusal("smb-nas-share", SecurityRefusal::ReplySignatureInvalid);
        }
        assert_eq!(
            capture.events(),
            vec![
                SecurityEvent::SmbSignatureRejectionsStarted {
                    scope: SmbScope::Host("testnas".into()),
                    source: SmbSignatureSource::ShareListing,
                },
                SecurityEvent::SmbSignatureRejectionsStarted {
                    scope: SmbScope::Volume("smb-nas-share".into()),
                    source: SmbSignatureSource::DirectConnection,
                },
            ]
        );
    }

    /// The same for a server that didn't confirm the negotiation (#931).
    #[test]
    fn an_unconfirmed_negotiation_reaches_the_security_log_under_its_own_scope() {
        let capture = testing::capture_events();
        record_share_listing_refusal("testnas", SecurityRefusal::NegotiationInvalid);
        record_direct_connection_refusal("smb-nas-share", SecurityRefusal::NegotiationInvalid);
        assert_eq!(
            capture.events(),
            vec![
                SecurityEvent::SmbNegotiationRejectionsStarted {
                    scope: SmbScope::Host("testnas".into())
                },
                SecurityEvent::SmbNegotiationRejectionsStarted {
                    scope: SmbScope::Volume("smb-nas-share".into())
                },
            ]
        );
    }
}
