//! What each OS's own SMB client does for Cmdr: mount a share as a kernel mount, list a host's
//! shares with the OS's command-line tool when smb2 can't, and say whether its sign-in helper
//! can wedge. A platform seam (`docs/guides/platform-seams.md`).

use std::future::Future;

use cmdr_smb::{ShareListError, ShareListResult};

use super::{MountError, MountResult};
use crate::file_system::volume::eject::ServerDisconnect;
use crate::network::server_identity::SmbServer;

#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux/mod.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;

#[cfg(unix)]
mod unix;

/// What `smbutil view` printed, read into shares. The macOS arm runs the command; the tests
/// read its output on every OS.
#[cfg(any(target_os = "macos", test))]
mod smbutil_output;

/// Windows' mapped-drive rules (letters, UNC and Credential Manager names, Win32 answers). The
/// Windows arm calls them; the tests pin them on every OS.
#[cfg(any(target_os = "windows", test))]
mod wnet_rules;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    type ShareList = Result<ShareListResult, ShareListError>;
    type MountAnswer = Result<MountResult, MountError>;

    let _: fn(&str, &str, Option<&str>, Option<&str>, u16) -> MountAnswer = mount_share_sync;
    let _: fn(&[SmbServer]) -> Vec<String> = smb_mounts_from_host;
    let _: fn() -> Option<u32> = sign_in_helper_pid;
    let _: bool = CAN_WEDGE;
    let _: MountLogWords = MOUNT_LOG_WORDS;
    let _: fn(&str, &str, &str) = remember_os_sign_in;
    let _: fn(&str) = forget_os_sign_in;
    // An `async fn` doesn't coerce to a fn pointer, so these pins name each one's arguments and the
    // output its future resolves to.
    let _: fn() = || {
        fn resolves_to<T, F: Future<Output = T>>(_: F) {}
        resolves_to::<ShareList, _>(list_shares_cli_as_guest("", None, 0));
        resolves_to::<ShareList, _>(list_shares_cli_on_open_session("", None, 0));
        resolves_to::<Option<ShareList>, _>(list_shares_cli_with_password("", None, 0, "", ""));
        resolves_to::<ServerDisconnect, _>(unmount_host_shares(Vec::new()));
    };
}

/// Mounts `share` on `server` through the OS, blocking until it answers. Call it through
/// [`super::mount_share`], which bounds it, reads a give-up, and words a "not found".
pub(crate) use imp::mount_share_sync;

/// Unmounts every SMB share the OS has mounted from `targets`, answering what went and, on Linux,
/// what stayed and why.
#[cfg(target_os = "linux")]
pub(crate) use imp::unmount_host_shares;

/// Unmounts every SMB share the OS has mounted from `targets`, answering what went. Under 15 s in
/// all, because `diskutil unmount` may wait for the OS to release a mount.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) async fn unmount_host_shares(targets: Vec<SmbServer>) -> ServerDisconnect {
    let limit = std::time::Duration::from_secs(15);
    let unmounted =
        cmdr_fs::deadline::blocking_with_timeout(limit, vec![], move || imp::unmount_smb_shares_from_host(&targets))
            .await;
    ServerDisconnect {
        unmounted,
        kept: Vec::new(),
    }
}

/// The mount roots of the SMB shares the OS has mounted from `targets`: what
/// [`unmount_host_shares`] would take, read without touching a mount. A Servers row
/// offers Disconnect when there's any.
pub(crate) use imp::smb_mounts_from_host;

/// Takes away the mapped drive whose root is `root`, answering the Win32 code, or `None` for a
/// root no letter maps: a mapped share's eject (`file_system/volume/eject/platform/windows.rs`).
#[cfg(target_os = "windows")]
pub(crate) use imp::unmap_drive;

/// Hands a server-wide SMB sign-in Cmdr was told to remember to the OS's own store, where its
/// mounts and file manager read it: Credential Manager on Windows, shared with Explorer. A
/// no-op where the OS mount takes Cmdr's credentials each time (macOS, Linux).
pub(crate) use imp::remember_os_sign_in;

/// Forgets what [`remember_os_sign_in`] handed over for `server`. A no-op where it's one.
pub(crate) use imp::forget_os_sign_in;

/// The account Windows saved an SMB sign-in under for a server, read with no prompt: Credential
/// Manager. Windows only: macOS's Finder item is `system_saved_password`'s to read, and Linux keeps
/// none.
#[cfg(target_os = "windows")]
pub(crate) use imp::os_saved_account;

/// Whether this OS's mount can wedge in a sign-in helper (macOS's `NetAuthSysAgent`).
pub(crate) use imp::CAN_WEDGE;

/// How a log line names what a share falls back to and where it runs. Logs are English (no
/// catalog), but they land in error reports, so each OS's line names its own mount and machine.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MountLogWords {
    /// What a share stays on when the direct connection doesn't get in.
    pub(crate) mount: &'static str,
    /// This machine, as "reachable from …".
    pub(crate) machine: &'static str,
    /// What on this machine can refuse Cmdr's own route to a server the mount reaches.
    pub(crate) route_blockers: &'static str,
}

/// This OS's words for the SMB fallback log (`smb_connect_failure::log_direct_connect_failure`).
pub(crate) use imp::MOUNT_LOG_WORDS;

/// The sign-in helper's pid right now, or `None` when it isn't running or this OS has none.
pub(crate) use imp::sign_in_helper_pid;

/// The host's shares as a guest, from the OS's own command-line client.
pub(crate) use imp::list_shares_cli_as_guest;

/// The host's shares through a session the OS already has open to it (a share Finder mounted),
/// from its own command-line client. ❗ No password of anyone's goes out: with no open session
/// it answers `AuthRequired`, so it lists only while something else is signed in.
pub(crate) use imp::list_shares_cli_on_open_session;

/// The host's shares under an explicit username and password, from the OS's own command-line
/// client, or `None` when that client can't take a password without putting it in argv.
pub(crate) use imp::list_shares_cli_with_password;
