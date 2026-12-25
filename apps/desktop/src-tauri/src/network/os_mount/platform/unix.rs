//! macOS and Linux: the kernel's mount table names the SMB mounts from a server.

use crate::network::server_identity::{SmbServer, smb_share_mounts_from};

/// The kernel mount table's SMB mounts from `targets`. macOS's whole answer; Linux adds the shares GVFS
/// lists (`linux/mod.rs`).
pub(crate) fn smb_mounts_from_host(targets: &[SmbServer]) -> Vec<String> {
    smb_share_mounts_from(targets)
        .into_iter()
        .map(|(mount_point, _share)| mount_point)
        .collect()
}
