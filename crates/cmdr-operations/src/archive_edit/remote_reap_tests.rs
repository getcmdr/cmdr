//! What a remote zip edit clears before it starts: a stale upload temp a crash left beside
//! THIS archive goes, and nothing else does (a live upload's, another archive's, one the
//! in-flight ledger records, or a listed name that leads out of the folder).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::super::super::testing::TestOperations;
use super::pull_apply_upload_swap;
use super::remote_test_support::{
    NoHooks, add_entry, build_zip, read_remote_zip, remote_parent_with_zip, running_state, sibling_names,
};
use crate::in_flight_temps::{VolumeHome, track_temp};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use cmdr_archive::mutator::{self, Changeset};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_fs::{app_path, testing::test_volume_id};

/// Unix-seconds "now", for aging a seeded temp relative to the reaper threshold.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Seeds a leftover temp file next to (or near) the archive with a chosen mtime,
/// so a reap test can model a stale crash leftover vs a live concurrent upload.
/// The bytes don't matter — the reaper only lists names and mtimes, then deletes.
async fn seed_temp(parent: &InMemoryVolume, temp_path: &Path, modified_at_secs: u64) {
    parent
        .create_file(&crate::testing::app_path_of(temp_path), b"partial upload")
        .await
        .expect("seed temp");
    parent.set_modified_at(temp_path, Some(modified_at_secs));
}

/// A plain add edit, driven against `parent` through the remote orchestration.
/// Returns whether the edit committed (the error type isn't `Debug`, so callers
/// assert on the boolean rather than `.expect()`ing).
async fn run_add_edit(parent: Arc<dyn Volume>, archive_path: PathBuf) -> bool {
    pull_apply_upload_swap(
        parent,
        &test_volume_id("remote"),
        crate::testing::app_path_of(&archive_path),
        running_state(),
        Default::default(),
        move |working: &Path| -> Result<(), super::EditError> {
            let changeset = Changeset {
                adds: vec![add_entry("added.txt", b"fresh bytes")],
                ..Default::default()
            };
            mutator::apply(working, &changeset, &NoHooks).expect("local mutator apply");
            Ok(())
        },
    )
    .await
    .is_ok()
}

#[tokio::test]
async fn remote_edit_reaps_a_stale_temp_for_the_same_archive() {
    // A crash between a prior upload and its swap left `bundle.zip.cmdr-tmp-<uuid>`
    // on the remote, well older than the reap threshold. The next edit of the same
    // archive must delete it.
    let archive_path = PathBuf::from("/device/bundle.zip");
    let stale_temp = PathBuf::from("/device/bundle.zip.cmdr-tmp-0000stale");
    let parent = remote_parent_with_zip(&archive_path, &build_zip(&[("keep.txt", b"keep me")])).await;
    seed_temp(parent.as_ref(), &stale_temp, now_secs() - 48 * 60 * 60).await;

    assert!(
        run_add_edit(parent.clone() as Arc<dyn Volume>, archive_path.clone()).await,
        "the remote edit should commit"
    );

    let names = sibling_names(parent.as_ref(), &archive_path).await;
    assert!(
        !names.iter().any(|n| n.contains(".cmdr-tmp-")),
        "the stale leftover temp should be reaped, got: {names:?}"
    );
    // The edit itself still landed.
    let back = read_remote_zip(parent.as_ref(), &archive_path).await;
    assert!(back.contains_key("added.txt"), "the edit committed");
}

/// A POSIX server's `sub\bundle.zip` is one name in `/device` on every host: its stale temp
/// there is reaped, and `/device/sub`, which Windows' `Path` read as the archive's folder,
/// keeps another archive's leftover.
#[tokio::test]
async fn the_temp_reap_of_a_backslash_name_sweeps_its_own_folder() {
    let parent = InMemoryVolume::new("Remote");
    parent.create_directory(app_path!("/device")).await.expect("the folder");
    parent
        .create_directory(app_path!("/device/sub"))
        .await
        .expect("the decoy folder");
    parent
        .create_file(
            app_path!("/device/sub\\bundle.zip"),
            &build_zip(&[("keep.txt", b"keep me")]),
        )
        .await
        .expect("seed remote zip");
    // Dated through the typed door: the double's `&Path` helpers read `\` as a separator
    // on Windows.
    let stale = std::time::UNIX_EPOCH + Duration::from_secs(now_secs() - 48 * 60 * 60);
    for temp in [
        "/device/sub\\bundle.zip.cmdr-tmp-0000stale",
        "/device/sub/bundle.zip.cmdr-tmp-0000stale",
    ] {
        let temp = AppPath::from_normalized(temp).expect("canonical");
        parent.create_file(temp, b"partial upload").await.expect("seed temp");
        parent
            .apply_metadata(temp, &cmdr_fs::metadata::CarriedMetadata::default(), Some(stale))
            .await;
    }
    let parent = Arc::new(parent);

    // The reap runs before the pull, whatever the edit then does.
    let _ = run_add_edit(
        parent.clone() as Arc<dyn Volume>,
        PathBuf::from("/device/sub\\bundle.zip"),
    )
    .await;

    let in_device = parent.list_directory(app_path!("/device"), None).await.expect("list");
    assert!(
        !in_device.iter().any(|e| e.name.wire().contains(".cmdr-tmp-")),
        "the archive's own stale temp is reaped: {in_device:?}"
    );
    let in_sub = parent
        .list_directory(app_path!("/device/sub"), None)
        .await
        .expect("list");
    assert_eq!(
        in_sub.iter().map(|e| e.name.wire()).collect::<Vec<_>>(),
        vec!["bundle.zip.cmdr-tmp-0000stale"],
        "the decoy folder keeps its leftover"
    );
}

/// A parent whose listing of `/device` also names a stale-looking "temp" that isn't one
/// plain name, the way only a hostile or broken server lists one, and that records every
/// delete it's asked for.
struct HostileTempListing {
    inner: Arc<InMemoryVolume>,
    deletes: std::sync::Mutex<Vec<String>>,
}

impl Volume for HostileTempListing {
    cmdr_fs::plain_volume_answers!(plain => delete_directory);
    crate::forward_volume_methods!(
        inner => name, root, lane_key, connection_state, connection_generation, attempt_reconnect, get_metadata, exists,
        is_directory, create_file, create_directory, create_directory_all, apply_metadata, metadata_caps,
        folder_metadata, clear_blockers, rename, get_space_info, local_path, supports_streaming,
        supports_unknown_length_writes, supports_export, supports_local_fs_access, operations_are_local,
        max_concurrent_ops, create_directory_errors_on_existing_dir, scan_for_copy, scan_for_copy_batch,
        scan_for_conflicts, open_read_stream, write_from_stream, write_is_single_shot, publishes_writes_whole,
        resolved_path, backend_kind, links_land_last, listings_end_early, node_identity, reached_node,
        tells_links_apart, undecided_folder, unlisted_files, flush_writes, unknown_length_files,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<cmdr_fs::entry::FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let entries = self.inner.list_directory(path, on_progress).await?;
            if path.as_str() == "/device" {
                // Re-pinned at the row door: a typed row can't hold a name that isn't one
                // plain name, so a backend skips (and counts) this one and the reap never
                // meets it. The reap's own plain-name check stays as defense in depth.
                let name = "bundle.zip.cmdr-tmp-0000stale/../../victim.txt";
                let refused =
                    cmdr_fs::entry::FileEntry::from_listed_text(name, &format!("/device/{name}"), false, false);
                assert!(matches!(refused, Err(cmdr_fs::entry::NotARow::Name(_))), "{refused:?}");
            }
            Ok(entries)
        })
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        use cmdr_fs::ignore_poison::IgnorePoison as _;
        self.deletes.lock_ignore_poison().push(path.as_str().to_owned());
        self.inner.delete(path)
    }
}

#[tokio::test]
async fn the_temp_reap_never_deletes_a_listed_name_that_isnt_one_plain_name() {
    // A share that lists `bundle.zip.cmdr-tmp-…/../../victim.txt` in the archive's folder
    // must not get a delete for it: joined onto the folder, it names a file outside it,
    // and a server resolves the `..`.
    let archive_path = PathBuf::from("/device/bundle.zip");
    let inner = remote_parent_with_zip(&archive_path, &build_zip(&[("keep.txt", b"keep me")])).await;
    let parent = Arc::new(HostileTempListing {
        inner,
        deletes: std::sync::Mutex::new(Vec::new()),
    });

    assert!(
        run_add_edit(parent.clone() as Arc<dyn Volume>, archive_path.clone()).await,
        "the remote edit should commit"
    );

    let deletes = parent.deletes.lock().expect("test lock").clone();
    assert!(
        deletes.iter().all(|path| !path.contains("..")),
        "no delete may leave the archive's folder, got: {deletes:?}"
    );
}

#[tokio::test]
async fn remote_edit_keeps_a_fresh_temp_for_the_same_archive() {
    // A temp with a recent mtime models a live concurrent upload from ANOTHER Cmdr
    // instance (another machine on the same share). It must NOT be reaped mid-flight.
    let archive_path = PathBuf::from("/device/bundle.zip");
    let fresh_temp = PathBuf::from("/device/bundle.zip.cmdr-tmp-1111fresh");
    let parent = remote_parent_with_zip(&archive_path, &build_zip(&[("keep.txt", b"keep me")])).await;
    seed_temp(parent.as_ref(), &fresh_temp, now_secs()).await;

    assert!(
        run_add_edit(parent.clone() as Arc<dyn Volume>, archive_path.clone()).await,
        "the remote edit should commit"
    );

    let names = sibling_names(parent.as_ref(), &archive_path).await;
    assert!(
        names.iter().any(|n| n == "bundle.zip.cmdr-tmp-1111fresh"),
        "a fresh temp (a live concurrent upload) must be spared, got: {names:?}"
    );
}

#[tokio::test]
async fn remote_edit_ignores_a_stale_temp_for_a_different_archive() {
    // A stale temp belonging to a DIFFERENT archive in the same dir must never be
    // touched — the reaper matches only this archive's own temp-name shape.
    let archive_path = PathBuf::from("/device/bundle.zip");
    let other_temp = PathBuf::from("/device/other.zip.cmdr-tmp-2222other");
    let parent = remote_parent_with_zip(&archive_path, &build_zip(&[("keep.txt", b"keep me")])).await;
    seed_temp(parent.as_ref(), &other_temp, now_secs() - 48 * 60 * 60).await;

    assert!(
        run_add_edit(parent.clone() as Arc<dyn Volume>, archive_path.clone()).await,
        "the remote edit should commit"
    );

    let names = sibling_names(parent.as_ref(), &archive_path).await;
    assert!(
        names.iter().any(|n| n == "other.zip.cmdr-tmp-2222other"),
        "a different archive's temp must be left alone, got: {names:?}"
    );
}

#[tokio::test]
async fn remote_edit_reap_delete_failure_does_not_fail_the_edit() {
    // The reap is best-effort: even when deleting the stale temp fails, the edit
    // must still commit.
    let archive_path = PathBuf::from("/device/bundle.zip");
    let stale_temp = PathBuf::from("/device/bundle.zip.cmdr-tmp-3333stuck");
    let parent = remote_parent_with_zip(&archive_path, &build_zip(&[("keep.txt", b"keep me")])).await;
    seed_temp(parent.as_ref(), &stale_temp, now_secs() - 48 * 60 * 60).await;
    let faulty = FaultyVolume::wrapping(Arc::clone(&parent))
        .failing_call_at(
            FaultyOp::Delete,
            stale_temp.clone(),
            1,
            VolumeError::IoError {
                message: "the server refused".to_owned().into(),
                raw_os_error: None,
            },
        )
        .arc();

    assert!(
        run_add_edit(faulty.clone() as Arc<dyn Volume>, archive_path.clone()).await,
        "the edit commits despite a reap delete failure"
    );

    assert!(faulty.fault_fired(FaultyOp::Delete), "the reap's delete was refused");
    let back = read_remote_zip(parent.as_ref(), &archive_path).await;
    assert!(back.contains_key("added.txt"), "the edit committed");
}

#[tokio::test]
async fn remote_edit_reap_spares_a_temp_the_ledger_records() {
    // A year-old temp the in-flight ledger records for this volume is a swap a
    // crash cut off after the original's delete: the archive's ONLY copy, which
    // the volume's sweep lands. The age gate alone would reap it.
    let archive_path = PathBuf::from("/device/bundle.zip");
    let recorded_temp = PathBuf::from("/device/bundle.zip.cmdr-tmp-4444landing");
    let parent = remote_parent_with_zip(&archive_path, &build_zip(&[("keep.txt", b"keep me")])).await;
    seed_temp(parent.as_ref(), &recorded_temp, now_secs() - 365 * 24 * 60 * 60).await;
    let engine = TestOperations::new();
    let earlier = engine.new_operation_state(Duration::from_millis(50));
    track_temp(
        &earlier,
        Some(VolumeHome::new(&test_volume_id("remote"))),
        &crate::testing::app_path_of(&recorded_temp),
    );

    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let result = pull_apply_upload_swap(
        parent.clone() as Arc<dyn Volume>,
        &test_volume_id("remote"),
        crate::testing::app_path_of(&archive_path),
        state,
        Default::default(),
        move |working: &Path| -> Result<(), super::EditError> {
            let changeset = Changeset {
                adds: vec![add_entry("added.txt", b"fresh bytes")],
                ..Default::default()
            };
            mutator::apply(working, &changeset, &NoHooks).expect("local mutator apply");
            Ok(())
        },
    )
    .await;
    assert!(result.is_ok(), "the remote edit should commit");

    let names = sibling_names(parent.as_ref(), &archive_path).await;
    assert!(
        names.iter().any(|n| n == "bundle.zip.cmdr-tmp-4444landing"),
        "❗ a recorded temp is never reaped, got: {names:?}"
    );
}
