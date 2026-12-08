//! A listing from a hostile server or device names an entry `../x`, `/x`, or
//! `a/b`. Every engine that joins a listed name onto a destination path has to
//! refuse it, typed, rather than write outside the folder the user picked.
//!
//! Such a name is no row: the row door (`FileEntry::from_listed_text`) refuses it where a
//! backend lists it, so the engines never meet one (pinned here), and their own refusal
//! (`ListedName`) stays as defense in depth. The remaining cells lie through
//! `InMemoryVolume::set_reported_name` with a plain name onto a real `LocalVolume` over a
//! tempdir, so an escape is a file on disk the cell can see.

use super::copy::copy_volumes_with_progress;
use super::rename_merge_test_support::make_state;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::VolumeCopyConfig;
use cmdr_fs::app_path;
use cmdr_fs::entry::{FileEntry, NotARow};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_local::LocalVolume;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

/// Every name class that isn't one plain path component.
const HOSTILE_NAMES: &[&str] = &[
    "../escape.txt",
    "/escape.txt",
    "sub/../../escape.txt",
    "nested/escape.txt",
    "..",
    ".",
    "",
    "nul\0escape.txt",
];

fn config() -> VolumeCopyConfig {
    VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    }
}

/// Every regular file under `root`, relative to it.
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in cmdr_fs::dir_read::read_dir(&dir).expect("read_dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path.strip_prefix(root).expect("under root").to_path_buf());
            }
        }
    }
    out
}

/// Every hostile name class is no row: re-pinned at the row door, which refuses each one
/// (`NotARow::Name`) where a listing makes its row, so the backend skips and counts it and no
/// engine (a copy's merge, a folder walk, a same-volume rename-merge) ever joins one onto a
/// destination. The engines' own refusal (`ListedName`) stays as defense in depth.
#[test]
fn a_listed_name_that_isnt_one_plain_component_is_no_row() {
    for &name in HOSTILE_NAMES {
        let refused = FileEntry::from_listed_text(name, "/album/evil.txt", false, false);
        assert!(matches!(refused, Err(NotARow::Name(_))), "{name:?}: {refused:?}");
    }
}

/// The symlink-then-folder trick, the half that needs a link already at the
/// destination: `inbox/album/a` is a link to a folder outside, and the source
/// brings a FOLDER `a` holding `x`. The walk must treat the link as a leaf (a
/// type clash for the policy), ❌ never merge through it, under every policy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_never_merges_through_a_destination_link() {
    use crate::types::ConflictResolution;

    let engine = TestOperations::new();
    for policy in [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
        ConflictResolution::OverwriteSmaller,
    ] {
        let source = InMemoryVolume::new("Phone").with_space_info(10_000_000, 10_000_000);
        source.create_directory(app_path!("/album")).await.unwrap();
        source.create_directory(app_path!("/album/a")).await.unwrap();
        source.create_file(app_path!("/album/a/x"), b"EVIL").await.unwrap();
        let source: Arc<dyn Volume> = Arc::new(source);

        let dest_dir = TempDir::new().unwrap();
        let outside = dest_dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(dest_dir.path().join("inbox/album")).unwrap();
        cmdr_fs::testing::symlink(&outside, dest_dir.path().join("inbox/album/a")).unwrap();
        let dest: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
            "Dest",
            dest_dir.path().to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));

        let _ = copy_volumes_with_progress(
            Arc::new(CollectorEventSink::new()),
            "link-then-dir-copy",
            &make_state(&engine),
            source,
            &crate::testing::app_paths_of(&[PathBuf::from("/album")]),
            dest,
            &crate::testing::app_path_of(Path::new("/inbox")),
            &VolumeCopyConfig {
                conflict_resolution: policy,
                ..config()
            },
        )
        .await;

        assert!(
            !outside.join("x").exists(),
            "{policy:?}: the folder merged through the destination link"
        );
    }
}

/// The other half: one listing names a FILE (standing in for a source link,
/// which no backend recreates as a link) and a FOLDER the same. The second
/// meets the first as an ordinary clash in a level this copy made
/// (`repeated_name_tests.rs`), so under every policy nothing can lead it outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_with_a_file_and_folder_listed_under_one_name_stays_inside() {
    use crate::types::ConflictResolution;

    let engine = TestOperations::new();
    for policy in [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
        ConflictResolution::OverwriteSmaller,
    ] {
        let source = InMemoryVolume::new("Phone").with_space_info(10_000_000, 10_000_000);
        source.create_directory(app_path!("/album")).await.unwrap();
        source.create_file(app_path!("/album/link"), b"LINK").await.unwrap();
        source.set_reported_name(Path::new("/album/link"), "a");
        source.create_directory(app_path!("/album/a")).await.unwrap();
        source.create_file(app_path!("/album/a/x"), b"EVIL").await.unwrap();
        let source: Arc<dyn Volume> = Arc::new(source);

        let dest_dir = TempDir::new().unwrap();
        std::fs::create_dir(dest_dir.path().join("inbox")).unwrap();
        let dest: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
            "Dest",
            dest_dir.path().to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));

        let _ = copy_volumes_with_progress(
            Arc::new(CollectorEventSink::new()),
            "file-and-dir-one-name",
            &make_state(&engine),
            source,
            &crate::testing::app_paths_of(&[PathBuf::from("/album")]),
            dest,
            &crate::testing::app_path_of(Path::new("/inbox")),
            &VolumeCopyConfig {
                conflict_resolution: policy,
                ..config()
            },
        )
        .await;

        for file in files_under(dest_dir.path()) {
            assert!(
                file.starts_with("inbox/album"),
                "{policy:?}: {} landed outside the copied folder",
                file.display()
            );
        }
    }
}
