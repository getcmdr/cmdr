//! Unit tests for `naming.rs` (the volume-side ` (N)` namer), split out as a
//! `#[path]` child so the module itself stays readable. `super::` here is
//! `naming` and `super::super::` is `volume`, the same one-level-shallower rule
//! every other `*_tests.rs` in this directory follows.

use super::*;
use cmdr_fs::app_path;
use cmdr_fs::volume::InMemoryVolume;
use std::path::Path;

// ======================================================================
// find_unique_volume_name — TOCTOU reservation on local-FS dest volumes
// ======================================================================
//
// Volume-side sibling of `unique_name::find_unique_name`. For a Rename
// resolution the chosen `name (N)` must be atomically RESERVED with an
// `O_CREAT|O_EXCL` placeholder when the destination volume is backed by a
// local filesystem (`local_path().is_some()`), so a concurrent writer
// (second Cmdr op, cloud-sync agent, backup tool) can't land a file at the
// same name between our pick and the streaming write. A probe alone would
// leave a TOCTOU window. Mirrors the reservation suite in `unique_name_tests.rs`.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_fs_rename_reserves_the_chosen_name_on_disk() {
    use cmdr_local::LocalVolume;
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("notes.txt");
    std::fs::write(&target, b"original").unwrap();

    let vol: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));

    let claimed = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        false,
        &ClaimedNames::default(),
    )
    .await;
    let unique = claimed.path;

    assert_eq!(unique.file_name().unwrap(), "notes (1).txt");
    // The O_EXCL placeholder must already exist on disk after the call.
    assert!(
        crate::testing::start_native_of(&unique).exists(),
        "reservation must create the placeholder on a local-FS dest"
    );
    // And the caller is TOLD, because it owes taking the placeholder back if its
    // write never happens.
    assert!(
        claimed.reserved_on_disk,
        "a reservation that put a file on disk has to say so"
    );
    // A second call escalates to (2), proving the first reservation persisted.
    let next = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(next.file_name().unwrap(), "notes (2).txt");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_fs_rename_keeps_extension_in_the_right_place() {
    use cmdr_local::LocalVolume;
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("report.pdf");
    std::fs::write(&target, b"x").unwrap();

    let vol: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let unique = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "report (1).pdf");
    assert!(
        crate::testing::start_native_of(&unique).exists(),
        "reservation must create the placeholder"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_local_dest_does_not_reserve_a_placeholder() {
    // MTP / SMB / InMemory have no exclusive-create semantics here
    // (`local_path()` is `None`), so the function must NOT try to touch the
    // real local FS. It returns the next free name based on `exists()`,
    // accepting the documented narrow residual window.
    let dst = Arc::new(InMemoryVolume::new("dst"));
    dst.create_file(app_path!("/notes.txt"), b"old").await.unwrap();
    let dst_dyn: Arc<dyn Volume> = dst.clone();

    let claimed = find_unique_volume_name(
        &dst_dyn,
        &crate::testing::app_path_of(Path::new("/notes.txt")),
        false,
        &ClaimedNames::default(),
    )
    .await;
    let unique = claimed.path;
    assert_eq!(unique.file_name().unwrap(), "notes (1).txt");
    // No placeholder was created on the in-memory volume.
    assert!(
        !dst.exists(&unique).await,
        "non-local dest must not pre-create the renamed name"
    );
    // So nothing owes a cleanup, and a caller that deleted this name would be
    // deleting something it never created.
    assert!(!claimed.reserved_on_disk, "a probed name reserved nothing");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_fs_rename_continues_a_trailing_sequence() {
    // The volume namer shares `cmdr_fs::numbered_names` with
    // the local-FS namer, so a name that already ends in ` (N)` continues the
    // series here too instead of nesting into `notes (1) (1).txt`.
    use cmdr_local::LocalVolume;
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("notes (1).txt");
    std::fs::write(&target, b"original").unwrap();

    let vol: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));

    let unique = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "notes (2).txt");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_local_dest_continues_a_trailing_sequence_too() {
    // The `exists()`-probe branch takes the same route through the shared
    // convention, so MTP / SMB dests number identically to local ones.
    let dst = Arc::new(InMemoryVolume::new("dst"));
    dst.create_file(app_path!("/notes (1).txt"), b"old").await.unwrap();
    let dst_dyn: Arc<dyn Volume> = dst.clone();

    let unique = find_unique_volume_name(
        &dst_dyn,
        &crate::testing::app_path_of(Path::new("/notes (1).txt")),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "notes (2).txt");
}

/// A DIRECTORY never takes the `O_CREAT|O_EXCL` reservation, even on a local-FS
/// destination: the placeholder is a file, and one sitting where the copy is
/// about to create a directory makes the merge walker's `create_directory`
/// report `AlreadyExists` and try to merge into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_directory_name_is_never_reserved_with_a_file_placeholder() {
    use cmdr_local::LocalVolume;
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("docs");
    std::fs::create_dir(&target).unwrap();

    let vol: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "dst",
        temp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));

    let unique = find_unique_volume_name(
        &vol,
        &crate::testing::app_path_of(&target),
        true,
        &ClaimedNames::default(),
    )
    .await
    .path;

    assert_eq!(unique.file_name().unwrap(), "docs (1)");
    assert!(
        !crate::testing::start_native_of(&unique).exists(),
        "the picked directory name must be left free for the merge walker to create"
    );
}

/// A directory has no extension, so `is_directory` picks the candidate KIND too:
/// the number goes after the whole name, never inside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dot_in_a_directory_name_is_part_of_the_name_on_a_volume() {
    let dst = Arc::new(InMemoryVolume::new("dst"));
    dst.create_directory(app_path!("/backup.2024")).await.unwrap();
    let dst_dyn: Arc<dyn Volume> = dst.clone();

    let unique = find_unique_volume_name(
        &dst_dyn,
        &crate::testing::app_path_of(Path::new("/backup.2024")),
        true,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "backup.2024 (1)");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_numeric_parenthetical_is_not_a_sequence_on_a_volume() {
    let dst = Arc::new(InMemoryVolume::new("dst"));
    dst.create_file(app_path!("/Report (final).pdf"), b"old").await.unwrap();
    let dst_dyn: Arc<dyn Volume> = dst.clone();

    let unique = find_unique_volume_name(
        &dst_dyn,
        &crate::testing::app_path_of(Path::new("/Report (final).pdf")),
        false,
        &ClaimedNames::default(),
    )
    .await
    .path;
    assert_eq!(unique.file_name().unwrap(), "Report (final) (1).pdf");
}

// ======================================================================
// take_back_reservation — only Cmdr's own empty file goes
// ======================================================================

/// ❗ The volume can't tell the size of what's at the name, so nothing says it's still Cmdr's
/// empty file. A size nobody can tell isn't 0.
#[tokio::test]
async fn a_reservation_of_unknown_size_stays() {
    struct NoSizes {
        inner: Arc<InMemoryVolume>,
    }

    crate::forward_volume_methods!(impl Volume for NoSizes, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn get_metadata<'a>(
            &'a self,
            path: &'a AppPath,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<cmdr_fs::entry::FileEntry, cmdr_fs::volume::VolumeError>> + Send + 'a>,
        > {
            Box::pin(async move {
                let entry = self.inner.get_metadata(path).await?;
                Ok(cmdr_fs::entry::FileEntry { size: None, ..entry })
            })
        }
    });

    let store = Arc::new(InMemoryVolume::new("Disk"));
    let held = app_path!("/notes (1).txt");
    store.create_file(held, b"theirs").await.unwrap();
    let volume: Arc<dyn Volume> = Arc::new(NoSizes {
        inner: Arc::clone(&store),
    });

    take_back_reservation(&volume, held, &ClaimedNames::default()).await;
    assert!(store.exists(held).await, "somebody's file went");
}

/// The other side of it: Cmdr's own empty file doesn't stay behind.
#[tokio::test]
async fn an_empty_reservation_is_taken_back() {
    let volume: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Disk"));
    let held = app_path!("/notes (1).txt");
    volume.create_file(held, b"").await.unwrap();
    let claimed = ClaimedNames::default();
    claimed.hold_placeholder(held);

    take_back_reservation(&volume, held, &claimed).await;
    assert!(!volume.exists(held).await, "an empty file nobody asked for stays");
    assert!(claimed.take_unfilled_placeholders().is_empty());
}
