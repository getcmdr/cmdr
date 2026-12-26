//! Where a saved SMB share's move to a new address lands: its first mount there, which says the id
//! favorites, tabs, history, and `lastUsedPaths` re-key to.
//!
//! Everything before that mount (Save, "Eject and save", the passwords) is `server_move_smb.rs`.

use cmdr_fs::log_private::LogPrivate;

use crate::network::from_app::FavoritesFollow;
use crate::network::known_shares::CompletedMove;
use crate::network::live_volumes::{LiveVolumes, MovedShare};
use cmdr_fs::volume::{ConnectionState, FavoriteVolume};

/// Completes a share's pending move at its first mount at the new address: favorites
/// re-key to the id the mount reported, and the panes follow (`ServerPlaceMoved`).
///
/// ❗ The new id is LIVE (it just mounted), so the event carries its state: a pane
/// following it to a `saved` row would dial a share that's already up. Go to path's
/// recents hold OS paths under the mount, which name no server, so they stay.
pub(crate) async fn complete(moved: CompletedMove, live: &LiveVolumes, favorites_follow: FavoritesFollow) {
    let name = share_label(&moved.share_name, &moved.server_name);
    let volume = FavoriteVolume {
        id: moved.new_volume_id.clone(),
        root: moved.new_mount_path.clone(),
        name: name.clone(),
    };
    let old_id = moved.old_volume_id.clone();
    // Waited for: a pane that followed first would show an id no favorite has yet.
    let followed = tokio::task::spawn_blocking(move || favorites_follow(&old_id, &volume)).await;
    if followed.is_err() {
        log::warn!(target: "volume", "following a moved share's favorites broke down");
    }
    let state = live
        .registry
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
    live.news.share_moved(MovedShare {
        old_prefix: moved.old_mount_path.unwrap_or_else(|| moved.new_mount_path.clone()),
        old_volume_id: moved.old_volume_id,
        new_volume_id: moved.new_volume_id,
        new_mount_path: moved.new_mount_path,
        name,
        connection_state: state,
    });
}

/// What the volume list calls a share: its mount row's spelling, `{share} on {server}`.
pub(crate) fn share_label(share: &str, server: &str) -> String {
    crate::network::smb_share_label::filed(share, server, None, None)
}

#[cfg(test)]
#[path = "smb_move_landing_test.rs"]
mod tests;
