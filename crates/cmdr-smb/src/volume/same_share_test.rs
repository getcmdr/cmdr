//! A share that answers again with another folder behind it, against the in-memory server. What
//! that means for a move is the app's `network/smb_same_share_test.rs`, and what counts as the
//! same is its `network/smb_same_share.rs`; the judge here goes by the numbers alone.

use super::super::test_support::*;
use super::super::testing::memory_server::MemorySmbServer;
use super::super::{SmbConnectionParams, SmbVolume, connect_smb_volume};
use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::ConnectionState as Seen;
use cmdr_fs::volume::host::same_place::{PlaceLook, SamePlace};

const WAIT: Duration = Duration::from_secs(10);
const DOCS: &str = "docs";

struct ByNumbers;

impl SamePlace for ByNumbers {
    fn is_the_same(&self, was: &PlaceLook, now: &PlaceLook) -> bool {
        was.entries
            .iter()
            .any(|(name, number)| now.entries.get(name) == Some(number))
    }
}

fn at(path: &str) -> AppPathBuf {
    AppPathBuf::parse(&format!("/Volumes/docs/{path}"), PathFlavor::Posix).expect("a test path")
}

async fn docs_with(folders: &[&str]) -> (MemorySmbServer, SmbVolume) {
    let server = MemorySmbServer::start(&[DOCS]).await;
    for folder in folders {
        server.put_folder(DOCS, folder);
    }
    let share = connect_smb_volume(
        DOCS,
        MountAnchor::at_share_root("/Volumes/docs"),
        &cmdr_fs::testing::test_volume_id(&format!("same-share-{}", server.port())),
        SmbConnectionParams::new("127.0.0.1", DOCS, server.port(), None, None),
        VolumeHost::builder().same_place(Arc::new(ByNumbers)).build(),
    )
    .await
    .expect("a guest gets in");
    knows(&share, folders).await;
    (server, share)
}

/// Waits until the last look found exactly `names`.
async fn knows(share: &SmbVolume, names: &[&str]) {
    wait_until_async(WAIT, "a look at the share", || {
        share.inner.known_names_for_test().is_some_and(|mut known| {
            known.sort();
            known == names
        })
    })
    .await;
}

/// Every connection ended with a restart, so the next call finds out: it comes back in place, or
/// the share is lost.
async fn finds_out(share: &SmbVolume) {
    let _ = share.get_metadata(&at("anything")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_share_comes_back_only_as_itself_and_is_tried_again() {
    let (server, share) = docs_with(&["reports"]).await;
    let _held = share.hold_same_place().expect("a share tells");
    let real = server.restart_serving(DOCS, server.empty_disk()).await;
    finds_out(&share).await;
    for _ in 0..2 {
        let back = share.attempt_reconnect().await;
        assert!(matches!(back, Err(VolumeError::DeviceDisconnected(_))), "{back:?}");
        assert_eq!(share.connection_state(), Some(Seen::Disconnected));
    }
    server.restart_serving(DOCS, real).await;
    share.attempt_reconnect().await.expect("its disks are up");
    assert_eq!(share.connection_state(), Some(Seen::Direct));
}

/// The person's pane shows whatever is there, and an operation started then starts on that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_nobody_holds_comes_back_as_whatever_it_is() {
    let (server, share) = docs_with(&["reports"]).await;
    drop(share.hold_same_place());
    let looks = server.top_listings();
    server.restart_serving(DOCS, server.empty_disk()).await;
    finds_out(&share).await;
    share.attempt_reconnect().await.expect("nobody asked");
    knows(&share, &[]).await;
    assert_eq!(server.top_listings(), looks + 1, "one look, for the next operation");
}

/// The connection drops with nobody waiting on it, so the next write is what finds out. A small
/// file goes straight to its final name, over the transfer session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_transfer_session_opens_onto_another_share() {
    let (server, share) = docs_with(&["reports"]).await;
    let _held = share.hold_same_place();
    let real = server.restart_serving(DOCS, server.empty_disk()).await;
    assert!(
        share.transfer_lease().await.is_err(),
        "the main session doesn't come back either"
    );
    assert!(share.create_file(&at("a.txt"), b"a").await.is_err());
    let wrong = server.restart_serving(DOCS, real).await;
    assert_eq!(wrong.paths(), Vec::<String>::new());
    share.attempt_reconnect().await.expect("its disks are up");
    share.transfer_lease().await.expect("and transfers go on");
}

/// An empty share proves nothing by itself, so what the operation puts there has to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_share_is_told_by_what_the_operation_put_there() {
    let (server, share) = docs_with(&[]).await;
    let _held = share.hold_same_place();
    share.create_file(&at("a.txt"), b"a").await.expect("creates");
    knows(&share, &["a.txt"]).await;
    server.restart().await;
    finds_out(&share).await;
    share.attempt_reconnect().await.expect("it's the same share");
}

/// Everything known by name gets a new number, as an Overwrite gives it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_operation_replaces_never_makes_it_another_share() {
    let (server, share) = docs_with(&["a.txt", "b.txt"]).await;
    let _held = share.hold_same_place();
    for name in ["a.txt", "b.txt"] {
        share.create_file(&at("new"), b"new").await.expect("creates");
        share.delete(&at(name)).await.expect("deletes");
        share
            .rename(&at("new"), &at(name), true)
            .await
            .expect("takes its place");
    }
    knows(&share, &["a.txt", "b.txt"]).await;
    server.restart().await;
    finds_out(&share).await;
    share.attempt_reconnect().await.expect("it's the same share");
}
