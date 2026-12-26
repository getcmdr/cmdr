//! The model every OS publishes: one `LocationInfo` per switcher row (`cmdr_fs::volume`'s, so
//! favorites and the listing share it without this module), the SMB facts a mount source carries,
//! and the network mount a path lies on. A leaf: it names nothing above it, so the listing, the
//! broadcast, and every arm can all depend on it.

pub use cmdr_fs::volume::{LocationCategory, LocationInfo};

/// Default volume ID for the root filesystem.
pub const DEFAULT_VOLUME_ID: &str = "root";

/// An SMB share folds case: Windows servers do, and so does Samba's default for the clients
/// Cmdr is. A mounted share's GVFS row, a saved share, and the `smb://` network row answer it.
pub(crate) const SMB_SHARE_CASE_SENSITIVE: bool = false;

/// A phone's storage (MTP, ADB) folds case: FAT and exFAT cards do, and so does Android's shared
/// storage.
pub(crate) const DEVICE_STORAGE_CASE_SENSITIVE: bool = false;

/// A server place (SFTP, WebDAV, S3, NFS) compares names exactly, as a POSIX server, a URL path,
/// and an object key all do. A Windows server behind SFTP would fold, but nothing tells us which.
pub(crate) const SERVER_PLACE_CASE_SENSITIVE: bool = true;

/// The volume-shaped name for the same struct: discovery calls every entry a
/// location, and everything downstream of it calls the ones backed by a mount a
/// volume.
pub use LocationInfo as VolumeInfo;

/// What to call a mounted SMB share in the volume list ("private on Home NAS"). Handed in, because
/// the names a person gave their servers belong to `network`, which sits above this module:
/// `network::smb_share_label::mounted`, through [`RowSources`](super::RowSources).
pub(crate) type SmbShareLabel = fn(&SmbMountInfo) -> String;

/// Information about an SMB mount, from its mount source (`statfs` on macOS, `/proc/mounts` on
/// Linux) or a GVFS share's folder name.
#[derive(Debug, Clone)]
pub struct SmbMountInfo {
    /// Server hostname or IP (for example, "192.168.50.10").
    pub server: String,
    /// Share name, ONE path segment (for example, "testshare"). This is what goes to
    /// TreeConnect, so it can never carry a separator.
    pub share: String,
    /// Where inside the share this mount is anchored, `/`-separated and without
    /// leading or trailing separators (for example, "example.com"). `None` for the
    /// ordinary mount, which sits at the share root.
    ///
    /// macOS follows a DFS referral by making a SECOND mount underneath the
    /// namespace root (`/Volumes/SYSVOL/example.com` beside `/Volumes/SYSVOL`),
    /// and a subdirectory mount looks the same; on Linux, `mount -t cifs
    /// //server/share/sub` records the whole path in the device field. Both are
    /// the same SHARE, so both derive the same volume ID and ride one session; the
    /// anchor is what a path on this mount has to be joined onto before it goes on
    /// the wire, and it reaches the backend as `SmbVolume`'s `share_root`.
    pub subpath: Option<String>,
    /// Username if present in the mount source (for example, "test_user_3").
    pub username: Option<String>,
    /// Port from the mount source (for example, 10480). Defaults to 445.
    pub port: u16,
}

/// The network mount a path lexically lies on, read from the kernel's cached mount table
/// (`getfsstat(MNT_NOWAIT)` on macOS, `/proc/mounts` on Linux): ❌ never a `statfs` on the path,
/// which on a slow share waits on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NetworkMount {
    /// Where it's mounted, for example `/Volumes/testshare`.
    pub mount_point: String,
    /// What the switcher calls it, from the table alone (an SMB share reads "share on server").
    pub name: String,
}
