//! Where each OS records which share a mount is. A platform seam (`docs/guides/platform-seams.md`).

use super::MountIdentity;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;
/// macOS and Linux both name the share in the mount's source (`//user@host/share/sub`).
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod mount_source;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&str) -> Option<MountIdentity> = identity_from_statfs;
}

/// Reads a mount's identity off the mount: `statfs` (macOS), `/proc/mounts` or a GVFS share
/// folder's name (Linux), the drive table (Windows). `None` if the path isn't an SMB mount.
///
/// Used so the mount-time `register_smb_volume` derives the same canonical ID as the OS-event
/// watcher (which only has the mount path to work with). The caller's `server` may be an mDNS
/// service name or display string that the mount would normalize to an IP, so deriving from the
/// mount is what makes the two sites agree. The anchor rides along for the same reason: the
/// caller knows which share it ASKED for, only the mount knows where the OS put it (a DFS
/// referral lands a second mount a directory inside the namespace root).
pub(crate) use imp::identity_from_statfs;
