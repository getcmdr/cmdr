//! What switching the direct connection off does to a share's sessions, against the
//! in-memory server: they close at once, everything on them ends with the switch as its
//! reason, and nothing dials again. What that means for a copy, a move, and the queue is
//! the app's `network_cells/smb_switched_off_test.rs`.

use super::super::test_support::*;
use super::super::testing::memory_server::{HeldRequest, Hold, HoldAt, MemorySmbServer};
use super::super::{SmbConnectionParams, SmbVolume, connect_smb_volume};
use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{ConnectionState as Seen, StreamLength, WriteMode};

const FILE_BYTES: usize = 3 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(10);

fn at(path: &str) -> AppPathBuf {
    AppPathBuf::parse(&format!("/Volumes/docs/{path}"), PathFlavor::Posix).expect("a test path")
}

async fn docs() -> (MemorySmbServer, Arc<SmbVolume>) {
    let server = MemorySmbServer::start(&["docs"]).await;
    server.put_file("docs", "big.bin", &vec![7; FILE_BYTES]);
    let share = connect_smb_volume(
        "docs",
        MountAnchor::at_share_root("/Volumes/docs"),
        &cmdr_fs::testing::test_volume_id(&format!("switched-off-{}", server.port())),
        SmbConnectionParams::new("127.0.0.1", "docs", server.port(), None, None),
        VolumeHost::detached(),
    )
    .await
    .expect("a guest gets in");
    (server, Arc::new(share))
}

async fn switch_off(share: &SmbVolume) {
    share.off_switch().expect("SMB has a switch").switch_off().await;
}

fn is_switched_off<T>(answer: &Result<T, VolumeError>) -> bool {
    matches!(answer, Err(VolumeError::DirectConnectionOff(share)) if share == "docs")
}

/// Runs `call` until the server holds its request, switches the share off, and answers
/// what the call came back with. The hold is never released: nothing waits for the server.
async fn cut_off_at<T: Send + 'static>(
    share: &Arc<SmbVolume>,
    hold: &Hold,
    call: impl Future<Output = Result<T, VolumeError>> + Send + 'static,
) -> Result<T, VolumeError> {
    let running = tokio::spawn(call);
    hold.reached().await;
    switch_off(share).await;
    running.await.expect("the call doesn't panic")
}

/// Every connection the share holds closes: the main one, the watcher's, the transfer
/// session's, and a scan's pool. And nothing opens another, whoever asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_connection_closes_and_none_comes_back() {
    let (server, share) = docs().await;
    drain(share.open_read_stream(&at("big.bin")).await.expect("opens")).await;
    share.begin_scan_session().await;
    // Main, transfer, and the pool's four; the watcher's arrives on its own time.
    assert!(server.open_connections() >= 6, "{} open", server.open_connections());

    switch_off(&share).await;
    server.all_connections_closed().await;
    assert_eq!(share.connection_state(), Some(Seen::SwitchedOff));
    let opened = server.connections_opened();

    assert!(
        is_switched_off(&share.attempt_reconnect().await),
        "a wake or a pane's retry"
    );
    assert!(is_switched_off(&share.list_directory(&at(""), None).await), "a pane");
    assert!(is_switched_off(
        &share.list_directory_for_scan(&at(""), None, &Default::default()).await
    ));
    assert!(is_switched_off(&share.open_read_stream(&at("big.bin")).await), "a copy");
    share.begin_scan_session().await;
    let successor = make_test_volume_with_id(share.volume_id().as_str());
    share.on_superseded();
    assert!(!share.rejoin_as_superseded(&successor), "an operation still holding it");
    assert_eq!(server.connections_opened(), opened, "nothing dialed");
    assert_eq!(server.open_connections(), 0);
}

/// A drop already under way changes nothing: a share waiting out its backoff, or one in
/// the middle of a reconnect, stays down.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconnect_under_way_stops_and_installs_nothing() {
    let (server, share) = docs().await;
    share.inner.live_connection.with_connection(|conn| conn.mark_dead());
    share.inner.transition_to_disconnected(share.inner.state.generation());
    // Held at its first look at the share, which is after its login.
    let hold = server.hold(HeldRequest::Open, "", 0, HoldAt::BeforeItHappens);
    let reconnecting = tokio::spawn({
        let share = Arc::clone(&share);
        async move {
            share.attempt_reconnect().await?;
            share.get_metadata(&at("big.bin")).await.map(|_| ())
        }
    });
    hold.reached().await;
    switch_off(&share).await;
    assert!(is_switched_off(&reconnecting.await.expect("no panic")));
    server.all_connections_closed().await;
    assert_eq!(share.connection_state(), Some(Seen::SwitchedOff));
}

/// A session replaced by a newer one still serves the copies that hold it, and the switch
/// reaches it all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_session_a_copy_still_holds_closes_too() {
    let (server, share) = docs().await;
    let switch = share.off_switch().expect("SMB has a switch");
    share.on_superseded();
    // The rest of the file never comes, so the download can't be over before the switch.
    let _rest = server.hold(HeldRequest::Read, "big.bin", 1, HoldAt::BeforeItHappens);
    let mut stream = share.open_read_stream(&at("big.bin")).await.expect("still serves");
    assert!(stream.next_chunk().await.is_some_and(|chunk| chunk.is_ok()));

    switch.switch_off().await;
    let mut last = None;
    while let Some(chunk) = stream.next_chunk().await {
        last = Some(chunk);
    }
    assert!(is_switched_off(&last.expect("it ends on the reason")));
    server.all_connections_closed().await;
    drop((stream, share));
    // The download's own task lets go of the share a moment after its last word.
    wait_until_async(WAIT, "the switch to keep nothing alive", || switch.is_spent()).await;
}

/// A download stops between two chunks with the reason, not at the end of its patience.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_ends_with_the_switch_as_its_reason() {
    let (server, share) = docs().await;
    let hold = server.hold(HeldRequest::Read, "big.bin", 2, HoldAt::BeforeItHappens);
    let mut stream = share.open_read_stream(&at("big.bin")).await.expect("opens");
    hold.reached().await;
    switch_off(&share).await;
    let mut got = 0;
    let ended = loop {
        match stream
            .next_chunk()
            .await
            .expect("a cut-off download never reads as complete")
        {
            Ok(chunk) => got += chunk.len(),
            Err(error) => break error,
        }
    };
    assert!(got < FILE_BYTES);
    assert!(is_switched_off::<()>(&Err(ended)));
}

/// An open file (the viewer's) fails its next read with the reason, and never reopens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_file_answers_the_switch_and_never_reopens() {
    let (server, share) = docs().await;
    let reader = share.open_random_reader(&at("big.bin")).await.expect("opens");
    assert_eq!(reader.read_at(0, 4).await.expect("reads"), [7; 4]);
    switch_off(&share).await;
    let opened = server.connections_opened();
    assert!(is_switched_off(&reader.read_at(4, 4).await));
    let _ = reader.close().await;
    assert_eq!(server.connections_opened(), opened);
}

/// The last step of a write, cut off on either side of it: the caller hears the switch,
/// as a fault whose outcome is unknown and that nothing may wait out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_cut_off_is_a_fault_nothing_waits_out() {
    for (side, landed) in [(HoldAt::BeforeItHappens, false), (HoldAt::BeforeTheAnswer, true)] {
        let (server, share) = docs().await;
        let hold = server.hold(HeldRequest::Rename, "big.bin", 0, side);
        let renaming = Arc::clone(&share);
        let answer = cut_off_at(&share, &hold, async move {
            renaming.rename(&at("big.bin"), &at("done.bin"), false).await
        })
        .await;
        let error = answer.expect_err("cut off");
        assert!(
            error.transport_fault().is_some() && !error.is_a_fault_that_may_pass(),
            "{error:?}"
        );
        server.all_connections_closed().await;
        assert_eq!(server.file("docs", "done.bin").is_some(), landed, "{side:?}");
        assert_eq!(server.file("docs", "big.bin").is_some(), !landed, "{side:?}");
    }
}

/// Whether the share tells its links from its folders is asked right before a delete: cut off on
/// the way, or asked after the switch, the answer is the switch. ❌ Never "couldn't be reached",
/// which a person may go on from over the system's mount.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_about_links_answers_the_switch() {
    let (server, share) = docs().await;
    let hold = server.hold(HeldRequest::Open, "", 0, HoldAt::BeforeItHappens);
    let asking = Arc::clone(&share);
    let cut_off = cut_off_at(&share, &hold, async move { asking.tells_links_apart().await }).await;
    assert!(is_switched_off(&cut_off), "{cut_off:?}");

    let after = share.tells_links_apart().await;
    assert!(is_switched_off(&after), "{after:?}");
    let picked = share
        .undecided_folder(&[at("folder")], cmdr_fs::volume::FoldersGo::Whole)
        .await;
    assert!(is_switched_off(&picked), "{picked:?}");
}

/// An upload cut off mid-file leaves what it sent under the name it was sent to, which for
/// a copy is a temp's. One frame carries a small file whole, so its name holds all of it
/// or nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_small_files_one_frame_lands_whole_or_not_at_all() {
    for side in [HoldAt::BeforeItHappens, HoldAt::BeforeTheAnswer] {
        let (server, share) = docs().await;
        let hold = server.hold(HeldRequest::Write, "note.txt", 0, side);
        let writing = Arc::clone(&share);
        let note = b"a note that fits one frame".to_vec();
        let length = StreamLength::Known(note.len() as u64);
        let stream = Box::new(super::super::read_stream::InlineReadStream::new(note.clone(), None));
        let answer = cut_off_at(&share, &hold, async move {
            writing
                .write_from_stream(&at("note.txt"), WriteMode::CreateNew, length, stream, &|_| {
                    std::ops::ControlFlow::Continue(())
                })
                .await
        })
        .await;
        assert!(is_switched_off(&answer));
        server.all_connections_closed().await;
        // This server runs a frame request by request; a real one takes it whole or not.
        // What Cmdr owes is that the frame was sent whole, so nothing of it is missing.
        if side == HoldAt::BeforeTheAnswer {
            assert_eq!(server.file("docs", "note.txt"), Some(note));
        }
    }
}
