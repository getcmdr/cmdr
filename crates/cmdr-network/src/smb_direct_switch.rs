//! The two switches that keep shares off Cmdr's direct connection, and what flipping one
//! does right now: "Connect directly to SMB shares", for every share
//! ([`set_direct_connections_enabled`]), and the per-share "Use Cmdr's fast direct connection",
//! as the volume switcher asks about it, by volume id.
//!
//! Off means off now: every direct session the switch covers is closed at once, whatever is
//! running on it (`smb_direct_off.rs`), and then the share is served without one. A share
//! the system has mounted carries on through that mount. One Cmdr kept to itself ("Keep SMB
//! shares inside Cmdr only"), or whose mount is gone, has nothing left to be served by, so
//! it's disconnected and stays in the Servers list.
//!
//! The per-share choice itself lives in `known_shares` (keyed by server and share, so it
//! outlives any one mount's volume id), and the auto upgrade reads it in
//! `smb_upgrade::register_smb_volume`.

use crate::from_app::FromApp;
use crate::known_shares;
use crate::live_volumes::LiveVolumes;
use crate::os_mount_notice::withdraw_os_mount_notice;
use crate::smb_direct_off;
use crate::smb_in_app_only::is_in_app_root;
use crate::smb_upgrade::{
    MOUNT_READ_LIMIT, lock_volume_upgrade, os_mount_at, register_replacing_predecessor, tried_volume_ids,
};
use cmdr_fs::deadline::blocking_with_timeout;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::ConnectionState;
use cmdr_fs::volume::host::indexing::WatchGap;
use cmdr_volumes::VolumeManager;
use cmdr_volumes::discovery::{SmbMountInfo, get_smb_mount_info};
use std::collections::BTreeSet;
use std::time::Duration;

/// What switching a share's direct connection on or off did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DirectConnectionSwitch {
    /// The choice is saved, and nothing else needed to change now: the share was
    /// already on the OS mount when switched off, or switched on (the caller starts
    /// the connect it wants, with its own sign-in and toasts).
    Saved,
    /// Switched off while a direct session served the share, so the share went back
    /// to the macOS mount right away.
    ReturnedToOsMount,
    /// Switched off on a share only the direct session served, so the share is
    /// disconnected. It stays in the Servers list.
    Disconnected,
    /// No SMB share is mounted behind this volume (anymore), so there's nothing to
    /// switch. Nothing was saved.
    NotAnSmbShare,
    /// The mount didn't answer a status read in time, and no direct session says which share it
    /// is. Nothing was saved.
    MountNotResponding,
}

/// What reading the share behind a volume came back with.
#[derive(Debug)]
pub(crate) enum ShareRead {
    Smb(SmbMountInfo),
    NotSmb,
    NotResponding,
}

/// Reads the SMB share behind `volume_id`, bounded by `limit`.
///
/// Reads the mount for a direct share too: its OS mount stays up underneath the
/// session, and the mount is the one place the server and share are spelled the
/// way the auto upgrade will see them. A share Cmdr keeps to itself has no mount, connected
/// or not, so its saved row answers.
pub(crate) async fn read_share_within(
    volumes: &VolumeManager,
    volume_id: &str,
    limit: Duration,
    read: impl FnOnce(&str) -> Option<SmbMountInfo> + Send + 'static,
) -> ShareRead {
    let volume = volumes.get(volume_id);
    if volume
        .as_ref()
        .is_none_or(|volume| is_in_app_root(&volume.root().wire()))
    {
        return share_kept_in_app(volume_id).map_or(ShareRead::NotSmb, ShareRead::Smb);
    }
    let Some(root) = volume.and_then(|volume| cmdr_volumes::discovery::mount_text_of(volume.root())) else {
        return ShareRead::NotSmb;
    };
    let Some(info) = blocking_with_timeout(limit, None, move || Some(read(&root))).await else {
        return ShareRead::NotResponding;
    };
    match info {
        Some(info) => ShareRead::Smb(info),
        None => ShareRead::NotSmb,
    }
}

/// The share saved under `volume_id`, when Cmdr keeps it to itself. Its server goes by the
/// address the session dials, which is what the in-app-only connect asks the switch by.
fn share_kept_in_app(volume_id: &str) -> Option<SmbMountInfo> {
    let row = known_shares::share_by_volume_id(volume_id)?;
    if !is_in_app_root(row.mount_path.as_deref()?) {
        return None;
    }
    Some(SmbMountInfo {
        server: row.address?,
        share: row.share_name,
        subpath: None,
        username: row.username,
        port: row.port.unwrap_or(445),
    })
}

/// Whether the share behind `volume_id` may use Cmdr's direct connection, or `None`
/// when there's no SMB share behind it to ask about (or its mount didn't answer).
pub async fn direct_connection_enabled_for(volumes: &VolumeManager, volume_id: &str) -> Option<bool> {
    direct_connection_enabled_within(volumes, volume_id, MOUNT_READ_LIMIT, get_smb_mount_info).await
}

/// [`direct_connection_enabled_for`], reading the mount through `read` within `limit`.
pub async fn direct_connection_enabled_within(
    volumes: &VolumeManager,
    volume_id: &str,
    limit: Duration,
    read: impl FnOnce(&str) -> Option<SmbMountInfo> + Send + 'static,
) -> Option<bool> {
    match read_share_within(volumes, volume_id, limit, read).await {
        ShareRead::Smb(info) => Some(known_shares::direct_connection_enabled(&[&info.server], &info.share)),
        ShareRead::NotSmb => None,
        ShareRead::NotResponding => smb_direct_off::share_of_open_session(volume_id)
            .map(|(server, share)| known_shares::direct_connection_enabled(&[&server], &share)),
    }
}

/// Saves the switch for the share behind `volume_id`, and when it goes OFF, closes every
/// direct session to the share now and lets the system mount serve it.
///
/// Now, and not at the next mount, because a person who switches this off wants the
/// connection gone: a dot that stays green reads as the switch not working. ❗ That cuts off
/// whatever is running on it, a copy included, which stops with the switch as its reason
/// (`VolumeError::DirectConnectionOff`) and doesn't carry on over the mount.
///
/// Switching ON only saves: the caller runs "Connect directly" for a share on the OS
/// mount, which owns the credentials, the sign-in sheet, and the toasts.
pub async fn set_direct_connection_for(app: &FromApp, volume_id: &str, enabled: bool) -> DirectConnectionSwitch {
    set_direct_connection_within(app, volume_id, enabled, MOUNT_READ_LIMIT, get_smb_mount_info).await
}

/// [`set_direct_connection_for`], reading the mount through `read` within `limit`.
pub async fn set_direct_connection_within(
    app: &FromApp,
    volume_id: &str,
    enabled: bool,
    limit: Duration,
    read: impl FnOnce(&str) -> Option<SmbMountInfo> + Send + 'static,
) -> DirectConnectionSwitch {
    let (server, share) = match read_share_within(app.live.registry, volume_id, limit, read).await {
        ShareRead::Smb(info) => (info.server, info.share),
        ShareRead::NotSmb => return DirectConnectionSwitch::NotAnSmbShare,
        // ❗ A mount that hangs says nothing about the direct connection beside it, which may
        // be fine and is what the person wants gone. The session knows whose it is.
        ShareRead::NotResponding => match smb_direct_off::share_of_open_session(volume_id) {
            Some(names) if !enabled => names,
            _ => return DirectConnectionSwitch::MountNotResponding,
        },
    };
    // ❗ Saved BEFORE anything is closed, so nothing that dials from here on gets a session.
    known_shares::set_direct_connection_enabled(&server, &share, enabled);
    if enabled {
        return DirectConnectionSwitch::Saved;
    }
    // Off retires the share's slow-connection notice, whatever route flipped it:
    // its button would do exactly what the user just opted out of. On leaves it,
    // since the connect the caller starts next may still fail.
    withdraw_os_mount_notice(volume_id, &*app.events);
    let mut volume_ids = smb_direct_off::close_sessions_of_switched_off_shares().await;
    volume_ids.remove(volume_id);
    let others = volume_ids.iter().map(|id| serve_without_direct_connection(app, id));
    let (served, _) = futures_util::future::join(
        serve_without_direct_connection(app, volume_id),
        futures_util::future::join_all(others),
    )
    .await;
    match served {
        ServedBy::AsBefore => DirectConnectionSwitch::Saved,
        ServedBy::OsMount => DirectConnectionSwitch::ReturnedToOsMount,
        ServedBy::Nothing => DirectConnectionSwitch::Disconnected,
    }
}

/// Lets the share with these names connect directly again: the switch behind the offer a
/// switched-off share makes when someone opens it, which has no volume to ask by. Only the
/// share's own switch; the setting for every share is the frontend's to turn on.
pub fn allow_direct_connection(server: &str, share: &str) {
    known_shares::set_direct_connection_enabled(server, share, true);
}

/// Saves "Connect directly to SMB shares" for this run, and when it goes OFF, closes every
/// direct session there is, as the per-share switch does for one share.
///
/// After it, a direct session under a switched-off setting is one a person clicked for
/// ("Connect directly now"), so reconnecting it is theirs too. ❗ That's why only the flip
/// closes anything: the frontend may push "off" again.
pub fn set_direct_connections_enabled(app: &FromApp, enabled: bool) {
    // ❗ Stored BEFORE the sessions are collected: a dial that lands after that reads the
    // setting off, and one that landed earlier is on the list.
    let was_enabled = crate::smb_switches::replace_direct_smb_enabled(enabled);
    if was_enabled && !enabled {
        let (app, closing) = (app.clone(), smb_direct_off::close_every_session());
        app.host
            .runtime()
            .spawn(async move { serve_everything_without_direct_connections(&app, closing).await });
    }
}

/// The flip of [`set_direct_connections_enabled`]. `closing` first, all of the sessions, since
/// what serves each share next waits for a dial in flight on it.
async fn serve_everything_without_direct_connections(app: &FromApp, closing: impl Future<Output = BTreeSet<String>>) {
    closing.await;
    let shares = tried_volume_ids().into_iter().map(|volume_id| async move {
        withdraw_os_mount_notice(&volume_id, &*app.events);
        serve_without_direct_connection(app, &volume_id).await;
    });
    futures_util::future::join_all(shares).await;
}

/// What serves a share once its direct connection is switched off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServedBy {
    /// No direct session served it, so nothing changed.
    AsBefore,
    /// The system mount under it.
    OsMount,
    /// Nothing: it's disconnected.
    Nothing,
}

/// Replaces the switched-off session under `volume_id` with the macOS mount it rides on, or
/// disconnects the share when there's none.
///
/// Under the per-volume upgrade lock, so it waits for a dial in flight, which hears about
/// the switch as it lands and closes its own session (`register_session_unless_switched_off`).
/// ❗ So a session that's live by now is a newer choice of the person's, a click or the switch
/// back on, and it stays. One that was closed goes either way: nothing can bring it back.
pub(crate) async fn serve_without_direct_connection(app: &FromApp, volume_id: &str) -> ServedBy {
    let _upgrade_guard = lock_volume_upgrade(volume_id).await;
    let Some((registered_id, current)) = app.live.registry.registered(volume_id) else {
        return ServedBy::AsBefore;
    };
    if current.connection_state() != Some(ConnectionState::SwitchedOff) {
        return ServedBy::AsBefore;
    }
    let mounted_at = os_mount_root_of(app.live.registry, volume_id, current.as_ref());
    let Some(os_mount) = mounted_at.and_then(|root| os_mount_at(current.name(), &root, &app.host, &app.live)) else {
        disconnect(&app.live, volume_id, &current).await;
        return ServedBy::Nothing;
    };
    if os_mount.root() != current.root() {
        // A share kept inside Cmdr, which something else mounted beside it: the panes on
        // the session's own root have nowhere to stay, and the registry keeps the first
        // root it was given until the id is free.
        disconnect(&app.live, volume_id, &current).await;
    }
    // The session's volume is superseded, ❌ never unmounted: the share itself went nowhere.
    register_replacing_predecessor(&app.live, &registered_id, os_mount).await;
    // The session's watcher stopped with it, and nothing on the OS mount sees another
    // machine's changes, so an index of this share can't go on reading as fresh.
    app.host.indexing().watch_gap(&registered_id, WatchGap::WatcherStopped);
    log::info!(target: "cmdr_lib::network::smb_direct_switch", "Handed {volume_id} back to the macOS mount at {}",
        LogPrivate::dir_path(current.root().wire().as_ref())
    );
    ServedBy::OsMount
}

/// Where the system has this share mounted, if it does: the root the session sits at, or, for
/// a share Cmdr keeps to itself, one the registry saw mounted beside it.
fn os_mount_root_of(
    volumes: &VolumeManager,
    volume_id: &str,
    current: &dyn cmdr_fs::volume::Volume,
) -> Option<cmdr_fs::app_path::AppPathBuf> {
    if current.paths_are_os_visible() {
        return Some(current.root().to_owned());
    }
    if !is_in_app_root(&current.root().wire()) {
        // The mount it sat on went away.
        return None;
    }
    volumes
        .known_roots(volume_id)
        .into_iter()
        .find(|root| !is_in_app_root(&root.wire()))
}

/// Takes a share only its direct session served out of the registry, and sends the panes on
/// it home, as Disconnect does. Its saved row stays, so it's still in the Servers list.
async fn disconnect(live: &LiveVolumes, volume_id: &str, volume: &std::sync::Arc<dyn cmdr_fs::volume::Volume>) {
    if crate::server_places::disconnect_place_inner(live, volume_id).await {
        return;
    }
    // Its mount went away under it, so it isn't one Disconnect knows as Cmdr's own.
    let root = volume.root().wire().into_owned();
    let leaving = std::sync::Arc::clone(volume);
    let _ = tokio::task::spawn_blocking(move || leaving.on_unmount()).await;
    live.registry.unregister(volume_id);
    live.news.volumes_changed();
    live.news.volume_gone(volume_id, &root);
    log::info!(target: "cmdr_lib::network::smb_direct_switch", "Disconnected {volume_id}: its direct connection is switched off, and no system mount serves it");
}

#[cfg(test)]
#[path = "smb_direct_switch_test.rs"]
mod tests;
