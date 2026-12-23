//! The local walk: running totals, the stop, and an unreadable subfolder skipped
//! rather than ending the count.

#[cfg(unix)] // POSIX modes, for the locked-subfolder cell.
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use cmdr_listing::testing::test_listing_id;
use tokio::time::Instant;

use super::jobs::{self, Joined};
use super::measure::{Live, MeasureError, folder_on_volume, start, walk_local};
use crate::test_support::TestDir;

fn fresh_job(tag: &str) -> Arc<jobs::Job> {
    match jobs::enqueue(&test_listing_id(tag), Vec::new(), Instant::now()) {
        Joined::Owner(job) => job,
        Joined::Waiter { .. } | Joined::Retiring(_) => panic!("a fresh tag owns its job"),
    }
}

#[test]
fn the_walk_counts_files_folders_and_bytes() {
    let dir = TestDir::new("measure-count");
    std::fs::create_dir_all(dir.join("a/b")).expect("mkdir");
    std::fs::write(dir.join("a/one.txt"), vec![0u8; 100]).expect("write");
    std::fs::write(dir.join("a/b/two.txt"), vec![0u8; 50]).expect("write");
    let live = Live::default();

    let measured = walk_local(&dir.join("a"), &fresh_job("measure-count"), &live).expect("readable");

    assert_eq!(
        (measured.progress.files, measured.progress.dirs, measured.progress.bytes),
        (2, 1, 150)
    );
    assert_eq!(measured.skipped, 0);
    assert_eq!(
        live.snapshot(),
        measured.progress,
        "the running total ends at the total"
    );
    jobs::cancel(&test_listing_id("measure-count"));
}

/// #2224: a link back up its own path, on a share the OS mounted, lists as the folder it leads
/// to. It counts nothing, and the size isn't a lower bound for it.
#[test]
fn a_link_back_up_that_lists_as_a_folder_counts_nothing() {
    use cmdr_fs::testing::{FolderIds, hide_links_under, skip_without_symlinks, symlink};
    if skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("measure-hidden-loop");
    std::fs::create_dir_all(dir.join("a/b")).expect("mkdir");
    std::fs::write(dir.join("a/b/two.txt"), vec![0u8; 50]).expect("write");
    symlink("..", dir.join("a").join("b").join("up")).expect("symlink");
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let _hidden = hide_links_under(&dir, ids);
        let tag = format!("measure-hidden-loop-{ids:?}");
        let measured = walk_local(&dir.join("a"), &fresh_job(&tag), &Live::default()).expect("readable");
        assert_eq!(
            (measured.progress.files, measured.progress.dirs, measured.progress.bytes),
            (1, 1, 50),
            "{ids:?}"
        );
        assert_eq!(measured.skipped, 0, "{ids:?}");
        jobs::cancel(&test_listing_id(&tag));
    }
}

/// #2225: on Windows, a folder `new.` beside `new` read as `new`, so the parent counted one twice.
#[test]
fn a_folder_ending_in_a_dot_counts_beside_its_sibling() {
    let dir = TestDir::new("measure-dotted");
    let exact = std::fs::canonicalize(&dir).expect("the exact form");
    for (folder, size) in [("new", 1), ("new.", 20)] {
        std::fs::create_dir(exact.join(folder)).expect("mkdir");
        std::fs::write(exact.join(folder).join("same.txt"), vec![0u8; size]).expect("write");
    }

    let measured = walk_local(&dir, &fresh_job("measure-dotted"), &Live::default()).expect("readable");

    assert_eq!((measured.progress.files, measured.progress.bytes), (2, 21));
    jobs::cancel(&test_listing_id("measure-dotted"));
    for folder in ["new", "new."] {
        cmdr_fs::dir_read::remove_dir_all(exact.join(folder)).expect("clean up");
    }
}

/// Off the local disk the copy scan measures, which counts the scanned folder itself; a
/// row's folder count is what it holds, as the local walk's is.
#[tokio::test]
async fn a_folder_off_the_local_disk_counts_only_what_it_holds() {
    use crate::file_system::volume::{InMemoryVolume, Volume};
    use cmdr_fs::app_path;

    let volume = InMemoryVolume::new("Measured");
    volume.create_directory(app_path!("/a")).await.expect("the folder");
    volume.create_directory(app_path!("/a/b")).await.expect("a subfolder");
    volume
        .create_file(app_path!("/a/b/two.txt"), &[0; 50])
        .await
        .expect("a file");
    let live = Arc::new(Live::default());

    let measured = start(
        Arc::new(volume),
        "/a".to_string(),
        fresh_job("measure-volume"),
        Arc::clone(&live),
    )
    .await
    .expect("the measurement ends")
    .expect("readable");

    assert_eq!((measured.progress.files, measured.progress.dirs), (1, 1));
    assert_eq!(
        live.snapshot(),
        measured.progress,
        "the running total ends at the total"
    );
    jobs::cancel(&test_listing_id("measure-volume"));
}

/// A file with two names counts its bytes once on disk (`physical`), while the running
/// total counts every name it met. On Windows the node id comes off the folder's bulk listing,
/// and the link count through a handle on the repeated file alone.
#[test]
fn a_hard_linked_file_counts_its_bytes_once_on_disk() {
    let dir = TestDir::new("measure-hardlink");
    std::fs::create_dir_all(dir.join("a")).expect("mkdir");
    std::fs::write(dir.join("a/original.bin"), vec![0u8; 1000]).expect("write");
    std::fs::hard_link(dir.join("a/original.bin"), dir.join("a/link.bin")).expect("hard link");
    std::fs::write(dir.join("a/other.bin"), vec![0u8; 300]).expect("write");

    let measured = walk_local(&dir.join("a"), &fresh_job("measure-hardlink"), &Live::default()).expect("readable");

    assert_eq!((measured.progress.files, measured.progress.bytes), (3, 2300));
    assert_eq!(measured.physical, 1300, "the shared file's bytes count once");
    jobs::cancel(&test_listing_id("measure-hardlink"));
}

/// A linked folder counts what's in its target (the walk follows its root), and a link
/// inside counts as itself, never its target's bytes: the node read follows exactly where
/// the walk does.
#[test]
fn a_linked_folder_counts_its_targets_files_and_a_link_inside_counts_as_itself() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("measure-linked");
    std::fs::create_dir_all(dir.join("real")).expect("mkdir");
    std::fs::write(dir.join("real/file.bin"), vec![0u8; 500]).expect("write");
    std::fs::write(dir.join("big.bin"), vec![0u8; 9000]).expect("write");
    cmdr_fs::testing::symlink(dir.join("big.bin"), dir.join("real/to-big.bin")).expect("symlink");
    cmdr_fs::testing::symlink(dir.join("real"), dir.join("alias")).expect("symlink");

    let measured = walk_local(&dir.join("alias"), &fresh_job("measure-linked"), &Live::default()).expect("readable");

    assert_eq!(
        (measured.progress.files, measured.progress.bytes, measured.physical),
        (1, 500, 500),
        "the file inside, and not the 9000 bytes behind the inner link"
    );
    jobs::cancel(&test_listing_id("measure-linked"));
}

#[cfg(unix)] // A POSIX 0000 mode locks the subfolder; Windows needs an ACL for that.
#[test]
fn an_unreadable_subfolder_is_skipped_and_the_rest_still_counted() {
    // Root bypasses chmod restrictions (including in the Linux test container).
    // SAFETY: geteuid takes no arguments, accesses no caller memory, and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = TestDir::new("measure-skip");
    std::fs::create_dir_all(dir.join("a/locked")).expect("mkdir");
    std::fs::write(dir.join("a/open.txt"), vec![0u8; 10]).expect("write");
    std::fs::write(dir.join("a/locked/secret.txt"), vec![0u8; 99]).expect("write");
    let locked = dir.join("a/locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");

    let measured = walk_local(&dir.join("a"), &fresh_job("measure-skip"), &Live::default());

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
    let measured = measured.expect("the folder itself is readable");
    assert_eq!(measured.progress.bytes, 10, "what it could read");
    assert!(measured.skipped >= 1, "and how much it couldn't");
    jobs::cancel(&test_listing_id("measure-skip"));
}

/// A mounted share can list two files under one name, and only one of them opens: the other is
/// one the count couldn't read.
#[test]
fn an_item_no_path_reaches_counts_as_one_it_couldnt_read() {
    let dir = TestDir::new("measure-twins");
    std::fs::write(dir.join("cafe\u{301}.txt"), vec![0u8; 10]).expect("write");
    std::fs::write(dir.join("other"), vec![0u8; 99]).expect("write");
    let _twin = cmdr_fs::testing::PlayedTwin::of(&dir, "other", "cafe\u{301}.txt");

    let measured = walk_local(&dir, &fresh_job("measure-twins"), &Live::default()).expect("readable");

    assert_eq!((measured.progress.files, measured.progress.bytes), (1, 10));
    assert_eq!(measured.skipped, 1);
    jobs::cancel(&test_listing_id("measure-twins"));
}

#[test]
fn a_folder_that_isnt_there_is_unreadable_and_a_stop_stops() {
    let dir = TestDir::new("measure-missing");
    let stopped = fresh_job("measure-missing");

    let missing = walk_local(&dir.join("nope"), &stopped, &Live::default());
    assert!(matches!(missing, Err(MeasureError::Unreadable(_))));

    std::fs::create_dir_all(dir.join("x")).expect("mkdir");
    jobs::cancel(&test_listing_id("measure-missing"));
    assert_eq!(
        walk_local(&dir.join("x"), &stopped, &Live::default()),
        Err(MeasureError::Stopped)
    );
}

/// A row's folder text reaches its volume as the row spelled it on every OS (a POSIX share
/// path is the fallback on Windows): an escape is the row's own address, kept as is, so the walk
/// names the folder the row listed, and a `..` names no folder.
#[test]
fn a_rows_folder_text_reaches_its_volume_as_the_row_spelled_it() {
    let escape = char::from_u32(0x10_FEC3).expect("a private-use code point");
    let listed = format!("/share/caf{escape}");
    let folder = folder_on_volume(&listed).expect("a share path");
    assert_eq!(folder.wire(), listed.as_str());
    assert!(matches!(
        folder_on_volume("/share/../x"),
        Err(MeasureError::Unreadable(_))
    ));
}
