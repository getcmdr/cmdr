//! A copy off a share the OS mounted, whose listings call a link the folder it points to:
//! `loop -> ..` used to be scanned lap after lap (#2224), and copied as real files where the
//! server stopped at its own limit on links. The move's cell is in
//! `transfer/move_op/move_source_sweep_tests.rs`, the delete's in
//! `delete/local_link_delete_tests.rs`, and the zip's in `archive_edit/copy_into_tests.rs`.

use std::path::Path;
#[cfg(unix)]
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::types::{SkipCause, WriteOperationConfig, WriteOperationType};
#[cfg(unix)]
use cmdr_fs::app_path::AppPath;
#[cfg(unix)]
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{FolderIds, TestDir, hide_links_under, skip_without_symlinks, symlink};
#[cfg(unix)]
use cmdr_fs::volume::{ListingProgress, Volume, VolumeError};
#[cfg(unix)]
use tokio_util::sync::CancellationToken;

/// share/beside/other.txt, and share/album/{a.txt, sub/b.txt, up -> .., link -> ../beside}
pub(crate) fn share(name: &str) -> TestDir {
    let dir = TestDir::new(name);
    let album = dir.join("album");
    std::fs::create_dir_all(album.join("sub")).expect("mkdir");
    std::fs::create_dir(dir.join("beside")).expect("mkdir");
    std::fs::write(dir.join("beside").join("other.txt"), b"other").expect("write");
    std::fs::write(album.join("a.txt"), b"a").expect("write");
    std::fs::write(album.join("sub").join("b.txt"), b"bb").expect("write");
    symlink("..", album.join("up")).expect("symlink");
    symlink(Path::new("..").join("beside"), album.join("link")).expect("symlink");
    dir
}

/// A local volume over a share the OS mounted: its rows call a link the folder it points to.
#[cfg(unix)] // `LocalPosixVolume`.
pub(crate) struct MountedShare {
    inner: Arc<dyn Volume>,
}

#[cfg(unix)]
impl MountedShare {
    pub(crate) fn at(dir: &Path) -> Arc<dyn Volume> {
        Arc::new(Self {
            inner: Arc::new(cmdr_local::LocalPosixVolume::local_folder(
                "Share",
                dir.to_path_buf(),
                crate::host::testing::pane_order_host(),
            )),
        })
    }
}

#[cfg(unix)]
crate::forward_volume_methods!(impl Volume for MountedShare, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let mut rows = self.inner.list_directory(path, on_progress).await?;
            rows.iter_mut().for_each(|row| row.is_symlink = false);
            Ok(rows)
        })
    }

    // What a delete lists through.
    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        _cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory(path, on_progress)
    }

    fn list_directory_as_source<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory(path, None)
    }
});

#[test]
fn a_copy_takes_each_folder_once_and_counts_the_link_back_up_as_skipped() {
    if skip_without_symlinks() {
        return;
    }
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let dir = share("hidden-loop-copy");
        let _hidden = hide_links_under(&dir, ids);
        let dest = TestDir::new("hidden-loop-copy-dest");
        let engine = TestOperations::new();
        let events = CollectorEventSink::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));

        copy_files_with_progress_inner(
            &events,
            "op-hidden-loop",
            &state,
            &[dir.join("album")],
            &dest,
            &WriteOperationConfig::default(),
        )
        .expect("the copy finishes");

        let album = dest.join("album");
        assert!(album.join("a.txt").exists() && album.join("sub").join("b.txt").exists());
        assert!(
            album.join("link").join("other.txt").exists(),
            "{ids:?}: a link to a folder beside is no loop, so its files come along"
        );
        assert!(!album.join("up").exists(), "{ids:?}");
        let complete = events.complete.lock_ignore_poison();
        assert_eq!(
            (complete[0].files_processed, complete[0].files_skipped),
            (4, 1),
            "{ids:?}"
        );
        let skipped = state.skips.snapshot();
        assert_eq!(skipped.items.len(), 1);
        assert_eq!(skipped.items[0].reason, SkipCause::Link);
        assert!(skipped.items[0].path.ends_with("up"));
    }
}

/// Nested filesystems of one name can all give their root one id (btrfs subvolumes over NFS). They
/// read as a loop by id, and a copy without them is missing files.
#[test]
fn a_copy_takes_real_folders_of_one_name_and_one_id_whole() {
    let dir = TestDir::new("nested-ids-copy");
    let deepest = Path::new("data").join("data").join("data");
    std::fs::create_dir_all(dir.join(&deepest)).expect("mkdir");
    std::fs::write(dir.join(&deepest).join("deep.txt"), b"deep").expect("write");
    let _hidden = hide_links_under(&dir, FolderIds::Repeated);
    let dest = TestDir::new("nested-ids-copy-dest");
    let events = CollectorEventSink::new();
    let state = Arc::new(TestOperations::new().new_operation_state(Duration::from_millis(0)));

    copy_files_with_progress_inner(
        &events,
        "op-nested-ids",
        &state,
        &[dir.join("data")],
        &dest,
        &WriteOperationConfig::default(),
    )
    .expect("the copy finishes");

    assert_eq!(
        std::fs::read(dest.join(&deepest).join("deep.txt")).expect("copied"),
        b"deep"
    );
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 0);
}

#[test]
fn a_dry_run_counts_what_the_copy_takes() {
    if skip_without_symlinks() {
        return;
    }
    let dir = share("hidden-loop-dry");
    let _hidden = hide_links_under(&dir, FolderIds::Kept);
    let dest = TestDir::new("hidden-loop-dry-dest");
    let state = Arc::new(TestOperations::new().new_operation_state(Duration::from_millis(0)));

    let found = crate::scan_dry_run::dry_run_scan(
        &[dir.join("album")],
        &dest,
        &state,
        &CollectorEventSink::new(),
        "op-hidden-loop-dry",
        WriteOperationType::Copy,
        Duration::from_secs(3600),
    )
    .expect("the dry run finishes");

    assert_eq!((found.file_count, found.total_bytes), (3, 8));
}
