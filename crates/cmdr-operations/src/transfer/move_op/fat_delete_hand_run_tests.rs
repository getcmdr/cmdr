//! Folders deleted for good on a real FAT32 and a real exFAT image (macOS), where the kernel keeps
//! `name`'s tags in `._name` and removes that file along with `name`.
//!
//! ❗ HAND-RUN, never in a lane, for the reason and by the rules in `fat_merge_hand_run_tests.rs`, whose
//! rig this shares: one attach and one detach per test, and `pnpm check disk-images` subtracts this
//! module (`diskImageHandRunTestAtoms`). Run it with
//! `cargo nextest run -p cmdr-operations --run-ignored only -E 'test(fat_delete_hand_run::)'`.
//! What needs no such drive is in `../../delete/dotted_files_tests.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::disk_images::CreateFs;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::fat_merge_hand_run::{BOTH_ORDERS, Rig, listed, on_a_drive, seed_both_orders, tagged};
use super::test_support::{OnAnnounce, make_state};
use crate::delete::delete_files_with_progress_inner;
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::state::{OperationIntent, WriteOperationState};
use crate::testing::TestOperations;
use crate::types::{WriteOperationConfig, WriteOperationError};

/// `album` in a folder of its own: pairs listed in both orders, tagged folders, an empty one, and a
/// `._alone` of nobody's.
fn tagged_album(rig: &Rig, cell: &str) -> PathBuf {
    let (_, parent) = rig.cell(cell);
    let album = parent.join("album");
    // First, into an untouched folder, where the slots fall as it needs them.
    seed_both_orders(&album);
    tagged(&album, "sub/deep/in.txt", "in");
    std::fs::create_dir(album.join("empty")).expect("mkdir");
    for folder in ["", "sub", "sub/deep", "empty"] {
        xattr::set(album.join(folder), "user.cmdr-test", b"a folder's").expect("tag");
    }
    std::fs::write(album.join("._alone"), "a file of its own").expect("write");
    album
}

/// Every file under `folder`, the `._name` ones too.
fn files_in(folder: &Path) -> usize {
    let inside = listed(folder).into_iter().map(|name| folder.join(name));
    inside.map(|path| if path.is_dir() { files_in(&path) } else { 1 }).sum()
}

fn delete_on(state: &Arc<WriteOperationState>, folder: &Path) -> (CollectorEventSink, Result<(), WriteOperationError>) {
    let events = CollectorEventSink::new();
    let ended = delete_files_with_progress_inner(
        &events,
        &OperationId::from_wire("fat-delete"),
        state,
        &[folder.to_path_buf()],
        &WriteOperationConfig::default(),
    );
    (events, ended)
}

/// Deletes `folder` and finds nothing of it left, its own `._name` included.
fn goes_whole(folder: &Path, what: &str) {
    let files = files_in(folder);
    let (events, ended) = delete_on(&make_state(&TestOperations::new(), 0), folder);
    ended.unwrap_or_else(|e| panic!("{what}: {e:?}"));
    let parent = folder.parent().expect("a parent");
    assert_eq!(listed(parent), Vec::<String>::new(), "{what}");
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete[0].files_processed, files, "{what}: each file counts once");
}

fn a_tagged_folder(rig: &Rig) {
    let album = tagged_album(rig, "tagged");
    assert!(
        files_in(&album) > 2 * BOTH_ORDERS.len(),
        "the drive keeps the tags as files"
    );
    goes_whole(&album, "tagged");
}

/// The same through the volume engine, several files at once.
fn through_the_volume_engine(rig: &Rig) {
    let album = tagged_album(rig, "volume");
    let parent = album.parent().expect("a parent").to_path_buf();
    let files = files_in(&album);
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    runtime.block_on(async {
        let engine = TestOperations::new();
        let host = crate::host::testing::pane_order_host();
        let id = test_volume_id("fat-delete");
        let volume = crate::local_disk::folder_volume("USB", rig.drive.clone(), host);
        engine.volumes().register(&id, volume);
        let events = Arc::new(CollectorEventSink::new());
        engine
            .delete_files_start(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                vec![crate::testing::app_path_of(&album)],
                WriteOperationConfig::default(),
                Some(id),
                Initiator::User,
                None,
            )
            .await
            .expect("starts");
        wait_until_async(Duration::from_secs(20), "the delete to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        let errors = events.errors.lock_ignore_poison();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(events.complete.lock_ignore_poison()[0].files_processed, files);
    });
    assert_eq!(listed(&parent), Vec::<String>::new());
}

/// Somebody else removes an item right before its turn, and the kernel its `._name`.
fn an_item_that_leaves_by_itself(rig: &Rig) {
    let album = tagged_album(rig, "vanishes");
    let hook = OnAnnounce::new();
    let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
    let leaves = album.join(BOTH_ORDERS[0]);
    hook.set(move |_| drop(std::fs::remove_file(&leaves)));

    let (_, ended) = delete_on(&make_state(&engine, 0), &album);

    ended.expect("everything goes");
    assert_eq!(listed(album.parent().expect("a parent")), Vec::<String>::new());
}

/// Cancelled between files, then deleted again.
fn a_cancelled_delete(rig: &Rig) {
    for stop_at in [1, 2, 5] {
        let what = format!("cancel-{stop_at}");
        let album = tagged_album(rig, &what);
        let hook = OnAnnounce::new();
        let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
        let state = make_state(&engine, 0);
        let (intent, seen) = (Arc::clone(&state), AtomicUsize::new(0));
        hook.set(move |_| {
            if seen.fetch_add(1, Ordering::Relaxed) + 1 == stop_at {
                intent.intent().set_for_test(OperationIntent::Stopped);
            }
        });

        let (_, ended) = delete_on(&state, &album);

        assert!(
            matches!(ended, Err(WriteOperationError::Cancelled { .. })),
            "{what}: {ended:?}"
        );
        assert!(album.exists(), "{what}");
        goes_whole(&album, &what);
    }
}

/// A picked folder holding nothing but a `._` file: that one is listed, so it goes as itself.
fn a_folder_of_one_dotted_file(rig: &Rig) {
    let (_, parent) = rig.cell("alone");
    std::fs::create_dir(parent.join("album")).expect("mkdir");
    std::fs::write(parent.join("album/._alone"), "picked with its folder").expect("write");
    goes_whole(&parent.join("album"), "alone");
}

/// A `._` file arrives once the folder is empty: nobody picked it, so both stay and the person hears so.
///
/// ❗ The last cell. A bare `rmdir` of such a folder hung a FAT32 test in the kernel for good
/// (`crates/cmdr-fs/DETAILS.md` § "`testing::disk_images`"), so a removal that no longer looks first
/// would leave this image attached.
fn a_dotted_file_nobody_picked(rig: &Rig) {
    let (_, parent) = rig.cell("late");
    let album = parent.join("album");
    tagged(&album, "x", "x");
    let late = album.join("._late");
    let hook = OnAnnounce::new();
    let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
    hook.set({
        let (album, late) = (album.clone(), late.clone());
        move |path| {
            if path == album {
                std::fs::write(&late, "the only copy").expect("it arrives");
            }
        }
    });

    let (events, ended) = delete_on(&make_state(&engine, 0), &album);

    assert!(
        matches!(&ended, Err(WriteOperationError::FolderStayed { holds_items: true, .. })),
        "{ended:?}"
    );
    assert!(events.complete.lock_ignore_poison().is_empty(), "never done over it");
    assert_eq!(listed(&album), ["._late"]);
    assert_eq!(std::fs::read_to_string(&late).expect("still there"), "the only copy");
}

fn every_cell(rig: &Rig) {
    a_tagged_folder(rig);
    through_the_volume_engine(rig);
    an_item_that_leaves_by_itself(rig);
    a_cancelled_delete(rig);
    a_folder_of_one_dotted_file(rig);
    a_dotted_file_nobody_picked(rig);
}

#[test]
#[ignore = "hand-run: attaches a real FAT32 image, whose FSKit unmount no lane may drive"]
fn a_delete_on_fat32_takes_what_was_picked_and_nothing_else() {
    on_a_drive(CreateFs::LegacyFat32, "CMDRDELF", every_cell);
}

#[test]
#[ignore = "hand-run: attaches a real exFAT image, whose FSKit unmount no lane may drive"]
fn a_delete_on_exfat_takes_what_was_picked_and_nothing_else() {
    on_a_drive(CreateFs::LegacyExFat, "CMDRDELX", every_cell);
}
