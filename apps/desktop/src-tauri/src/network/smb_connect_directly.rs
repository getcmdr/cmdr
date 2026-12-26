//! "Connect directly": upgrading an OS-mounted SMB share to a direct smb2 session
//! because someone asked, and answering with where that left the volume.
//!
//! Three doors, one per place the password comes from: Cmdr's own store
//! ([`connect_directly`]), the sign-in sheet ([`connect_directly_with_credentials`]),
//! and the password Finder saved in the login keychain
//! ([`connect_directly_with_system_saved_password`]). The Tauri commands in
//! `commands::network` pass straight through.
//!
//! A person clicked for each of those, so each connects whatever the settings said at the
//! click, and turns the share's "Use Cmdr's fast direct connection" switch back on first
//! (`claim_mounted_share`). ❗ A switch flipped off while the click is still on its way wins
//! over it (`smb_direct_off::AskedBy`).
//!
//! ❗ Nobody clicked for a direct connection when an agent calls `upgrade_smb_to_direct` or
//! the indexer needs a session (`ensure_direct_smb`, which a resume reaches on its own), so
//! both take [`connect_directly_unless_switched_off`], which flips no switch and leaves a
//! switched-off share alone.
//!
//! Nothing here takes an `AppHandle`, so the MCP executor (generic over `Runtime`)
//! can call it. Each door holds the mDNS browse for its own run
//! (`smb_server_address::discover_server`), so every caller gets the same answer.
//!
//! The auto-upgrade paths (the startup pass, the mount watcher) answer nobody, so
//! they go through `smb_upgrade::register_smb_volume` instead, and it's their
//! failure the OS-mount notice announces.

use crate::network::from_app::FromApp;
use crate::network::keychain;
use crate::network::smb_connect_failure::{CredentialsNeededReason, UpgradeError, UpgradeFailure};
use crate::network::smb_direct_off::AskedBy;
use crate::network::smb_server_address::{
    AutoSignIn, CredentialLookup, DiscoveredServer, auto_sign_in, discover_server, friendly_server_name,
    get_keychain_password,
};
use crate::network::smb_upgrade::{MOUNT_READ_LIMIT, try_smb_upgrade};
use crate::volumes::{SmbMountInfo, get_smb_mount_info};
use cmdr_fs::deadline::blocking_with_timeout;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeId;
use cmdr_secrets::SecretStore;
use cmdr_volumes::VolumeManager;
use std::sync::Arc;
use std::time::Duration;

mod platform;

pub(crate) use platform::{connect_directly_with_system_saved_password, system_has_saved_password};

/// How long an upgrade gives mDNS to name the server before looking up saved
/// credentials by its address alone.
const HOSTNAME_WAIT: Duration = Duration::from_millis(1500);

/// Where a "Connect directly" left the volume.
///
/// Every variant is an answer the caller words, a vanished volume included: a
/// share going away between the offer and the press (an unmount, an eject, a
/// network drop) is an ordinary outcome, not a breakdown. Flattened into a string
/// `Err`, it once left the OS-mount notice offering a retry on a volume that no
/// longer existed, press after press (ERR-SHUSC).
#[derive(Debug, serde::Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UpgradeResult {
    /// The volume uses direct smb2 now, or already did.
    Success,
    /// Credentials needed: the caller asks for them.
    CredentialsNeeded {
        server: String,
        share: String,
        port: u16,
        /// Friendly display name for the server (mDNS hostname or IP).
        display_name: String,
        /// Username hint: the account a refused attempt went out as, else (on
        /// `NoCredential`) the username macOS mounted the share with, which the sheet
        /// pre-fills only when Cmdr remembers no account for the share or server.
        username_hint: Option<String>,
        /// Why a credential is needed, which decides what the sign-in sheet says
        /// first.
        reason: CredentialsNeededReason,
    },
    /// Couldn't reach the server (DNS, network, unreachable, too slow).
    NetworkError {
        reason: UpgradeFailure,
        /// Friendly server name for the frontend to name in its copy.
        display_name: String,
    },
    /// No volume is registered under this id anymore, or nothing is mounted at its
    /// root: the share was unmounted, ejected, or dropped off the network. There's
    /// no connection left to upgrade, and no retry can make one.
    VolumeGone,
    /// Something is mounted at the volume's root, but not an SMB share, so there's
    /// nothing to upgrade.
    NotSmbMount,
    /// The OS mount behind the volume didn't answer a status read in time: its
    /// server went quiet, or the network dropped without the mount noticing yet.
    /// Nothing was dialed, and a later press may work.
    MountNotResponding,
    /// The person switched direct connections off while this press was still on its way, so
    /// there's none: the newer choice wins.
    SwitchedOff,
}

/// The OS mount a direct session would take over from.
#[derive(Debug)]
struct MountedShare {
    /// The id the share is registered under.
    volume_id: VolumeId,
    mount_path: String,
    info: SmbMountInfo,
    /// Who the connection is for, as of when it was asked for.
    asked_by: AskedBy,
}

/// What the OS says is at a volume's root.
#[derive(Debug)]
enum MountRead {
    /// An SMB mount, and what the OS records about it.
    Smb(SmbMountInfo),
    /// Something else is mounted there, or a plain directory was left behind.
    NotSmb,
    /// Nothing is there: macOS removes a `/Volumes` mount point along with its
    /// mount.
    Gone,
}

/// Reads what's mounted at `mount_path`.
///
/// Blocking, and for as long as a network mount's server stays quiet: `statfs` and
/// `stat` on a hung mount wait 30-120 s.
fn read_mount(mount_path: &str) -> MountRead {
    if let Some(info) = get_smb_mount_info(mount_path) {
        return MountRead::Smb(info);
    }
    // No SMB mount there. Whether the root exists at all is what separates a share
    // that just went away from a volume that never was one.
    if crate::volumes::os_mount_path(mount_path).exists() {
        MountRead::NotSmb
    } else {
        MountRead::Gone
    }
}

/// `find_mounted_share`, with the mount read and its limit passed in so a test
/// can stand in a mount that never answers.
async fn find_mounted_share_within(
    volumes: &VolumeManager,
    volume_id: &str,
    limit: Duration,
    read: impl FnOnce(&str) -> MountRead + Send + 'static,
) -> Result<MountedShare, UpgradeResult> {
    let Some((volume_id, volume)) = volumes.registered(volume_id) else {
        return Err(UpgradeResult::VolumeGone);
    };
    // ❗ A session that was switched off a moment ago is no connection: what serves the share
    // next replaces it, and this dial queues behind that on the upgrade lock.
    if volume.backend_kind() == cmdr_fs::volume::BackendKind::Smb
        && volume.connection_state() != Some(cmdr_fs::volume::ConnectionState::SwitchedOff)
    {
        return Err(UpgradeResult::Success);
    }
    let Some(mount_path) = crate::volumes::mount_text_of(volume.root()) else {
        return Err(UpgradeResult::NotSmbMount);
    };
    let path = mount_path.clone();
    // ❗ Only this read is bounded, ❌ never the whole flow: the saved-password door
    // goes on to wait for the person's answer to the Keychain consent dialog.
    let Some(mount) = blocking_with_timeout(limit, None, move || Some(read(&path))).await else {
        log::warn!(target: "cmdr_lib::network::smb_connect_directly", "The mount at {mount_path} didn't answer a status read within {limit:?}; not dialing",
            mount_path = LogPrivate::dir_path(&mount_path)
        );
        return Err(UpgradeResult::MountNotResponding);
    };
    match mount {
        MountRead::Smb(info) => Ok(MountedShare {
            volume_id,
            mount_path,
            info,
            asked_by: AskedBy::Cmdr,
        }),
        MountRead::NotSmb => Err(UpgradeResult::NotSmbMount),
        MountRead::Gone => Err(UpgradeResult::VolumeGone),
    }
}

/// `find_mounted_share` for a door someone ASKED for a direct session through, which
/// also turns the share's "Use Cmdr's fast direct connection" switch back on.
///
/// Asking is consent, and the switch has to follow it: otherwise a share switched
/// off would get this one session and then stay on the OS mount at every launch,
/// with no way to click back to the default short of finding the switch.
async fn claim_mounted_share(volumes: &VolumeManager, volume_id: &str) -> Result<MountedShare, UpgradeResult> {
    claim_mounted_share_within(volumes, volume_id, MOUNT_READ_LIMIT, read_mount).await
}

/// [`claim_mounted_share`], with the mount read and its limit passed in so a test can
/// stand in a share.
async fn claim_mounted_share_within(
    volumes: &VolumeManager,
    volume_id: &str,
    limit: Duration,
    read: impl FnOnce(&str) -> MountRead + Send + 'static,
) -> Result<MountedShare, UpgradeResult> {
    let share = find_mounted_share_within(volumes, volume_id, limit, read).await?;
    crate::network::known_shares::set_direct_connection_enabled(&share.info.server, &share.info.share, true);
    Ok(MountedShare {
        asked_by: AskedBy::person(),
        ..share
    })
}

/// The `CredentialsNeeded` answer for the share `info` describes.
fn credentials_needed(
    info: SmbMountInfo,
    display_name: String,
    username_hint: Option<String>,
    reason: CredentialsNeededReason,
) -> UpgradeResult {
    UpgradeResult::CredentialsNeeded {
        server: info.server,
        share: info.share,
        port: info.port,
        display_name,
        username_hint,
        reason,
    }
}

/// Upgrades `volume_id` with the credentials Cmdr stored for its share, or answers
/// `CredentialsNeeded` when there are none or the server turns them down. A guest's mount connects
/// as a guest.
///
/// ❗ Only for a person's click: it connects a switched-off share too, and switches it on.
pub(crate) async fn connect_directly(app: &FromApp, volume_id: &str) -> UpgradeResult {
    let share = match claim_mounted_share(app.live.registry, volume_id).await {
        Ok(share) => share,
        Err(answer) => return answer,
    };
    let sign_in = stored_sign_in(&app.secrets, &share).await;
    connect_with_stored(app, share, sign_in).await
}

/// A person switched direct connections off, for this share or for all of them, so
/// nothing was dialed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DirectConnectionOff;

/// [`connect_directly`] for a caller nobody clicked for (an agent's tool, the indexer): what
/// a person switched off stays off. A share that's already direct answers `Success`, since
/// the person connected it themselves.
pub(crate) async fn connect_directly_unless_switched_off(
    app: &FromApp,
    volume_id: &str,
) -> Result<UpgradeResult, DirectConnectionOff> {
    connect_directly_unless_switched_off_within(app, volume_id, MOUNT_READ_LIMIT, read_mount).await
}

/// [`connect_directly_unless_switched_off`], with the mount read and its limit passed in so a
/// test can stand in a share.
async fn connect_directly_unless_switched_off_within(
    app: &FromApp,
    volume_id: &str,
    limit: Duration,
    read: impl FnOnce(&str) -> MountRead + Send + 'static,
) -> Result<UpgradeResult, DirectConnectionOff> {
    let share = match find_mounted_share_within(app.live.registry, volume_id, limit, read).await {
        Ok(share) => share,
        Err(answer) => return Ok(answer),
    };
    // Before the lookup, so a switched-off share costs no Keychain read, and again after
    // it, since a person can flip a switch while it waits. A flip after that closes the
    // session this dial lands (it queues behind the dial on the upgrade lock), and the last
    // read answers that rather than a connection that's gone.
    let (server, name) = (share.info.server.clone(), share.info.share.clone());
    refuse_if_switched_off(&server, &name)?;
    let sign_in = stored_sign_in(&app.secrets, &share).await;
    refuse_if_switched_off(&server, &name)?;
    match connect_with_stored(app, share, sign_in).await {
        UpgradeResult::SwitchedOff => Err(DirectConnectionOff),
        answer => {
            refuse_if_switched_off(&server, &name)?;
            Ok(answer)
        }
    }
}

fn refuse_if_switched_off(server: &str, share: &str) -> Result<(), DirectConnectionOff> {
    match crate::network::smb_direct_off::switched_off(&[server], share) {
        None => Ok(()),
        Some(_) => Err(DirectConnectionOff),
    }
}

/// What Cmdr's own store has for a share, and who its server is.
struct StoredSignIn {
    credentials: Option<(String, String)>,
    display_name: String,
    /// Keeps the mDNS browse up until the dial is done.
    _discovered: DiscoveredServer,
}

/// Looks up the credentials Cmdr stored for `share`.
async fn stored_sign_in(secrets: &Arc<dyn SecretStore>, share: &MountedShare) -> StoredSignIn {
    let MountedShare {
        volume_id,
        mount_path,
        info,
        asked_by: _,
    } = share;
    log::info!(target: "cmdr_lib::network::smb_connect_directly", "Upgrading volume {} to SmbVolume: server={:?}, share={:?}, user={:?}",
        volume_id,
        LogPrivate::host(&info.server),
        LogPrivate::volume(&info.share),
        info.username.as_deref().map(LogPrivate::user)
    );

    // The mount source carries the IP, but Cmdr keys its Keychain entries by the
    // mDNS hostname, so look under both. The short wait gives mDNS a chance to
    // warm up, so nobody is asked for a password they already saved.
    let discovered = discover_server(&info.server, HOSTNAME_WAIT).await;
    let credentials = get_keychain_password(
        secrets,
        &info.server,
        discovered.hostname.as_deref(),
        info.port,
        &info.share,
        mount_path,
        CredentialLookup::PersonStarted,
    )
    .await;
    StoredSignIn {
        credentials,
        display_name: friendly_server_name(&info.server),
        _discovered: discovered,
    }
}

/// Dials `share` with what [`stored_sign_in`] found.
async fn connect_with_stored(app: &FromApp, share: MountedShare, sign_in: StoredSignIn) -> UpgradeResult {
    let MountedShare {
        volume_id,
        mount_path,
        info,
        asked_by,
    } = share;
    let StoredSignIn {
        credentials,
        display_name,
        _discovered,
    } = sign_in;
    // A guest's mount has no password to save or to ask for, so it goes as the guest it is, as
    // every upgrade nobody clicked for does.
    let (username, password) = match auto_sign_in(info.username.as_deref(), credentials) {
        AutoSignIn::Saved { username, password } => {
            log::info!(target: "cmdr_lib::network::smb_connect_directly", "Found Keychain credentials for user={:?}", LogPrivate::user(&username));
            (Some(username), Some(password))
        }
        AutoSignIn::Guest => (None, None),
        AutoSignIn::StayOnMount { account } => {
            log::info!(target: "cmdr_lib::network::smb_connect_directly", "No stored credentials found, requesting credentials from user");
            return credentials_needed(info, display_name, Some(account), CredentialsNeededReason::NoCredential);
        }
    };

    let upgraded = try_smb_upgrade(
        app,
        &info,
        asked_by,
        &mount_path,
        username.as_deref(),
        password.as_deref(),
        &volume_id,
    )
    .await;
    match upgraded {
        Ok(()) => UpgradeResult::Success,
        Err(UpgradeError::Refused(refusal)) if username.is_none() => {
            log::info!(target: "cmdr_lib::network::smb_connect_directly", "The server turned a guest down ({refusal:?}), requesting credentials from user");
            let hint = info.username.clone();
            credentials_needed(info, display_name, hint, CredentialsNeededReason::NoCredential)
        }
        Err(UpgradeError::Refused(refusal)) => {
            log::info!(target: "cmdr_lib::network::smb_connect_directly", "Stored credentials didn't work ({refusal:?}), requesting new credentials");
            credentials_needed(info, display_name, username, refusal.into())
        }
        Err(UpgradeError::Network { reason, display_name }) => UpgradeResult::NetworkError { reason, display_name },
        Err(UpgradeError::SwitchedOff) => UpgradeResult::SwitchedOff,
    }
}

/// Upgrades `volume_id` with the credentials the user typed into the sign-in
/// sheet, saving them to the Keychain on success when `remember_in_keychain` asks.
pub(crate) async fn connect_directly_with_credentials(
    app: &FromApp,
    volume_id: &str,
    username: Option<String>,
    password: Option<String>,
    remember_in_keychain: bool,
) -> UpgradeResult {
    let MountedShare {
        volume_id,
        mount_path,
        info,
        asked_by,
    } = match claim_mounted_share(app.live.registry, volume_id).await {
        Ok(share) => share,
        Err(answer) => return answer,
    };

    // Resolved so a remembered password is saved under the hostname, not the raw IP.
    let discovered = discover_server(&info.server, HOSTNAME_WAIT).await;
    let hostname = discovered.hostname.as_deref();
    let display_name = friendly_server_name(&info.server);

    let upgraded = try_smb_upgrade(
        app,
        &info,
        asked_by,
        &mount_path,
        username.as_deref(),
        password.as_deref(),
        &volume_id,
    )
    .await;
    match upgraded {
        Ok(()) => {
            if remember_in_keychain && let (Some(u), Some(p)) = (&username, &password) {
                let server_key =
                    &crate::network::server_identity::smb_server(hostname.unwrap_or(&info.server), info.port);
                if let Err(e) = keychain::save_credentials(&*app.secrets, server_key, Some(&info.share), u, p) {
                    log::warn!(target: "cmdr_lib::network::smb_connect_directly", "Couldn't save credentials to Keychain: {}", e);
                }
            }
            UpgradeResult::Success
        }
        Err(UpgradeError::Refused(refusal)) => credentials_needed(info, display_name, username, refusal.into()),
        Err(UpgradeError::Network { reason, display_name }) => UpgradeResult::NetworkError { reason, display_name },
        Err(UpgradeError::SwitchedOff) => UpgradeResult::SwitchedOff,
    }
}

#[cfg(test)]
#[path = "smb_connect_directly_test.rs"]
mod tests;
