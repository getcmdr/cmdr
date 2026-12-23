//! A copy off a share the OS mounted, whose listings call a link the folder it points to:
//! `loop -> ..` used to be scanned lap after lap (#2224), and copied as real files where the
//! server stopped at its own limit on links. The move's cell is in
//! `transfer/move_op/move_source_sweep_tests.rs`, the delete's in
//! `delete/local_link_delete_tests.rs`, and the zip's in `archive_edit/copy_into_tests.rs`. Merges,
//! attributes, and tags are in `hidden_loop_write_tests.rs`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::types::{SkipCause, WriteOperationConfig, WriteOperationType};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{CarriedMetadata, StagedItem, StagedTimes, apply_staged};
use cmdr_fs::testing::{FolderIds, TestDir, hide_links_under, skip_without_symlinks, symlink};
#[cfg(unix)]
use cmdr_fs::volume::Volume;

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

/// A local volume over `dir`, which the test makes play a share the OS mounted
/// (`hide_links_under`): its rows call a link the folder it points to, in every listing call.
#[cfg(unix)] // `LocalPosixVolume`.
pub(crate) fn mounted_share(dir: &Path) -> Arc<dyn Volume> {
    Arc::new(cmdr_local::LocalPosixVolume::local_folder(
        "Share",
        dir.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ))
}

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
    // Three folders made in one tick of a coarse clock share a date, and one folder has one.
    for (level, folder) in ["data", "data/data", "data/data/data"].into_iter().enumerate() {
        let times = StagedTimes {
            modified: Some(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + level as u64)),
            accessed: None,
        };
        apply_staged(StagedItem::Path(&dir.join(folder)), &CarriedMetadata::default(), times);
    }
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

/// The link itself selected: what it leads to isn't, so it's the same counted skip.
#[test]
fn a_copy_of_a_selected_link_back_up_takes_nothing_and_counts_it() {
    if skip_without_symlinks() {
        return;
    }
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let dir = share("hidden-loop-copy-itself");
        let _hidden = hide_links_under(&dir, ids);
        let dest = TestDir::new("hidden-loop-copy-itself-dest");
        let events = CollectorEventSink::new();
        let state = Arc::new(TestOperations::new().new_operation_state(Duration::from_millis(0)));

        copy_files_with_progress_inner(
            &events,
            "op-hidden-loop-itself",
            &state,
            &[dir.join("album").join("up")],
            &dest,
            &WriteOperationConfig::default(),
        )
        .expect("the copy finishes");

        assert!(!dest.join("up").exists(), "{ids:?}");
        assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1, "{ids:?}");
    }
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
