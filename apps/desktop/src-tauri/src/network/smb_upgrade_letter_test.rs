//! A share Windows maps to a letter again while its session lives on (#1905): the upgrade has
//! nothing to dial, and the share still has to move to the letter.

use super::{MountToUpgrade, register_smb_volume, resolve_and_register_smb_volume};
use crate::ignore_poison::IgnorePoison;
use crate::network::os_mount_notice::FallbackNotice;
use crate::network::smb_server_address::CredentialLookup;
use crate::network::testing::OwnNetwork;
use crate::volume_registry::test_support::RetiringVolume;
use crate::volumes::SmbMountInfo;
use cmdr_fs::volume::smb_volume_id;
use std::sync::Mutex;

/// ⏏ took the letter away and the session lived on at the UNC root. The pane lists on the new
/// letter the moment the mount answers, before the drive watcher hears of it.
#[tokio::test]
async fn a_live_share_mapped_again_moves_to_its_letter_before_the_pane_lists_it() {
    let own = OwnNetwork::new();
    let (server, share) = ("198.51.100.19", "remapped");
    let volume_id = smb_volume_id(server, 445, share);
    let manager = own.live.registry;
    let unc = format!("//{server}/{share}/");
    let (live, retired) = RetiringVolume::at(&unc);
    manager.register(&volume_id, live);

    register_smb_volume(
        &own,
        MountToUpgrade {
            server,
            share,
            mount_path: "Q:/",
            port: 445,
            username: None,
            password: None,
        },
        FallbackNotice::Announce,
    )
    .await;

    let served = manager.get(&volume_id).expect("still registered");
    assert_eq!(served.root().wire(), "Q:/");
    assert!(!retired(), "the live session moved with it");
    manager.unregister(&volume_id);
}

/// #2559: a share can unmount while its connection is being made, and on Linux nothing else takes
/// the late session down again. So every automatic attempt ends by handing its mount path on, one
/// that had nothing to dial included.
#[tokio::test]
async fn an_automatic_attempt_ends_by_handing_on_its_mount_path() {
    let own = OwnNetwork::new();
    static HANDED_ON: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mount = SmbMountInfo {
        server: "198.51.100.20".to_string(),
        share: "let-go".to_string(),
        username: None,
        port: 445,
        subpath: None,
    };
    let volume_id = smb_volume_id(&mount.server, mount.port, &mount.share);
    let manager = own.live.registry;
    let (live, _) = RetiringVolume::at("//198.51.100.20/let-go/");
    manager.register(&volume_id, live);

    resolve_and_register_smb_volume(
        &own,
        &mount,
        "Q:/",
        FallbackNotice::StayQuiet,
        CredentialLookup::SessionOnly,
        |path| HANDED_ON.lock_ignore_poison().push(path.to_string()),
    )
    .await;

    assert_eq!(*HANDED_ON.lock_ignore_poison(), ["Q:/"]);
    manager.unregister(&volume_id);
}
