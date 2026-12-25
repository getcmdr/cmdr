//! The reversal runner's own cells: which progress frames go out, and the acts it
//! performs.

use super::*;
use crate::testing::TestOperations;
use cmdr_fs::app_path;

/// Two rules govern which frames go out, and both matter: the throttle keeps a
/// million-item reversal from emitting an event per item, and the "landed on
/// the total" exemption keeps a throttled run from ending on a stale frame that
/// says 1 of 3.
#[test]
fn the_throttle_holds_frames_back_but_never_the_one_that_lands_on_the_total() {
    let engine = TestOperations::new();
    let reversal = Reversal::emitting_every(&engine, "progress-throttle", Duration::from_secs(600));
    let runner = reversal.runner();
    let report = |files_done: u64| RollbackProgress {
        checking_originals: false,
        files_done,
        files_total: 3,
        bytes_done: files_done,
        bytes_total: 3,
        current_name: None,
    };

    runner.report_progress(report(0));
    runner.report_progress(report(1));
    runner.report_progress(report(2));
    assert_eq!(
        reversal.frames().len(),
        1,
        "the first frame goes out at once; the interval holds the rest back"
    );

    runner.report_progress(report(3));
    let frames = reversal.frames();
    assert_eq!(frames.len(), 2, "the frame that reaches the total ignores the throttle");
    assert_eq!(frames[1].files_done, 3);
    assert_eq!(frames[1].phase, WriteOperationPhase::RollingBack);
}

/// The check of a compress's originals goes through the same throttle, ❌ never one event per
/// file. What the throttle never holds back is a frame that changes what's counted, or that
/// starts the count over.
#[test]
fn a_check_of_the_originals_is_throttled_but_its_start_restart_and_end_go_out() {
    use WriteOperationPhase::{CheckingOriginals, RollingBack};

    let engine = TestOperations::new();
    let reversal = Reversal::emitting_every(&engine, "check-throttle", Duration::from_secs(600));
    let runner = reversal.runner();
    let report = |checking_originals, files_done: u64, files_total: u64| {
        runner.report_progress(RollbackProgress {
            checking_originals,
            files_done,
            files_total,
            bytes_done: 0,
            bytes_total: 0,
            current_name: None,
        });
    };

    report(false, 0, 1);
    for checked in 0..400 {
        report(true, checked, 1_000);
    }
    // A pause ended: the check starts over.
    for checked in 0..=1_000 {
        report(true, checked, 1_000);
    }
    report(false, 1, 1);

    let frames: Vec<_> = reversal
        .frames()
        .iter()
        .map(|frame| (frame.phase, frame.files_done, frame.files_total))
        .collect();
    assert_eq!(
        frames,
        [
            (RollingBack, 0, 1),
            (CheckingOriginals, 0, 1_000),
            (CheckingOriginals, 0, 1_000),
            (CheckingOriginals, 1_000, 1_000),
            (RollingBack, 1, 1),
        ]
    );
}

/// ❗ Undoing a move on an object store, where a big file's rename is a copy
/// (`Volume::rename_work`) and `rename` refuses it: the file goes back
/// copied and then deleted, never through the `rename` that would fail.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_same_volume_restore_that_renames_by_copy_goes_back_by_copy() {
    use cmdr_fs::volume::{InMemoryVolume, Volume};

    let volume: Arc<dyn Volume> = Arc::new(
        InMemoryVolume::new("Bucket")
            .with_whole_publish()
            .with_renames_by_copy()
            .with_space_info(1_000_000, 1_000_000),
    );
    volume.create_directory(app_path!("/moved")).await.unwrap();
    volume
        .create_file(app_path!("/moved/big.mov"), b"frames")
        .await
        .unwrap();
    let engine = TestOperations::new();
    let reversal = Reversal::on(&engine, "restore-by-copy");

    reversal
        .runner()
        .perform(InverseAct::Restore {
            from: &volume,
            from_path: app_path!("/moved/big.mov"),
            to: &volume,
            to_path: app_path!("/home/big.mov"),
            same_volume: true,
            force: false,
            is_directory: false,
            moved_copy_may_wait: false,
        })
        .await
        .expect("the restore lands");

    assert!(volume.exists(app_path!("/home/big.mov")).await, "back where it started");
    assert!(
        !volume.exists(app_path!("/moved/big.mov")).await,
        "and gone from where it was"
    );
}

/// ❗ `write_op_type` falls through to a delete, so each inverse kind that isn't a removal
/// needs its own arm: without one, an attributes undo would show in the queue,
/// `cmdr://state`, and the quit prompt as a DELETE.
#[test]
fn an_undo_runs_as_its_own_kind_and_only_a_removal_as_a_delete() {
    use cmdr_operation_log::rollback::inverse_kind;

    assert_eq!(write_op_type(OpKind::Attributes), WriteOperationType::Attributes);
    assert_eq!(write_op_type(OpKind::Tag), WriteOperationType::Tag);
    for kind in [
        OpKind::Copy,
        OpKind::Move,
        OpKind::Trash,
        OpKind::Rename,
        OpKind::CreateFolder,
        OpKind::CreateFile,
        OpKind::ArchiveEdit,
        OpKind::Tag,
        OpKind::Attributes,
    ] {
        let inverse = inverse_kind(kind);
        assert_eq!(
            write_op_type(inverse) == WriteOperationType::Delete,
            inverse == OpKind::Delete,
            "{kind:?}'s undo runs as {:?}",
            write_op_type(inverse)
        );
    }
}

/// The attributes act lands the whole target, and a node that took the item's name since
/// the planner's check is refused typed, never written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_attributes_act_lands_the_target_and_refuses_another_node() {
    use cmdr_fs::file_identity::FileId;
    use cmdr_fs::volume::{InMemoryVolume, Volume};

    let volume: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("V"));
    volume.create_file(app_path!("/a.txt"), b"x").await.unwrap();
    let current = volume.read_attributes(app_path!("/a.txt")).await.unwrap();
    let engine = TestOperations::new();
    let reversal = Reversal::on(&engine, "attributes-act");
    let act = |target| InverseAct::WriteAttributes {
        volume_id: "v",
        volume: &volume,
        path: app_path!("/a.txt"),
        target,
    };

    let wanted = cmdr_fs::metadata::AttributeState {
        mode: Some(0o600),
        ..current
    };
    reversal.runner().perform(act(&wanted)).await.expect("lands");
    assert_eq!(
        volume.read_attributes(app_path!("/a.txt")).await.unwrap().mode,
        Some(0o600)
    );

    let stranger = cmdr_fs::metadata::AttributeState {
        mode: Some(0o777),
        identity: Some(FileId::from_stored(0, 999_999)),
        ..current
    };
    let refused = reversal.runner().perform(act(&stranger)).await;
    assert!(matches!(refused, Err(ActRefusal::NotTheCheckedItem)), "{refused:?}");
    assert_eq!(
        volume.read_attributes(app_path!("/a.txt")).await.unwrap().mode,
        Some(0o600),
        "untouched"
    );
}

/// ❗ An item that was held never went under its private name, so nothing is left for the leftover
/// sweep. The sweep runs beside the next undo, which hides the same item under the same name: it
/// gave it a name back in the middle of that, and the undo then took it for gone. One that did go,
/// or may have, is still the sweep's.
#[tokio::test]
async fn only_an_item_that_may_be_hidden_is_left_to_the_sweep() {
    use crate::transfer::volume::held_volume::{HeldVolume, busy_error};
    use cmdr_fs::volume::{InMemoryVolume, Volume};

    let before = app_path!("/b");
    let private = app_path!("/.cmdr-bulk-rename-1");
    let home = app_path!("/a");
    for (label, refusal, left) in [
        ("held", Some(busy_error()), 0),
        ("cut off", Some(VolumeError::ConnectionTimeout("no answer".into())), 1),
        ("moved", None, 1),
    ] {
        // Knowing no volume by that id, so what's left to the sweep waits for one.
        let engine = TestOperations::new();
        let inner = Arc::new(InMemoryVolume::new("Drive"));
        inner.create_file(before, b"a").await.unwrap();
        let mut drive = HeldVolume::over(&inner);
        if let Some(refusal) = refusal {
            drive = drive.holding("/b", 1, refusal);
        }
        let volume: Arc<dyn Volume> = Arc::new(drive);
        let reversal = Reversal::on(&engine, "hidden");
        let runner = reversal.runner();

        let item = HiddenItem {
            volume_id: "drive",
            volume: &volume,
            private,
            before,
            home,
        };
        assert!(runner.about_to_hide(item).await, "{label}: it's written down");
        let _ = runner
            .perform(InverseAct::Restore {
                from: &volume,
                from_path: before,
                to: &volume,
                to_path: private,
                same_volume: true,
                force: false,
                is_directory: false,
                moved_copy_may_wait: false,
            })
            .await;
        runner.hidden.release();

        let ledger = engine.stores().ledger();
        assert_eq!(ledger.pending_paths().len(), left, "{label}");
    }
}
