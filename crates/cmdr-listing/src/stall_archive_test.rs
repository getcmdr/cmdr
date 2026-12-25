//! The stall watch over a real archive (getcmdr/cmdr#2227): reading the contents list of a big
//! compressed tar means reading the whole file, which enumerates nothing for its whole length.
//! Bytes that keep arriving are progress the pane shows; bytes that stop are a stall, whether
//! the archive sits on a local disk or a connected volume.
//!
//! On tokio's paused clock, with every task and read on the test's own runtime: a read in flight
//! keeps that clock from moving by itself, so time passes only where a test advances it, however
//! slow the machine is.

use crate::testing::unique_listing_id;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use cmdr_archive::test_fixtures::{build_tar_gz, incompressible};
use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::app_path::RelativeAppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{AppTestDir, unique_test_id};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, ListingPhase, Volume};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::Listings;
use crate::stall::{HungReads, StallPolicy, StallWatch};
use crate::testing::{FakeMountTable, StreamingListingState, TestEngine, TestListingGuard, request};

/// Several of the archive's progress reports (100 ms apart) fit in one stall window.
const POLICY: StallPolicy = StallPolicy {
    stall_after: Duration::from_millis(400),
    first_backoff: Duration::from_millis(20),
    max_backoff: Duration::from_millis(80),
};

/// What the clock moves at a time: one of the archive's progress reports, a quarter of the window.
const STEP: Duration = Duration::from_millis(100);

/// What the archive's one member holds: about thirty reads of the file.
const MEMBER_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
enum On {
    LocalDisk,
    ConnectedVolume,
}

/// Every read of the archive's file waits for the test's word. Dropping this lets all of them go.
struct PacedReads {
    /// One message per read that got there.
    arrived: UnboundedReceiver<()>,
    go: mpsc::Sender<()>,
}

impl PacedReads {
    /// Waits until the next read is held.
    async fn next(&mut self) {
        self.arrived.recv().await.expect("the archive has more to read");
    }

    fn let_one_go(&self) {
        self.go.send(()).expect("a read is waiting");
    }
}

/// A `.tar.gz` on `on`, whose every read of the file is paced by the [`PacedReads`] beside it.
struct Rig {
    engine: TestEngine,
    volume_id: String,
    /// The archive's own folder, as a pane asks for it.
    path: String,
    size: u64,
    /// Held for its `Drop`: the local archive lives here.
    _dir: AppTestDir,
}

impl Rig {
    async fn new(on: On) -> (Self, PacedReads) {
        let (arrive, arrived) = unbounded_channel();
        let (go, word) = mpsc::channel();
        let word = Mutex::new(word);
        // Both fail once the test let go of its end, and then nothing is held any more.
        let before_read = Arc::new(move || {
            let _ = arrive.send(());
            let _ = word.lock_ignore_poison().recv();
        });
        let dir = AppTestDir::new("stall_archive");
        let bytes = build_tar_gz(&[("data.bin", &incompressible(MEMBER_BYTES))]);
        let path = dir
            .app_path()
            .join_relative(RelativeAppPath::new("big.tar.gz").expect("a relative name"))
            .expect("the archive's path");
        let parent = InMemoryVolume::new("parent");
        let parent = match on {
            On::LocalDisk => {
                std::fs::write(dir.native().join("big.tar.gz"), &bytes).expect("write the archive");
                parent.with_local_fs_access()
            }
            On::ConnectedVolume => {
                parent.create_file(&path, &bytes).await.expect("load the archive");
                parent
            }
        };
        let archive = ArchiveVolume::new_at(
            Arc::new(parent),
            path.clone(),
            ArchiveFormat::Tar(TarCodec::Gzip),
            VolumeHost::builder().runtime(Handle::current()).build(),
        )
        .with_read_hook(before_read);
        let mounts = FakeMountTable::default().mount("/", "apfs", "/dev/disk3s1s1");
        let engine = TestEngine::builder()
            .mounts(Arc::new(mounts))
            .runtime(Handle::current())
            .build();
        let volume_id = unique_test_id("stall-archive");
        engine
            .volumes
            .register(&volume_id, Arc::new(archive) as Arc<dyn Volume>);
        let rig = Self {
            engine,
            volume_id,
            path: path.wire().into_owned(),
            size: bytes.len() as u64,
            _dir: dir,
        };
        (rig, PacedReads { arrived, go })
    }

    /// Starts listing the archive's top; the guard owns the listing.
    fn list(&self) -> (TestListingGuard, tokio::task::JoinHandle<bool>) {
        let guard = TestListingGuard::adopt(&self.engine, unique_listing_id("stall-archive-listing"));
        let state = Arc::new(StreamingListingState::with_stall_watch(StallWatch {
            policy: POLICY,
            reads: Arc::new(HungReads::new()),
        }));
        let engine = Listings::clone(&self.engine);
        let (id, volume_id, path) = (guard.id().clone(), self.volume_id.clone(), self.path.clone());
        let task =
            tokio::spawn(async move { engine.read_with(&state, &request(&id, &volume_id, &path)).await.is_ok() });
        (guard, task)
    }

    fn stalls(&self) -> usize {
        self.engine.events.stalled.lock_ignore_poison().len()
    }

    /// Every `(done, total)` the pane heard, in order.
    fn read_so_far(&self) -> Vec<(u64, Option<u64>)> {
        let phases = self.engine.events.phases.lock_ignore_poison();
        phases
            .iter()
            .filter_map(|(_, phase)| match phase {
                ListingPhase::ReadingArchive {
                    done_bytes,
                    total_bytes,
                } => Some((*done_bytes, *total_bytes)),
                _ => None,
            })
            .collect()
    }
}

async fn a_slow_read_that_keeps_moving_shows_its_progress(on: On) {
    let (rig, mut reads) = Rig::new(on).await;

    let started = tokio::time::Instant::now();
    let (_guard, mut task) = rig.list();
    let listed = loop {
        tokio::select! {
            listed = &mut task => break listed,
            // A slow drive: each read far shorter than the stall window, all of them far longer.
            Some(()) = reads.arrived.recv() => {
                tokio::time::advance(STEP).await;
                reads.let_one_go();
            }
        }
    };
    assert!(listed.expect("the listing never panics"), "the archive lists");

    assert!(
        started.elapsed() > POLICY.stall_after * 3,
        "test setup: the read outlasted the stall window"
    );
    assert_eq!(rig.stalls(), 0, "bytes that keep arriving are no stall");
    let read = rig.read_so_far();
    assert!(read.len() >= 3, "the pane follows the read: {read:?}");
    assert!(read.windows(2).all(|pair| pair[0].0 < pair[1].0), "{read:?}");
    // The end of the file can be read twice, and the total then follows (`ReadMeter::phase`).
    assert!(
        read.iter().all(|(done, total)| *total == Some(rig.size.max(*done))),
        "{read:?}"
    );
}

async fn a_read_that_stops_partway_stalls(on: On) {
    let (rig, mut reads) = Rig::new(on).await;

    let (_guard, task) = rig.list();
    for _ in 0..3 {
        reads.next().await;
        reads.let_one_go();
    }
    // The fourth is on its way, and stays there.
    reads.next().await;
    let mut waited = Duration::ZERO;
    while rig.stalls() == 0 {
        assert!(
            waited < POLICY.stall_after * 10,
            "the stopped read never reported a stall"
        );
        tokio::time::advance(STEP).await;
        waited += STEP;
    }

    assert!(waited >= POLICY.stall_after, "a stall after only {waited:?}");
    let read = rig.read_so_far();
    assert_eq!(
        read.len(),
        1,
        "what arrived before the stop shows, and nothing after it: {read:?}"
    );
    drop(reads);
    assert!(
        task.await.expect("the listing never panics"),
        "the archive lists once the drive is back"
    );
    assert_eq!(rig.stalls(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_slow_local_archive_shows_progress_and_no_stall() {
    a_slow_read_that_keeps_moving_shows_its_progress(On::LocalDisk).await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_archive_on_a_connected_volume_shows_progress_and_no_stall() {
    a_slow_read_that_keeps_moving_shows_its_progress(On::ConnectedVolume).await;
}

#[tokio::test(start_paused = true)]
async fn a_local_archive_whose_drive_stops_partway_stalls() {
    a_read_that_stops_partway_stalls(On::LocalDisk).await;
}

#[tokio::test(start_paused = true)]
async fn an_archive_whose_connected_volume_stops_partway_stalls() {
    a_read_that_stops_partway_stalls(On::ConnectedVolume).await;
}
