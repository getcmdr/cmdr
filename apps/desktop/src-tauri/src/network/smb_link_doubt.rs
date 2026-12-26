//! Reaching a mounted share's server to tell its links from its folders, for the write engine
//! (`cmdr-operations`' `share_links.rs`): a delete or a move through the OS's mount goes into a
//! link as if it were a folder (#2298).
//!
//! An operation asks, not a person pressing "Connect directly", so this follows the switches: a
//! share (or all of them) switched off is refused, ❌ never dialed. It announces nothing either:
//! the dialog that asked says what came of it.

use crate::network::from_app::FromApp;
use crate::network::smb_connect_failure::UpgradeError;
use crate::network::smb_direct_off::{self, AskedBy, DirectOffScope};
use crate::network::smb_direct_switch::{ShareRead, read_share_within};
use crate::network::smb_pane_upgrade::RETRY_COOLDOWN;
use crate::network::smb_server_address::{
    AutoSignIn, CredentialLookup, auto_sign_in, discover_server, get_keychain_password,
};
use crate::network::smb_switches::is_direct_smb_enabled;
use crate::network::smb_upgrade::{MOUNT_READ_LIMIT, try_smb_upgrade};
use crate::volumes::{SmbMountInfo, get_smb_mount_info};
use cmdr_fs::app_path::{AppPath, PathArithmetic as _};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{BackendKind, ConnectionState, VolumeId, VolumeScheme};
use cmdr_operations::LinkDoubt;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// How long mDNS gets to name the server, as the other connects give it.
const HOSTNAME_WAIT: Duration = Duration::from_millis(1500);

/// Puts the share `volume_id` on its direct connection where that's allowed: `Ok` once it's
/// served by one, at once when it already is.
///
/// # Errors
///
/// Why nobody can tell this share's links from its folders.
pub(crate) async fn connect_to_see_links(app: &FromApp, volume_id: &str) -> Result<(), LinkDoubt> {
    connect_to_see_links_within(app, volume_id, MOUNT_READ_LIMIT, get_smb_mount_info).await
}

/// [`connect_to_see_links`], with the mount read and its limit passed in so a test can stand in a
/// share.
async fn connect_to_see_links_within(
    app: &FromApp,
    volume_id: &str,
    limit: Duration,
    read: impl FnOnce(&str) -> Option<SmbMountInfo> + Send + 'static,
) -> Result<(), LinkDoubt> {
    let Some((volume_id, volume)) = app.live.registry.registered(volume_id) else {
        return Err(LinkDoubt::NotReachable);
    };
    if volume.backend_kind() == BackendKind::Smb {
        // Switched off a moment ago, and not yet back on its mount: ❌ never "it's connected".
        return match volume.connection_state() {
            Some(ConnectionState::SwitchedOff) if is_direct_smb_enabled() => Err(LinkDoubt::SwitchedOffForShare),
            Some(ConnectionState::SwitchedOff) => Err(LinkDoubt::SwitchedOffForAll),
            _ => Ok(()),
        };
    }
    if !is_direct_smb_enabled() {
        return Err(LinkDoubt::SwitchedOffForAll);
    }
    let ShareRead::Smb(info) = read_share_within(app.live.registry, volume_id.as_str(), limit, read).await else {
        return Err(LinkDoubt::NotReachable);
    };
    if let Some(off) = switched_off(&info) {
        return Err(off);
    }
    let Some(mount_path) = crate::volumes::mount_text_of(volume.root()) else {
        return Err(LinkDoubt::NotReachable);
    };
    let discovered = discover_server(&info.server, HOSTNAME_WAIT).await;
    // A person started the operation, or said yes to the agent that did.
    let saved = get_keychain_password(
        &app.secrets,
        &info.server,
        discovered.hostname.as_deref(),
        info.port,
        &info.share,
        &mount_path,
        CredentialLookup::PersonStarted,
    )
    .await;
    let (username, password) = match auto_sign_in(info.username.as_deref(), saved) {
        AutoSignIn::Saved { username, password } => (Some(username), Some(password)),
        AutoSignIn::Guest => (None, None),
        AutoSignIn::StayOnMount { .. } => return Err(LinkDoubt::SignInNeeded),
    };
    let dialed = try_smb_upgrade(
        app,
        &info,
        AskedBy::Cmdr,
        &mount_path,
        username.as_deref(),
        password.as_deref(),
        &volume_id,
    )
    .await;
    dialed.map_err(|error| match error {
        // By whichever of the server's names the switch goes, so ❌ never "not reachable".
        UpgradeError::SwitchedOff => switched_off(&info).unwrap_or(LinkDoubt::SwitchedOffForShare),
        UpgradeError::Refused(_) => switched_off(&info).unwrap_or(LinkDoubt::SignInNeeded),
        UpgradeError::Network { .. } => switched_off(&info).unwrap_or(LinkDoubt::NotReachable),
    })
}

/// How long deleting, moving, or renaming a file waits for the direct connection.
const SOON: Duration = Duration::from_secs(3);

/// The shares whose connection didn't come up in time, and when that was.
static LATELY_NOT: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);

/// Puts the share `volume_id` on its direct connection before picked files and links go, so a link
/// goes as itself: through the system's mount Samba acts on the file or folder it leads to. Only
/// where the switches allow it, and only if it comes up [`SOON`]; one that didn't isn't tried again
/// for as long as a pane leaves such a share alone ([`RETRY_COOLDOWN`]). It says nothing and refuses
/// nothing. Free for a share that's connected, and for any other volume.
pub(crate) async fn connect_soon(app: &FromApp, volume_id: &str) {
    if VolumeScheme::of(volume_id) != VolumeScheme::Smb || !is_direct_smb_enabled() {
        return;
    }
    let on_its_mount = (app.live.registry.get(volume_id)).is_some_and(|v| v.backend_kind() != BackendKind::Smb);
    if on_its_mount {
        let (app, share) = (app.clone(), volume_id.to_string());
        let runtime = app.host.runtime();
        connect_soon_within(volume_id, SOON, &runtime, async move {
            connect_to_see_links(&app, &share).await
        })
        .await;
    }
}

/// [`connect_soon`] for a share on its mount, with the connecting itself and its limit passed in.
async fn connect_soon_within(
    volume_id: &str,
    limit: Duration,
    runtime: &Runtime,
    connect: impl Future<Output = Result<(), LinkDoubt>> + Send + 'static,
) {
    let lately = |at: &Instant| at.elapsed() < RETRY_COOLDOWN;
    if LATELY_NOT.lock_ignore_poison().get(volume_id).is_some_and(lately) {
        return;
    }
    // On a task of its own: a dial that takes longer still lands, for the next one to find.
    let connected = tokio::time::timeout(limit, runtime.spawn(connect)).await;
    match connected {
        Ok(Ok(Ok(()))) => {}
        // The person's switch costs nothing to read, and counts the moment they flip it back.
        Ok(Ok(Err(why))) if why.is_switched_off() => {}
        _ => {
            LATELY_NOT
                .lock_ignore_poison()
                .insert(volume_id.to_string(), Instant::now());
        }
    }
}

/// The SMB share mounted at `path` or above it, by the id its volume would have and its name: for
/// one no volume serves yet. Off the mount table, so it never waits for a server.
pub(crate) fn mounted_share_at(path: &AppPath) -> Option<(VolumeId, String)> {
    let mounts = crate::volumes::smb_mounts()?;
    let mut at = Some(path);
    // From the inside out, so a share mounted inside another answers for itself.
    while let Some(folder) = at {
        let text = crate::volumes::mount_text_of(folder);
        if let Some((_, info)) = mounts
            .iter()
            .find(|(mount_point, _)| Some(mount_point) == text.as_ref())
        {
            let id = cmdr_fs::volume::smb_volume_id(&info.server, info.port, &info.share);
            return Some((id, info.share.clone()));
        }
        at = folder.parent();
    }
    None
}

/// Which switch keeps the share behind `info` on its OS mount, if one does.
fn switched_off(info: &SmbMountInfo) -> Option<LinkDoubt> {
    smb_direct_off::switched_off(&[&info.server], &info.share).map(|off| match off {
        DirectOffScope::EveryShare => LinkDoubt::SwitchedOffForAll,
        DirectOffScope::ThisShare => LinkDoubt::SwitchedOffForShare,
    })
}

#[cfg(test)]
#[path = "smb_link_doubt_test.rs"]
mod tests;
