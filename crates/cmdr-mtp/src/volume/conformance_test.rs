//! The shared `Volume` conformance promises, asserted against a virtual MTP
//! device.
//!
//! These live apart from `volume_impl_test.rs` because they assert something
//! different in kind: not how this backend behaves, but that it keeps the
//! contracts `cmdr_fs::volume::conformance` holds EVERY backend to.
//! `delete_test.rs` is the third sibling — the non-recursion contract needs
//! enough MTP-specific scaffolding (the manager's own refusal) to earn its own file. The
//! SMB twin is `cmdr-smb`'s `volume::conformance_test`.

use crate::testing::{ConnectedDevice, connect_virtual_device, device_lock, test_connection_manager, volume_for};
use crate::volume::MtpVolume;
use crate::volume::test_paths::child;
use cmdr_fs::volume::Volume as _;

/// A connected device and a volume over its writable storage, with `primed`
/// listed as well as the root.
async fn connect_primed_volume(primed: Option<&str>) -> (ConnectedDevice, MtpVolume) {
    let device = connect_virtual_device(test_connection_manager()).await;
    let volume = volume_for(test_connection_manager(), &device, primed).await;
    (device, volume)
}

/// The shared `Volume::rename` no-clobber assertion, over a real `MtpVolume`.
///
/// MTP is the backend with no protocol-level exclusivity to lean on: PTP has no
/// rename-if-absent, so the refusal is a hand-written `exists` probe in front of
/// `rename_object` and nothing but this assertion would notice it going away. It
/// wouldn't even leave a visible collision behind: the protocol happily hosts two
/// siblings with the same name, and the virtual device's rename is a
/// `std::fs::rename`, which replaces the destination and answers OK. Why the
/// probe can't be anything tighter: `mtp/volume_impl.rs`, on the guard itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rename_honors_the_shared_no_clobber_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(Some("/Documents")).await;

    cmdr_fs::volume::conformance::assert_rename_refuses_an_existing_destination(
        &volume,
        cmdr_fs::app_path!("/Documents/report.txt"),
        cmdr_fs::app_path!("/Documents/notes.txt"),
    )
    .await;

    device.teardown(test_connection_manager()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_write_honors_the_shared_early_refusal_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(Some("/Documents")).await;

    cmdr_fs::volume::conformance::assert_unknown_write_is_refused_before_io(
        &volume,
        cmdr_fs::app_path!("/Documents/notes.txt"),
        b"Meeting notes: discuss MTP E2E test strategy.\n",
    )
    .await;

    device.teardown(test_connection_manager()).await;
}

/// The shared `Volume::create_file` no-clobber assertion, over a real `MtpVolume`: a new
/// file onto a taken name refuses, leaves the file alone, and adds no twin beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_file_honors_the_shared_no_clobber_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(Some("/Documents")).await;
    let count = async |volume: &MtpVolume| {
        volume
            .list_directory(cmdr_fs::app_path!("/Documents"), None)
            .await
            .expect("list")
            .len()
    };
    let before = count(&volume).await;

    cmdr_fs::volume::conformance::assert_create_file_refuses_to_clobber(
        &volume,
        cmdr_fs::app_path!("/Documents/notes.txt"),
        b"other bytes",
    )
    .await;
    assert_eq!(count(&volume).await, before, "a refused create adds no same-named item");

    device.teardown(test_connection_manager()).await;
}

/// A new file lands whole on a free name, under the device path and under the `mtp://` one a
/// pane sends, and an empty one is a file too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_created_file_holds_its_bytes() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(Some("/Documents")).await;
    let from_a_pane = child(&child(volume.root(), "Documents"), "pasted.txt");

    for (path, content) in [
        (cmdr_fs::app_path!("/Documents/pasted (1).txt").to_owned(), &b"one"[..]),
        (from_a_pane, &b"two, longer"[..]),
        (cmdr_fs::app_path!("/Documents/empty.txt").to_owned(), &b""[..]),
    ] {
        volume.create_file(&path, content).await.expect("the name is free");
        let mut stream = volume.open_read_stream(&path).await.expect("open what landed");
        let mut landed = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            landed.extend(chunk.expect("read what landed"));
        }
        assert_eq!(landed, content, "{}", path.wire());
    }

    device.teardown(test_connection_manager()).await;
}

/// A phone that re-keyed the folder since it was listed (Android's media rescan) refuses the
/// first upload before a byte lands; the create heals the handle and lands, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_created_file_lands_after_the_device_rekeyed_its_folder() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(Some("/Documents")).await;
    crate::virtual_device::rekey_virtual_object(
        crate::virtual_device::VIRTUAL_DEVICE_SERIAL,
        std::path::Path::new("Documents"),
    )
    .expect("/Documents was listed, so it can be re-keyed");

    volume
        .create_file(cmdr_fs::app_path!("/Documents/pasted.txt"), b"pasted")
        .await
        .expect("lands on the second try");

    let rows = volume
        .list_directory(cmdr_fs::app_path!("/Documents"), None)
        .await
        .expect("list");
    assert_eq!(rows.iter().filter(|row| row.name == "pasted.txt").count(), 1);

    device.teardown(test_connection_manager()).await;
}

/// The shared `Volume::create_directory_all` honesty assertion, over a real
/// `MtpVolume` — the backend the honesty question was written for.
///
/// MTP is the one that answers `create_directory_errors_on_existing_dir() ==
/// false`, so the trait's default walk can't learn "it was already there" from a
/// collision error; it has to learn it from the `exists` probe it runs first. If
/// that probe were ever dropped as redundant, `create_folder` would make a
/// SECOND `Documents` beside the first and the walk would report `Created` — and
/// the transfer driver would then skip every destination conflict probe inside a
/// folder full of the user's files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_directory_all_honors_the_shared_honesty_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(None).await;

    cmdr_fs::volume::conformance::assert_create_directory_all_reports_an_existing_dir_honestly(
        &volume,
        cmdr_fs::app_path!("/Documents"),
    )
    .await;

    device.teardown(test_connection_manager()).await;
}

/// The shared file-in-the-way assertion, over a real `MtpVolume`.
///
/// MTP addresses a new folder by its parent's object handle, so nothing in the
/// protocol says "that parent isn't a folder" in a way the walk could read. The
/// walk has to ask what it found.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_directory_all_honors_the_shared_file_in_the_way_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(Some("/Documents")).await;

    cmdr_fs::volume::conformance::assert_create_directory_all_refuses_a_file_in_the_way(
        &volume,
        cmdr_fs::app_path!("/Documents/notes.txt"),
    )
    .await;

    device.teardown(test_connection_manager()).await;
}

/// The shared dates claim: rows carry the device's capture date as created,
/// which `supported_dates` claims, and never an added date.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listing_dates_honor_the_shared_claim_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(Some("/Documents")).await;

    cmdr_fs::volume::conformance::assert_listing_dates_are_claimed(&volume, cmdr_fs::app_path!("/Documents")).await;

    device.teardown(test_connection_manager()).await;
}

/// The shared writability-declaration assertion: `is_writable()` and what the
/// device actually accepts say the same thing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn is_writable_honors_the_shared_declaration_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(None).await;

    cmdr_fs::volume::conformance::assert_writability_matches_the_mutations_offered(
        &volume,
        cmdr_fs::app_path!("/scratch"),
    )
    .await;

    device.teardown(test_connection_manager()).await;
}

/// The shared export-handshake assertion, over a real `MtpVolume`: bytes come
/// back through bounded `GetPartialObject64` windows, and `supports_export()`
/// says so.
///
/// Seeded through the device's BACKING DIR plus a rescan, so the read is judged
/// against bytes this backend didn't upload itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn export_honors_the_shared_handshake_contract() {
    let _guard = device_lock().await;
    let content = b"the bytes a copy would move";
    let fixture = crate::virtual_device::setup_virtual_mtp_device();
    std::fs::write(fixture.root().join("internal/exported.txt"), content).expect("seed the file on the device");
    crate::virtual_device::rescan_virtual_device();
    let device = crate::testing::connect_fixture(test_connection_manager(), fixture).await;
    let volume = volume_for(test_connection_manager(), &device, None).await;

    cmdr_fs::volume::conformance::assert_export_matches_the_bytes_offered(
        &volume,
        cmdr_fs::app_path!("/exported.txt"),
        content,
    )
    .await;

    device.teardown(test_connection_manager()).await;
}

/// The shared date assertions, over a real `MtpVolume`: an upload carries the
/// source's date in its ObjectInfo, and a read reports the device's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_keeps_the_source_date_per_the_shared_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(Some("/Documents")).await;

    let dated = cmdr_fs::app_path!("/Documents/dated.txt");
    cmdr_fs::volume::conformance::assert_write_from_stream_keeps_the_source_date(
        &volume,
        dated,
        std::time::Duration::ZERO,
    )
    .await;
    cmdr_fs::volume::conformance::assert_read_stream_reports_the_listed_date(&volume, dated).await;
    cmdr_fs::volume::conformance::assert_landed_time_agrees_with_get_metadata(
        &volume,
        cmdr_fs::app_path!("/Documents/landed.txt"),
    )
    .await;

    device.teardown(test_connection_manager()).await;
}

/// The shared `NotFound`-payload assertion, over a real `MtpVolume`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn not_found_honors_the_shared_path_payload_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(None).await;

    cmdr_fs::volume::conformance::assert_not_found_carries_the_path(&volume, cmdr_fs::app_path!("/no-such-file.txt"))
        .await;

    device.teardown(test_connection_manager()).await;
}

/// The shared conflict-scan assertion, over a real `MtpVolume`: a destination
/// the paste would create answers "nothing clashes", not the `NotFound` the
/// cache-aware listing hands back for a path it can't resolve.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflict_scan_honors_the_shared_missing_destination_contract() {
    let _guard = device_lock().await;
    let (device, volume) = connect_primed_volume(None).await;

    cmdr_fs::volume::conformance::assert_conflict_scan_reads_a_missing_destination_as_empty(
        &volume,
        cmdr_fs::app_path!("/not-created-yet"),
    )
    .await;

    device.teardown(test_connection_manager()).await;
}
