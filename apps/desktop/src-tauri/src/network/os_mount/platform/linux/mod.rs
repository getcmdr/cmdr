//! Linux: GVFS's `gio mount` (`mount.rs`), `smbclient -L` for share lists (`smbclient.rs`), and
//! no NetFS sign-in helper to wedge.

mod distro;
mod mount;
mod smbclient;

use cmdr_smb::{ShareListError, ShareListResult};

use crate::file_system::volume::eject::{ServerDisconnect, platform::unmount_shares};
use crate::network::server_identity::{self, SmbServer};
use crate::volumes::{gvfs_shares, is_gvfs_share, smb_mount_info_at};

pub(crate) use mount::mount_share_sync;

/// `gio mount` keeps the plain answers: no sign-in helper sits between it and the server.
pub(crate) const CAN_WEDGE: bool = false;

/// A GVFS mount (or a CIFS one the user made), and no Local Network permission: only a firewall
/// refuses a route.
pub(crate) const MOUNT_LOG_WORDS: super::MountLogWords = super::MountLogWords {
    mount: "the OS mount (GVFS or CIFS)",
    machine: "this computer",
    route_blockers: "a firewall rule",
};

/// The SMB mounts from `targets`: the mount table's (CIFS), and the shares GVFS lists. Read fresh,
/// since it follows a Disconnect or a Forget that just changed them, and off the main thread.
pub(crate) fn smb_mounts_from_host(targets: &[SmbServer]) -> Vec<String> {
    let hosts = crate::network::fresh_discovered_hosts();
    let gvfs = gvfs_shares::mounted().unwrap_or_else(gvfs_shares::last_listed);
    let from_targets = |path: &String| {
        smb_mount_info_at(path).is_some_and(|info| server_identity::mount_is_from(&info, targets, &hosts))
    };
    let mut mounts = super::unix::smb_mounts_from_host(targets);
    mounts.retain(|path| !is_gvfs_share(path));
    mounts.extend(gvfs.into_iter().filter(from_targets));
    mounts
}

/// GVFS's shares through `gio`, CIFS mounts through `umount`, which only root may run: one that
/// refuses is named as kept. No deadline over them all, since each share's teardown has its own.
pub(crate) async fn unmount_host_shares(targets: Vec<SmbServer>) -> ServerDisconnect {
    let mounts = tokio::task::spawn_blocking(move || smb_mounts_from_host(&targets)).await;
    unmount_shares(mounts.unwrap_or_default()).await
}

/// Nothing to hand over: `gio mount` takes Cmdr's credentials on stdin each time.
pub(crate) fn remember_os_sign_in(_server: &str, _username: &str, _password: &str) {}

/// Nothing was handed over.
pub(crate) fn forget_os_sign_in(_server: &str) {}

/// GVFS keeps no sign-in Cmdr reads.
pub(crate) fn os_saved_account(_server: &str) -> Option<String> {
    None
}

/// No sign-in helper.
pub(crate) fn sign_in_helper_pid() -> Option<u32> {
    None
}

/// Linux fallback: delegate to `smbclient -L` (guest access).
pub(crate) async fn list_shares_cli_as_guest(
    hostname: &str,
    ip_address: Option<&str>,
    port: u16,
) -> Result<ShareListResult, ShareListError> {
    use log::debug;
    let host = ip_address.unwrap_or(hostname);
    debug!(
        "Trying share-list fallback: host={:?}, port={}, backend=smbclient, auth=guest",
        cmdr_fs::log_private::LogPrivate::host(host),
        port
    );

    let shares = smbclient::run_smbclient_list(host, port, None).await?;
    Ok(ShareListResult {
        shares,
        auth_mode: cmdr_smb::AuthMode::GuestAllowed,
        from_cache: false,
    })
}

/// Linux fallback: `smbclient` can't ride another client's session, so this answers
/// `AuthRequired` and the person gets the sign-in sheet.
pub(crate) async fn list_shares_cli_on_open_session(
    _hostname: &str,
    _ip_address: Option<&str>,
    _port: u16,
) -> Result<ShareListResult, ShareListError> {
    Err(ShareListError::AuthRequired {
        message: "smbclient has no open session to list through".to_string(),
    })
}

/// `smbclient -L -A <authfile>`: the password rides in a 0o600 temp file, never argv.
pub(crate) async fn list_shares_cli_with_password(
    hostname: &str,
    ip_address: Option<&str>,
    port: u16,
    username: &str,
    password: &str,
) -> Option<Result<ShareListResult, ShareListError>> {
    Some(smbclient_with_password(hostname, ip_address, port, username, password).await)
}

/// `smbclient -L -U` (authenticated access).
async fn smbclient_with_password(
    hostname: &str,
    ip_address: Option<&str>,
    port: u16,
    username: &str,
    password: &str,
) -> Result<ShareListResult, ShareListError> {
    use log::debug;
    let host = ip_address.unwrap_or(hostname);
    debug!(
        "Trying share-list fallback: host={:?}, port={}, user={:?}, backend=smbclient, auth=credentials",
        cmdr_fs::log_private::LogPrivate::host(host),
        port,
        cmdr_fs::log_private::LogPrivate::user(username)
    );

    let shares = smbclient::run_smbclient_list(host, port, Some((username, password))).await?;
    Ok(ShareListResult {
        shares,
        auth_mode: cmdr_smb::AuthMode::CredsRequired,
        from_cache: false,
    })
}
