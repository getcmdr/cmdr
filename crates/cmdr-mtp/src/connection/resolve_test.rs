//! Path → handle resolution when the path cache doesn't know the path.
//!
//! The cache only knows what some listing put there, and a path reaches an op by
//! many routes that never listed its parent: a pane restored after a reconnect, a
//! search result, a go-to-path, or a pane still showing a file another op already
//! removed. Every one of those used to fail as an untyped "path not in cache", so
//! the user read a generic failure instead of either a working copy or a clear
//! "already moved or deleted".
//!
//! Two halves, both pinned here: a miss re-lists the parent chain and carries on,
//! and a path the device really doesn't hold answers the TYPED
//! `MtpConnectionError::ObjectNotFound` carrying the path that was asked for.

use crate::connection::{MTP_READ_PACING, MtpConnectionError};
use crate::testing::{connect_virtual_device, device_lock, test_connection_manager};

/// A read of a file whose folder nobody listed heals the cache and succeeds.
///
/// `/DCIM/Burst` is two levels below the primed root, so this covers a heal that
/// has to walk more than one missing ancestor.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_below_folders_nobody_listed_heals_and_succeeds() {
    let _guard = device_lock().await;
    let device = connect_virtual_device(test_connection_manager()).await;
    let expected = std::fs::metadata(device.root().join("internal/DCIM/Burst/burst-001.jpg"))
        .expect("the fixture seeds burst-001.jpg")
        .len();

    let session = test_connection_manager()
        .open_read_session(
            &device.id,
            device.storage_id,
            "/DCIM/Burst/burst-001.jpg",
            0,
            MTP_READ_PACING,
        )
        .await;

    match session {
        Ok(session) => assert_eq!(session.total_size(), expected, "the heal must resolve the right object"),
        Err(e) => panic!("a path whose folders were never listed must heal, got {e:?}"),
    }

    device.teardown(test_connection_manager()).await;
}

/// Acting again on a file an earlier op already deleted answers the typed
/// not-found, naming the file. This is the stale-pane repeat delete from the
/// field: the pane still showed the file, so the user deleted it twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_object_already_deleted_answers_object_not_found_with_its_path() {
    let _guard = device_lock().await;
    let device = connect_virtual_device(test_connection_manager()).await;
    let manager = test_connection_manager();
    manager
        .list_directory(&device.id, device.storage_id, "/Documents")
        .await
        .expect("listing the folder the pane shows");
    manager
        .delete_object(&device.id, device.storage_id, "/Documents/report.txt")
        .await
        .expect("the first delete removes the file");

    let again = manager
        .delete_object(&device.id, device.storage_id, "/Documents/report.txt")
        .await;
    assert!(
        matches!(&again, Err(MtpConnectionError::ObjectNotFound { path, .. }) if path == "/Documents/report.txt"),
        "a second delete of a gone file must be the typed not-found naming it, got {again:?}"
    );

    let read = manager
        .open_read_session(
            &device.id,
            device.storage_id,
            "Documents/report.txt",
            0,
            MTP_READ_PACING,
        )
        .await;
    assert!(
        matches!(&read, Err(MtpConnectionError::ObjectNotFound { path, .. }) if path == "/Documents/report.txt"),
        "a copy of a gone file must be the typed not-found too, whichever spelling it arrives in, got {:?}",
        read.err()
    );

    device.teardown(test_connection_manager()).await;
}

/// A path under a folder that doesn't exist is not-found for the path ASKED
/// about, not for the missing folder: the user acted on the file, so the message
/// names the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_under_a_missing_folder_is_not_found_for_the_path_asked_about() {
    let _guard = device_lock().await;
    let device = connect_virtual_device(test_connection_manager()).await;

    let outcome = test_connection_manager()
        .delete_object(&device.id, device.storage_id, "/Nowhere/ghost.txt")
        .await;
    assert!(
        matches!(&outcome, Err(MtpConnectionError::ObjectNotFound { path, .. }) if path == "/Nowhere/ghost.txt"),
        "got {outcome:?}"
    );

    device.teardown(test_connection_manager()).await;
}

/// A folder 150 levels below anything listed resolves on the stack an MTP op
/// really runs on, a 2 MiB tokio worker (#1541): the heal lists each missing
/// ancestor from one loop. A heal that resolved each parent by nesting the next
/// listing overflowed it near 90 levels in a debug build (macOS 27, this cell
/// at 400 levels, 2026-11-27). Deeper costs this cell more than it proves: the
/// virtual phone's listing slows with depth, so 400 levels took 17 s.
#[cfg(unix)] // Windows' debug frames are larger; the walk is the same code there.
#[test]
fn a_folder_150_levels_below_anything_listed_heals_on_a_workers_stack() {
    const DEPTH: usize = 150;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(2 * 1024 * 1024)
        .enable_all()
        .build()
        .unwrap();
    let listed = runtime
        .block_on(runtime.spawn(async {
            let _guard = device_lock().await;
            let fixture = crate::virtual_device::setup_virtual_mtp_device();
            let spine = format!("Deep{}", "/d".repeat(DEPTH));
            let bottom = fixture.root().join("internal").join(&spine);
            std::fs::create_dir_all(&bottom).unwrap();
            std::fs::write(bottom.join("bottom.bin"), vec![0; 11]).unwrap();
            let manager = test_connection_manager();
            let device = crate::testing::connect_fixture(manager, fixture).await;
            let listed = manager
                .list_directory(&device.id, device.storage_id, &format!("/{spine}"))
                .await;
            device.teardown(manager).await;
            listed
        }))
        .expect("the heal ends without overflowing its stack");

    let names: Vec<String> = listed
        .expect("the heal finds the folder")
        .into_iter()
        .map(|e| e.name.wire().into_owned())
        .collect();
    assert_eq!(names, ["bottom.bin"]);
}

/// The other direction, handle → path, as the index's live feed asks it: an object whose
/// device name holds an escape-range code point (a literal U+10FEFF) comes back in the
/// app's spelling of its row, through MTP's own alphabet (UTF-16 units), ❌ never as the literal
/// storage path, which read as app text is a live escape for the byte `0xFF` (#1355). So the index
/// keys the object as the walk did and refreshes the folder the pane keys.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_index_feed_spells_a_device_name_as_the_app_spells_its_row() {
    use cmdr_fs::app_path::{AppPathBuf, Namer, PathFlavor};

    let _guard = device_lock().await;
    let manager = test_connection_manager();
    let device = connect_virtual_device(manager).await;
    let listed = "/x\u{10FEFF}";
    let created = manager
        .create_folder(&device.id, device.storage_id, "/", &listed[1..])
        .await
        .expect("creating the folder on the device");

    let resolved = manager
        .resolve_object_for_index(&device.id, device.storage_id, created.handle)
        .await;
    device.teardown(manager).await;

    let resolved = resolved.expect("the handle resolves");
    assert_eq!(
        resolved.path,
        AppPathBuf::from_native_text(listed, Namer::Units, PathFlavor::Posix).expect("an app path"),
        "the app's spelling of the folder's row"
    );
    assert_eq!(resolved.path.native_text_in(Namer::Units).as_deref(), Some(listed));
    assert!(resolved.is_directory);
}
