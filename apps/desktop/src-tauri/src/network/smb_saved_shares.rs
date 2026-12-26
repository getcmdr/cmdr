//! Saved SMB shares: recording a share when Cmdr mounts it, and bringing a saved
//! one back to life.
//!
//! The store is `known_shares.rs` (its share rows); this is the wiring around it.
//! Model, writers, and what may and may not write: `network/DETAILS.md` § "Saved SMB shares".
//!
//! ❗ **Only Cmdr's own mounts write here.** The mount watcher, the startup adopter,
//! the pane-open upgrade, and "Connect directly" see mounts nobody asked Cmdr to
//! save (Finder's, macOS's at login), and a row for one of those would invent a
//! history. Their volume ids are the same `statfs` ids, so a saved row and a live
//! mount of one share dedupe by id without either writer knowing about the other.
//! The one other writer is an explicit "remember this place": favoriting a folder
//! on a share nothing saved ([`remember_favorited_share`]).

use crate::network::from_app::FromApp;
use crate::network::from_app::ThisRun;
use crate::network::live_volumes::LiveVolumes;
use crate::network::live_volumes::VolumeNews;
use cmdr_secrets::SecretStore;
use std::sync::Arc;
use std::time::Duration;

use crate::network::connect_wiring::{AttemptGuard, AttemptTable, DialTicket, Landing, MovablePlace};
use crate::network::known_shares::{self, AuthOptions, ConnectionMode, KnownNetworkShare};
use crate::network::one_shot_credentials::SecretOffer;
use crate::network::os_mount::MountError;
use crate::network::os_mount_notice::FallbackNotice;
use crate::network::server_connect_outcome::ServerConnectOutcome;
use crate::network::smb_in_app_only::WayIn;
use crate::network::{keychain, smb_upgrade};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::VolumeId;

/// How long a Keychain read or write may take, the bound the secret commands use.
const SECRET_STORE_LIMIT: Duration = Duration::from_secs(15);

/// The attempts a sheet's Cancel can reach, by the caller's own attempt id.
static ATTEMPTS: AttemptTable = AttemptTable::new("an smb share");

/// Calls off the saved-share connect running under `attempt_id`. ❗ It stops the
/// WAITING: a kernel mount already under way can't be taken back and may still
/// finish, and then the share simply shows up mounted.
pub fn cancel_connect(attempt_id: &str) -> bool {
    ATTEMPTS.cancel(attempt_id)
}

/// Calls off every saved-share connect to `place`, a share whose server just moved
/// (`server_move::smb`). A courtesy only: [`connect_saved_share`]'s landing check is
/// what keeps one from saving the old address again.
pub fn cancel_dials_to(place: &VolumeId) -> usize {
    ATTEMPTS.cancel_dials_to(place)
}

/// What a mount through Cmdr went through with, for [`remember_mount`].
pub struct MountedShare<'a> {
    /// The name the person knows the server by (the discovery list's `name`).
    pub host_name: &'a str,
    /// What the mount dialed.
    pub address: &'a str,
    pub port: u16,
    pub share: &'a str,
    /// The account it signed in as, `None` for guest.
    pub username: Option<&'a str>,
    pub mount_path: &'a str,
}

/// Records a share Cmdr just mounted, with the volume id the mount itself has.
///
/// A mount that doesn't say which volume it is (not an SMB mount, or one whose
/// `statfs` didn't answer in time) is still recorded, without a place: its share
/// list can show it, and the next mount fills the id in.
///
/// ❗ The first mount of a share whose server MOVED completes the move: its id is the
/// one favorites and tabs re-key to (`smb_move_landing::complete`). It is also the
/// first connect of a host saved without contact (`manual_servers::note_first_connect`).
pub async fn remember_mount(app: &FromApp, mounted: MountedShare<'_>) -> Option<VolumeId> {
    // An in-app-only root has no `statfs` row to read an identity off: its
    // volume is the one the registry serves at that root, registered by the
    // dial that just landed.
    let volume_id = if crate::network::smb_in_app_only::is_in_app_root(mounted.mount_path) {
        app.live.registry.mount_id_for_path(mounted.mount_path)
    } else {
        smb_upgrade::mounted_volume_id(mounted.mount_path).await
    };
    let completed = known_shares::remember_share(KnownNetworkShare {
        server_name: mounted.host_name.to_string(),
        share_name: mounted.share.to_string(),
        protocol: "smb".to_string(),
        last_connected_at: cmdr_fs::timestamps::now_rfc3339(),
        last_connection_mode: if mounted.username.is_some() {
            ConnectionMode::Credentials
        } else {
            ConnectionMode::Guest
        },
        // What a MOUNT learns about the host's auth stance is nothing: a guest
        // mount going through doesn't say an account would have been refused.
        last_known_auth_options: AuthOptions::GuestOrCredentials,
        username: mounted.username.map(str::to_string),
        address: Some(mounted.address.to_string()),
        port: (mounted.port != 445).then_some(mounted.port),
        volume_id: volume_id.as_ref().map(VolumeId::to_string),
        mount_path: volume_id.as_ref().map(|_| mounted.mount_path.to_string()),
        pinned: false,
        server_guid: None,
        server_guid_proof: crate::network::server_guid::GuidProof::Unauthenticated,
    });
    if let Some(completed) = completed {
        crate::network::smb_move_landing::complete(completed, &app.live, app.favorites_follow).await;
    }
    // A host saved without contact is connected now, so it may join the discovery list.
    crate::network::manual_servers::note_first_connect(
        &crate::network::server_identity::SmbServer::new(mounted.address, mounted.port),
        app.data_dir.as_deref(),
    );
    if let Some(id) = &volume_id {
        crate::network::smb_server_guid::adopt_live_guid(id.as_str(), &app.host.runtime(), app.run);
    }
    volume_id
}

/// The landing key a moved SMB SERVER leaves behind (`server_move::smb`), for a mount that
/// names no saved place until it's up: the share-list mount. Keyed by the server's
/// `credential_key`, so the spellings a password already pairs (`testnas.local`, `nas`) pair here too.
pub fn server_place(host: &str, port: u16) -> MovablePlace {
    use crate::network::server_identity::{credential_key, smb_server};
    MovablePlace::SmbServer {
        key: credential_key(&smb_server(host, port)),
    }
}

/// [`remember_mount`] for a mount that set out at `set_out` from a share list: one of a
/// server that moved away since is NOT remembered, since that would save the old
/// address again beside the moved host. The kernel mount itself stays; it's the person's.
pub async fn remember_mount_since(app: &FromApp, mounted: MountedShare<'_>, set_out: DialTicket) -> Option<VolumeId> {
    let place = server_place(mounted.address, mounted.port);
    let Some(_landing) = crate::network::connect_wiring::land_since(&[place], set_out).await else {
        log::info!(target: "volume", "a share-list mount landed after its server moved; not saving the old address");
        return None;
    };
    remember_mount(app, mounted).await
}

/// Records a share an ADD named (`smb://test_user_6@host/Container`), before anything
/// mounted it: a saved share with no place yet.
///
/// ❗ Republishes the lists: the Servers list and share lists re-list on `volumes-changed`,
/// and an Add that changed only a share's account changed no volume, so the row
/// kept its old account until the pane re-listed.
///
/// ❗ Contacts nothing: no mount went through, so the GUID probe skips the row
/// (`smb_server_guid::rows_to_probe`) until one does. So it claims no connection
/// either: a new row reads "never used", and a saved one keeps its time.
pub fn remember_named_share(news: &dyn VolumeNews, host_name: &str, share: &str, username: Option<&str>) {
    known_shares::remember_share(KnownNetworkShare {
        server_name: host_name.to_string(),
        share_name: share.to_string(),
        protocol: "smb".to_string(),
        last_connected_at: String::new(),
        last_connection_mode: ConnectionMode::Credentials,
        last_known_auth_options: AuthOptions::GuestOrCredentials,
        username: username.map(str::to_string),
        address: None,
        port: None,
        volume_id: None,
        mount_path: None,
        pinned: false,
        server_guid: None,
        server_guid_proof: crate::network::server_guid::GuidProof::Unauthenticated,
    });
    news.volumes_changed();
}

/// Saves the share mounted at `mount_path` when nothing has saved it yet, because a folder on it
/// was just favorited: a Finder-mounted share has no row, so once it unmounts nothing could dial
/// the favorite, an explicit "remember this place" (`network/DETAILS.md` § "Saved SMB shares").
///
/// ❗ Unpinned (a favorite is no request to crowd the switcher), and a share that's already saved
/// is left exactly as it is. The server goes by the address the mount dialed, spelled the way a
/// manual server is in the discovery list (`manual_servers::discovery_name`, so `localhost:11481`
/// off 445), since nothing here knows a nicer name for it. ❗ That's the name a Cmdr mount of the
/// same server files its shares under; a port-less one would list as a second server in the Servers list. The account's password lives in Finder's Keychain item, not Cmdr's,
/// so the first offline pick asks once through the sign-in sheet.
///
/// Reads the mount table for `mount_path`, which the add gate just resolved as live. Runs inside
/// the add command's blocking, deadline-bound write. ❗ The cached table on macOS, ❌ never a
/// `statfs` on the share: that waits on the server, and a slow one ran the add out of time
/// (cmdr-reports#40).
pub fn remember_favorited_share(mount_path: &str, volume_id: &str, runtime: &Runtime, run: ThisRun) {
    let info = crate::volumes::smb_mount_info_at(mount_path);
    let Some(info) = info else {
        // A non-SMB mount has no source to read.
        log::debug!(target: "cmdr_lib::network::smb_saved_shares", "No SMB mount source at {mount_path:?}; the favorite's share isn't saved",
            mount_path = LogPrivate::dir_path(mount_path)
        );
        return;
    };
    let row = favorited_share_row(
        &info.server,
        info.port,
        &info.share,
        info.username.as_deref(),
        mount_path,
        volume_id,
    );
    if known_shares::remember_share_unless_saved(row) {
        crate::network::smb_server_guid::adopt_live_guid(volume_id, runtime, run);
        log::info!(target: "cmdr_lib::network::smb_saved_shares", "Saved the share {:?} on {:?} for a favorite",
            LogPrivate::volume(&info.share),
            LogPrivate::host(&info.server)
        );
    }
}

/// The row [`remember_favorited_share`] files: a share place no Cmdr mount went through, unpinned.
fn favorited_share_row(
    server: &str,
    port: u16,
    share: &str,
    username: Option<&str>,
    mount_path: &str,
    volume_id: &str,
) -> KnownNetworkShare {
    KnownNetworkShare {
        server_name: crate::network::manual_servers::discovery_name(server, port),
        share_name: share.to_string(),
        protocol: "smb".to_string(),
        last_connected_at: cmdr_fs::timestamps::now_rfc3339(),
        last_connection_mode: if username.is_some() {
            ConnectionMode::Credentials
        } else {
            ConnectionMode::Guest
        },
        last_known_auth_options: AuthOptions::GuestOrCredentials,
        username: username.map(str::to_string),
        address: Some(server.to_string()),
        port: (port != 445).then_some(port),
        volume_id: Some(volume_id.to_string()),
        mount_path: Some(mount_path.to_string()),
        pinned: false,
        server_guid: None,
        server_guid_proof: crate::network::server_guid::GuidProof::Unauthenticated,
    }
}

/// Brings a saved share place to life: mounts it as its account, connects the
/// direct session the usual way, and records the mount. The SMB arm of
/// `commands::servers::connect_saved_place`.
///
/// ❗ A share saved "as test_user_6" mounts as test_user_6, with the password the sheet just
/// offered or the one the Keychain holds for the host. No password for it answers
/// `NeedsCredentials`, ❌ never a guest attempt, which on a `map to guest` Samba
/// would "work" and show the wrong files. A share saved without an account mounts
/// as guest. `username` is the sheet's account field, which wins: SMB's sheet lets
/// the account change (`SignInShape::UsernamePassword`), and the row then
/// remembers the new one.
///
/// ❗ A password is remembered only once the mount went through, SMB's rule
/// everywhere (`servers/DETAILS.md` § "Remember, and who decides where it
/// starts").
///
/// ❗ A mount to an address the share's server moved away from while it was out is
/// neither remembered nor answered as connected (`set_out` is when the caller read the
/// row, `connect_wiring::DialTicket`): remembering it would save the old address again
/// beside the moved one. The kernel mount itself can't be taken back.
pub async fn connect_saved_share(
    app: &FromApp,
    row: KnownNetworkShare,
    set_out: DialTicket,
    attempt_id: &str,
    secret: Option<SecretOffer>,
    username: Option<String>,
) -> ServerConnectOutcome {
    let place = known_shares::place_id(&row);
    let (cancel, attempt) = ATTEMPTS.register_dialing(attempt_id, vec![place], set_out);
    let mut row = row;
    if let Some(username) = username.filter(|u| !u.trim().is_empty()) {
        row.username = Some(username.trim().to_string());
    }
    let Some(address) = row.address.clone() else {
        // Only a mount fills an address in, and only a mounted row has a place.
        return ServerConnectOutcome::Unreachable;
    };
    let port = row.port.unwrap_or(445);

    // ❗ Before the password: a share that can't open whatever the answer asks for nothing.
    let way_in = crate::network::smb_in_app_only::way_in(&[&address, &row.server_name], &row.share_name, port);
    if let WayIn::SwitchedOff(scope) = way_in {
        return ServerConnectOutcome::DirectConnectionOff {
            server: address,
            share: row.share_name,
            scope,
        };
    }

    let password = match (&row.username, &secret) {
        (None, _) => None,
        (Some(_), Some(offer)) => Some(offer.secret.clone()),
        (Some(username), None) => match stored_password(&app.secrets, &row.server_name, username).await {
            Some(password) => Some(password),
            None => return ServerConnectOutcome::NeedsCredentials,
        },
    };

    // In-app-only: no system mount is made; the direct session is the whole
    // connection. ❗ The cancel token is not consulted mid-dial (smb2 bounds
    // its own waits, and a landed dial is let go by the landing check below,
    // as in `mount_network_share`).
    if way_in == WayIn::InAppOnly {
        let connected = crate::network::smb_in_app_only::register_smb_volume_in_app_only(
            app,
            &address,
            &row.share_name,
            row.username.as_deref(),
            password.as_deref(),
            port,
        )
        .await;
        let (volume_id, root) = match connected {
            Ok(pair) => pair,
            Err(error) => return outcome_of(&error),
        };
        let Some(_landing) = land_in_app_only(&app.live, &attempt, &volume_id).await else {
            return ServerConnectOutcome::Cancelled;
        };
        if let (Some(username), Some(offer)) = (&row.username, &secret)
            && offer.remember
        {
            store_password(&app.secrets, &row.server_name, username, &offer.secret).await;
        }
        let remembered = remember_mount(
            app,
            MountedShare {
                host_name: &row.server_name,
                address: &address,
                port,
                share: &row.share_name,
                username: row.username.as_deref(),
                mount_path: &root,
            },
        )
        .await;
        return match remembered
            .or(row.volume_id.map(VolumeId::from_wire))
            .or(Some(volume_id))
        {
            Some(volume_id) => ServerConnectOutcome::Connected { volume_id },
            None => ServerConnectOutcome::Unreachable,
        };
    }

    let mount = crate::network::os_mount::mount_share(
        address.clone(),
        row.share_name.clone(),
        row.username.clone(),
        password.clone(),
        port,
        None,
        &cancel,
    )
    .await;
    // ❗ A cancel comes back from the mount, ❌ not around it: a cancel after a long
    // wait on a server that answers is a stuck sign-in helper, which the user needs
    // to hear about (`netfs_wedge`).
    let mounted = match mount {
        Ok(mounted) => mounted,
        Err(error) => return outcome_of(&error),
    };

    // The direct session, the way every mount Cmdr makes gets one. Someone is
    // looking at this share, so a fallback to the kernel mount is worth saying.
    smb_upgrade::register_smb_volume(
        app,
        smb_upgrade::MountToUpgrade {
            server: &address,
            share: &row.share_name,
            mount_path: &mounted.mount_path,
            port,
            username: row.username.as_deref(),
            password: password.as_deref(),
        },
        FallbackNotice::Announce,
    )
    .await;

    let Some(_landing) = attempt.land().await else {
        return ServerConnectOutcome::Cancelled;
    };
    if let (Some(username), Some(offer)) = (&row.username, &secret)
        && offer.remember
    {
        store_password(&app.secrets, &row.server_name, username, &offer.secret).await;
    }

    let volume_id = remember_mount(
        app,
        MountedShare {
            host_name: &row.server_name,
            address: &address,
            port,
            share: &row.share_name,
            username: row.username.as_deref(),
            mount_path: &mounted.mount_path,
        },
    )
    .await;
    match volume_id.or(row.volume_id.map(VolumeId::from_wire)) {
        Some(volume_id) => ServerConnectOutcome::Connected { volume_id },
        None => ServerConnectOutcome::Unreachable,
    }
}

/// Holds the landing open for an in-app-only dial that just registered `volume_id`, or
/// lets that session go and answers `None` when the place moved while the dial was out.
///
/// ❗ Unlike a kernel mount, which "can't be taken back", the session is Cmdr's own and
/// nothing is mounted beside it, so letting it go costs nothing; left registered it
/// would be a connected share nobody asked for, at the address the place left. It goes
/// through the one drop path, so a pane standing on it is sent home.
async fn land_in_app_only(live: &LiveVolumes, attempt: &AttemptGuard, volume_id: &VolumeId) -> Option<Landing> {
    let landing = attempt.land().await;
    if landing.is_none() {
        crate::network::server_places::disconnect_place_inner(live, volume_id.as_str()).await;
    }
    landing
}

/// The password this session knows for `username` on the host, or `None` when it
/// knows none, knows another account's, or the store didn't answer in time.
///
/// ❗ Through `keychain::read_server_credentials_once`, the memo the share list and a
/// bare mount share: an account a sheet proved this session answers first, and the
/// store itself is read at most once per server per session, hit or miss.
async fn stored_password(secrets: &Arc<dyn SecretStore>, host_name: &str, username: &str) -> Option<String> {
    let (secrets, host) = (Arc::clone(secrets), host_name.to_string());
    let stored = cmdr_fs::deadline::blocking_with_timeout(SECRET_STORE_LIMIT, None, move || {
        keychain::read_server_credentials_once(&*secrets, &host)
    })
    .await?;
    (stored.username == username).then_some(stored.password)
}

/// Files the password the sheet offered, once the mount it opened went through. A
/// store that says no is logged and carried on from: the share is mounted, and
/// all that's lost is "silent next time".
async fn store_password(secrets: &Arc<dyn SecretStore>, host_name: &str, username: &str, password: &str) {
    let secrets = Arc::clone(secrets);
    let (host, user, secret) = (host_name.to_string(), username.to_string(), password.to_string());
    let stored = cmdr_fs::deadline::blocking_with_timeout(SECRET_STORE_LIMIT, false, move || {
        keychain::save_credentials(&*secrets, &host, None, &user, &secret).is_ok()
    })
    .await;
    if !stored {
        log::warn!(target: "cmdr_lib::network::smb_saved_shares", "The share mounted, but the Keychain didn't store its password for host={host_name:?}",
            host_name = LogPrivate::host(host_name)
        );
    }
}

/// A mount's refusal, in the servers family's outcome vocabulary.
///
/// ❗ `AuthRequired` (a guest turned away) is `NeedsCredentials`, ❌ never a
/// rejection: nobody offered a password to be wrong. A share that turns a
/// signed-in account away reads as a rejection of that account, since the sheet's
/// answer is another password for the same place.
pub(crate) fn outcome_of(error: &MountError) -> ServerConnectOutcome {
    match error {
        MountError::AuthRequired { .. } => ServerConnectOutcome::NeedsCredentials,
        MountError::AuthFailed { .. } | MountError::PermissionDenied { .. } => {
            ServerConnectOutcome::AuthenticationRejected
        }
        MountError::Timeout { .. } => ServerConnectOutcome::TimedOut,
        MountError::SignInHelperStuck { .. } => ServerConnectOutcome::SignInHelperStuck,
        MountError::Cancelled { .. } => ServerConnectOutcome::Cancelled,
        MountError::DirectConnectionOff { server, share, scope } => ServerConnectOutcome::DirectConnectionOff {
            server: server.clone(),
            share: share.clone(),
            scope: *scope,
        },
        MountError::HostUnreachable { .. }
        | MountError::ShareNotFound { .. }
        | MountError::UnsupportedProtocol { .. }
        | MountError::MountRefused { .. }
        | MountError::MountMissing { .. }
        | MountError::GvfsMissing
        | MountError::SignedInAsAnother { .. }
        | MountError::PortNotSupported { .. }
        | MountError::Unexpected { .. } => {
            log::info!(target: "cmdr_lib::network::smb_saved_shares", "A saved share didn't mount: {error:?}");
            ServerConnectOutcome::Unreachable
        }
    }
}

#[cfg(test)]
#[path = "smb_saved_shares_test.rs"]
mod tests;
