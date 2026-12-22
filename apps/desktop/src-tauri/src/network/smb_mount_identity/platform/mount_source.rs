//! macOS and Linux: the mount's own source names its server, port, share, and anchor.

use super::MountIdentity;

pub(crate) fn identity_from_statfs(mount_path: &str) -> Option<MountIdentity> {
    let info = crate::volumes::get_smb_mount_info(mount_path)?;
    Some(MountIdentity {
        volume_id: crate::file_system::volume::smb_volume_id(&info.server, info.port, &info.share).into_unswept(),
        share_root: info.subpath.unwrap_or_default(),
    })
}
