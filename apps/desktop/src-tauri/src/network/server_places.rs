//! What holds for a saved server's place whatever its protocol: the one way its session goes.

use crate::network::{nfs_volume_wiring, s3_volume_wiring, sftp_volume_wiring, smb_in_app_only, webdav_volume_wiring};

/// The body of `commands::servers::disconnect_place`, so the eject path and this
/// module can drop a place's session without going through IPC.
///
/// ❗ The ONE way a place's session is dropped. Calling either wiring's
/// `disconnect` directly skips the `VolumeUnmounted` event, which is what sends a
/// pane standing on the place home.
pub(crate) async fn disconnect_place_inner(volume_id: &str) -> bool {
    let root = crate::server_volumes::place_root(volume_id);
    let dropped = sftp_volume_wiring::disconnect(volume_id).await
        || webdav_volume_wiring::disconnect(volume_id).await
        || s3_volume_wiring::disconnect(volume_id).await
        || nfs_volume_wiring::disconnect(volume_id).await
        // An in-app-only SMB share: no system mount to unmount, so its
        // session drop is the disconnect (the wiring answers false for every
        // SMB volume served beside a mount).
        || smb_in_app_only::disconnect_volume(volume_id).await;
    if dropped {
        crate::volume_broadcast::emit_volume_gone(volume_id, root.as_deref().unwrap_or_default());
    }
    dropped
}
