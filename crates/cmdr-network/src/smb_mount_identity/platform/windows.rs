//! Windows: the drive table's row for a letter mapped to a whole share (no call on the share: the
//! redirector's own table), keyed by the id the table gives it, so the direct session lands on the
//! drive's own volume. A drive mapped to a folder below a share is a volume of its own
//! (`crates/cmdr-volumes/src/discovery/DETAILS.md` § "Windows: a volume per drive"), which no upgrade takes over: `None`.

use super::MountIdentity;

pub(crate) fn identity_from_statfs(mount_path: &str) -> Option<MountIdentity> {
    let (root, fs_type, source) = cmdr_volumes::discovery::get_mount_point(mount_path)?;
    let whole_share = source
        .strip_prefix("//")
        .is_some_and(|rest| rest.trim_end_matches('/').split('/').count() == 2);
    (cmdr_volumes::discovery::is_smb_fs_type(Some(&fs_type)) && whole_share).then(|| MountIdentity {
        volume_id: cmdr_volumes::discovery::volume_id_for_mount(&root),
        share_root: String::new(),
    })
}
