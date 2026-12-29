//! Real copies between a local disk and a live SFTP server, driven through the
//! app's own `copy_between_volumes`.
//!
//! ❗ **The point is the entry point.** `cmdr-sftp`'s own Docker suite exercises
//! every method the copy engine calls, and it was fully green while both
//! directions of an actual copy were broken in the app: one on a capability
//! predicate the crate never states (`supports_export`), the other on a
//! pre-flight check that read the backend's honest "I can't measure free space"
//! as "there's no room". Neither is reachable from inside the crate, because
//! neither lives there. So these cells start where the transfer dialog starts.
//!
//! Every cell checksums the bytes at BOTH ends. A copy that lands a file of the
//! right length full of the wrong bytes is a data-loss bug that an `exists()`
//! assertion reports as a pass.
//!
//! The scenarios themselves live in `network_transfer_test_support.rs`, shared
//! with the WebDAV suite so a claim can't hold on one backend and quietly rot on
//! the other. The cells stay here because the integration lane selects them by
//! the `sftp_integration_` name prefix.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::volume::Volume;

use super::network_dates_test_support::{
    a_copy_off_the_server_keeps_the_source_date, a_copy_onto_the_server_keeps_the_source_date,
    copied_folders_off_the_server_keep_their_dates, copied_folders_onto_the_server_keep_their_dates,
};
use super::network_transfer_test_support::{
    a_cancelled_upload_leaves_nothing_behind, a_copy_of_only_some_files_lands_only_those,
    a_directory_tree_lands_intact_off_the_server, a_directory_tree_lands_intact_on_the_server,
    a_pre_existing_destination_still_probes_each_name, an_overwrite_answer_replaces_the_destination_bytes,
    awkward_names_survive_a_round_trip, clean_deep, read_all, run_copy, self_describing_bytes, sha256,
};
use super::sftp_test_support::{SftpFixture, fixture, fixture_on};
use cmdr_fs::testing::TestDir;
use cmdr_local::LocalPosixVolume;

/// Big enough to cross the read and write windows rather than ride in one
/// request, so reassembly and offset bookkeeping are actually exercised.
const PAYLOAD_BYTES: usize = 700_000;

/// Copy OFF the server: the direction `supports_export()` gates.
///
/// Before that predicate was stated, this never started at all — `copy_between_volumes`
/// refused it synchronously and logged nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_copying_off_a_server_lands_every_byte() {
    let (remote, dir) = fixture("app-copy-from").await;

    let content = self_describing_bytes(PAYLOAD_BYTES, "downloaded.bin");
    let remote_file = dir.join("downloaded.bin");
    remote
        .create_file(&cmdr_operations::testing::app_path_of(&remote_file), &content)
        .await
        .expect("seed the file on the server");

    // The checksum at the SOURCE end, taken off the server itself rather than
    // from the buffer we wrote, so a bad seed can't make a bad copy look good.
    let source_digest = sha256(&read_all(remote.as_ref(), &remote_file).await);
    assert_eq!(source_digest, sha256(&content), "the fixture seed must round-trip");

    let local_dir = TestDir::new("sftp_copy_off_server");
    let local: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "Local",
        &*local_dir,
        super::suite_host::volume_host(),
    ));

    run_copy(
        "copy-off-sftp",
        Arc::clone(&remote),
        vec![remote_file.clone()],
        Arc::clone(&local),
        PathBuf::from(""),
    )
    .await;

    let landed = read_all(local.as_ref(), Path::new("downloaded.bin")).await;
    assert_eq!(landed.len(), content.len(), "the copy landed the wrong number of bytes");
    assert_eq!(
        sha256(&landed),
        source_digest,
        "the bytes on local disk must checksum to what the server holds"
    );

    clean_deep(remote.as_ref(), &dir).await;
}

/// Copy ONTO a server that can't report free space: the direction the
/// free-space pre-flight killed.
///
/// A server without `statvfs@openssh.com` answers `get_space_info` with
/// `NotSupported`, and the pre-flight used to propagate that as a failure, so
/// every copy in died after roughly half a second with a message that named
/// neither the check nor the reason. The sparse fixture is that server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_copying_onto_a_server_lands_every_byte() {
    let (remote, dir) = fixture_on(SftpFixture::NoPosixRename, "app-copy-to").await;

    // ❗ The destination really can't answer the space question, which is the
    // whole point of this cell.
    assert!(
        matches!(
            remote.get_space_info().await,
            Err(cmdr_fs::volume::VolumeError::NotSupported)
        ),
        "this cell only means something while the server can't report free space"
    );

    let content = self_describing_bytes(PAYLOAD_BYTES, "uploaded.bin");
    let local_dir = TestDir::new("sftp_copy_onto_server");
    let local: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "Local",
        &*local_dir,
        super::suite_host::volume_host(),
    ));
    local
        .create_file(
            &super::network_transfer_test_support::place_on(local.as_ref(), Path::new("uploaded.bin")),
            &content,
        )
        .await
        .expect("seed the local file");

    let source_digest = sha256(&read_all(local.as_ref(), Path::new("uploaded.bin")).await);
    assert_eq!(source_digest, sha256(&content), "the local seed must round-trip");

    run_copy(
        "copy-onto-sftp",
        Arc::clone(&local),
        vec![PathBuf::from("uploaded.bin")],
        Arc::clone(&remote),
        dir.clone(),
    )
    .await;

    let landed = read_all(remote.as_ref(), &dir.join("uploaded.bin")).await;
    assert_eq!(landed.len(), content.len(), "the copy landed the wrong number of bytes");
    assert_eq!(
        sha256(&landed),
        source_digest,
        "the bytes on the server must checksum to what local disk holds"
    );

    clean_deep(remote.as_ref(), &dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_copying_a_directory_tree_onto_a_server_lands_it_intact() {
    let (remote, dir) = fixture("app-tree-to").await;
    a_directory_tree_lands_intact_on_the_server(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_copying_a_directory_tree_off_a_server_lands_it_intact() {
    let (remote, dir) = fixture("app-tree-from").await;
    a_directory_tree_lands_intact_off_the_server(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_copy_of_only_some_files_lands_only_those() {
    let (remote, dir) = fixture("app-only-some").await;
    a_copy_of_only_some_files_lands_only_those(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_cancelled_upload_leaves_nothing_behind() {
    let (remote, dir) = fixture("app-cancel").await;
    a_cancelled_upload_leaves_nothing_behind(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_an_overwrite_answer_replaces_the_destination_bytes() {
    let (remote, dir) = fixture("app-overwrite").await;
    an_overwrite_answer_replaces_the_destination_bytes(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_pre_existing_destination_still_probes_each_name() {
    let (remote, dir) = fixture("app-pre-existing").await;
    a_pre_existing_destination_still_probes_each_name(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_awkward_names_survive_a_round_trip() {
    let (remote, dir) = fixture("app-awkward-names").await;
    awkward_names_survive_a_round_trip(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_copy_onto_a_server_keeps_the_source_date() {
    let (remote, dir) = fixture("app-dated-onto").await;
    a_copy_onto_the_server_keeps_the_source_date(remote, dir, Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_copy_off_a_server_keeps_the_source_date() {
    let (remote, dir) = fixture("app-dated-off").await;
    a_copy_off_the_server_keeps_the_source_date(remote, dir, Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_folders_copied_onto_a_server_keep_their_dates() {
    let (remote, dir) = fixture("app-dated-folders-onto").await;
    copied_folders_onto_the_server_keep_their_dates(remote, dir, Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_folders_copied_off_a_server_keep_their_dates() {
    let (remote, dir) = fixture("app-dated-folders-off").await;
    copied_folders_off_the_server_keep_their_dates(remote, dir).await;
}

/// The loss note against a real server: a tagged local file copied onto SFTP
/// (which has nowhere to put an xattr) reports its tags on the completion, and
/// an untagged one reports nothing. Both land every byte.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_tagged_upload_reports_its_tags_and_an_untagged_one_nothing() {
    use cmdr_fs::ignore_poison::IgnorePoison as _;
    use cmdr_operations::testing::{LostMetadata, LostMetadataClass, MetadataLeftBehind};

    let (remote, dir) = fixture("app-metadata-loss").await;
    let local_dir = TestDir::new("sftp_metadata_loss");
    for name in ["tagged.txt", "plain.txt"] {
        let file = std::fs::File::create(local_dir.join(name)).expect("seed the local file");
        std::io::Write::write_all(&mut &file, name.as_bytes()).expect("write it");
        // An mtime before its birth drags APFS's birth down to it (and Linux's
        // birth is after it), so neither has a creation date worth reporting:
        // the tags are the only difference between the two.
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_611_909_015))
            .expect("date it");
    }
    xattr::set(local_dir.join("tagged.txt"), "user.cmdr.tag", b"red").expect("tag it");
    let local: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "Local",
        &*local_dir,
        super::suite_host::volume_host(),
    ));

    let left_behind = |copy: &super::network_transfer_test_support::RunningCopy| {
        copy.events.complete.lock_ignore_poison()[0]
            .metadata_left_behind
            .clone()
    };
    let tagged = run_copy(
        "metadata-loss-tagged",
        Arc::clone(&local),
        vec![PathBuf::from("tagged.txt")],
        Arc::clone(&remote),
        dir.clone(),
    )
    .await;
    let plain = run_copy(
        "metadata-loss-plain",
        local,
        vec![PathBuf::from("plain.txt")],
        Arc::clone(&remote),
        dir.clone(),
    )
    .await;

    assert_eq!(
        left_behind(&tagged),
        Some(MetadataLeftBehind {
            classes: vec![LostMetadata {
                class: LostMetadataClass::ExtendedAttributes,
                item_count: 1
            }]
        }),
        "the tags stayed behind, and the note says so"
    );
    assert_eq!(left_behind(&plain), None, "a plain file loses nothing worth a note");
    assert_eq!(read_all(remote.as_ref(), &dir.join("tagged.txt")).await, b"tagged.txt");

    clean_deep(remote.as_ref(), &dir).await;
}
