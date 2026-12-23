//! A volume delete treats a symbolic link as a leaf: it removes the link and
//! never walks into what it points at (#505).
//!
//! Over a real `LocalPosixVolume` (an attached drive, a cloud drive), whose
//! listing reports a link to a folder with `is_directory` set, so a pane shows
//! it as a folder. Each cell covers one place a delete learns what an entry is:
//! a link inside the selected folder, and a selected link answered by a fresh
//! probe, by a cold scan preview, and by the parent's cached pane listing.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, POSIX modes, or errnos (windows-port plan, tasks 35 and 36).

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::super::event_sinks::CollectorEventSink;
use super::super::host::testing::PaneListings;
use super::super::state::{CachedScanResult, WriteOperationState};
use super::super::testing::TestOperations;
use super::super::types::WriteOperationConfig;
use super::volume_walker::delete_volume_files_with_progress_inner;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{CopyScanResult, EntryKind, Volume, VolumeError, WatchCoverage};
use cmdr_listing::testing::TestListing;
use cmdr_local::LocalPosixVolume;

/// A drive holding `project/notes.txt` and `project/data -> ../photos`, with
/// the link's target `photos/keep.jpg` outside the selection.
struct Drive {
    dir: TestDir,
    volume: Arc<dyn Volume>,
}

impl Drive {
    fn new(name: &str) -> Self {
        let dir = TestDir::new(name);
        std::fs::create_dir_all(dir.join("project")).unwrap();
        std::fs::write(dir.join("project/notes.txt"), b"notes").unwrap();
        std::fs::create_dir_all(dir.join("photos")).unwrap();
        std::fs::write(dir.join("photos/keep.jpg"), b"the only copy").unwrap();
        cmdr_fs::testing::symlink(dir.join("photos"), dir.join("project/data")).unwrap();
        let volume = Arc::new(LocalPosixVolume::local_folder(
            "Drive",
            &*dir,
            super::super::host::testing::pane_order_host(),
        )) as Arc<dyn Volume>;
        Self { dir, volume }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn photos_intact(&self) -> bool {
        std::fs::read(self.path("photos/keep.jpg")).is_ok_and(|bytes| bytes == b"the only copy")
    }

    fn link_gone(&self) -> bool {
        std::fs::symlink_metadata(self.path("project/data")).is_err()
    }
}

async fn delete(
    engine: &TestOperations,
    volume: Arc<dyn Volume>,
    volume_id: &str,
    sources: &[PathBuf],
    config: WriteOperationConfig,
) -> Result<(), super::super::types::WriteOperationError> {
    let state: Arc<WriteOperationState> = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let sink = CollectorEventSink::new();
    delete_volume_files_with_progress_inner(
        volume,
        volume_id,
        &sink,
        volume_id,
        &state,
        &crate::testing::app_paths_of(sources),
        &config,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_inside_the_selected_folder_is_removed_and_its_target_kept() {
    let drive = Drive::new("link_delete_nested");
    let engine = TestOperations::new();

    let result = delete(
        &engine,
        Arc::clone(&drive.volume),
        "link-nested",
        &[drive.path("project")],
        WriteOperationConfig::default(),
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert!(
        drive.photos_intact(),
        "the link's target is outside the selection and stays"
    );
    assert!(
        !drive.path("project").exists(),
        "the selected folder goes, link included"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_link_with_no_preview_is_removed_and_its_target_kept() {
    let drive = Drive::new("link_delete_top_level");
    let engine = TestOperations::new();

    let result = delete(
        &engine,
        Arc::clone(&drive.volume),
        "link-top-level",
        &[drive.path("project/data")],
        WriteOperationConfig::default(),
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert!(drive.photos_intact());
    assert!(drive.link_gone(), "the link itself is what was selected");
    assert!(drive.path("project/notes.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_link_a_cold_preview_called_a_folder_is_removed_and_its_target_kept() {
    let drive = Drive::new("link_delete_cold_preview");
    let engine = TestOperations::new();
    let link = drive.path("project/data");
    // The preview's top stat follows a link, so it saw a folder of one file.
    engine.stores().previews().insert_scan_result(
        "preview-link".to_string(),
        CachedScanResult::from_volume_batch(
            crate::types::ScanPreviewPurpose::Delete,
            vec![AppPathBuf::from_native(&link).expect("a native test path")],
            1,
            13,
            13,
            vec![(
                AppPathBuf::from_native(&link).expect("a native test path"),
                CopyScanResult {
                    file_count: 1,
                    dir_count: 0,
                    total_bytes: 13,
                    dedup_bytes: 13,
                    top_level_is_directory: true,
                    top_level_modified_at: None,
                    top_level_created_at: None,
                },
            )],
        ),
    );

    let result = delete(
        &engine,
        Arc::clone(&drive.volume),
        "link-cold-preview",
        &[link],
        WriteOperationConfig {
            preview_id: Some("preview-link".to_string()),
            ..WriteOperationConfig::default()
        },
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert!(drive.photos_intact());
    assert!(drive.link_gone());
}

/// The drive above, its listings watched, so the parent's pane listing
/// answers what a selected entry is.
struct Watched {
    inner: Arc<dyn Volume>,
}

impl Volume for Watched {
    crate::forward_volume_methods!(inner => name, root, local_path, list_directory, get_metadata, exists, is_directory, delete);
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        self.inner.entry_kind(path)
    }
    fn listing_watch_coverage(&self, _path: &AppPath) -> WatchCoverage {
        WatchCoverage::EveryWriter
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_link_its_pane_listing_shows_as_a_folder_is_removed_and_its_target_kept() {
    let drive = Drive::new("link_delete_parent_hint");
    let panes = PaneListings::new();
    let engine = TestOperations::seeing(&panes);
    let watched: Arc<dyn Volume> = Arc::new(Watched {
        inner: Arc::clone(&drive.volume),
    });
    let volume_id = "link-parent-hint";
    engine.volumes().register(volume_id, Arc::clone(&watched));
    panes.show_volume(volume_id, Arc::clone(&watched));
    // What a pane shows for the link: a folder, with the link bit set.
    let project = drive.path("project");
    let link_entry = FileEntry::test_row("data", drive.path("project/data").display().to_string(), true, true);
    let _listing = TestListing::new()
        .volume(volume_id)
        .path(project.display().to_string())
        .entries(vec![link_entry])
        .sequence(1)
        .insert(panes.panes(), "link-parent");

    let result = delete(
        &engine,
        watched,
        volume_id,
        &[drive.path("project/data")],
        WriteOperationConfig::default(),
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert!(drive.photos_intact());
    assert!(drive.link_gone());
}

/// A pane on a share the OS mounted deletes through its volume, whose rows call a link back up
/// the folder it leads to. Walked, the delete went round it lap after lap and removed the
/// folder's files through it, and `up` below leads to what nobody selected (seen on a QNAP
/// share, macOS 27.2, 2026-12-23: 40 laps, then "done", with the link still there).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_link_back_up_refuses_the_delete_before_anything_is_removed() {
    use cmdr_fs::testing::{FolderIds, hide_links_under};
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let drive = Drive::new("link_delete_hidden_loop");
        std::fs::create_dir(drive.path("project/sub")).unwrap();
        cmdr_fs::testing::symlink("../..", drive.path("project/sub/up")).unwrap();
        let _hidden = hide_links_under(&drive.dir, ids);

        let result = delete(
            &TestOperations::new(),
            crate::hidden_loop_tests::mounted_share(&drive.dir),
            "link-hidden-loop",
            &[drive.path("project/notes.txt"), drive.path("project")],
            WriteOperationConfig::default(),
        )
        .await;

        assert!(
            matches!(&result, Err(super::super::types::WriteOperationError::LinkLeadsBack { path, leads_to })
                if path.ends_with("project/sub/up") && !leads_to.ends_with("project")),
            "{ids:?}: names the link, on the first lap: {result:?}"
        );
        assert!(
            drive.path("project/notes.txt").exists(),
            "{ids:?}: nothing goes, not even what was selected beside it"
        );
        assert!(drive.photos_intact(), "{ids:?}: nor anything beside the selection");
    }
}

/// The preview a delete's dialog made of the selected link at `link`: one leaf of no bytes.
fn preview_one_leaf(engine: &TestOperations, preview_id: &str, link: &std::path::Path) {
    let app_link = AppPathBuf::from_native(link).expect("a native test path");
    let one_leaf = CopyScanResult {
        file_count: 1,
        dir_count: 0,
        total_bytes: 0,
        dedup_bytes: 0,
        top_level_is_directory: false,
        top_level_modified_at: None,
        top_level_created_at: None,
    };
    engine.stores().previews().insert_scan_result(
        preview_id.to_string(),
        CachedScanResult::from_volume_batch(
            crate::types::ScanPreviewPurpose::Delete,
            vec![app_link.clone()],
            1,
            0,
            0,
            vec![(app_link, one_leaf)],
        ),
    );
}

/// Selecting the link itself: only the server can remove it, so the delete says it's a loop,
/// ❌ never a "try again" that can't work. With the dialog's preview, which counted the link as
/// one leaf, and without.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_hidden_link_back_up_refuses_as_a_loop() {
    use cmdr_fs::testing::{FolderIds, hide_links_under};
    for (ids, previewed) in [
        (FolderIds::Kept, false),
        (FolderIds::Kept, true),
        (FolderIds::MadeUpPerPath, false),
        (FolderIds::MadeUpPerPath, true),
    ] {
        let drive = Drive::new("link_delete_hidden_loop_itself");
        let up = drive.path("project/up");
        cmdr_fs::testing::symlink("..", &up).unwrap();
        let _hidden = hide_links_under(&drive.dir, ids);
        let engine = TestOperations::new();
        preview_one_leaf(&engine, "preview-loop", &up);

        let result = delete(
            &engine,
            crate::hidden_loop_tests::mounted_share(&drive.dir),
            "link-hidden-loop-itself",
            std::slice::from_ref(&up),
            WriteOperationConfig {
                preview_id: previewed.then(|| "preview-loop".to_string()),
                ..WriteOperationConfig::default()
            },
        )
        .await;

        assert!(
            matches!(&result, Err(super::super::types::WriteOperationError::LinkLeadsBack { path, .. }) if path.ends_with("project/up")),
            "{ids:?}, previewed {previewed}: {result:?}"
        );
        assert!(
            drive.path("project/notes.txt").exists() && drive.photos_intact(),
            "{ids:?}"
        );
    }
}

/// Real folders of one name nested in each other can share one id, and are no loop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_folders_that_share_one_id_on_a_mounted_share_are_deleted() {
    use cmdr_fs::testing::{FolderIds, hide_links_under};
    let dir = TestDir::new("link_delete_one_id");
    std::fs::create_dir_all(dir.join("data/data")).unwrap();
    std::fs::write(dir.join("data/data/deep.txt"), b"deep").unwrap();
    let _hidden = hide_links_under(&dir, FolderIds::Repeated);
    let share = crate::hidden_loop_tests::mounted_share(&dir);

    let result = delete(
        &TestOperations::new(),
        share,
        "link-one-id",
        &[dir.join("data")],
        WriteOperationConfig::default(),
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert!(!dir.join("data").exists());
}

/// A mount that shows its links (NFS, `sshfs`) removes one that leads back up like any other:
/// only a mount that calls it a folder can't. With the dialog's preview, and without.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_link_back_up_the_mount_shows_as_a_link_is_removed() {
    for previewed in [false, true] {
        let drive = Drive::new("link_delete_shown_loop");
        let up = drive.path("project/up");
        cmdr_fs::testing::symlink("..", &up).unwrap();
        let _mount = cmdr_fs::testing::mount_showing_links_under(&drive.dir);
        let engine = TestOperations::new();
        preview_one_leaf(&engine, "preview-shown-loop", &up);

        let result = delete(
            &engine,
            Arc::clone(&drive.volume),
            "link-shown-loop",
            std::slice::from_ref(&up),
            WriteOperationConfig {
                preview_id: previewed.then(|| "preview-shown-loop".to_string()),
                ..WriteOperationConfig::default()
            },
        )
        .await;

        assert!(result.is_ok(), "previewed {previewed}: {result:?}");
        assert!(
            std::fs::symlink_metadata(&up).is_err(),
            "previewed {previewed}: the link went"
        );
        assert!(drive.path("project/notes.txt").exists() && drive.photos_intact());
    }
}

/// The parent's pane listing calls the link a folder, so nothing asked what it is before the
/// walk went in: the refusal still names the link, ❌ never a folder seen through it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_hidden_link_back_up_a_pane_listing_calls_a_folder_is_named_itself() {
    use cmdr_fs::testing::{FolderIds, hide_links_under};
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let drive = Drive::new("link_delete_hidden_loop_hint");
        let up = drive.path("project/up");
        cmdr_fs::testing::symlink("..", &up).unwrap();
        let _hidden = hide_links_under(&drive.dir, ids);
        let panes = PaneListings::new();
        let engine = TestOperations::seeing(&panes);
        let watched: Arc<dyn Volume> = Arc::new(Watched {
            inner: Arc::clone(&drive.volume),
        });
        let volume_id = "link-hidden-loop-hint";
        engine.volumes().register(volume_id, Arc::clone(&watched));
        panes.show_volume(volume_id, Arc::clone(&watched));
        let row = FileEntry::test_row("up", up.display().to_string(), true, false);
        let _listing = TestListing::new()
            .volume(volume_id)
            .path(drive.path("project").display().to_string())
            .entries(vec![row])
            .sequence(1)
            .insert(panes.panes(), "link-hidden-loop-parent");

        let result = delete(
            &engine,
            watched,
            volume_id,
            std::slice::from_ref(&up),
            WriteOperationConfig::default(),
        )
        .await;

        assert!(
            matches!(&result, Err(super::super::types::WriteOperationError::LinkLeadsBack { path, .. }) if path.ends_with("project/up")),
            "{ids:?}: {result:?}"
        );
        assert!(
            drive.path("project/notes.txt").exists() && drive.photos_intact(),
            "{ids:?}"
        );
    }
}
