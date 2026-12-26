//! Who hears of a moved share, and in what order. Which favorites follow is the app's to test
//! (`server_move_smb_test.rs` there).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::volume::VolumeId;

use super::*;
use crate::network::live_volumes::{EditedRoot, VolumeNews};
use crate::network::testing::OwnNetwork;

/// Whether the favorites have followed. One test alone writes it.
static FAVORITES_FOLLOWED: AtomicBool = AtomicBool::new(false);

/// Panes that remember whether the favorites had followed when they heard.
#[derive(Default)]
struct Panes {
    heard_after_the_favorites: AtomicBool,
}

impl VolumeNews for Panes {
    fn volumes_changed(&self) {}
    fn volume_gone(&self, _volume_id: &str, _volume_path: &str) {}
    fn root_edited(&self, _edited: EditedRoot) {}
    fn share_moved(&self, _moved: MovedShare) {
        self.heard_after_the_favorites
            .store(FAVORITES_FOLLOWED.load(Ordering::SeqCst), Ordering::SeqCst);
    }
    fn backend_replaced(&self, _volume_id: &VolumeId) {}
}

/// ❗ A pane that followed first would show the share under an id no favorite has yet.
#[tokio::test]
async fn the_favorites_follow_before_the_panes_hear() {
    let own = OwnNetwork::new();
    let panes = Arc::new(Panes::default());
    let live = LiveVolumes {
        registry: own.live.registry,
        news: Arc::clone(&panes) as Arc<dyn VolumeNews>,
    };
    complete(
        CompletedMove {
            old_volume_id: "smb-old".to_string(),
            old_mount_path: Some("/Volumes/docs".to_string()),
            new_volume_id: "smb-new".to_string(),
            new_mount_path: "/Volumes/docs-1".to_string(),
            share_name: "docs".to_string(),
            server_name: "198.18.0.21".to_string(),
        },
        &live,
        |old_id, volume| {
            assert_eq!((old_id, volume.id.as_str()), ("smb-old", "smb-new"));
            assert_eq!(volume.root, "/Volumes/docs-1");
            FAVORITES_FOLLOWED.store(true, Ordering::SeqCst);
        },
    )
    .await;
    assert!(panes.heard_after_the_favorites.load(Ordering::SeqCst));
}
