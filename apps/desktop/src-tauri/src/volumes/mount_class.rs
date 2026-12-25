//! What kind of mount a path sits on: the class a local volume registered there publishes, and the
//! share's volume id when it's an SMB one.

use std::path::Path;

use cmdr_fs::volume::VolumeId;
use cmdr_local::filesystem_kind::{is_network, probe_mount_for_path};

/// The [`MountClass`](cmdr_fs::volume::MountClass) of the mount at `root`, for a
/// `LocalPosixVolume` being registered on it.
///
/// ❗ Built from the SAME two facts `Index::start_volume`'s routing reads, so the
/// published `can_be_indexed` and the router can't disagree: [`is_network`]
/// (via `mount_facts`) is the local-external walker's test, and
/// [`smb_volume_id_for_path`] is the SMB gate's. Blocking like both (a `statfs`,
/// and for a network mount the SMB lookup), so call it where registration already
/// probes the mount, ❌ never per query.
pub(crate) fn mount_class_at(root: &Path) -> cmdr_fs::volume::MountClass {
    classify_mount(!is_network(&probe_mount_for_path(root)), || {
        smb_volume_id_for_path(&root.to_string_lossy()).is_some()
    })
}

/// The pure half of [`mount_class_at`]. The SMB question is asked only for a
/// mount that isn't a local disk, since it costs a second lookup.
fn classify_mount(is_local_disk: bool, is_smb_share: impl FnOnce() -> bool) -> cmdr_fs::volume::MountClass {
    use cmdr_fs::volume::MountClass;
    if is_local_disk {
        MountClass::LocalDisk
    } else if is_smb_share() {
        MountClass::SmbShare
    } else {
        MountClass::OtherNetwork
    }
}

/// Map an SMB mount path to its index volume id, if the path is on an SMB mount.
///
/// Returns `Some(smb_volume_id(server, port, share))` when `path` resolves to an
/// `smbfs`/`cifs` mount, else `None`. Keyed by `(server, port, share)` (via
/// `smb_volume_id`), the SAME id the `VolumeManager` registers the share under, so
/// a listing under `/Volumes/<share>` resolves to the SMB volume's index, not
/// `root`.
pub(crate) fn smb_volume_id_for_path(path: &str) -> Option<VolumeId> {
    let info = super::get_smb_mount_info(path)?;
    Some(cmdr_fs::volume::smb_volume_id(&info.server, info.port, &info.share))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A local path is not an SMB mount. The negative case is what keeps a
    /// `/Users/...` listing routing to the local index instead of a share's.
    #[test]
    fn a_local_path_has_no_smb_volume_id() {
        assert!(smb_volume_id_for_path("/Users/someone/Documents").is_none());
        assert!(smb_volume_id_for_path("/").is_none());
    }

    /// The class a registered mount publishes is the router's own answer: the
    /// local walker for a local disk, the SMB gate for a share, nothing for the
    /// rest. A local disk never pays for the SMB lookup.
    #[test]
    fn a_mount_is_classed_the_way_the_index_would_route_it() {
        use cmdr_fs::volume::MountClass;
        assert_eq!(
            classify_mount(true, || panic!("a local disk never asks about SMB")),
            MountClass::LocalDisk
        );
        assert_eq!(classify_mount(false, || true), MountClass::SmbShare);
        assert_eq!(classify_mount(false, || false), MountClass::OtherNetwork);
    }
}
