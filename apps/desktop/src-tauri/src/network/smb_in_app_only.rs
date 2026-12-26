//! "Keep SMB shares inside Cmdr only" (`network.smbInAppOnly`): a share Cmdr
//! connects to is served by its direct smb2 session alone, under a root only
//! Cmdr speaks (`smb-in-app://…`), with NO system mount made for it.
//!
//! What this module owns is the vocabulary: the root text, how to recognize
//! it, the one decision every Cmdr-initiated connect asks before touching
//! the OS mount machinery ([`way_in`]), and the dial
//! itself ([`register_smb_volume_in_app_only`], over `smb_upgrade`'s shared
//! lock, retry, and registration parts).
//!
//! ❗ Scope is Cmdr's OWN connects only (a share-list mount, a saved-share
//! connect): a share Finder or macOS mounted is left exactly as it is, mount
//! and all, and still adopts its direct session beside it as before.
//!
//! With direct connections switched off, for every share or for this one, a share under this
//! mode has no way in, and says so ([`WayIn::SwitchedOff`]).

use crate::network::from_app::FromApp;
use crate::network::live_volumes::LiveVolumes;
use crate::network::server_identity::SmbServer;
use crate::network::smb_direct_off::{AskedBy, DirectOffScope, switched_off};
use cmdr_fs::volume::VolumeId;
use cmdr_volumes::VolumeManager;

/// The scheme every in-app-only root carries. Distinct from `smb://`, which
/// is the Servers list's own root (`share_list_volume`): a pane standing on
/// `smb://<server>/<share>` is looking at a share ROW, never at files.
pub(crate) const ROOT_PREFIX: &str = "smb-in-app://";

/// The root a direct-only session for `share` on `server` is registered at:
/// `smb-in-app://<server>:<port>/<share>`, server and share NFC-folded like
/// every SMB name this app sends or keys. `server` is the address the dial
/// resolved to, so the root, the connection params, and the volume id
/// (`smb_volume_id` over the same spelling) agree by construction.
pub(crate) fn root_of(server: &str, port: u16, share: &str) -> String {
    use unicode_normalization::UnicodeNormalization;

    format!(
        "{ROOT_PREFIX}{}:{port}/{}",
        server.nfc().collect::<String>(),
        share.nfc().collect::<String>()
    )
}

/// [`root_of`], or `None` when the minted text isn't a path the app can hold (a share
/// named `..`, a NUL in a name). Both names come from the server, so the dial is
/// refused up front instead of reaching `MountRoot::new`'s invariant.
pub(crate) fn mint_root(server: &str, port: u16, share: &str) -> Option<String> {
    use cmdr_fs::app_path::{AppPathBuf, PathFlavor};

    let root = root_of(server, port, share);
    AppPathBuf::parse(&root, PathFlavor::Posix).ok().map(|_| root)
}

/// Whether `text` is (or is under) an in-app-only root.
pub(crate) fn is_in_app_root(text: &str) -> bool {
    text.starts_with(ROOT_PREFIX)
}

/// Whether `server`/`share` is already mounted by the OS (Finder, a login
/// item, an earlier Cmdr connect made before this mode was on): the mount
/// table snapshot, which never touches a mount, so it can't stall on a hung
/// share. Such a share keeps its system mount and adopts its direct session
/// beside it, the usual way: Cmdr unmounting a mount it didn't make would
/// take the person's Finder share away under them.
pub(crate) fn os_mount_exists(server: &str, port: u16, share: &str) -> bool {
    use cmdr_fs::name_fold::fold_name;

    let Some(mounts) = crate::volumes::smb_mounts() else {
        // The table wouldn't answer: say nothing is known mounted, so the
        // connect proceeds in-app-only. A mount that exists anyway is found
        // by the watcher and adopted beside this session, never unmounted.
        return false;
    };
    let target = SmbServer::new(server, port);
    let hosts = crate::network::fresh_discovered_hosts();
    mounts.iter().any(|(_, info)| {
        info.port == port
            && fold_name(&info.share) == fold_name(share)
            && target.is(&SmbServer::new(&info.server, info.port), &hosts)
    })
}

/// How a connect Cmdr starts reaches a share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WayIn {
    /// Its direct session alone, with no system mount ([`register_smb_volume_in_app_only`]).
    InAppOnly,
    /// A system mount, with the direct session beside it if the switches allow one.
    SystemMount,
    /// Not at all: the person keeps shares inside Cmdr only, and switched direct
    /// connections off. ❗ The answer is to say so and offer the switch, ❌ never a system
    /// mount, which the mode promises not to make.
    SwitchedOff(DirectOffScope),
}

/// The one decision a Cmdr-initiated connect asks before touching the OS mount machinery.
/// `servers` is every spelling the caller has for the server, the address first.
///
/// A share the system already has mounted goes through that mount whatever the mode, since
/// Cmdr adopts it.
pub(crate) fn way_in(servers: &[&str], share: &str, port: u16) -> WayIn {
    if !crate::network::smb_switches::smb_in_app_only()
        || servers.iter().any(|server| os_mount_exists(server, port, share))
    {
        return WayIn::SystemMount;
    }
    match switched_off(servers, share) {
        Some(scope) => WayIn::SwitchedOff(scope),
        None => WayIn::InAppOnly,
    }
}

/// Drops an in-app-only volume's session and takes it out of the registry:
/// there is no system mount to unmount (that is the mode's whole point), so
/// dropping the session IS the disconnect, as for an SFTP place. Answers
/// whether there was an in-app-only volume to drop — a share served beside a
/// system mount is never touched here; its disconnect still unmounts.
///
/// ❗ The `VolumeUnmounted` event is the caller's (`disconnect_place_inner`):
/// this only unregisters and broadcasts the volume list, like the other
/// wirings' `disconnect`.
pub(crate) async fn disconnect_volume(live: &LiveVolumes, volume_id: &str) -> bool {
    use cmdr_fs::volume::BackendKind;

    let manager = live.registry;
    let Some(volume) = manager.get(volume_id) else {
        return false;
    };
    if volume.backend_kind() != BackendKind::Smb || !is_in_app_root(&volume.root().wire()) {
        return false;
    }
    let volume = std::sync::Arc::clone(&volume);
    let _ = tokio::task::spawn_blocking(move || volume.on_unmount()).await;
    manager.unregister(volume_id);
    live.news.volumes_changed();
    log::info!(target: "volume", "disconnected in-app-only SMB volume {volume_id}");
    true
}

/// The registered in-app-only volumes whose share sits on one of `targets`:
/// the host-level Disconnect's synthetic half (there is no mount of theirs
/// for `unmount_host_shares` to take). A synthetic volume's saved
/// row names its server; matching goes through it by identity, never by the
/// id's shape.
pub(crate) fn in_app_volume_ids_of(volumes: &VolumeManager, targets: &[SmbServer]) -> Vec<VolumeId> {
    let hosts = crate::network::fresh_discovered_hosts();
    volumes
        .list_volumes_with_handles()
        .into_iter()
        .filter(|(_, volume)| {
            volume.backend_kind() == cmdr_fs::volume::BackendKind::Smb && is_in_app_root(&volume.root().wire())
        })
        .filter_map(|(id, _)| {
            let row = crate::network::known_shares::share_by_volume_id(id.as_str())?;
            let server = SmbServer::new(&row.address?, row.port.unwrap_or(445));
            targets.iter().any(|target| target.is(&server, &hosts)).then_some(id)
        })
        .collect()
}

/// Connects a share in-app-only: dials its direct smb2 session with NO system
/// mount made beside it, and registers the volume at its `smb-in-app://…`
/// root. Answers `(volume_id, root wire)` — the root the registry actually
/// serves, which is the minted one unless an incumbent kept its seat — or the
/// typed [`MountError`](crate::network::os_mount::MountError) the frontend
/// words, so the share-list mount and a saved-share connect run their usual
/// sign-in ladder over it unchanged.
///
/// The caller has already decided this door is the in-app-only one
/// ([`WayIn::InAppOnly`]): the mode on, direct connections on, no
/// system mount of the share already up. ❗ A share already OS-mounted never
/// reaches here, so nothing this dials can strand a Finder mount: it adopts
/// beside it through `register_smb_volume` as before.
///
/// The volume id keys on the RESOLVED server (the address actually dialed),
/// there being no `statfs` row to read a canonical spelling off: the root
/// minted below, the connection params, and the id all carry that one
/// spelling by construction.
pub(crate) async fn register_smb_volume_in_app_only(
    app: &FromApp,
    server: &str,
    share: &str,
    username: Option<&str>,
    password: Option<&str>,
    port: u16,
) -> Result<(VolumeId, String), crate::network::os_mount::MountError> {
    use crate::network::os_mount::MountError;
    use crate::network::smb_connect_failure::{
        DirectConnectOutcome, MountEvidence, UpgradeFailure, log_direct_connect_failure, record_security_refusal,
    };
    use crate::network::smb_server_address::{ServerAddress, dialable_name, resolve_server_address};
    use cmdr_fs::log_private::LogPrivate;
    use cmdr_fs::volume::Volume as _;
    use cmdr_smb::volume::connect_smb_volume;

    let unreachable = || MountError::HostUnreachable {
        server: server.to_string(),
    };
    let ServerAddress::Connectable(resolved_server) = resolve_server_address(server) else {
        return Err(unreachable());
    };
    let Ok(resolved_server) = dialable_name(&resolved_server).await else {
        return Err(unreachable());
    };
    let volume_id = cmdr_fs::volume::smb_volume_id(&resolved_server, port, share);

    let servers = [server, resolved_server.as_str()];
    let switched_off_now = |scope| MountError::DirectConnectionOff {
        server: server.to_string(),
        share: share.to_string(),
        scope,
    };

    let _upgrade_guard = crate::network::smb_upgrade::lock_volume_upgrade(volume_id.as_str()).await;
    // Asked again under the lock: a switch flipped during the sign-in question still counts.
    if let Some(scope) = switched_off(&servers, share) {
        return Err(switched_off_now(scope));
    }
    if crate::network::smb_upgrade::is_already_direct(app.live.registry, volume_id.as_str())
        && let Some(existing) = app.live.registry.get(&volume_id)
    {
        return Ok((volume_id, existing.root().wire().into_owned()));
    }

    let Some(root) = mint_root(&resolved_server, port, share) else {
        return Err(MountError::ShareNotFound {
            server: server.to_string(),
            share: share.to_string(),
        });
    };
    let params = cmdr_smb::volume::SmbConnectionParams::new(&resolved_server, share, port, username, password);
    match crate::network::smb_upgrade::connect_with_retry(|| {
        connect_smb_volume(
            share,
            cmdr_smb::volume::MountAnchor::at_share_root(root.clone()),
            &volume_id,
            params.clone(),
            app.host.clone(),
        )
    })
    .await
    {
        Ok(volume) => {
            crate::network::smb_server_guid::record_session_guid(&volume, volume_id.as_str(), share, username).await;
            let served_root = volume.root().wire().into_owned();
            crate::network::smb_upgrade::register_session_unless_switched_off(
                &app.live,
                &volume_id,
                volume,
                AskedBy::Cmdr,
                &servers,
                share,
            )
            .await
            .map_err(switched_off_now)?;
            log::info!(target: "cmdr_lib::network::smb_in_app_only", "Registered in-app-only SmbVolume for share={} on server={} at {}",
                LogPrivate::volume(share),
                LogPrivate::host(server),
                LogPrivate::dir_path(&served_root),
            );
            crate::network::os_mount_notice::clear_os_mount_notice(server);
            app.host.indexing().resume_after_reconnect(&volume_id);
            // The root the registry serves may be an incumbent's (an OS mount
            // that won the seat in the race): answer that one, so the pane
            // lands where listing actually happens.
            let served = app
                .live
                .registry
                .get(&volume_id)
                .map(|v| v.root().wire().into_owned())
                .unwrap_or(served_root);
            Ok((volume_id, served))
        }
        Err(dial) => {
            record_security_refusal(volume_id.as_str(), &dial, &*app.events);
            let reason = UpgradeFailure::of_dial(&dial, MountEvidence::NoAnswer);
            log_direct_connect_failure(
                &resolved_server,
                share,
                &dial,
                reason,
                DirectConnectOutcome::SurfacedToCaller,
                username,
            );
            let refusal = crate::network::smb_connect_failure::Refusal::of(
                &dial.error,
                crate::network::smb_connect_failure::SignInIdentity::from_username(username),
            );
            Err(mount_error_of(
                server,
                share,
                username,
                refusal,
                reason,
                format!("{:?}", dial.error.kind()),
            ))
        }
    }
}

/// What a refused in-app-only dial answers, in the mount vocabulary the
/// frontend already words: a guest turned away at either step is a sign-in
/// question (`AuthRequired`, never `AuthFailed`: no password was judged), an
/// account judged at sign-in is `AuthFailed`, and an account the SHARE turned
/// away is `PermissionDenied` (the password worked; asking again loops).
/// Anything that never reached a verdict on the identity rides the network
/// answers. Pure, so the mapping is pinned without a server.
pub(crate) fn mount_error_of(
    server: &str,
    share: &str,
    username: Option<&str>,
    refusal: Option<crate::network::smb_connect_failure::Refusal>,
    reason: crate::network::smb_connect_failure::UpgradeFailure,
    detail: String,
) -> crate::network::os_mount::MountError {
    use crate::network::os_mount::MountError;
    use crate::network::smb_connect_failure::{RefusedAt, SignInIdentity, UpgradeFailure};

    if let Some(refusal) = refusal {
        return match (refusal.identity, refusal.at) {
            (SignInIdentity::Guest, _) => MountError::AuthRequired {
                server: server.to_string(),
                share: share.to_string(),
            },
            (SignInIdentity::Account, RefusedAt::SignIn) => MountError::AuthFailed {
                server: server.to_string(),
            },
            (SignInIdentity::Account, RefusedAt::Share) => MountError::PermissionDenied {
                server: server.to_string(),
                share: share.to_string(),
                username: username.unwrap_or_default().to_string(),
            },
        };
    }
    match reason {
        UpgradeFailure::ShareNotOnServer => MountError::ShareNotFound {
            server: server.to_string(),
            share: share.to_string(),
        },
        UpgradeFailure::TooSlow => MountError::Timeout {
            server: server.to_string(),
        },
        UpgradeFailure::Unreachable | UpgradeFailure::HostNotFound | UpgradeFailure::BlockedByThisMac => {
            MountError::HostUnreachable {
                server: server.to_string(),
            }
        }
        UpgradeFailure::Unexpected
        | UpgradeFailure::OtherServerNotAllowed
        | UpgradeFailure::NegotiationInvalid
        | UpgradeFailure::EncryptionUnavailable
        | UpgradeFailure::EncryptionRequired => MountError::Unexpected {
            server: server.to_string(),
            share: share.to_string(),
            detail,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_of_mints_the_scheme_text_with_port_and_share() {
        assert_eq!(
            root_of("Testnas.Local", 445, "Public"),
            "smb-in-app://Testnas.Local:445/Public"
        );
        assert_eq!(
            root_of("192.168.50.10", 11480, "data"),
            "smb-in-app://192.168.50.10:11480/data"
        );
    }

    #[test]
    fn root_of_folds_server_and_share_to_nfc() {
        // macOS spells a name decomposed where the server stores it composed;
        // the root is keyed and matched component-wise, so it folds like
        // every other SMB name at this boundary.
        assert_eq!(
            root_of("cafe\u{301}-nas", 445, "Re\u{301}gi NAS"),
            "smb-in-app://caf\u{e9}-nas:445/R\u{e9}gi NAS"
        );
    }

    #[test]
    fn a_refused_dial_maps_by_who_and_where() {
        use crate::network::os_mount::MountError;
        use crate::network::smb_connect_failure::{Refusal, RefusedAt, SignInIdentity, UpgradeFailure};

        let guest_at_sign_in = mount_error_of(
            "nas.local",
            "data",
            None,
            Some(Refusal {
                identity: SignInIdentity::Guest,
                at: RefusedAt::SignIn,
            }),
            UpgradeFailure::Unexpected,
            "detail".to_string(),
        );
        assert_eq!(
            guest_at_sign_in,
            MountError::AuthRequired {
                server: "nas.local".to_string(),
                share: "data".to_string()
            },
            "a guest turned away is asked for, never told its password was wrong"
        );

        let account_at_share = mount_error_of(
            "nas.local",
            "data",
            Some("test_user_1"),
            Some(Refusal {
                identity: SignInIdentity::Account,
                at: RefusedAt::Share,
            }),
            UpgradeFailure::Unexpected,
            "detail".to_string(),
        );
        assert_eq!(
            account_at_share,
            MountError::PermissionDenied {
                server: "nas.local".to_string(),
                share: "data".to_string(),
                username: "test_user_1".to_string()
            },
            "signed in fine, then the share said no"
        );

        let missing = mount_error_of(
            "nas.local",
            "data",
            Some("test_user_1"),
            None,
            UpgradeFailure::ShareNotOnServer,
            "detail".to_string(),
        );
        assert_eq!(
            missing,
            MountError::ShareNotFound {
                server: "nas.local".to_string(),
                share: "data".to_string()
            }
        );
    }

    #[test]
    fn mint_root_refuses_a_share_name_the_app_cannot_hold() {
        assert!(mint_root("testnas.local", 445, "public").is_some());
        assert_eq!(mint_root("testnas.local", 445, ".."), None, "a dot name is no share");
        assert_eq!(mint_root("testnas.local", 445, "pub\0lic"), None, "a NUL is no name");
    }

    /// `cmdr-smb` reads this same text to tell a synthetic root from an OS mount point
    /// (`MountRoot::new`) and keeps its own copy: a change here without it there would
    /// make an in-app volume claim its paths open in other apps.
    #[test]
    fn root_prefix_is_the_scheme_cmdr_smb_reads() {
        assert_eq!(ROOT_PREFIX, "smb-in-app://");
    }

    #[test]
    fn is_in_app_root_reads_the_scheme_only() {
        assert!(is_in_app_root("smb-in-app://nas:445/Public"));
        assert!(is_in_app_root("smb-in-app://nas:445/Public/Documents"));
        assert!(!is_in_app_root("smb://nas/Public"), "the Servers list keeps its scheme");
        assert!(!is_in_app_root("/Volumes/Public"));
    }
}
