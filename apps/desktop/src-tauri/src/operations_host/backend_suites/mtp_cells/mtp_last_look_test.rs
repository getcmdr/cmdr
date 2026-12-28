//! The last look at originals with dates before they leave a phone, over MTP to a virtual device: a move's, and
//! the ones "Move into the archive" deletes. Cmdr listed the folder a moment ago and somebody uses the phone
//! meanwhile. ❗ Each original is asked about by its number right before it goes, so what changed stays.
//!
//! The rules are the engine's (`crates/cmdr-operations/src/transfer/volume/move_last_look_tests.rs`,
//! `delete/packed_last_look_tests.rs`); what counts here is what a phone's own answers show.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{CancellationToken, Volume, VolumeError, VolumeId};
use cmdr_mtp::virtual_device::rescan_virtual_device;
use cmdr_operation_log::store::FileLook;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{OperationEventSink, VolumeCopyConfig, WriteOperationConfig};

use super::super::adb_transfer_test::{RegisteredLocal, registered_local};
use crate::mtp::test_support::{ConnectedDevice, connect_virtual_device, device_lock, teardown, volume_for};
use crate::operations_host::app_engine;
use crate::volume_registry::get_volume_manager;

/// In the order they go.
const FIRST: &str = "notes.txt";
const OTHER: &str = "report.txt";

/// What somebody does to [`OTHER`] on the phone once [`FIRST`] went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meanwhile {
    Nothing,
    /// Saved in place, as long as it was.
    Saved,
    /// Another file as long as the old one took its name.
    Replaced,
    Taken,
}

/// How the originals leave the phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Moved,
    /// "Move into the archive": a compress, then the delete of what it packed.
    IntoAnArchive,
}

type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The phone, which somebody uses right after its first file went.
struct InUse {
    phone: Arc<dyn Volume>,
    other: PathBuf,
    meanwhile: Mutex<Option<Meanwhile>>,
    /// Every file it was asked to delete.
    asked_to_delete: Mutex<Vec<AppPathBuf>>,
}

cmdr_operations::forward_volume_methods!(impl Volume for InUse, phone => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<(), VolumeError>> {
        self.delete_with_cancel(path, None)
    }
    fn delete_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        cancel: Option<&'a CancellationToken>,
    ) -> Answer<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.asked_to_delete.lock_ignore_poison().push(path.to_owned());
            let gone = self.phone.delete_with_cancel(path, cancel).await;
            if let Some(meanwhile) = self.meanwhile.lock_ignore_poison().take() {
                happens(meanwhile, &self.other);
            }
            gone
        })
    }
    fn delete_files<'a>(&'a self, paths: &'a [AppPathBuf]) -> Answer<'a, Vec<Result<(), VolumeError>>> {
        Box::pin(async move {
            let mut answers = Vec::new();
            for path in paths {
                answers.push(self.delete(path).await);
            }
            answers
        })
    }
});

fn dated(file: &std::path::Path, hours_ago: u64) {
    let when = SystemTime::now() - Duration::from_secs(hours_ago * 3_600);
    std::fs::File::options()
        .write(true)
        .open(file)
        .and_then(|file| file.set_modified(when))
        .expect("takes a date");
}

fn happens(meanwhile: Meanwhile, file: &std::path::Path) {
    let as_long = "x".repeat(std::fs::read(file).expect("it's still there").len());
    match meanwhile {
        Meanwhile::Nothing => return,
        Meanwhile::Saved => std::fs::write(file, as_long).expect("saves"),
        Meanwhile::Replaced => {
            std::fs::remove_file(file).expect("the old one goes");
            rescan_virtual_device();
            std::fs::write(file, as_long).expect("another");
        }
        Meanwhile::Taken => std::fs::remove_file(file).expect("goes"),
    }
    if meanwhile != Meanwhile::Taken {
        dated(file, 1);
    }
    rescan_virtual_device();
}

/// A phone whose `/Documents` holds [`FIRST`] and [`OTHER`], both a day old.
struct Rig {
    device: ConnectedDevice,
    id: VolumeId,
    local: RegisteredLocal,
    phone: Arc<InUse>,
}

impl Rig {
    async fn new(meanwhile: Meanwhile) -> Self {
        let device = connect_virtual_device().await;
        let documents = device.root().join("internal/Documents");
        for file in [FIRST, OTHER] {
            dated(&documents.join(file), 24);
        }
        rescan_virtual_device();
        let phone = Arc::new(InUse {
            phone: Arc::new(volume_for(&device, None).await),
            other: documents.join(OTHER),
            meanwhile: Mutex::new(Some(meanwhile)),
            asked_to_delete: Mutex::default(),
        });
        let id = cmdr_fs::volume::mtp_ids::mtp_volume_id(&device.id, device.storage_id);
        get_volume_manager().register(&id, Arc::clone(&phone) as Arc<dyn Volume>);
        Self {
            device,
            id,
            local: registered_local("mtp-last-look"),
            phone,
        }
    }

    /// Takes `/Documents` off the phone, and answers how many files changed meanwhile, by the completion.
    async fn leaves(&self, way: Way) -> u32 {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
        let sources = vec![app_path!("/Documents").to_owned()];
        let dest = self.local.dir.to_string_lossy().into_owned();
        match way {
            Way::Moved => {
                app_engine()
                    .start_volume_move(
                        sink,
                        self.id.clone(),
                        sources,
                        self.local.volume_id.clone(),
                        dest,
                        VolumeCopyConfig::default(),
                        Initiator::User,
                        None,
                    )
                    .await
                    .expect("the move starts");
            }
            Way::IntoAnArchive => {
                let packing = Arc::new(CollectorEventSink::new());
                let packed = app_engine()
                    .start_volume_compress(
                        Arc::clone(&packing) as Arc<dyn OperationEventSink>,
                        self.id.clone(),
                        sources.clone(),
                        self.local.volume_id.clone(),
                        format!("{dest}/out.zip"),
                        VolumeCopyConfig {
                            remember_originals: true,
                            ..VolumeCopyConfig::default()
                        },
                        None,
                        Initiator::User,
                    )
                    .await
                    .expect("the compress starts");
                changed(&packing).await;
                let config = WriteOperationConfig {
                    packed_by: Some(packed.operation_id),
                    ..WriteOperationConfig::default()
                };
                app_engine()
                    .delete_files_start(sink, sources, config, Some(self.id.clone()), Initiator::User, None)
                    .await
                    .expect("the delete starts");
            }
        }
        changed(&events).await
    }

    fn was_asked_to_delete(&self, file: &str) -> bool {
        let asked = self.phone.asked_to_delete.lock_ignore_poison();
        asked.iter().any(|path| path.wire().ends_with(file))
    }

    async fn unplugged(self) {
        get_volume_manager().unregister(&self.id);
        teardown(self.device).await;
    }
}

/// Waits for the operation to complete, and answers how many files it kept as changed.
async fn changed(events: &CollectorEventSink) -> u32 {
    wait_until_async(Duration::from_secs(20), "the operation settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let complete = events.complete.lock_ignore_poison();
    let done = complete
        .first()
        .unwrap_or_else(|| panic!("it completes: {:?}", events.errors.lock_ignore_poison()));
    done.appeared_during_move.as_ref().map_or(0, |left| left.changed_count)
}

async fn a_changed_original_stays(way: Way) {
    let _guard = device_lock().await;
    for meanwhile in [Meanwhile::Saved, Meanwhile::Replaced] {
        let rig = Rig::new(meanwhile).await;
        let new_bytes = "x".repeat(std::fs::read(&rig.phone.other).expect("there").len());

        let changed = rig.leaves(way).await;

        let what = format!("{way:?}, {meanwhile:?}");
        assert!(rig.was_asked_to_delete(FIRST), "{what}: precondition: the first went");
        assert_eq!(
            std::fs::read_to_string(&rig.phone.other).ok(),
            Some(new_bytes),
            "{what}: it stays"
        );
        assert_eq!(changed, 1, "{what}");
        rig.unplugged().await;
    }
}

/// ❗ Not deleted by its name: whatever turns up there by then is nobody's to take.
async fn an_original_somebody_took_is_left_alone(way: Way) {
    let _guard = device_lock().await;
    let rig = Rig::new(Meanwhile::Taken).await;

    assert_eq!(rig.leaves(way).await, 0, "{way:?}");

    assert!(rig.was_asked_to_delete(FIRST), "{way:?}: precondition: the first went");
    assert!(!rig.was_asked_to_delete(OTHER), "{way:?}");
    rig.unplugged().await;
}

async fn untouched_originals_go_with_their_folder(way: Way) {
    let _guard = device_lock().await;
    let rig = Rig::new(Meanwhile::Nothing).await;

    assert_eq!(rig.leaves(way).await, 0, "{way:?}");

    assert!(!rig.device.root().join("internal/Documents").exists(), "{way:?}");
    rig.unplugged().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_moved_original_changed_on_the_phone_meanwhile_stays() {
    a_changed_original_stays(Way::Moved).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_packed_original_changed_on_the_phone_meanwhile_stays() {
    a_changed_original_stays(Way::IntoAnArchive).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_moved_original_somebody_took_is_left_alone() {
    an_original_somebody_took_is_left_alone(Way::Moved).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_packed_original_somebody_took_is_left_alone() {
    an_original_somebody_took_is_left_alone(Way::IntoAnArchive).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_untouched_originals_go_with_their_folder() {
    untouched_originals_go_with_their_folder(Way::Moved).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_untouched_packed_originals_go_with_their_folder() {
    untouched_originals_go_with_their_folder(Way::IntoAnArchive).await;
}

/// The look that decides whether undoing a move takes the moved copy off the phone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_an_undos_look_sees_what_the_phone_just_saved() {
    let _guard = device_lock().await;
    let rig = Rig::new(Meanwhile::Nothing).await;
    let other = app_path!("/Documents/report.txt");
    let phone = &*rig.phone.phone;
    phone
        .list_directory(app_path!("/Documents"), None)
        .await
        .expect("listed");
    let before = FileLook::at(phone, other).await;
    assert!(before.is_still(&FileLook::at(phone, other).await), "precondition");

    happens(Meanwhile::Saved, &rig.phone.other);

    assert!(!before.is_still(&FileLook::at(phone, other).await));
    rig.unplugged().await;
}
