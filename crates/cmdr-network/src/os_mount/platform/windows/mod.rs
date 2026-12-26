//! Windows: a share mounts as a mapped drive (`WNetAddConnection2W`, `wnet.rs`), what Explorer's
//! "Map network drive" makes, on the highest free letter, and the drive watcher brings it in like
//! any other drive. Windows' own saved SMB sign-ins live in Credential Manager
//! (`credential_manager.rs`), shared with Explorer. No share-list CLI, so smb2's own listing is
//! the only one. The pure rules are `super::wnet_rules`.

mod credential_manager;
mod wnet;

use cmdr_fs::log_private::LogPrivate;
use cmdr_smb::{ShareListError, ShareListResult};

use super::wnet_rules::{self, ConnectAnswer, ConnectAttempt, MappedShare};
use crate::os_mount::{MountError, MountResult};
use crate::server_identity::SmbServer;

/// Maps `share` on `server` to the highest free drive letter, or answers the letter already
/// mapped to it. The mount path is the drive's app root (`Z:/`).
///
/// **Decision/Why: a letter, ❌ not a letterless (deviceless) connection.** A share Cmdr mounts
/// should be what a mount is on macOS: a volume every app sees, a row in the switcher, and an
/// arrival the drive watcher hears (`volume_lifecycle/DETAILS.md` § "Windows: drive arrival and
/// removal"). A deviceless `\\server\share` connection is none of those: the drive table and the
/// watcher never see it. The letter goes from `Z:` down, as Explorer and `net use *` pick, and
/// isn't remembered for the next sign-in, the lifetime of a macOS mount.
pub fn mount_share_sync(
    server: &str,
    share: &str,
    username: Option<&str>,
    password: Option<&str>,
    port: u16,
) -> Result<MountResult, MountError> {
    if port != wnet_rules::SMB_PORT {
        return Err(MountError::PortNotSupported {
            server: server.to_string(),
            port,
        });
    }
    let host = wnet_rules::unc_host(server);
    if let Some(mapped) = mapped_shares_of(&[SmbServer::new(&host, wnet_rules::SMB_PORT)])
        .into_iter()
        .find(|m| wnet_rules::same_share(&m.share, share))
    {
        return Ok(MountResult {
            mount_path: mapped.root,
            already_mounted: true,
        });
    }
    let remote = wnet_rules::unc_root(&host, share);
    let attempt = ConnectAttempt {
        server,
        share,
        username,
    };
    for letter in wnet_rules::letters_to_try(wnet::letters_in_use()) {
        let device = format!("{letter}:");
        let code = wnet::add_connection(&device, &remote, username, password);
        match wnet_rules::read_connect_code(code, &attempt) {
            ConnectAnswer::Connected => {
                cmdr_volumes::discovery::forget_drive_table();
                log::info!(target: "cmdr_lib::network::os_mount::platform::imp", "Mapped share={:?} on server={:?} to device={device}", // allowed-log-private: a drive letter, not the person's data
                    LogPrivate::volume(share),
                    LogPrivate::host(server)
                );
                return Ok(MountResult {
                    mount_path: wnet_rules::drive_root(letter),
                    already_mounted: false,
                });
            }
            ConnectAnswer::LetterTaken => {}
            ConnectAnswer::Refused(refusal) => return Err(refusal),
        }
    }
    Err(MountError::Unexpected {
        server: server.to_string(),
        share: share.to_string(),
        detail: "every drive letter from D: to Z: is in use".to_string(),
    })
}

/// Takes away every drive letter mapped to a share on one of `targets`, Explorer's mappings
/// included (as macOS unmounts Finder's), answering the roots that went. A drive with files open
/// stays, and the log says so.
pub fn unmount_smb_shares_from_host(targets: &[SmbServer]) -> Vec<String> {
    let mut unmounted = Vec::new();
    for mapped in mapped_shares_of(targets) {
        let device = mapped.device();
        match wnet::cancel_connection(&device, false) {
            0 => {
                cmdr_volumes::discovery::forget_drive_table();
                log::info!(target: "cmdr_lib::network::os_mount::platform::imp", "Disconnected a mapped drive: device={device}"); // allowed-log-private: a drive letter
                unmounted.push(mapped.root);
            }
            code => {
                log::warn!(target: "cmdr_lib::network::os_mount::platform::imp", // allowed-log-private: a drive letter
                    "Kept a mapped drive: device={device}, source=os, backend=wnet, error_kind=cancel, code={code}"
                );
            }
        }
    }
    unmounted
}

/// The roots of the drive letters mapped to a share on one of `targets`, the ones
/// [`unmount_smb_shares_from_host`] takes away. Windows has no SMB mount table of its own
/// (`volumes::smb_mounts` answers nothing here), so this is what a Servers row asks before it
/// offers Disconnect.
pub fn smb_mounts_from_host(targets: &[SmbServer]) -> Vec<String> {
    mapped_shares_of(targets).into_iter().map(|m| m.root).collect()
}

/// Takes away the drive letter whose app root is `root` (`Z:/`), when a share is mapped there:
/// a mapped share's eject, the one-drive twin of [`unmount_smb_shares_from_host`]. `force`
/// takes it away with files open, as `ForceUnmount` asks. `None` for a root that's no
/// letter's; else the Win32 code (0 for done).
pub fn unmap_drive(root: &str, force: bool) -> Option<u32> {
    let device = wnet_rules::drive_device(root)?;
    let code = wnet::cancel_connection(&device, force);
    if code == 0 {
        cmdr_volumes::discovery::forget_drive_table();
        log::info!(target: "cmdr_lib::network::os_mount::platform::imp", "Disconnected a mapped drive: device={device}"); // allowed-log-private: a drive letter
    }
    Some(code)
}

/// The drive letters mapped to a whole share on one of `targets` (Windows dials 445 only).
fn mapped_shares_of(targets: &[SmbServer]) -> Vec<MappedShare> {
    let Some(rows) = cmdr_volumes::discovery::mount_rows() else {
        return Vec::new();
    };
    let hosts = crate::fresh_discovered_hosts();
    wnet_rules::mapped_shares(&rows, |fs| cmdr_volumes::discovery::is_smb_fs_type(Some(fs)))
        .into_iter()
        .filter(|m| {
            let mapped = SmbServer::new(&m.host, wnet_rules::SMB_PORT);
            targets.iter().any(|t| t.is(&mapped, &hosts))
        })
        .collect()
}

/// Shares a sign-in Cmdr was told to remember with Windows: Credential Manager's entry for the
/// server, so Explorer (and a mount that names no account) signs in with it too. A server off
/// 445 shares nothing (`wnet_rules::credential_target`). Best effort: Cmdr's own copy is already
/// saved, so a refusal is logged and carried on from.
pub(crate) fn remember_os_sign_in(server: &str, username: &str, password: &str) {
    // ❗ A test build never writes the person's real vault; `credential_manager`'s own tests
    // write a target of their own.
    if cfg!(any(test, feature = "testing")) {
        return;
    }
    let Some(target) = wnet_rules::credential_target(server) else {
        return;
    };
    if let Err(code) = credential_manager::save(&target, username, password) {
        log::warn!(target: "cmdr_lib::network::os_mount::platform::imp", "Credential Manager didn't keep the sign-in for server={:?}: source=os, backend=credman, error_kind=write, code={code}",
            LogPrivate::host(server)
        );
    }
}

/// Forgets Windows' saved sign-in for `server`, so a forgotten password doesn't sign the next
/// mount in silently. It's the one Explorer uses too: one saved sign-in per server.
pub(crate) fn forget_os_sign_in(server: &str) {
    if cfg!(any(test, feature = "testing")) {
        return;
    }
    let Some(target) = wnet_rules::credential_target(server) else {
        return;
    };
    if let Err(code) = credential_manager::forget(&target) {
        log::warn!(target: "cmdr_lib::network::os_mount::platform::imp", "Credential Manager didn't forget the sign-in for server={:?}: source=os, backend=credman, error_kind=delete, code={code}",
            LogPrivate::host(server)
        );
    }
}

/// The account Windows saved a sign-in under for `server`, from Credential Manager: no prompt,
/// ❌ never the password, which only Windows' own sign-in can read.
pub(crate) fn os_saved_account(server: &str) -> Option<String> {
    credential_manager::saved_account(&wnet_rules::credential_target(server)?)
}

/// No NetFS sign-in helper.
pub(crate) const CAN_WEDGE: bool = false;

/// Windows' own SMB client, and no Local Network permission: only a firewall refuses a route.
pub(crate) const MOUNT_LOG_WORDS: super::MountLogWords = super::MountLogWords {
    mount: "the mapped drive",
    machine: "this PC",
    route_blockers: "a firewall rule",
};

/// No NetFS sign-in helper.
pub(crate) fn sign_in_helper_pid() -> Option<u32> {
    None
}

/// No share-list CLI yet.
pub(crate) async fn list_shares_cli_as_guest(
    _hostname: &str,
    _ip_address: Option<&str>,
    _port: u16,
) -> Result<ShareListResult, ShareListError> {
    Err(ShareListError::ProtocolError {
        message: "No share listing fallback available on this platform".to_string(),
    })
}

/// No share-list CLI yet.
pub(crate) async fn list_shares_cli_on_open_session(
    _hostname: &str,
    _ip_address: Option<&str>,
    _port: u16,
) -> Result<ShareListResult, ShareListError> {
    Err(ShareListError::AuthRequired {
        message: "No open-session share listing on this platform".to_string(),
    })
}

/// No share-list CLI yet.
pub(crate) async fn list_shares_cli_with_password(
    _hostname: &str,
    _ip_address: Option<&str>,
    _port: u16,
    _username: &str,
    _password: &str,
) -> Option<Result<ShareListResult, ShareListError>> {
    Some(Err(ShareListError::ProtocolError {
        message: "No share listing fallback available on this platform".to_string(),
    }))
}
