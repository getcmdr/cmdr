//! What saving an edited file back to a phone rests on: which storages open files by working copy,
//! and a look at a file that the device answers now.

use std::sync::Arc;

use cmdr_fs::app_path;
use cmdr_fs::volume::{Volume, VolumeError};

use super::MtpVolume;
use crate::testing::{connect_fixture, connect_virtual_device, device_lock, test_connection_manager, volume_for};
use crate::virtual_device::{
    rescan_virtual_device, setup_virtual_mtp_device, setup_virtual_mtp_device_without_renames,
};

/// A read-only card, and a device that can't rename, have no way to land a save: their files
/// answer as they always did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_storage_that_can_swap_a_file_opens_by_working_copy() {
    let _guard = device_lock().await;
    let manager = test_connection_manager();
    let phone = connect_virtual_device(manager).await;
    let card = *phone.storage_ids.get(1).expect("a read-only card");
    assert!(volume_for(manager, &phone, None).await.opens_by_working_copy());
    let card = MtpVolume::new(Arc::clone(manager), &phone.id, card, "SD Card");
    assert!(!card.opens_by_working_copy());
    phone.teardown(manager).await;

    let camera = connect_fixture(manager, setup_virtual_mtp_device_without_renames()).await;
    let storage = volume_for(manager, &camera, None).await;
    assert!(!storage.opens_by_working_copy(), "uploads alone don't make a safe save");
    camera.teardown(manager).await;

    let nowhere = MtpVolume::new(Arc::clone(manager), "mtp-not-here-1", 65537, "Test");
    assert!(!nowhere.opens_by_working_copy());
}

/// ❗ The listing cache answers `get_metadata` for five seconds. A save judged by that would go
/// over what the phone just saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_look_sees_what_the_phone_just_saved() {
    let _guard = device_lock().await;
    let manager = test_connection_manager();
    let device = connect_fixture(manager, setup_virtual_mtp_device()).await;
    let volume = volume_for(manager, &device, Some("/Documents")).await;
    let notes = app_path!("/Documents/notes.txt");
    let on_disk = device.root().join("internal/Documents/notes.txt");

    let before = volume.fresh_metadata(notes).await.expect("there");
    let listed = volume.get_metadata(notes).await.expect("there");
    let facts = |row: &cmdr_fs::entry::FileEntry| (row.path.clone(), row.size, row.modified_at, row.inode);
    assert_eq!(facts(&before), facts(&listed), "the same row");

    std::fs::write(&on_disk, "saved on the phone").expect("the phone saves");
    rescan_virtual_device();
    let now = volume.fresh_metadata(notes).await.expect("there");
    assert_eq!(now.size, Some(18));
    assert_eq!(
        volume.get_metadata(notes).await.expect("there").size,
        before.size,
        "why there's a fresh one: this is the cached row"
    );

    // Another object under the name, as an app that saves by replacing leaves it.
    std::fs::remove_file(&on_disk).expect("gone");
    rescan_virtual_device();
    std::fs::write(&on_disk, "and again").expect("a new file");
    rescan_virtual_device();
    let replaced = volume.fresh_metadata(notes).await.expect("there");
    assert_eq!(replaced.size, Some(9));

    std::fs::remove_file(&on_disk).expect("gone");
    rescan_virtual_device();
    assert!(matches!(
        volume.fresh_metadata(notes).await,
        Err(VolumeError::NotFound(_))
    ));
    let root = volume.fresh_metadata(app_path!("/")).await.expect("the root");
    assert!(root.is_directory);
    device.teardown(manager).await;
}

/// ❗ A move off a phone asks about each of its originals, so one look may cost no more than its own
/// `GetObjectInfo`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_looks_share_one_storage_lookup_and_no_listing() {
    let _guard = device_lock().await;
    let manager = test_connection_manager();
    let device = connect_virtual_device(manager).await;
    let volume = volume_for(manager, &device, Some("/Documents")).await;
    let listings = manager.wire_listing_count(&device.id).await;

    for _ in 0..3 {
        volume
            .fresh_metadata(app_path!("/Documents/notes.txt"))
            .await
            .expect("there");
    }

    assert_eq!(manager.storage_lookup_count(&device.id).await, 1);
    assert_eq!(manager.wire_listing_count(&device.id).await, listings);
    device.teardown(manager).await;
}
