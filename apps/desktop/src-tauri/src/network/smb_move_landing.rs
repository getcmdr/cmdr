//! Where a saved SMB share's move to a new address lands: its first mount there, which says the id
//! favorites, tabs, history, and `lastUsedPaths` re-key to.
//!
//! Everything before that mount (Save, "Eject and save", the passwords) is `server_move_smb.rs`.

use cmdr_fs::log_private::LogPrivate;

use crate::favorites::store::FavoriteVolume;
use crate::file_system::volume::ConnectionState;
use crate::network::known_shares::CompletedMove;
use crate::volume_broadcast::{self, MovedPlace, ServerPlaceMoved};

/// Completes a share's pending move at its first mount at the new address: favorites
/// re-key to the id the mount reported, and the panes follow (`ServerPlaceMoved`).
///
/// ❗ The new id is LIVE (it just mounted), so the event carries its state: a pane
/// following it to a `saved` row would dial a share that's already up. Go to path's
/// recents hold OS paths under the mount, which name no server, so they stay.
pub(crate) async fn complete(moved: CompletedMove) {
    let name = share_label(&moved.share_name, &moved.server_name);
    let volume = FavoriteVolume {
        id: moved.new_volume_id.clone(),
        root: moved.new_mount_path.clone(),
        name: name.clone(),
    };
    let old_id = moved.old_volume_id.clone();
    let followed =
        tokio::task::spawn_blocking(move || crate::favorites::store::follow_share_move(&old_id, &volume)).await;
    if followed.is_err() {
        log::warn!(target: "volume", "following a moved share's favorites broke down");
    }
    let state = crate::file_system::volume::manager::get_volume_manager()
        .get(&moved.new_volume_id)
        .and_then(|volume| volume.connection_state())
        .unwrap_or(ConnectionState::OsMount);
    log::info!(
        target: "volume",
        "{} mounted at its server's new address; {} follows to {}",
        LogPrivate::volume(&moved.share_name),
        moved.old_volume_id,
        moved.new_volume_id
    );
    volume_broadcast::emit_server_place_moved(ServerPlaceMoved {
        old_prefix: moved.old_mount_path.unwrap_or_else(|| moved.new_mount_path.clone()),
        new_prefix: moved.new_mount_path.clone(),
        places: vec![MovedPlace {
            old_volume_id: moved.old_volume_id,
            new_volume_id: moved.new_volume_id,
            new_root: moved.new_mount_path.clone(),
            new_landing: moved.new_mount_path,
            name,
            connection_state: Some(state),
        }],
    });
}

/// What the volume list calls a share: its mount row's spelling, `{share} on {server}`.
pub(crate) fn share_label(share: &str, server: &str) -> String {
    crate::network::smb_share_label::filed(share, server, None, None)
}
