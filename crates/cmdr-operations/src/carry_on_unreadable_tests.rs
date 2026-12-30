//! Folders the scan can't open for want of rights (`carry_on.rs`): each is one item of the list, with no
//! count of what's in it, and the rest goes on. On the disk and between volumes.
//!
//! ❗ Every cell about a move names what must STILL be at the source: nobody saw what's in such a folder,
//! so a delete of it, or of a folder above it, takes files nobody ever copied.

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::testing::UnreadableFolder;
use cmdr_fs::volume::BackendKind;

use crate::carry_on_drive_tests::{Between, FILES, OnDisk, finished, stopped};
use crate::testing::{app_path_buf, app_path_of};
use crate::types::{ConflictResolution, NotTransferredItem, PermissionSide, SourceItemOutcome, WriteOperationError};
use crate::undo_test_support::Route;

fn assert_is_the_folder(item: &NotTransferredItem, path: &str) {
    assert!(item.path.ends_with(path), "{item:?}");
    assert!(item.is_folder && item.holds_uncounted, "❗ it claims a count: {item:?}");
    assert_eq!(item.files, 1, "{item:?}");
    assert!(
        matches!(
            item.reason,
            WriteOperationError::PermissionDenied {
                side: Some(PermissionSide::Source),
                refused_folder: None,
                ..
            }
        ),
        "❗ the source refused, and no folder's write rights are to blame: {item:?}"
    );
}

// ---- On the disk ----

/// ❗ The folder stays with all it holds and every folder above it, and everything else goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_wont_open_is_one_item_and_the_rest_goes_on() {
    for (is_move, staged) in [(false, false), (true, true)] {
        let rig = OnDisk::new(true, staged, &[]);
        let closed = UnreadableFolder::at(&rig.dir.join("from/photos/deep"));
        rig.run(is_move).await;
        drop(closed);
        let list = finished(&rig.journaled);
        assert_eq!((list.files, list.items.len()), (1, 1), "{list:?}");
        assert_is_the_folder(&list.items[0], "from/photos/deep");
        for path in FILES {
            let is_in_it = path.starts_with("photos/deep");
            assert_eq!(rig.at_dest(path), !is_in_it, "move: {is_move}, {path}");
            assert_eq!(rig.at_source(path), is_in_it || !is_move, "❗ move: {is_move}, {path}");
        }
        assert!(
            !rig.dir.join("to/photos/deep").exists(),
            "an empty twin says that it came over"
        );
        assert_eq!(rig.dir.join("from/zeta").exists(), !is_move);

        let events = &rig.journaled.events;
        let complete = events.complete.lock_ignore_poison()[0].clone();
        assert_eq!(
            (complete.files_processed, complete.files_skipped),
            (5, 1),
            "{complete:?}"
        );
        assert!(
            complete.appeared_during_move.is_none(),
            "it was there all along: {complete:?}"
        );
        let done = events.source_items_done.lock_ignore_poison();
        let photos = done.iter().rfind(|event| event.source_path.ends_with("photos"));
        assert_eq!(photos.expect("a verdict").outcome, SourceItemOutcome::Failed);
    }
}

/// ❗ An EMPTY folder that won't open is the one an `rmdir` would take without a word: it stays, and so
/// does the folder that holds nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_leaves_an_empty_folder_that_wont_open() {
    let rig = OnDisk::new(true, true, &[]);
    let closed = rig.dir.join("from/zeta/alone/closed");
    std::fs::create_dir_all(&closed).expect("mkdir");
    let guard = UnreadableFolder::at(&closed);
    rig.run(true).await;
    drop(guard);
    let list = finished(&rig.journaled);
    assert_is_the_folder(&list.items[0], "from/zeta/alone/closed");
    assert!(closed.is_dir(), "❗ it's gone");
    assert!(rig.at_dest("zeta/last.txt") && !rig.at_source("zeta/last.txt"));
    assert!(
        !rig.dir.join("from/photos").exists(),
        "a folder that moved whole is gone"
    );
}

/// ❗ Only a missing right is the folder's own. A drive or a share that fails to list one may fail to list
/// them all, so nothing is copied, moved, or removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_fails_to_list_in_any_other_way_stops_the_job() {
    for class in [OsErrorClass::Io, OsErrorClass::TimedOut, OsErrorClass::NotFound] {
        for (is_move, staged) in [(false, false), (true, true)] {
            let rig = OnDisk::new(true, staged, &[]);
            let code = class.host_code().expect("every OS has a code for it");
            let failing = UnreadableFolder::answering(&rig.dir.join("from/photos/deep"), code);
            rig.run(is_move).await;
            drop(failing);
            let (_, list) = stopped(&rig.journaled);
            assert!(list.is_none(), "{class:?}: {list:?}");
            for path in FILES {
                assert!(rig.at_source(path) && !rig.at_dest(path), "❗ {class:?}, {path}");
            }
        }
    }
}

/// A picked one, beside a picked one that goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_folder_that_wont_open_stays_and_the_other_goes() {
    for (is_move, staged) in [(false, false), (true, true)] {
        let rig = OnDisk::new(true, staged, &[]);
        let closed = UnreadableFolder::at(&rig.dir.join("from/photos"));
        rig.run(is_move).await;
        drop(closed);
        let list = finished(&rig.journaled);
        assert_eq!(list.items.len(), 1, "{list:?}");
        assert_is_the_folder(&list.items[0], "from/photos");
        for path in FILES {
            assert_eq!(rig.at_dest(path), path.starts_with("zeta"), "{path}");
            assert_eq!(rig.at_source(path), path.starts_with("photos") || !is_move, "❗ {path}");
        }
        let done = rig.journaled.events.source_items_done.lock_ignore_poison();
        let photos = done.iter().rfind(|event| event.source_path.ends_with("photos"));
        let photos = photos.expect("a verdict");
        assert_eq!(
            (photos.outcome, photos.source_removed),
            (SourceItemOutcome::Failed, false)
        );
    }
}

/// ❗ The undo of such a move brings back what moved, and leaves the folder alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_move_past_a_folder_that_wont_open_brings_the_rest_home() {
    let rig = OnDisk::new(true, true, &[]);
    let closed = UnreadableFolder::at(&rig.dir.join("from/photos/deep"));
    let sources = ["photos", "zeta"].map(|name| app_path_of(&rig.dir.join("from").join(name)));
    let (into, events) = (app_path_of(&rig.dir.join("to")), rig.journaled.events.clone());
    let skip = ConflictResolution::Skip;
    let route = Route::on_the_disk(true);
    let id = rig
        .journaled
        .transfer(route, sources.to_vec(), &into, skip, events)
        .await;
    let row = rig.journaled.row(&id);
    assert_eq!((row.items_done, row.items_skipped), (4, Some(1)), "{row:?}");
    let report = rig.journaled.undo(&id).await;
    drop(closed);
    assert!(report.operations[0].refusal.is_none(), "{report:?}");
    assert!(FILES.iter().all(|path| rig.at_source(path)), "{report:?}");
}

/// ❗ What the app does today: the scan ends the job, with the failure it always had.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_switch_a_folder_that_wont_open_stops_the_job_as_it_always_did() {
    for (is_move, staged) in [(false, false), (true, true)] {
        let rig = OnDisk::new(false, staged, &[]);
        let _closed = UnreadableFolder::at(&rig.dir.join("from/photos/deep"));
        rig.run(is_move).await;
        let (error, list) = stopped(&rig.journaled);
        assert!(matches!(error, WriteOperationError::IoError { .. }), "{error:?}");
        assert!(list.is_none());
        assert!(FILES.iter().all(|path| rig.at_source(path) && !rig.at_dest(path)));
    }
}

// ---- Between volumes ----

/// ❗ The same between volumes, whichever backend the folder is on. Its twin at the destination is made
/// before the folder is listed, and holds nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_wont_open_between_volumes_is_one_item_and_the_rest_goes_on() {
    for kind in [BackendKind::Local, BackendKind::Smb] {
        for (is_move, ops, folder) in [
            (false, 1, "/photos/deep"),
            (false, 4, "/photos/deep"),
            (true, 1, "/photos/deep"),
            (true, 4, "/photos/deep"),
            (true, 1, "/photos"),
        ] {
            let rig = Between::new(true, kind, ops, |source| source).await;
            rig.source.inner().set_unreadable_folder(&app_path_buf(folder));
            rig.run(is_move).await;
            rig.source.inner().clear_unreadable_folders();
            let list = finished(&rig.journaled);
            assert_eq!((list.files, list.items.len()), (1, 1), "{list:?}");
            assert_is_the_folder(&list.items[0], folder);
            for path in FILES {
                let is_in_it = format!("/{path}").starts_with(folder);
                assert_eq!(rig.at_dest(path).await, !is_in_it, "{folder}: {path}");
                assert_eq!(rig.at_source(path).await, is_in_it || !is_move, "❗ {folder}: {path}");
            }
            let complete = rig.journaled.events.complete.lock_ignore_poison()[0].clone();
            assert_eq!(complete.files_skipped, 1, "{complete:?}");
        }
    }
}

/// ❗ An empty one there too, whose delete no server would refuse.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_between_volumes_leaves_an_empty_folder_that_wont_open() {
    use cmdr_fs::volume::Volume;
    let rig = Between::new(true, BackendKind::Local, 1, |source| source).await;
    let closed: AppPathBuf = app_path_buf("/zeta/alone/closed");
    let source = rig.source.inner();
    source.create_directory_all(&closed).await.expect("a folder");
    source.set_unreadable_folder(&app_path_buf("/zeta/alone/closed"));
    rig.run(true).await;
    assert_is_the_folder(&finished(&rig.journaled).items[0], "/zeta/alone/closed");
    assert!(
        rig.source.inner().is_directory(&closed).await.unwrap_or(false),
        "❗ it's gone"
    );
    assert!(rig.at_dest("zeta/last.txt").await);
}

/// ❗ One that opens again by the time the move removes what it carried is no emptier for it: nothing of it
/// was carried, so it stays, and the folder that holds nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_opens_again_before_the_originals_go_stays_all_the_same() {
    use crate::transfer::volume::FaultyOp;
    use cmdr_fs::volume::{Volume, VolumeError};
    let closed = "/zeta/alone/closed";
    let refuses_once = |source: crate::transfer::volume::FaultyVolume<_>| {
        let error = VolumeError::PermissionDenied {
            path: closed.to_owned(),
            raw_os_error: None,
        };
        source.failing_call_at(FaultyOp::ListDirectory, closed, 1, error)
    };
    let rig = Between::new(true, BackendKind::Local, 1, refuses_once).await;
    let folder: AppPathBuf = app_path_buf(closed);
    let source = rig.source.inner();
    source.create_directory_all(&folder).await.expect("a folder");
    rig.run(true).await;
    assert!(rig.source.fault_fired(FaultyOp::ListDirectory));
    // By the time it was counted for the list it opened, so the count is a true one.
    assert_eq!(finished(&rig.journaled).items[0].path, closed);
    let stands = rig.source.inner().is_directory(&folder).await;
    assert!(stands.unwrap_or(false), "❗ it's gone");
    assert!(rig.at_dest("zeta/last.txt").await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_switch_a_folder_that_wont_open_between_volumes_stops_the_job() {
    for is_move in [false, true] {
        let rig = Between::new(false, BackendKind::Local, 1, |source| source).await;
        rig.source.inner().set_unreadable_folder(&app_path_buf("/photos/deep"));
        rig.run(is_move).await;
        rig.source.inner().clear_unreadable_folders();
        let (error, list) = stopped(&rig.journaled);
        assert!(
            matches!(error, WriteOperationError::PermissionDenied { .. }),
            "{error:?}"
        );
        assert!(list.is_none() && rig.all_at_source().await);
        assert!(
            !rig.at_dest("zeta/last.txt").await,
            "the scan ends it before a byte moves"
        );
    }
}
