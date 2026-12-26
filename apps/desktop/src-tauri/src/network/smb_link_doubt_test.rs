//! Which shares are dialed for their links, and what stands in the way. The dial itself needs a
//! server: `smb_upgrade_test.rs` and the Docker suites.

use super::*;
use crate::network::from_app::FromApp;
use crate::network::testing::OwnNetwork;
use crate::test_support::TestDir;
use cmdr_local::LocalVolume;
use cmdr_smb::volume::testing::memory_server::{HeldRequest, HoldAt, MemorySmbServer};
use std::sync::Arc;

const LIMIT: Duration = Duration::from_secs(3);

/// A mounted share registered in the test's own registry.
struct Mounted(String);

impl Mounted {
    fn at(own: &FromApp, label: &str, root: &std::path::Path) -> Self {
        let id = format!("test-link-doubt-{label}");
        own.live.registry.register(
            &cmdr_fs::testing::test_volume_id(&id),
            Arc::new(LocalVolume::local_folder(label, root, own.host.clone())),
        );
        Self(id)
    }

    async fn asked(&self, own: &FromApp, info: Option<SmbMountInfo>) -> Result<(), LinkDoubt> {
        connect_to_see_links_within(own, &self.0, LIMIT, move |_| info).await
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
    let own = OwnNetwork::new();
    let dir = TestDir::new("link_doubt_off");
    let volume = Mounted::at(&own, "off", &dir);
    let info = share("off", None);
    crate::network::known_shares::set_direct_connection_enabled(&info.server, &info.share, false);

    assert_eq!(
        volume.asked(&own, Some(info.clone())).await,
        Err(LinkDoubt::SwitchedOffForShare)
    );
    assert!(
        !crate::network::known_shares::direct_connection_enabled(&[&info.server], &info.share),
        "asking never turns the switch back on"
    );
}

#[tokio::test]
async fn a_dial_checks_the_switch_again_right_before_it() {
    let own = OwnNetwork::new();
    let info = share("off-late", None);
    crate::network::known_shares::set_direct_connection_enabled(&info.server, &info.share, false);
    let volume_id = cmdr_fs::volume::smb_volume_id(&info.server, info.port, &info.share);

    let dialed = try_smb_upgrade(&own, &info, AskedBy::Cmdr, "/Volumes/off-late", None, None, &volume_id).await;

    assert!(matches!(dialed, Err(UpgradeError::SwitchedOff)));
}

/// Mounted with an account Cmdr has no password for: never as a guest, which may see less.
#[tokio::test]
async fn a_share_mounted_with_an_unknown_password_needs_a_sign_in() {
    let own = OwnNetwork::new();
    let dir = TestDir::new("link_doubt_account");
    let volume = Mounted::at(&own, "account", &dir);
    let answer = volume.asked(&own, Some(share("account", Some("test_user_1")))).await;
    assert_eq!(answer, Err(LinkDoubt::SignInNeeded));
}

#[tokio::test]
async fn a_mount_that_is_gone_or_silent_answers_nothing() {
    let own = OwnNetwork::new();
    let dir = TestDir::new("link_doubt_gone");
    let volume = Mounted::at(&own, "gone", &dir);
    assert_eq!(volume.asked(&own, None).await, Err(LinkDoubt::NotReachable));
    assert_eq!(
        connect_to_see_links(&own, "test-link-doubt-nobody").await,
        Err(LinkDoubt::NotReachable)
    );
}

/// The switch goes off while the dial is out: the session that comes back is closed, the share
/// stays on its mount, and the answer names the switch, ❌ never "not reachable", which a person
/// can go on from.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_switch_flipped_during_the_dial_keeps_the_share_on_its_mount_and_is_the_answer() {
    let own = OwnNetwork::new();
    for (expected, flip) in [
        (LinkDoubt::SwitchedOffForAll, FLIP_ALL),
        (LinkDoubt::SwitchedOffForShare, FLIP_ONE),
    ] {
        let server = MemorySmbServer::start(&["docs"]).await;
        let info = SmbMountInfo {
            server: "127.0.0.1".to_string(),
            port: server.port(),
            ..share("docs", None)
        };
        let dir = TestDir::new("link_doubt_flip");
        let volume = Mounted::at(&own, "flip", &dir);
        let id = volume.0.clone();
        let hold = server.hold(HeldRequest::Open, "", 0, HoldAt::BeforeItHappens);
        let app = FromApp::clone(&own);
        let asked =
            tokio::spawn(async move { connect_to_see_links_within(&app, &id, LIMIT, move |_| Some(info)).await });
        hold.reached().await;
        flip(false);
        hold.release();

        assert_eq!(asked.await.expect("no panic"), Err(expected));
        server.all_connections_closed().await;
        let serving = own.live.registry.get(&volume.0).expect("still registered");
        assert_ne!(serving.backend_kind(), BackendKind::Smb, "still on its mount");
        flip(true);
    }
}

const FLIP_ALL: fn(bool) = crate::network::smb_switches::set_direct_smb_enabled;
const FLIP_ONE: fn(bool) = |on| crate::network::known_shares::set_direct_connection_enabled("127.0.0.1", "docs", on);

/// A share still served by the session its person just switched off isn't connected: the answer is
/// the switch, until the system's mount serves it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_that_was_just_switched_off_is_no_connection() {
    let own = OwnNetwork::new();
    let server = MemorySmbServer::start(&["docs"]).await;
    let id = format!("test-link-doubt-just-off-{}", server.port());
    let volume_id = cmdr_fs::testing::test_volume_id(&id);
    let session = cmdr_smb::volume::connect_smb_volume(
        "docs",
        cmdr_smb::volume::MountAnchor::at_share_root("/Volumes/docs"),
        &volume_id,
        cmdr_smb::volume::SmbConnectionParams::new("127.0.0.1", "docs", server.port(), None, None),
        own.host.clone(),
    )
    .await
    .expect("a guest gets in");
    own.live.registry.register(&volume_id, Arc::new(session));
    assert_eq!(connect_to_see_links(&own, &id).await, Ok(()));

    let direct = own.live.registry.get(&id).expect("registered");
    direct.off_switch().expect("SMB has a switch").switch_off().await;
    assert_eq!(
        connect_to_see_links(&own, &id).await,
        Err(LinkDoubt::SwitchedOffForShare)
    );
    FLIP_ALL(false);
    assert_eq!(connect_to_see_links(&own, &id).await, Err(LinkDoubt::SwitchedOffForAll));
    own.live.registry.unregister(&id);
}

/// A file on a share that can't be connected goes at once from the second one on: nobody asked for
/// a connection there, so nobody waits for one again and again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_that_did_not_come_up_is_not_waited_for_again_soon() {
    let own = OwnNetwork::new();
    // Long for a starved runner; nothing here waits it out.
    const LONG: Duration = Duration::from_secs(60);
    let tries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runtime = own.host.runtime();
    let dial = |id: &str, limit: Duration, answer: Option<Result<(), LinkDoubt>>| {
        let (id, tries, runtime) = (id.to_string(), Arc::clone(&tries), runtime.clone());
        async move {
            let connect = async move {
                tries.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                match answer {
                    Some(answer) => answer,
                    None => std::future::pending().await,
                }
            };
            connect_soon_within(&id, limit, &runtime, connect).await;
        }
    };
    let tried = || tries.swap(0, std::sync::atomic::Ordering::Relaxed);

    for (id, answer) in [
        ("test-soon-sign-in", Some(Err(LinkDoubt::SignInNeeded))),
        ("test-soon-hangs", None),
    ] {
        dial(id, Duration::from_millis(50), answer).await;
        dial(id, LONG, answer).await;
        assert_eq!(tried(), 1, "{id}");
    }
    // A switch is free to ask, and one flipped back counts right away.
    for answer in [Err(LinkDoubt::SwitchedOffForShare), Ok(())] {
        dial("test-soon-off", LONG, Some(answer)).await;
        dial("test-soon-off", LONG, Some(answer)).await;
        assert_eq!(tried(), 2, "{answer:?}");
    }
}

/// Only a share on its system mount is ever dialed for a file: not a disk, not a phone, and not one
/// whose switches say no.
#[tokio::test]
async fn a_file_anywhere_else_waits_for_nothing() {
    let own = OwnNetwork::new();
    for id in [
        "root",
        "sftp://test_user_1@testnas.local",
        "smb://nobody.testnas.local/registered",
    ] {
        connect_soon(&own, id).await;
        assert!(!LATELY_NOT.lock_ignore_poison().contains_key(id), "{id}");
    }
}
