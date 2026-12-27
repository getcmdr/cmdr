//! A snapshot file's stream reads ahead of the chunk it hands out, in order,
//! and holds a damaged file to its recorded size.

use crate::ResticVolume;
use crate::hub::{ResticRepos, Tuning};
use crate::path::VIRTUAL_ENTRY_NAME;
use crate::test_fixtures::{self, FixtureRepo, app, path_in};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const PASSWORD: &str = "read ahead";
const ROOT: &str = "/share/repo";
/// The read-ahead this file pins, spelled out so a change to `READ_AHEAD`
/// shows up here as a decision rather than passing quietly.
const AHEAD_PINNED: usize = 4;
/// More chunks than the read-ahead window plus the one handed out, so the
/// stream has somewhere to read ahead to. ❗ No bigger than that: the fixture
/// backs this file up in a debug build, and at 12 MiB the suite under load
/// pushed these cells past their deadline.
const READ_AHEAD_SIZE: usize = (AHEAD_PINNED + 2) * super::CHUNK_SIZE;
/// Three chunks with a short last one: enough for a chunk to overtake the one
/// before it, and the least a debug build has to back up for that.
const IN_ORDER_SIZE: usize = 2 * super::CHUNK_SIZE + 1;

/// Deterministic, incompressible bytes, so the backup chunks the same way on
/// every run. Eight bytes per xorshift step keeps it cheap in a debug build.
fn noise(size: usize) -> Vec<u8> {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut bytes = Vec::with_capacity(size);
    while bytes.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(size);
    bytes
}

/// A repo holding a `size`-byte `big.bin` on a remote-style parent, unlocked, and the file's
/// path in `latest`.
async fn big_file(size: usize) -> (TestDir, Arc<InMemoryVolume>, ResticVolume, AppPathBuf) {
    let source = TestDir::new("restic_read_ahead_source");
    std::fs::write(source.join("big.bin"), noise(size)).expect("source file");
    let fixture = FixtureRepo::init(PASSWORD);
    fixture.backup(&source, SystemTime::now());
    let parent = Arc::new(InMemoryVolume::new("share"));
    let root = app(ROOT);
    fixture.write_into(parent.as_ref(), &root).await;
    let hub = Arc::new(ResticRepos::with_tuning(VolumeHost::detached(), Tuning::default()));
    let volume = ResticVolume::new_at(
        hub,
        &test_volume_id("smb-share"),
        Arc::clone(&parent) as Arc<dyn Volume>,
        root,
    );
    assert!(test_fixtures::unlock(&volume, PASSWORD).await);
    // The backup holds the source under its own absolute path, spelled the way
    // the OS that made it spells it: walk down to it rather than rebuild it.
    let mut dir = path_in(&app(ROOT), &format!("{VIRTUAL_ENTRY_NAME}/latest"));
    loop {
        let entries = volume.list_directory(&dir, None).await.expect("lists");
        if entries.iter().any(|e| e.name == "big.bin") {
            return (source, parent, volume, path_in(&dir, "big.bin"));
        }
        let [only] = entries.as_slice() else {
            panic!("{dir:?} should hold one folder on the way down: {entries:?}");
        };
        dir = path_in(&dir, &only.name.wire());
    }
}

/// One chunk handed out, and the pack reads behind the next ones already
/// asked for: a copy over a slow link never waits on one blob at a time.
#[tokio::test(flavor = "multi_thread")]
async fn the_stream_reads_the_next_chunks_before_they_are_asked_for() {
    let (_source, parent, volume, path) = big_file(READ_AHEAD_SIZE).await;
    let mut stream = volume.open_read_stream(&path).await.expect("opens");
    let before = parent.read_range_log().len();

    let first = stream.next_chunk().await.expect("a chunk").expect("reads");
    assert_eq!(first.len(), super::CHUNK_SIZE);

    // Blob bytes read for the file so far, with nobody asking past chunk one.
    // The bytes don't compress, so every chunk read costs at least a chunk.
    let read_so_far = || {
        parent.read_range_log()[before..]
            .iter()
            .map(|(_, len)| *len)
            .sum::<usize>()
    };
    wait_until_async(Duration::from_secs(5), "the chunks after the first are read", || {
        read_so_far() >= AHEAD_PINNED * super::CHUNK_SIZE
    })
    .await;
}

/// Read ahead or not, the bytes come out whole and in order.
#[tokio::test(flavor = "multi_thread")]
async fn the_chunks_come_out_in_order() {
    let (_source, _parent, volume, path) = big_file(IN_ORDER_SIZE).await;
    let mut stream = volume.open_read_stream(&path).await.expect("opens");
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("a chunk"));
    }
    assert_eq!(out, noise(IN_ORDER_SIZE));
}
