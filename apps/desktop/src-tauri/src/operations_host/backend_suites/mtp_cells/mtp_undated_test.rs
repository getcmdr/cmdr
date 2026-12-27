//! The originals a move leaves on a device that dates nothing, deleted once a person says so (#2552),
//! over MTP to a virtual device. The rules are the engine's (`crates/cmdr-operations/src/undated_originals_tests.rs`);
//! what counts here is that a phone's own answers tell a replaced file, and a phone plugged in again.
//!
//! The device passes on the dates of the files behind it, and one from 1970-01-01 at 00:00 is no date.

use std::sync::Arc;
use std::time::SystemTime;

use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::VolumeId;
use cmdr_mtp::virtual_device::rescan_virtual_device;
use cmdr_mtp::{DeviceWatch, MtpDisconnectReason};
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{OperationEventSink, UndatedOriginalsAnswer, UndatedOriginalsOutcome, VolumeCopyConfig};

use super::super::adb_transfer_test::{RegisteredLocal, registered_local};
use crate::mtp::connection_manager;
use crate::mtp::test_support::{ConnectedDevice, connect_virtual_device, device_lock, teardown, volume_for};
use crate::operations_host::app_engine;
use crate::volume_registry::get_volume_manager;

const FILES: [&str; 2] = ["notes.txt", "report.txt"];

/// A phone whose `/Documents` holds [`FILES`] alone, none of them dated, and a folder to move them to.
struct Phone {
    device: ConnectedDevice,
    id: VolumeId,
    local: RegisteredLocal,
}

impl Phone {
    async fn new(what: &str) -> Self {
        let device = connect_virtual_device().await;
        let id = cmdr_fs::volume::mtp_ids::mtp_volume_id(&device.id, device.storage_id);
        let phone = Self {
            device,
            id,
            local: registered_local(what),
        };
        for file in FILES {
            phone.date_nothing(file);
        }
        rescan_virtual_device();
        let volume = volume_for(&phone.device, None).await;
        get_volume_manager().register(&phone.id, Arc::new(volume));
        phone
    }

    fn on_disk(&self, file: &str) -> std::path::PathBuf {
        self.device.root().join("internal/Documents").join(file)
    }

    fn date_nothing(&self, file: &str) {
        std::fs::File::options()
            .write(true)
            .open(self.on_disk(file))
            .and_then(|file| file.set_modified(SystemTime::UNIX_EPOCH))
            .expect("takes a date");
    }

    /// Moves `/Documents` off the phone, which only copies it, and answers the move's id.
    async fn moves_off(&self) -> OperationId {
        let events = Arc::new(CollectorEventSink::new());
        let started = app_engine()
            .start_volume_move(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                self.id.clone(),
                vec![app_path!("/Documents").to_owned()],
                self.local.volume_id.clone(),
                self.local.dir.to_string_lossy().into_owned(),
                VolumeCopyConfig::default(),
                Initiator::User,
                None,
            )
            .await
            .expect("the move starts");
        settled(&events).await;
        let complete = events.complete.lock_ignore_poison();
        let left = complete
            .first()
            .unwrap_or_else(|| panic!("it completes: {:?}", events.errors.lock_ignore_poison()))
            .appeared_during_move
            .as_ref();
        assert_eq!(left.map(|left| left.undated_count), Some(2), "precondition: both wait");
        for file in FILES {
            assert!(self.on_disk(file).exists() && self.local.dir.join("Documents").join(file).exists());
        }
        OperationId::from_wire(started.operation_id)
    }

    /// Answers Delete, and hands back how many stayed.
    async fn deletes(&self, moved: &OperationId) -> u32 {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
        let outcome = app_engine().answer_undated_originals(sink, moved, UndatedOriginalsAnswer::Delete);
        assert!(
            matches!(outcome, UndatedOriginalsOutcome::Deleting { .. }),
            "{outcome:?}"
        );
        settled(&events).await;
        let complete = events.complete.lock_ignore_poison();
        let done = complete
            .first()
            .unwrap_or_else(|| panic!("it completes: {:?}", events.errors.lock_ignore_poison()));
        done.appeared_during_move.as_ref().map_or(0, |left| left.unproven_count)
    }

    async fn unplugged(self) {
        get_volume_manager().unregister(&self.id);
        teardown(self.device).await;
    }
}

async fn settled(events: &CollectorEventSink) {
    wait_until_async(std::time::Duration::from_secs(20), "the operation settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_undated_originals_go_once_the_person_says_so() {
    let _guard = device_lock().await;
    let phone = Phone::new("mtp-undated").await;
    let moved = phone.moves_off().await;

    assert_eq!(phone.deletes(&moved).await, 0);

    assert!(
        !phone.device.root().join("internal/Documents").exists(),
        "with its folder"
    );
    for file in FILES {
        assert!(phone.local.dir.join("Documents").join(file).exists());
    }
    phone.unplugged().await;
}

/// ❗ Cmdr's listing of the folder is a moment old, and shows the file that was there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_file_that_took_an_undated_ones_name_stays() {
    let _guard = device_lock().await;
    let phone = Phone::new("mtp-undated-replaced").await;
    let moved = phone.moves_off().await;
    let volume = get_volume_manager().get(&phone.id).expect("registered");
    volume
        .list_directory(app_path!("/Documents"), None)
        .await
        .expect("the pane lists it");

    let replaced = phone.on_disk(FILES[1]);
    let as_long = "x".repeat(std::fs::read(&replaced).expect("there").len());
    std::fs::remove_file(&replaced).expect("gone");
    rescan_virtual_device();
    std::fs::write(&replaced, &as_long).expect("another");
    phone.date_nothing(FILES[1]);
    rescan_virtual_device();

    assert_eq!(phone.deletes(&moved).await, 1);

    assert!(!phone.on_disk(FILES[0]).exists());
    assert_eq!(std::fs::read_to_string(&replaced).expect("it stays"), as_long);
    phone.unplugged().await;
}

/// The same phone plugged in again numbers its files anew, and so does another one of its model.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn virtual_mtp_a_phone_plugged_in_again_keeps_its_undated_originals() {
    let _guard = device_lock().await;
    let phone = Phone::new("mtp-undated-replugged").await;
    let moved = phone.moves_off().await;
    let _ = connection_manager()
        .disconnect(&phone.device.id, MtpDisconnectReason::Removed)
        .await; // unplugged already is unplugged
    connection_manager()
        .connect(&phone.device.id, DeviceWatch::Off)
        .await
        .expect("the phone is back");
    assert!(
        get_volume_manager().get(&phone.id).is_some(),
        "precondition: the app's wiring registers it"
    );

    assert_eq!(phone.deletes(&moved).await, 2);

    for file in FILES {
        assert!(phone.on_disk(file).exists(), "{file}");
    }
    phone.unplugged().await;
}
