//! Two copies on one drive at once, as "Start now" makes them: the started one
//! doesn't wait on a paused one that sits mid-file, and neither takes the other's
//! new name (`crates/cmdr-operations/DETAILS.md` § "Starting one now").

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, StreamLength, Volume, VolumeError, VolumeReadStream};
use cmdr_operation_log::types::{Initiator, OperationId};
use tokio::sync::Semaphore;

use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::manager::{PauseOutcome, StartNowOutcome};
use crate::testing::TestOperations;
use crate::transfer::volume::{SourcesAtTurn, forward_volume_methods};
use crate::types::{ConflictResolution, LifecycleStatus, TransferLeaves, VolumeCopyConfig};

const WITHIN: Duration = Duration::from_secs(10);
const LANE: &str = "shared-drive";
/// Chunks of a gated file, a permit each.
const CHUNKS: usize = 4;
const CHUNK: usize = 1024;

/// A source whose file moves one chunk per permit, so a copy stands mid-file for
/// as long as a cell needs.
struct GatedSource {
    inner: InMemoryVolume,
    gate: Arc<Semaphore>,
}

struct GatedChunks {
    left: usize,
    gate: Arc<Semaphore>,
}

impl VolumeReadStream for GatedChunks {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if self.left == 0 {
                return None;
            }
            self.gate.acquire().await.ok()?.forget();
            self.left -= 1;
            Some(Ok(vec![b'A'; CHUNK]))
        })
    }
    fn total_size(&self) -> StreamLength {
        StreamLength::Known((CHUNKS * CHUNK) as u64)
    }
    fn bytes_read(&self) -> u64 {
        ((CHUNKS - self.left) * CHUNK) as u64
    }
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }
}

impl Volume for GatedSource {
    forward_volume_methods!(
        inner => name, root, lane_key, list_directory, get_metadata, exists, is_directory, get_space_info, local_path,
        supports_streaming, supports_export, supports_local_fs_access, operations_are_local, max_concurrent_ops,
        create_directory_errors_on_existing_dir, scan_for_copy, scan_for_copy_batch, delete_directory, resolved_path,
        backend_kind, links_land_last, listings_end_early, node_identity, reached_node, tells_links_apart,
        undecided_folder, unlisted_files, flush_writes, unknown_length_files,
    );
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn open_read_stream<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let gate = Arc::clone(&self.gate);
        Box::pin(async move { Ok(Box::new(GatedChunks { left: CHUNKS, gate }) as Box<dyn VolumeReadStream>) })
    }
}

/// One copy of `/{name}` from `source` into `/in` on `dest`: every in-memory volume is rooted at
/// `/`, so a copy into the root itself would hold the other's source.
struct Copy {
    id: OperationId,
    events: Arc<CollectorEventSink>,
}

impl Copy {
    async fn start(engine: &TestOperations, source: Arc<dyn Volume>, name: &str, dest: &Arc<InMemoryVolume>) -> Self {
        let events = Arc::new(CollectorEventSink::new());
        let started = engine
            .copy_between_volumes(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                test_volume_id("source"),
                source,
                vec![crate::testing::app_path_buf(&format!("/{name}"))],
                test_volume_id("dest"),
                Arc::clone(dest) as Arc<dyn Volume>,
                app_path!("/in").to_owned(),
                VolumeCopyConfig {
                    conflict_resolution: ConflictResolution::Overwrite,
                    ..VolumeCopyConfig::default()
                },
                Initiator::User,
                SourcesAtTurn::AsAsked(None),
            )
            .await
            .expect("the copy starts");
        Self {
            id: OperationId::from_wire(started.operation_id),
            events,
        }
    }

    async fn settled(&self) {
        wait_until_async(WITHIN, "the copy settles", || {
            !self.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }
}

/// A copy of `/{first}` paused in the middle of the file, and one of `/{second}`
/// waiting behind it on the same drive.
async fn one_paused_one_waiting(
    engine: &TestOperations,
    first: &str,
    second: &str,
) -> (Arc<InMemoryVolume>, Arc<Semaphore>, Copy, Copy) {
    let dest = Arc::new(
        InMemoryVolume::new("Dest")
            .with_lane_key(LANE)
            .with_space_info(1_000_000, 900_000),
    );
    dest.create_directory(app_path!("/in"))
        .await
        .expect("the folder both copy into");
    let gate = Arc::new(Semaphore::new(0));
    let big = GatedSource {
        inner: InMemoryVolume::new("Big").with_lane_key("big"),
        gate: Arc::clone(&gate),
    };
    let small = InMemoryVolume::new("Small").with_lane_key("small");
    for (volume, name, bytes) in [
        (&big.inner, first, vec![b'A'; CHUNKS * CHUNK]),
        (&small, second, b"small".to_vec()),
    ] {
        volume
            .create_file(&crate::testing::app_path_buf(&format!("/{name}")), &bytes)
            .await
            .expect("seed");
    }

    let paused = Copy::start(engine, Arc::new(big), first, &dest).await;
    gate.add_permits(1);
    wait_until_async(WITHIN, "the first chunk is taken", || gate.available_permits() == 0).await;
    assert_eq!(engine.pause_operation(&paused.id), PauseOutcome::Applied);
    let waiting = Copy::start(engine, Arc::new(small), second, &dest).await;
    assert_eq!(
        engine.manager().lifecycle_status(&waiting.id),
        Some(LifecycleStatus::Queued)
    );
    (dest, gate, paused, waiting)
}

async fn bytes_at(dest: &InMemoryVolume, path: &str) -> Vec<u8> {
    let mut stream = dest
        .open_read_stream(&crate::testing::app_path_buf(path))
        .await
        .expect("the file is there");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.expect("it reads"));
    }
    bytes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_copy_started_now_finishes_while_the_one_on_its_drive_is_paused_mid_file() {
    let engine = TestOperations::new();
    let (dest, gate, paused, waiting) = one_paused_one_waiting(&engine, "big.bin", "small.txt").await;

    assert_eq!(
        engine.start_queued_operation_now(&waiting.id, false),
        StartNowOutcome::Started,
        "one folder, two names"
    );
    waiting.settled().await;

    assert_eq!(bytes_at(&dest, "/in/small.txt").await, b"small");
    assert_eq!(
        engine.manager().lifecycle_status(&paused.id),
        Some(LifecycleStatus::Paused),
        "the paused one sat still"
    );

    gate.add_permits(CHUNKS);
    assert_eq!(engine.resume_operation(&paused.id), PauseOutcome::Applied);
    paused.settled().await;
    assert_eq!(bytes_at(&dest, "/in/big.bin").await, vec![b'A'; CHUNKS * CHUNK]);
    let left = dest.list_directory(app_path!("/in"), None).await.expect("a listing");
    assert_eq!(left.len(), 2, "no scratch file stays: {left:?}");
}

/// ❗ Both looked, both found the name free, and the second one lands first. The
/// other's landing refuses the taken name, even under Overwrite: it never
/// asked about THIS file, which wasn't there.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn two_copies_of_one_new_name_never_replace_each_other() {
    let engine = TestOperations::new();
    let (dest, gate, paused, waiting) = one_paused_one_waiting(&engine, "same.txt", "same.txt").await;

    assert_eq!(
        engine.start_queued_operation_now(&waiting.id, false),
        StartNowOutcome::SharesFiles,
        "both land one name"
    );
    assert_eq!(
        engine.start_queued_operation_now(&waiting.id, true),
        StartNowOutcome::Started
    );
    waiting.settled().await;
    assert_eq!(bytes_at(&dest, "/in/same.txt").await, b"small");

    gate.add_permits(CHUNKS);
    assert_eq!(engine.resume_operation(&paused.id), PauseOutcome::Applied);
    paused.settled().await;

    assert_eq!(
        bytes_at(&dest, "/in/same.txt").await,
        b"small",
        "what landed first stays"
    );
    assert_eq!(
        paused.events.errors.lock_ignore_poison().len(),
        1,
        "and the other says it couldn't land"
    );
}

/// ❗ A copy that lands under a chosen name is compared by that one: its own is free, and the
/// chosen one is what the operation ahead lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_name_is_what_a_waiting_copy_is_compared_by() {
    let engine = TestOperations::new();
    let source = Arc::new(InMemoryVolume::new("Source").with_lane_key("source"));
    let dest = Arc::new(InMemoryVolume::new("Dest").with_lane_key(LANE));
    // Nothing starts under an eject, so all of them wait in line.
    engine.volumes().set_ejecting(&test_volume_id("dest"), true);
    let mut ids = Vec::new();
    for (name, leaves) in [
        ("a.txt", TransferLeaves::default()),
        ("b.txt", TransferLeaves::single("A.txt")),
        ("c.txt", TransferLeaves::default()),
    ] {
        let started = engine
            .copy_between_volumes(
                Arc::new(CollectorEventSink::new()) as Arc<dyn OperationEventSink>,
                test_volume_id("source"),
                Arc::clone(&source) as Arc<dyn Volume>,
                vec![crate::testing::app_path_buf(&format!("/{name}"))],
                test_volume_id("dest"),
                Arc::clone(&dest) as Arc<dyn Volume>,
                app_path!("/docs").to_owned(),
                VolumeCopyConfig {
                    leaves,
                    ..VolumeCopyConfig::default()
                },
                Initiator::User,
                SourcesAtTurn::AsAsked(None),
            )
            .await
            .expect("the copy starts");
        ids.push(OperationId::from_wire(started.operation_id));
    }

    assert_eq!(
        engine.start_queued_operation_now(&ids[1], false),
        StartNowOutcome::SharesFiles
    );
    assert_eq!(
        engine.start_queued_operation_now(&ids[2], false),
        StartNowOutcome::DriveEjecting,
        "nothing to ask, so only the eject holds it"
    );
    for id in &ids {
        engine.cancel_operation(id);
    }
}
