//! Archives on a live server where the APP's part is what's under test: its registry
//! routing a path inside a `.zip` on the server, an edit whose engine asks that registry
//! which archive it writes, and the dialog's "is this name taken?" commands before a
//! compress. A registry double routes nothing, so it would pass where the real one breaks.
//!
//! The rest of each backend's archive cells need no registry:
//! `crates/cmdr-operations/tests/backend_suites/*_archive_integration_test.rs`. One file
//! for all three servers, since each cell is a delegation; the lane finds them by their
//! `smb_integration_` / `sftp_integration_` / `webdav_integration_` prefix.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::volume::Volume;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{ConflictResolution, OperationEventSink};

use super::network_archive_test_support::{await_archive_op, compress_onto, read_server_zip, seed_zip, seed_zip_at};
use super::network_look_alike_test_support::{CAFE_NFC, CAFE_NFD, RESUME_NFC, RESUME_NFD, assert_composes_new_names};
use super::network_safety_test_support::Registered;
use super::network_semantics_test_support::{local_volume, names_in, seed};
use super::network_transfer_test_support::{assert_no_staging_litter, clean_deep};
use super::suite_host::{suite_engine, volumes};
use super::{sftp_test_support, smb_test_support, webdav_test_support};

/// The parent-aware routing predicate sees a zip-INNER path on the server (the
/// `std::fs`-only one would say no), and the `.zip` itself stays a plain file.
async fn a_zip_inner_path_on_the_server_routes_as_inside_the_archive(remote: Arc<dyn Volume>, dir: PathBuf) {
    use cmdr_fs::app_path::RelativeAppPath;

    let (_zip_path, seeded) = seed_zip_at(remote.as_ref(), &dir).await;
    let registered = Registered::new(&remote, "zip-routing");
    // A pane names the zip absolutely, under the volume's root; the fixtures spell
    // their scratch dir relative to it (`cmdr-test-…`), which no route can place.
    let zip = match seeded.to_canonical() {
        Ok(_) => seeded,
        Err(_) => remote
            .root()
            .join_relative(RelativeAppPath::new(&seeded.wire()).expect("a relative scratch path"))
            .expect("joins under the root"),
    };
    let inner = zip
        .join_relative(RelativeAppPath::new("dir/drop.txt").expect("a relative path"))
        .expect("joins under the zip");

    assert!(
        volumes().path_is_inside_archive(&registered.id, &inner).await,
        "a zip-inner path on the server must route to the archive-edit driver"
    );
    assert!(
        !volumes().path_is_inside_archive(&registered.id, &zip).await,
        "the `.zip` itself is a plain file, not archive-inner"
    );

    clean_deep(remote.as_ref(), &dir).await;
    registered.leave();
}

/// Local files COPIED INTO a zip on the server: the new entries join the old
/// ones, and the result re-reads off the server as a valid archive.
async fn local_files_copied_into_a_zip_on_the_server_join_it(remote: Arc<dyn Volume>, dir: PathBuf) {
    let zip_path = seed_zip(remote.as_ref(), &dir).await;
    let registered = Registered::new(&remote, "zip-copy-into");
    let (_local_dir, local) = local_volume("zip-copy-into");
    seed(
        local.as_ref(),
        Path::new(""),
        &[("new.txt", b"fresh"), ("folder/deep.txt", b"deep")],
    )
    .await;

    let events = Arc::new(CollectorEventSink::new());
    suite_engine()
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            local,
            vec![PathBuf::from("new.txt"), PathBuf::from("folder")],
            zip_path.clone(),
            registered.id.clone(),
            ConflictResolution::Stop,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start the copy into the remote zip");
    await_archive_op(&events, "the copy into the remote zip").await;

    let back = read_server_zip(remote.as_ref(), &zip_path).await;
    assert_eq!(back.get("keep.txt").map(Vec::as_slice), Some(&b"keep me"[..]));
    assert_eq!(
        back.get("dir/drop.txt").map(Vec::as_slice),
        Some(&b"delete me from the server"[..]),
        "the entries the zip already had survive"
    );
    assert_eq!(back.get("new.txt").map(Vec::as_slice), Some(&b"fresh"[..]));
    assert_eq!(
        back.get("folder/deep.txt").map(Vec::as_slice),
        Some(&b"deep"[..]),
        "a folder lands with its structure"
    );
    assert_no_staging_litter(remote.as_ref(), &dir, "a copy into a remote zip").await;

    clean_deep(remote.as_ref(), &dir).await;
    registered.leave();
}

/// A compress onto a name the server holds in the other Unicode spelling: the
/// dialog's probe (`destination_exists`) says it's there, `path_exists` stays
/// byte-exact, and the compress replaces THAT archive in place, so the folder
/// ends with one entry in the server's spelling. A NEW archive's name then lands
/// composed.
async fn a_compress_replaces_a_look_alike_archive_in_place(remote: Arc<dyn Volume>, dir: PathBuf) {
    use crate::commands::file_system::{destination_exists, path_exists};

    let zip_nfc = CAFE_NFC.replace(".txt", ".zip");
    let zip_nfd = CAFE_NFD.replace(".txt", ".zip");
    seed(remote.as_ref(), &dir, &[(&zip_nfc, b"THEIR ARCHIVE")]).await;
    let registered = Registered::new(&remote, "compress-look-alike");

    let asked = dir.join(&zip_nfd).display().to_string();
    let there = destination_exists(Some(registered.id.clone()), asked.clone()).await;
    assert!(there.data && !there.timed_out, "the dialog must warn: {there:?}");
    let exact = path_exists(Some(registered.id.clone()), asked).await;
    assert!(
        !exact.data && !exact.timed_out,
        "path_exists stays byte-exact: {exact:?}"
    );

    let (local_dir, local) = local_volume("compress-look-alike");
    seed(local.as_ref(), Path::new(""), &[("one.txt", b"first")]).await;
    compress_onto(
        &local,
        vec![local_dir.join("one.txt")],
        dir.join(&zip_nfd),
        &registered.id,
    )
    .await;

    assert_eq!(
        names_in(remote.as_ref(), &dir).await,
        vec![zip_nfc.clone()],
        "❗ one archive, in the server's spelling"
    );
    let back = read_server_zip(remote.as_ref(), &dir.join(&zip_nfc)).await;
    assert_eq!(
        back.get("one.txt").map(Vec::as_slice),
        Some(&b"first"[..]),
        "the archive the server held is replaced by the new zip in place"
    );

    let resume_nfd = RESUME_NFD.replace(".txt", ".zip");
    let new_there = destination_exists(Some(registered.id.clone()), dir.join(&resume_nfd).display().to_string()).await;
    assert!(
        !new_there.data && !new_there.timed_out,
        "a free name reads free: {new_there:?}"
    );
    compress_onto(
        &local,
        vec![local_dir.join("one.txt")],
        dir.join(&resume_nfd),
        &registered.id,
    )
    .await;
    assert_composes_new_names(remote.as_ref());
    let mut expected = vec![zip_nfc.clone(), RESUME_NFC.replace(".txt", ".zip")];
    expected.sort();
    assert_eq!(
        names_in(remote.as_ref(), &dir).await,
        expected,
        "❗ a new archive lands beside it, composed"
    );

    clean_deep(remote.as_ref(), &dir).await;
    registered.leave();
}

// ── Cells ────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_archive_routing_detection() {
    let (remote, dir) = smb_test_support::fixture().await;
    a_zip_inner_path_on_the_server_routes_as_inside_the_archive(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_local_files_copied_into_a_zip_on_the_share_join_it() {
    let (remote, dir) = smb_test_support::fixture().await;
    local_files_copied_into_a_zip_on_the_server_join_it(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_compress_replaces_a_look_alike_archive_in_place_and_names_new_ones_composed() {
    let (remote, dir) = smb_test_support::fixture().await;
    a_compress_replaces_a_look_alike_archive_in_place(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_zip_inner_path_on_the_server_routes_as_inside_the_archive() {
    let (remote, dir) = sftp_test_support::fixture("zip-routing").await;
    a_zip_inner_path_on_the_server_routes_as_inside_the_archive(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_local_files_copied_into_a_zip_on_the_server_join_it() {
    let (remote, dir) = sftp_test_support::fixture("zip-copy-into").await;
    local_files_copied_into_a_zip_on_the_server_join_it(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_compress_replaces_a_look_alike_archive_in_place() {
    let (remote, dir) = sftp_test_support::fixture("compress-look-alike").await;
    a_compress_replaces_a_look_alike_archive_in_place(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_zip_inner_path_on_the_server_routes_as_inside_the_archive() {
    let (remote, dir) = webdav_test_support::fixture().await;
    a_zip_inner_path_on_the_server_routes_as_inside_the_archive(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_local_files_copied_into_a_zip_on_the_server_join_it() {
    let (remote, dir) = webdav_test_support::fixture().await;
    local_files_copied_into_a_zip_on_the_server_join_it(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_compress_replaces_a_look_alike_archive_in_place() {
    let (remote, dir) = webdav_test_support::fixture().await;
    a_compress_replaces_a_look_alike_archive_in_place(remote, dir).await;
}
