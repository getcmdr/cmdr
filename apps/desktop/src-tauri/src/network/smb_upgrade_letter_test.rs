//! A share Windows maps to a letter again while its session lives on (#1905): the upgrade has
//! nothing to dial, and the share still has to move to the letter.

use super::register_smb_volume;
use crate::file_system::volume::manager::get_volume_manager;
use crate::file_system::volume::manager::test_support::RetiringVolume;
use crate::file_system::volume::smb_volume_id;
use crate::network::os_mount_notice::FallbackNotice;

/// ⏏ took the letter away and the session lived on at the UNC root. The pane lists on the new
/// letter the moment the mount answers, before the drive watcher hears of it.
#[tokio::test]
async fn a_live_share_mapped_again_moves_to_its_letter_before_the_pane_lists_it() {
    let (server, share) = ("198.51.100.19", "remapped");
    let volume_id = smb_volume_id(server, 445, share);
    let manager = get_volume_manager();
    let unc = format!("//{server}/{share}/");
    let (live, retired) = RetiringVolume::at(&unc);
    manager.register(&volume_id, live);

    register_smb_volume(server, share, "Q:/", None, None, 445, FallbackNotice::Announce).await;

    let served = manager.get(&volume_id).expect("still registered");
    assert_eq!(served.root().wire(), "Q:/");
    assert!(!retired(), "the live session moved with it");
    manager.unregister(&volume_id);
}
