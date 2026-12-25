//! What an eject asks the OS: the tool that unmounts, whether a volume is ejectable, and how an
//! SMB disconnect takes a share down. A platform seam (`docs/guides/platform-seams.md`); the
//! rest of `eject/` (the kinds, the index stop, the retries, the holders) is every OS's.

use std::future::Future;

use super::ServerDisconnect;
use super::unmount_tool::{ToolOutcome, UnmountVerb};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

#[cfg(unix)]
mod unix;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(UnmountVerb) -> &'static str = tool_command;
    let _: fn(UnmountVerb, &str) -> ToolOutcome = run_tool_blocking;
    let _: fn(&str) -> bool = is_ejectable;
    let _: fn(&str) -> bool = is_network_mount;
    let _: fn(&str) -> Option<bool> = is_mounted;
    let _: fn(&str) -> bool = only_root_may_unmount;
    let _: fn(Option<&str>) -> bool = disconnect_unmounts;
    let _: fn(&str, &str) -> Option<ToolOutcome> = settled_before_the_tool;
    // An `async fn` doesn't coerce to a fn pointer, so this pins its arguments and the output its
    // future resolves to.
    let _: fn() = || {
        fn resolves_to<T, F: Future<Output = T>>(_: F) {}
        resolves_to::<ServerDisconnect, _>(unmount_host_shares(Vec::new()));
    };
}

/// The command `verb` runs, as a log line names it.
pub(super) use imp::tool_command;

/// Runs the unmount tool against `mount_path` and reports how it ended. Blocking, and unbounded:
/// `unmount_tool::run` puts it on the blocking pool under its timeout.
pub(super) use imp::run_tool_blocking;

#[cfg(windows)]
pub(super) use imp::share_root_to_unmount;
/// The mount an eject of the SMB share `volume_id` takes away, from its `active` root and the root
/// the control pressed showed (`shown_root`). macOS and Linux: the active root. Windows: the
/// drive letter the person saw, since one share can be on two.
#[cfg(unix)]
pub(super) use unix::share_root_to_unmount;

#[cfg(windows)]
pub(super) use imp::settled_before_the_tool;
/// What to answer instead of running the tool, asked right before it, when the mount at
/// `mount_path` isn't `volume_id`'s any more: Windows' letter can be mapped to another share
/// between the click and the call. `None` everywhere else, so the tool runs. Blocking.
#[cfg(unix)]
pub(super) use unix::settled_before_the_tool;

/// Whether something is still mounted at `mount_path`, read without touching the mount itself.
/// `None` when that couldn't be read, ❌ never "gone".
pub(super) use imp::is_mounted;

/// Whether a tool that turned the unmount of `mount_path` down could never have done it for the
/// account Cmdr runs under (a Linux CIFS mount), so there's no open file to look for. macOS and
/// Windows ask for rights themselves, or answer typed. Reads no mount.
pub(super) use imp::only_root_may_unmount;

/// Whether the volume at `mount_path` is a removable or ejectable one (a USB drive, an SD card, a
/// disk image), so an eject runs the tool's `Eject` verb. Blocking, and can hang on a dead
/// backing store: the caller bounds it (`deadlines::EJECTABILITY_CHECK_DEADLINE`).
pub(super) use imp::is_ejectable;

/// Whether the volume at `mount_path` sits on a network filesystem mount (macOS: `smbfs`, NFS,
/// AFP, WebDAV; Linux: a GVFS share), which the file manager ejects by unmounting it. macOS reports
/// every such mount as not ejectable, so without this a share macOS mounted read "This drive isn't
/// removable". Non-blocking: the mount table or the path alone.
pub(super) use imp::is_network_mount;

/// The teardown of a volume [`is_ejectable`] said yes to, where no per-disk flight runs: Linux's
/// tool against the volume alone, Windows' drive flight. macOS runs its per-disk flight instead
/// (`disk_flight`).
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(super) use imp::eject_ejectable;

/// Unmounts every SMB share the OS has mounted from `targets`, answering what went and, on Linux,
/// what stayed and why.
#[cfg(target_os = "linux")]
pub(crate) use imp::unmount_host_shares;

/// Unmounts every SMB share the OS has mounted from `targets`, answering what went. Under 15 s in
/// all, because `diskutil unmount` may wait for the OS to release a mount.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) async fn unmount_host_shares(targets: Vec<crate::network::server_identity::SmbServer>) -> ServerDisconnect {
    use crate::network::os_mount::platform::unmount_smb_shares_from_host;

    let limit = std::time::Duration::from_secs(15);
    let unmounted =
        cmdr_fs::deadline::blocking_with_timeout(limit, vec![], move || unmount_smb_shares_from_host(&targets)).await;
    ServerDisconnect {
        unmounted,
        kept: Vec::new(),
    }
}

/// Windows' eject of a drive, the sequence every route shares: pure over its `DriveSide`, so its
/// tests run on every OS (`volume_lifecycle/DETAILS.md` § "Windows: the drive flight").
#[cfg(any(target_os = "windows", test))]
mod drive_flight;

/// A VHD or VHDX that an unelevated Cmdr can't detach, ejected through File Explorer's Eject.
#[cfg(target_os = "windows")]
mod windows_shell_eject;

/// Whether "Disconnect" on the SMB volume mounted at `mount_path` unmounts the OS mount under it
/// (the unmount's own event then removes the volume), or only drops the direct session, leaving
/// any OS mount to whoever made it.
pub(super) use imp::disconnect_unmounts;

/// What Linux's holder scan reads (`holders/platform/linux.rs`), here because a GVFS share's unmount
/// asks for its holders first: the mount's device, the processes holding it (`None`: couldn't
/// tell), and what to call one.
#[cfg(target_os = "linux")]
pub(super) use imp::{holder, mount_device, pids_holding};
