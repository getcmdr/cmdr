//! What a transfer MEANS on a real SMB server (require Docker SMB containers):
//! merges under every policy, moves in both directions, same-share moves and
//! copies, and a destination addressed the way the transfer dialog addresses it.
//!
//! The backend-blind scenarios live in `network_semantics_test_support.rs`,
//! shared with `sftp_transfer_semantics_test.rs`; the dialog-addressed move and the
//! move between shares are SMB's own. Every test is `#[ignore]`d so default runs skip it. Start the
//! containers with `./apps/desktop/test/smb-servers/start.sh`, then run
//! `cargo nextest run smb_integration --run-ignored all`.
//!
//! A copy that survives its volume being replaced is the app's cell
//! (`operations_host/backend_suites/smb_replaced_volume_test.rs`), and the data-SAFETY cells are `smb_transfer_safety_test.rs`; the archive and
//! compress cells `smb_archive_integration_test.rs`.

use super::network_dates_test_support::{
    a_copy_off_the_server_keeps_the_source_date, a_copy_onto_the_server_keeps_the_source_date,
    copied_folders_off_the_server_keep_their_dates, copied_folders_onto_the_server_keep_their_dates,
};
use super::network_move_drift_test_support::{
    a_file_added_mid_move_off_the_server_stays, a_file_saved_over_mid_move_off_the_server_stays,
};
use super::network_named_leaves_test_support::{
    Verb, items_move_named_within_the_server_and_undo_restores_them,
    local_items_land_named_on_the_server_and_undo_restores_them,
};
use super::network_semantics_test_support::{
    a_copy_into_a_missing_nested_destination_makes_every_level,
    a_deep_clash_merge_under_overwrite_replaces_only_the_clash,
    a_deep_clash_merge_under_skip_keeps_every_dest_only_file, a_folder_moved_off_the_server_leaves_no_source,
    a_folder_moved_onto_the_server_leaves_no_source, a_move_merge_onto_the_server_spares_what_it_skipped,
    a_multi_megabyte_file_round_trips_byte_exact, a_rename_policy_lands_the_clash_beside_the_users_file,
    a_same_server_copy_duplicates_a_tree, a_same_server_move_merges_without_a_folder_prompt,
    a_same_server_move_replaces_the_clashing_files, a_same_server_move_without_a_clash_moves_the_folder_whole,
    many_files_at_full_concurrency_land_intact, overwrite_smaller_replaces_only_the_smaller_destination,
};
use super::network_transfer_test_support::a_copy_of_only_some_files_lands_only_those;
use super::smb_test_support::*;
use super::suite_host::suite_engine;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::testing::new_operation_state;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_merge_deep_clash_skip_all_preserves_dest_only_files() {
    let (remote, dir) = fixture().await;
    a_deep_clash_merge_under_skip_keeps_every_dest_only_file(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_deep_clash_merge_under_overwrite_replaces_only_the_clash() {
    let (remote, dir) = fixture().await;
    a_deep_clash_merge_under_overwrite_replaces_only_the_clash(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_rename_policy_lands_the_clash_beside_the_users_file() {
    let (remote, dir) = fixture().await;
    a_rename_policy_lands_the_clash_beside_the_users_file(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_overwrite_smaller_replaces_only_the_smaller_destination() {
    let (remote, dir) = fixture().await;
    overwrite_smaller_replaces_only_the_smaller_destination(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_move_merge_onto_the_share_spares_what_it_skipped() {
    let (remote, dir) = fixture().await;
    a_move_merge_onto_the_server_spares_what_it_skipped(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_folder_moved_onto_the_share_leaves_no_source() {
    let (remote, dir) = fixture().await;
    a_folder_moved_onto_the_server_leaves_no_source(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_folder_moved_off_the_share_leaves_no_source() {
    let (remote, dir) = fixture().await;
    a_folder_moved_off_the_server_leaves_no_source(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_file_saved_over_mid_move_off_the_share_stays() {
    let (remote, dir) = fixture().await;
    a_file_saved_over_mid_move_off_the_server_stays(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_file_added_mid_move_off_the_share_stays() {
    let (remote, dir) = fixture().await;
    a_file_added_mid_move_off_the_server_stays(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_same_share_move_merges_with_no_folder_prompt() {
    let (remote, dir) = fixture().await;
    a_same_server_move_merges_without_a_folder_prompt(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_same_share_move_replaces_the_clashing_files() {
    let (remote, dir) = fixture().await;
    a_same_server_move_replaces_the_clashing_files(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_same_share_nonconflicting_move_no_subtree_walk() {
    let (remote, dir) = fixture().await;
    a_same_server_move_without_a_clash_moves_the_folder_whole(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_same_share_copy_duplicates_a_tree() {
    let (remote, dir) = fixture().await;
    a_same_server_copy_duplicates_a_tree(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_of_only_some_files_lands_only_those() {
    let (remote, dir) = fixture().await;
    a_copy_of_only_some_files_lands_only_those(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_copy_creates_missing_nested_dest() {
    let (remote, dir) = fixture().await;
    a_copy_into_a_missing_nested_destination_makes_every_level(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_multi_megabyte_file_round_trips_byte_exact() {
    let (remote, dir) = fixture().await;
    a_multi_megabyte_file_round_trips_byte_exact(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_many_files_at_full_concurrency_round_trip_intact() {
    let (remote, dir) = fixture().await;
    many_files_at_full_concurrency_land_intact(remote, dir).await;
}

/// MOVE into a share SUBFOLDER addressed the way the transfer dialog addresses
/// it: a VOLUME-RELATIVE destination (`/<base>/photos`, leading slash and no
/// mount root, because the volume is a separate dropdown), anchored the way the
/// IPC boundary anchors it.
///
/// Every other test here spells its destination share-relative, which is why
/// none of them caught the shipped failure: unanchored, `to_smb_path` reads that
/// leading slash as absolute, finds the path outside the mount, and answers
/// `NotFound` before a single packet leaves the machine, so a 360 GB move died
/// in 2 ms reporting the DESTINATION as a missing source (ERR-XCP5Q). Anchoring
/// at the boundary is what makes the two dialects one path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_move_into_a_subfolder_addressed_the_way_the_dialog_addresses_it() {
    use cmdr_operations::VolumeCopyConfig;
    use cmdr_operations::testing::{CollectorEventSink, move_volumes_with_progress};
    use std::time::Duration;

    let smb_vol = Arc::new(make_docker_volume().await);
    let base = test_dir_name();
    ensure_clean(&smb_vol, &base).await;
    let dest_vol: Arc<dyn Volume> = smb_vol.clone();

    // The destination subfolder exists already, as `test_photos/…` did.
    smb_vol
        .create_directory(&cmdr_operations::testing::app_path_of(Path::new(&base)))
        .await
        .unwrap();
    smb_vol
        .create_directory(&cmdr_operations::testing::app_path_of(Path::new(&format!(
            "{base}/photos"
        ))))
        .await
        .unwrap();

    let local_dir = tempfile::TempDir::new().expect("create TempDir");
    std::fs::write(local_dir.path().join("clip.mp4"), b"footage").unwrap();
    let source_vol: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
        "src",
        local_dir.path().to_path_buf(),
        super::suite_host::volume_host(),
    ));

    // What the dialog puts on the wire, and what the boundary makes of it.
    let dialog_dest = format!("/{base}/photos");
    let dest_path = cmdr_fs::volume::root_anchored(
        &cmdr_operations::testing::std_view(smb_vol.root()),
        Path::new(&dialog_dest),
    );
    assert_eq!(
        dest_path,
        Path::new(&share_path(&format!("{base}/photos"))),
        "anchoring puts the mount root in front of the dialog's volume-relative path"
    );

    let state = Arc::new(new_operation_state(suite_engine(), Duration::from_millis(200)));
    let events = Arc::new(CollectorEventSink::new());
    let result = move_volumes_with_progress(
        events.clone(),
        &OperationId::from_wire("test-op-smb-dialog-dest"),
        &state,
        Arc::clone(&source_vol),
        &[super::network_transfer_test_support::place_on(
            source_vol.as_ref(),
            Path::new("clip.mp4"),
        )],
        Arc::clone(&dest_vol),
        &cmdr_operations::testing::app_path_of(&dest_path),
        &VolumeCopyConfig::default(),
    )
    .await;
    assert!(
        result.is_ok(),
        "a move into an existing share subfolder should succeed: {result:?}"
    );

    // The file is on the share, under the subfolder the dialog named, and the
    // move took the source with it.
    let mut stream = dest_vol
        .open_read_stream(&cmdr_operations::testing::app_path_of(Path::new(&format!(
            "{base}/photos/clip.mp4"
        ))))
        .await
        .expect("the moved file is readable at the destination");
    let mut landed = Vec::new();
    while let Some(Ok(chunk)) = stream.next_chunk().await {
        landed.extend_from_slice(&chunk);
    }
    assert_eq!(landed, b"footage");
    assert!(
        !local_dir.path().join("clip.mp4").exists(),
        "a completed move leaves no source behind"
    );

    ensure_clean(&smb_vol, &base).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_onto_a_share_keeps_the_source_date() {
    let (remote, dir) = fixture().await;
    a_copy_onto_the_server_keeps_the_source_date(remote, dir, Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_off_a_share_keeps_the_source_date() {
    let (remote, dir) = fixture().await;
    a_copy_off_the_server_keeps_the_source_date(remote, dir, Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_folders_copied_onto_a_share_keep_their_dates() {
    let (remote, dir) = fixture().await;
    copied_folders_onto_the_server_keep_their_dates(remote, dir, Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_folders_copied_off_a_share_keep_their_dates() {
    let (remote, dir) = fixture().await;
    copied_folders_off_the_server_keep_their_dates(remote, dir).await;
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_onto_a_share_keeps_the_creation_dates() {
    let (remote, dir) = fixture().await;
    super::network_dates_test_support::a_copy_onto_the_server_keeps_the_creation_dates(remote, dir).await;
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_off_a_share_keeps_the_creation_dates() {
    let (remote, dir) = fixture().await;
    super::network_dates_test_support::a_copy_off_the_server_keeps_the_creation_dates(remote, dir).await;
}

/// SMB to SMB on one share: `SmbVolume` has no server-side copy, so even a
/// same-share copy streams through the app, and the creation date has to ride
/// the stream like any other.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_within_a_share_keeps_the_creation_dates() {
    let (remote, dir) = fixture().await;
    super::network_dates_test_support::a_copy_within_the_server_keeps_the_creation_dates(remote, dir).await;
}

/// Filing from the local disk onto a share: each item lands under the name it
/// was given, as one copy, and one undo deletes exactly those copies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_copy_naming_each_item_lands_named_and_undoes() {
    let (remote, dir) = fixture().await;
    local_items_land_named_on_the_server_and_undo_restores_them(remote, dir, Verb::Copy).await;
}

/// The same as a move: one undo puts every item home under its original name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_move_naming_each_item_lands_named_and_undoes() {
    let (remote, dir) = fixture().await;
    local_items_land_named_on_the_server_and_undo_restores_them(remote, dir, Verb::Move).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_same_share_move_naming_each_item_lands_named_and_undoes() {
    let (remote, dir) = fixture().await;
    items_move_named_within_the_server_and_undo_restores_them(remote, dir).await;
}

// A move between two shares of one server (#1550), in its own file to keep
// this one short.
#[path = "smb_cross_share_test.rs"]
mod smb_cross_share_test;
