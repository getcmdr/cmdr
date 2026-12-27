//! A real SMB share that can't keep up (`#2119`), in both ways a client sees it: it
//! stops answering for longer than smb2 waits and then goes on over the same
//! connection, or it drops the connection again each time it's back. The transfer
//! waits, and every byte lands once.
//!
//! The silence is a [`TcpProxy`] of the test's own in front of the shared Samba
//! fixture, so no container is touched. How long the wait may last, and every
//! other server kind, is pinned without a server and in virtual time by
//! `transfer/volume/silent_server_tests.rs`. What only a live share can answer is
//! here: which errors the real client raises, what it makes of its session, and
//! that a request the server gets to late does no harm.
//!
//! smb2 calls a session dead after half a minute of silence, so the silent cells
//! ride the reconnect wait. The dropping one is where the per-item budget shows:
//! counting drops instead of new bytes fails it.
//!
//! `#[ignore]`d like every `smb_integration_` test; run it as `smb_outage_test.rs`
//! says.

use super::network_transfer_test_support::place_on;
use super::smb_test_support::*;

use cmdr_fs::testing::tcp_proxy::TcpProxy;
use cmdr_fs::testing::wait_until_async;
use cmdr_operations::testing::{
    CollectorEventSink, TestOperations, copy_volumes_with_progress, move_volumes_with_progress, new_operation_state,
};
use cmdr_operations::{OperationEventSink, VolumeCopyConfig};
use std::net::{Ipv4Addr, SocketAddr};

/// Past smb2's 30 s response deadline, so the calls in flight really fail.
const SILENCE: Duration = Duration::from_secs(45);

/// How long the transfer has to finish once it's under way.
const FINISHES_WITHIN: Duration = Duration::from_secs(120);

const SMALL_FILES: usize = 24;
const SMALL_BYTES: usize = 128 * 1024;
const BIG_BYTES: usize = 48 * 1024 * 1024;

fn content(index: usize, bytes: usize) -> Vec<u8> {
    (0..bytes).map(|i| ((i / 7 + index * 13) % 251) as u8).collect()
}

/// What the share does once the transfer is part-way.
#[derive(Clone, Copy)]
enum Struggle {
    /// It says nothing for [`SILENCE`].
    FallsSilent,
    /// It drops the connection this many times, each time once the transfer moves
    /// again.
    Drops(usize),
}

/// Transfers a folder of small files and a big one onto the share, which starts to
/// `struggle` once `after_bytes` have landed there.
async fn transfer_through(struggle: Struggle, moves: bool, after_bytes: u64) {
    let direct = Arc::new(make_docker_volume().await);
    let base = test_dir_name();
    ensure_clean(&direct, &base).await;
    direct
        .create_directory(&cmdr_operations::testing::app_path_of(Path::new(&base)))
        .await
        .expect("the destination folder");
    let proxy = TcpProxy::start(SocketAddr::from((Ipv4Addr::LOCALHOST, guest_port()))).await;
    let share: Arc<dyn Volume> =
        Arc::new(make_docker_volume_through(proxy.port(), super::suite_host::volume_host()).await);

    let local = tempfile::TempDir::new().expect("a local source dir");
    let folder = local.path().join("batch");
    std::fs::create_dir(&folder).expect("the source folder");
    let files: Vec<(String, Vec<u8>)> = (0..SMALL_FILES)
        .map(|n| (format!("f-{n:02}.bin"), content(n, SMALL_BYTES)))
        .chain([("big.bin".to_owned(), content(99, BIG_BYTES))])
        .collect();
    for (name, bytes) in &files {
        std::fs::write(folder.join(name), bytes).expect("a source file");
    }
    let source: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
        "src",
        local.path().to_path_buf(),
        super::suite_host::volume_host(),
    ));

    let engine = TestOperations::new();
    let state = Arc::new(new_operation_state(&engine, Duration::from_millis(50)));
    let op = engine.register_state("smb-silent", Arc::clone(&state));
    let events = Arc::new(CollectorEventSink::new());
    let transfer = {
        let (state, id) = (Arc::clone(&state), op.id().to_owned());
        let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
        let sources = [place_on(source.as_ref(), Path::new("batch"))];
        let dest = cmdr_operations::testing::app_path_of(Path::new(&base));
        tokio::spawn(async move {
            let config = VolumeCopyConfig {
                progress_interval_ms: 0,
                ..VolumeCopyConfig::default()
            };
            let done = if moves {
                move_volumes_with_progress(sink, &id, &state, source, &sources, share, &dest, &config).await
            } else {
                copy_volumes_with_progress(sink, &id, &state, source, &sources, share, &dest, &config).await
            };
            done.map_err(|failure| format!("{:?}", failure.error))
        })
    };

    wait_until_async(FINISHES_WITHIN, "the transfer to get part-way", || {
        let progress = events.progress.lock().expect("the events");
        progress.last().is_some_and(|event| event.bytes_done >= after_bytes)
    })
    .await;
    match struggle {
        Struggle::FallsSilent => {
            proxy.fall_silent_for(SILENCE);
            wait_until_async(FINISHES_WITHIN, "the transfer to say it waits for the share", || {
                state.outage.waiting_for().is_some() || transfer.is_finished()
            })
            .await;
        }
        Struggle::Drops(times) => {
            for _ in 0..times {
                let (dialed, heard) = (
                    proxy.connections_accepted(),
                    events.progress.lock().expect("the events").len(),
                );
                proxy.refuse().await;
                proxy.restore().await;
                wait_until_async(FINISHES_WITHIN, "the transfer to move again", || {
                    let moves_again = events.progress.lock().expect("the events").len() > heard + 20;
                    transfer.is_finished() || proxy.connections_accepted() > dialed && moves_again
                })
                .await;
            }
        }
    }
    assert!(!transfer.is_finished(), "it neither failed nor finished meanwhile");
    wait_until_async(FINISHES_WITHIN, "the transfer to finish", || transfer.is_finished()).await;
    let done = transfer.await.expect("the transfer task itself must not panic");
    done.expect("a share that goes on answering must not fail the transfer");

    let landed = cmdr_operations::testing::app_path_of(&PathBuf::from(&base).join("batch"));
    let mut names: Vec<String> = direct
        .list_directory(&landed, None)
        .await
        .expect("the folder on the share")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    names.sort();
    let mut expected: Vec<String> = files.iter().map(|(name, _)| name.clone()).collect();
    expected.sort();
    assert_eq!(names, expected, "every file once, and nothing of ours beside them");
    for (name, bytes) in &files {
        let path = PathBuf::from(&base).join("batch").join(name);
        assert_eq!(
            hash_volume_file(&*direct, &place_on(&*direct, &path)).await,
            hash_bytes(bytes),
            "{name} must land byte-exact"
        );
        assert_eq!(folder.join(name).exists(), !moves, "{name}'s original");
    }
    ensure_clean(&direct, &base).await;
}

/// The silence falls among the small files, most of them written in one frame and renamed in the next.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_waits_out_a_share_that_stops_answering() {
    transfer_through(Struggle::FallsSilent, false, 4 * SMALL_BYTES as u64).await;
}

/// The silence falls inside the big file, of a move: no original goes before its
/// copy has landed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_move_waits_out_a_share_that_stops_answering() {
    transfer_through(Struggle::FallsSilent, true, 16 * 1024 * 1024).await;
}

/// Eight drops inside the big file, the share back at once each time: the file
/// keeps its place, whatever number of drops it takes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_rides_out_a_share_that_keeps_dropping() {
    transfer_through(Struggle::Drops(8), false, 8 * 1024 * 1024).await;
}
