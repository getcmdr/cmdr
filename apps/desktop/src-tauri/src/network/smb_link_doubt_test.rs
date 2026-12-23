//! Which shares are dialed for their links, and what stands in the way. The dial itself needs a
//! server: `smb_upgrade_test.rs` and the Docker suites.

use super::*;
use crate::test_support::TestDir;
use cmdr_local::LocalVolume;
use std::sync::Arc;

const LIMIT: Duration = Duration::from_secs(3);

/// A mounted share registered for the length of one test, under an id no other test uses.
struct Mounted(String);

impl Mounted {
    fn at(label: &str, root: &std::path::Path) -> Self {
        let id = format!("test-link-doubt-{label}");
        get_volume_manager().register(
            &cmdr_fs::testing::test_volume_id(&id),
            Arc::new(LocalVolume::local_folder(label, root, crate::volume_host::host())),
        );
        Self(id)
    }

    async fn asked(&self, info: Option<SmbMountInfo>) -> Result<(), LinkDoubt> {
        connect_to_see_links_within(&self.0, LIMIT, move |_| info).await
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        get_volume_manager().unregister(&self.0);
    }
}

/// TEST-NET-2 (RFC 5737): never routed, so a dial that shouldn't happen can't quietly work.
fn share(name: &str, account: Option<&str>) -> SmbMountInfo {
    SmbMountInfo {
        server: "198.51.100.53".to_string(),
        share: name.to_string(),
        subpath: None,
        username: account.map(str::to_string),
        port: 445,
    }
}

#[tokio::test]
async fn a_share_switched_off_is_never_dialed_and_stays_off() {
    let dir = TestDir::new("link_doubt_off");
    let volume = Mounted::at("off", &dir);
    let info = share("off", None);
    crate::network::known_shares::set_direct_connection_enabled(&info.server, &info.share, false);

    assert_eq!(
        volume.asked(Some(info.clone())).await,
        Err(LinkDoubt::SwitchedOffForShare)
    );
    assert!(
        !crate::network::known_shares::direct_connection_enabled(&[&info.server], &info.share),
        "asking never turns the switch back on"
    );
}

#[tokio::test]
async fn a_dial_checks_the_switch_again_right_before_it() {
    let info = share("off-late", None);
    crate::network::known_shares::set_direct_connection_enabled(&info.server, &info.share, false);
    let volume_id = cmdr_fs::volume::smb_volume_id(&info.server, info.port, &info.share);

    let dialed = try_smb_upgrade(&info, AskedBy::Cmdr, "/Volumes/off-late", None, None, &volume_id).await;

    assert!(matches!(dialed, Err(UpgradeError::SwitchedOff)));
}

/// Mounted with an account Cmdr has no password for: never as a guest, which may see less.
#[tokio::test]
async fn a_share_mounted_with_an_unknown_password_needs_a_sign_in() {
    let dir = TestDir::new("link_doubt_account");
    let volume = Mounted::at("account", &dir);
    let answer = volume.asked(Some(share("account", Some("test_user_1")))).await;
    assert_eq!(answer, Err(LinkDoubt::SignInNeeded));
}

#[tokio::test]
async fn a_mount_that_is_gone_or_silent_answers_nothing() {
    let dir = TestDir::new("link_doubt_gone");
    let volume = Mounted::at("gone", &dir);
    assert_eq!(volume.asked(None).await, Err(LinkDoubt::NotReachable));
    assert_eq!(
        connect_to_see_links("test-link-doubt-nobody").await,
        Err(LinkDoubt::NotReachable)
    );
}

/// A session the switch just closed still serves the share until the mount takes over: ❌ no
/// answer to rely on, and no server that's merely away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_switched_off_a_moment_ago_counts_as_switched_off() {
    let server = cmdr_smb::volume::testing::memory_server::MemorySmbServer::start(&["closed"]).await;
    let id = format!("test-link-doubt-closed-{}", server.port());
    let volume_id = cmdr_fs::testing::test_volume_id(&id);
    let session = cmdr_smb::volume::connect_smb_volume(
        "closed",
        cmdr_smb::volume::MountAnchor::at_share_root("/Volumes/closed"),
        &volume_id,
        cmdr_smb::volume::SmbConnectionParams::new("127.0.0.1", "closed", server.port(), None, None),
        crate::volume_host::host(),
    )
    .await
    .expect("a guest gets in");
    let switch = cmdr_fs::volume::Volume::off_switch(&session).expect("SMB has a switch");
    get_volume_manager().register(&volume_id, Arc::new(session));
    let volume = Mounted(id);
    let info = share("closed", None);
    crate::network::known_shares::set_direct_connection_enabled(&info.server, &info.share, false);
    assert_eq!(volume.asked(Some(info.clone())).await, Ok(()), "still open");

    switch.switch_off().await;

    assert_eq!(volume.asked(Some(info)).await, Err(LinkDoubt::SwitchedOffForShare));
}
