//! Copies within one phone, over a virtual MTP device and through the start the app uses.
//!
//! ❗ The phone answers one call at a time, so an upload fed by a read from the same phone would
//! wait for itself and hold the phone for good (#2661). The bytes pass through a private file on
//! this computer, which the crate's `through_scratch_test.rs` looks at; here a whole copy ends,
//! and the phone answers afterwards.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::VolumeId;
use cmdr_mtp::virtual_device::rescan_virtual_device;
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{ConflictResolution, OperationEventSink, VolumeCopyConfig, WriteOperationPhase};

use crate::mtp::test_support::{ConnectedDevice, connect_virtual_device, device_lock, teardown, volume_for};
use crate::operations_host::app_engine;
use crate::volume_registry::get_volume_manager;

/// Three reads long (one brings up to 8 MiB), so a copy has a middle to stop in.
const BIG: usize = 20 * 1024 * 1024 + 7;

/// Far longer than any of these copies takes: one that waits for itself never ends.
const ENDS_WITHIN: Duration = Duration::from_secs(20);

struct Phone {
    device: ConnectedDevice,
    id: VolumeId,
}

impl Phone {
    /// A phone with `/Documents/album/{a.jpg,deep/b.jpg}`, `/Documents/movie.mp4`, and
    /// `/Documents/pack.zip` holding `inside.txt`.
    async fn connected() -> Self {
        let device = connect_virtual_device().await;
        let documents = device.root().join("internal/Documents");
        std::fs::create_dir_all(documents.join("album/deep")).expect("the album");
        std::fs::write(documents.join("album/a.jpg"), b"the only a").expect("a.jpg");
        std::fs::write(documents.join("album/deep/b.jpg"), movie()).expect("b.jpg");
        std::fs::write(documents.join("movie.mp4"), movie()).expect("movie.mp4");
        let mut pack = zip::ZipWriter::new(std::fs::File::create(documents.join("pack.zip")).expect("pack.zip"));
        pack.start_file("inside.txt", zip::write::SimpleFileOptions::default())
            .expect("an entry");
        pack.write_all(b"from the pack").expect("its bytes");
        pack.finish().expect("a zip");
        rescan_virtual_device();
        let id = cmdr_fs::volume::mtp_ids::mtp_volume_id(&device.id, device.storage_id);
        get_volume_manager().register(&id, Arc::new(volume_for(&device, None).await));
        Self { device, id }
    }

    fn on_disk(&self, inner: &str) -> PathBuf {
        self.device.root().join("internal").join(inner)
    }

    /// Starts copying `source` into `dest` and answers the sink and the operation.
    async fn start(&self, source: &str, dest: &str, events: &Arc<CollectorEventSink>) -> OperationId {
        let started = app_engine()
            .start_volume_copy(
                Arc::clone(events) as Arc<dyn OperationEventSink>,
                self.id.clone(),
                vec![AppPathBuf::from_wire(source).expect("an app path")],
                self.id.clone(),
                dest.to_owned(),
                VolumeCopyConfig {
                    conflict_resolution: ConflictResolution::Rename,
                    progress_interval_ms: 0,
                    ..VolumeCopyConfig::default()
                },
                Initiator::User,
                None,
            )
            .await
            .expect("starts");
        OperationId::from_wire(started.operation_id.as_str())
    }

    async fn copy(&self, source: &str, dest: &str) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        self.start(source, dest, &events).await;
        ended(&events).await;
        let errors = events.errors.lock_ignore_poison();
        assert!(errors.is_empty(), "{source} into {dest}: {errors:?}");
        drop(errors);
        assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{source} into {dest}");
        events
    }

    async fn unplugged(self) {
        get_volume_manager().unregister(&self.id);
        teardown(self.device).await;
    }
}

async fn ended(events: &CollectorEventSink) {
    wait_until_async(ENDS_WITHIN, "the copy settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

fn movie() -> Vec<u8> {
    (0..BIG).map(|i| (i % 251) as u8).collect()
}

/// Every name directly under `folder`, sorted.
fn names(folder: PathBuf) -> Vec<String> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(folder)
        .expect("lists")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_file_copies_to_another_folder_of_its_phone() {
    let _guard = device_lock().await;
    let phone = Phone::connected().await;

    let events = phone.copy("/Documents/movie.mp4", "/Music").await;

    assert_eq!(
        std::fs::read(phone.on_disk("Music/movie.mp4")).expect("copied"),
        movie()
    );
    assert_eq!(
        std::fs::read(phone.on_disk("Documents/movie.mp4")).expect("kept"),
        movie()
    );
    let progress = events.progress.lock_ignore_poison();
    let moved: Vec<u64> = progress.iter().map(|event| event.bytes_done).collect();
    let half = BIG as u64 / 2;
    assert!(
        moved.iter().any(|bytes| (1..half).contains(bytes)),
        "reading shows: {moved:?}"
    );
    assert!(
        moved.iter().any(|bytes| (half + 1..BIG as u64).contains(bytes)),
        "uploading shows: {moved:?}"
    );
    assert!(
        moved.iter().all(|bytes| *bytes <= BIG as u64),
        "never past the end: {moved:?}"
    );
    drop(progress);
    phone.unplugged().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_folder_copies_to_another_folder_of_its_phone() {
    let _guard = device_lock().await;
    let phone = Phone::connected().await;
    phone.copy("/Documents/album", "/Music").await;
    assert_eq!(
        std::fs::read(phone.on_disk("Music/album/a.jpg")).expect("a.jpg"),
        b"the only a"
    );
    assert_eq!(
        std::fs::read(phone.on_disk("Music/album/deep/b.jpg")).expect("b.jpg"),
        movie()
    );
    phone.unplugged().await;
}

/// ⌘C and ⌘V in one folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_file_and_a_folder_copy_next_to_themselves() {
    let _guard = device_lock().await;
    let phone = Phone::connected().await;
    phone.copy("/Documents/movie.mp4", "/Documents").await;
    phone.copy("/Documents/album", "/Documents").await;

    let found = names(phone.on_disk("Documents"));
    assert!(found.contains(&"movie (1).mp4".to_owned()), "{found:?}");
    assert!(found.contains(&"album (1)".to_owned()), "{found:?}");
    assert_eq!(
        std::fs::read(phone.on_disk("Documents/movie (1).mp4")).expect("the duplicate"),
        movie()
    );
    assert_eq!(
        std::fs::read(phone.on_disk("Documents/movie.mp4")).expect("the original"),
        movie()
    );
    assert_eq!(names(phone.on_disk("Documents/album (1)")), ["a.jpg", "deep"]);
    assert_eq!(
        std::fs::read(phone.on_disk("Documents/album (1)/deep/b.jpg")).expect("b.jpg"),
        movie()
    );
    phone.unplugged().await;
}

/// A zip on the phone unpacked onto the same phone reads through the same lock.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_zip_on_the_phone_unpacks_onto_it() {
    let _guard = device_lock().await;
    let phone = Phone::connected().await;
    phone.copy("/Documents/pack.zip/inside.txt", "/Music").await;
    assert_eq!(
        std::fs::read(phone.on_disk("Music/inside.txt")).expect("unpacked"),
        b"from the pack"
    );
    phone.unplugged().await;
}

/// Cancel in either half ends the copy, takes back what it made (a folder's duplicate would stand
/// there empty), and leaves the phone answering: the next copy goes through.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_canceled_copy_leaves_nothing_and_the_phone_answers() {
    let _guard = device_lock().await;
    let phone = Phone::connected().await;
    std::fs::remove_file(phone.on_disk("Documents/album/a.jpg")).expect("removed");
    rescan_virtual_device();
    let before = names(phone.on_disk("Documents"));
    let half = BIG as u64 / 2;
    for source in ["/Documents/movie.mp4", "/Documents/album"] {
        for from in [1, half + 1] {
            let events = Arc::new(CollectorEventSink::new());
            events.on_progress(move |event| {
                if event.phase == WriteOperationPhase::Copying && event.bytes_done >= from {
                    app_engine().cancel_write_operation(&OperationId::from_wire(event.operation_id.as_str()), false);
                }
            });
            phone.start(source, "/Documents", &events).await;
            ended(&events).await;
            assert_eq!(events.cancelled.lock_ignore_poison().len(), 1, "{source} at {from}");
            assert_eq!(names(phone.on_disk("Documents")), before, "{source} at {from}");
        }
    }
    phone.copy("/Documents/movie.mp4", "/Music").await;
    assert_eq!(
        std::fs::read(phone.on_disk("Music/movie.mp4")).expect("copied"),
        movie()
    );
    phone.unplugged().await;
}

/// A cut within the phone that skipped a clash: the move's reports (`/Documents/…`) and
/// the phone's own word say what's left of its `mtp://` paths. ❗ A file that has a moved one's name
/// since isn't.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_cut_keeps_what_its_move_left_on_the_phone() {
    use crate::clipboard::cut_paste::CutEnd;
    use crate::commands::clipboard_rest::RemoteCut;

    let _guard = device_lock().await;
    let phone = Phone::connected().await;
    std::fs::write(phone.on_disk("Music/movie.mp4"), b"theirs").expect("a clash");
    rescan_virtual_device();
    let root = get_volume_manager()
        .get(&phone.id)
        .expect("the phone")
        .root()
        .wire()
        .into_owned();
    let cut: Vec<String> = ["pack.zip", "movie.mp4", "album"]
        .map(|name| format!("{root}/Documents/{name}"))
        .to_vec();
    let events = Arc::new(CollectorEventSink::new());
    app_engine()
        .start_volume_move(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            phone.id.clone(),
            cut.iter()
                .map(|path| AppPathBuf::from_wire(path).expect("an app path"))
                .collect(),
            phone.id.clone(),
            "/Music".to_owned(),
            VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Skip,
                ..VolumeCopyConfig::default()
            },
            Initiator::User,
            None,
        )
        .await
        .expect("starts");
    ended(&events).await;
    std::fs::write(phone.on_disk("Documents/pack.zip"), b"new").expect("a newcomer");
    rescan_virtual_device();

    let gone = events
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .filter(|item| item.source_removed)
        .map(|item| item.source_path.clone())
        .collect();
    let left = |end| RemoteCut::new(phone.id.clone(), cut.clone()).left(end);
    assert_eq!(left(CutEnd::Stopped { gone }).await.paths, [cut[1].clone()]);
    // Asked with no report at all, the phone still knows the folder went.
    let gone = std::collections::HashSet::new();
    let left = left(CutEnd::Stopped { gone }).await;
    assert_eq!(left.paths, cut[..2]);
    assert!(left.unsure.is_empty(), "the phone answered for each");
    phone.unplugged().await;
}
