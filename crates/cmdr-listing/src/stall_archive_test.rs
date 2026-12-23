//! The stall watch over a real archive (getcmdr/cmdr#2227): reading the contents list of a big
//! compressed tar means reading the whole file, which enumerates nothing for its whole length.
//! Bytes that keep arriving are progress the pane shows; bytes that stop are a stall, whether
//! the archive sits on a local disk or a connected volume.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use cmdr_archive::test_fixtures::{build_tar_gz, incompressible};
use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::app_path::RelativeAppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{AppTestDir, unique_test_id, wait_until_async};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, ListingPhase, Volume};

use crate::Listings;
use crate::stall::{HungReads, StallPolicy, StallWatch};
use crate::testing::{FakeMountTable, StreamingListingState, TestEngine, TestListingGuard, request};

/// Several of the archive's progress reports (100 ms apart) fit in one stall window.
const POLICY: StallPolicy = StallPolicy {
    stall_after: Duration::from_millis(400),
    first_backoff: Duration::from_millis(20),
    max_backoff: Duration::from_millis(80),
};

/// Many times the policy's window, so a timeout means the behavior is missing.
const WITHIN: Duration = Duration::from_secs(10);

/// What the archive's one member holds: about thirty reads of the file.
const MEMBER_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
enum On {
    LocalDisk,
    ConnectedVolume,
}

/// A `.tar.gz` on `on`, whose every read of the file runs `before_read` first.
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
    async fn new(on: On, before_read: Arc<dyn Fn() + Send + Sync>) -> Self {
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
            VolumeHost::detached(),
        )
        .with_read_hook(before_read);
        let mounts = FakeMountTable::default().mount("/", "apfs", "/dev/disk3s1s1");
        let engine = TestEngine::builder().mounts(Arc::new(mounts)).build();
        let volume_id = unique_test_id("stall-archive");
        engine
            .volumes
            .register(&volume_id, Arc::new(archive) as Arc<dyn Volume>);
        Self {
            engine,
            volume_id,
            path: path.wire().into_owned(),
            size: bytes.len() as u64,
            _dir: dir,
        }
    }

    /// Starts listing the archive's top; the guard owns the listing.
    fn list(&self) -> (TestListingGuard, tokio::task::JoinHandle<bool>) {
        let guard = TestListingGuard::adopt(&self.engine, unique_test_id("stall-archive-listing"));
        let state = Arc::new(StreamingListingState::with_stall_watch(StallWatch {
            policy: POLICY,
            reads: Arc::new(HungReads::new()),
        }));
        let engine = Listings::clone(&self.engine);
        let (id, volume_id, path) = (guard.id().to_string(), self.volume_id.clone(), self.path.clone());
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

/// A read that waits until the test opens it, whichever read that is.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    opened: Condvar,
}

impl Gate {
    fn wait(&self) {
        let mut open = self.open.lock_ignore_poison();
        while !*open {
            open = self
                .opened
                .wait(open)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn open(&self) {
        *self.open.lock_ignore_poison() = true;
        self.opened.notify_all();
    }
}

async fn a_slow_read_that_keeps_moving_shows_its_progress(on: On) {
    let rig = Rig::new(
        on,
        // allowed-test-sleep: this drive IS slow, each read far shorter than the stall window
        // and all of them together longer.
        Arc::new(|| std::thread::sleep(Duration::from_millis(30))),
    )
    .await;

    let started = tokio::time::Instant::now();
    let (_guard, task) = rig.list();
    assert!(task.await.expect("the listing never panics"), "the archive lists");

    assert!(
        started.elapsed() > POLICY.stall_after,
        "the read outlasted the stall window"
    );
    assert_eq!(rig.stalls(), 0, "bytes that keep arriving are no stall");
    let read = rig.read_so_far();
    assert!(read.len() >= 3, "the pane follows the read: {read:?}");
    assert!(read.windows(2).all(|pair| pair[0].0 < pair[1].0), "{read:?}");
    assert!(
        read.iter()
            .all(|(done, total)| *total == Some(rig.size) && *done <= rig.size),
        "{read:?}"
    );
}

async fn a_read_that_stops_partway_stalls(on: On) {
    let gate = Arc::new(Gate::default());
    let (reads, held) = (AtomicUsize::new(0), Arc::clone(&gate));
    let rig = Rig::new(
        on,
        Arc::new(move || {
            if reads.fetch_add(1, Ordering::SeqCst) == 3 {
                held.wait();
            }
        }),
    )
    .await;

    let (_guard, task) = rig.list();
    wait_until_async(WITHIN, "the stopped read to report a stall", || rig.stalls() == 1).await;

    let read = rig.read_so_far();
    assert_eq!(
        read.len(),
        1,
        "what arrived before the stop shows, and nothing after it: {read:?}"
    );
    gate.open();
    assert!(
        task.await.expect("the listing never panics"),
        "the archive lists once the drive is back"
    );
    assert_eq!(rig.stalls(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_local_archive_shows_progress_and_no_stall() {
    a_slow_read_that_keeps_moving_shows_its_progress(On::LocalDisk).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_archive_on_a_connected_volume_shows_progress_and_no_stall() {
    a_slow_read_that_keeps_moving_shows_its_progress(On::ConnectedVolume).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_archive_whose_drive_stops_partway_stalls() {
    a_read_that_stops_partway_stalls(On::LocalDisk).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_whose_connected_volume_stops_partway_stalls() {
    a_read_that_stops_partway_stalls(On::ConnectedVolume).await;
}
