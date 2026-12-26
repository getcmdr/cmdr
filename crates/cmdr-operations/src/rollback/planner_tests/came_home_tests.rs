//! ❗ An undo of a move that copies its file home and then can't remove the moved copy
//! (`crates/cmdr-operation-log/DETAILS.md` § "A move back that's half done"). The row remembers
//! what came home, and only that lets a later try delete the copy. In every other case both
//! files stay.

use std::pin::Pin;
use std::sync::Arc;

use super::test_support::*;
use crate::transfer::volume::held_volume::{HeldVolume, busy_error};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{
    BackendKind, EntryKind, InMemoryVolume, ListingProgress, NodeIdentity, Volume, VolumeError, VolumeReadStream,
};
use cmdr_operation_log::rollback::RollbackReport;
use cmdr_operation_log::types::{ItemOutcome, OpKind, RollbackState, SkipReason};
use cmdr_operation_log::writer::JournalItem;
use futures_util::FutureExt;

/// Where the two ends of a move back sit, for every way one copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Between {
    TwoDrives,
    /// An object store's big file: its rename is a copy the engine runs.
    OneStoreByCopy,
    /// An object store's small file: its rename is one call that copies and deletes inside.
    OneStoreInOneCall,
}

const EVERYWHERE: [Between; 3] = [Between::TwoDrives, Between::OneStoreByCopy, Between::OneStoreInOneCall];

/// Every try one undo makes on a held item: four on the spot, one at the end. A batch rename's
/// has no last one.
fn all_tries(kind: OpKind) -> usize {
    if kind == OpKind::Rename { 4 } else { 5 }
}

fn denied() -> VolumeError {
    VolumeError::PermissionDenied {
        path: "/moved/a.jpg".into(),
        raw_os_error: None,
    }
}

/// A file moved from `/home/a.jpg` to `/moved/a.jpg`, whose undo meets `held` there.
struct Moved {
    rig: Rig,
    home: Arc<InMemoryVolume>,
    there: Arc<InMemoryVolume>,
    held: Arc<HeldVolume>,
}

impl Moved {
    async fn new(between: Between, kind: OpKind, hold: impl FnOnce(HeldVolume) -> HeldVolume) -> Self {
        Self::with_row(between, kind, |row| row, hold).await
    }

    async fn with_row(
        between: Between,
        kind: OpKind,
        shape: impl FnOnce(JournalItem) -> JournalItem,
        hold: impl FnOnce(HeldVolume) -> HeldVolume,
    ) -> Self {
        let rig = Rig::on_this_runtime();
        let there = InMemoryVolume::new("There").with_space_info(1_000_000, 1_000_000);
        let there = Arc::new(match between {
            Between::TwoDrives => there,
            Between::OneStoreByCopy => there.with_whole_publish().with_renames_by_copy(),
            Between::OneStoreInOneCall => there.with_whole_publish().with_object_store_renames(),
        });
        mkdir(&there, "/moved").await;
        put(&there, "/moved/a.jpg", b"photo").await;
        let held = Arc::new(hold(HeldVolume::over(&there)));
        rig.vm.register("there", Arc::clone(&held) as Arc<dyn Volume>);
        let (home, home_id) = if between == Between::TwoDrives {
            let home = Arc::new(InMemoryVolume::new("Home").with_space_info(1_000_000, 1_000_000));
            rig.register("home", Arc::clone(&home));
            (home, "home")
        } else {
            (Arc::clone(&there), "there")
        };
        mkdir(&home, "/home").await;
        rig.seed(
            "op",
            kind,
            home_id,
            Some("there"),
            RollbackState::Rollbackable,
            vec![shape(file_unit(0, home_id, "/home/a.jpg", "there", "/moved/a.jpg", 5))],
        );
        Self { rig, home, there, held }
    }

    /// One whose first undo brought the file home and was refused the delete with `refusal`,
    /// every time; the second undo is free to act.
    async fn half_done(between: Between, refusal: VolumeError) -> Self {
        let tries = if refusal.is_in_use() { 5 } else { 1 };
        let moved = Self::new(between, OpKind::Move, |v| v.holding("/moved/a.jpg", tries, refusal)).await;
        let report = moved.rig.rollback("op").await;
        assert_eq!(report.final_state, RollbackState::PartiallyRolledBack, "{report:?}");
        moved.assert_both().await;
        moved
    }

    async fn again(&self) -> RollbackReport {
        self.rig.rollback_as("op", "inv-2").await
    }

    /// The next undo keeps both files, never tried a removal, and says why.
    async fn assert_kept_by_the_next_undo(&self, what: &str) {
        let tries = self.held.tries_at("/moved/a.jpg");
        let report = self.again().await;
        assert_eq!(reasons(&report), [SkipReason::BothKept], "{what}: {report:?}");
        assert_eq!(report.final_state, RollbackState::PartiallyRolledBack, "{what}");
        assert!(exists(&self.home, "/home/a.jpg").await, "{what}");
        assert!(exists(&self.there, "/moved/a.jpg").await, "{what}");
        assert_eq!(self.held.tries_at("/moved/a.jpg"), tries, "{what}: no removal tried");
    }

    async fn assert_both(&self) {
        assert_eq!(read(&self.home, "/home/a.jpg").await, b"photo");
        assert_eq!(read(&self.there, "/moved/a.jpg").await, b"photo");
    }

    async fn assert_only_home(&self) {
        assert_eq!(read(&self.home, "/home/a.jpg").await, b"photo");
        assert!(!exists(&self.there, "/moved/a.jpg").await);
    }
}

fn reasons(report: &RollbackReport) -> Vec<SkipReason> {
    report.skips.iter().map(|skip| skip.reason).collect()
}

/// Held for a moment: the same undo finishes it, and copies the bytes once.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_held_for_a_moment_goes_in_the_same_undo() {
    for between in EVERYWHERE {
        for kind in [OpKind::Move, OpKind::Rename] {
            for tries in [1, all_tries(kind) - 1] {
                let moved = Moved::new(between, kind, |v| v.holding("/moved/a.jpg", tries, busy_error())).await;
                let report = moved.rig.rollback("op").await;
                let what = format!("{between:?} {kind:?} {tries}: {report:?}");
                assert_eq!(report.final_state, RollbackState::RolledBack, "{what}");
                moved.assert_only_home().await;
                assert_eq!(moved.held.tries_at("/moved/a.jpg"), tries + 1, "{what}");
            }
        }
    }
}

/// Held throughout, the row says the file is back; the next undo removes only the copy.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_held_throughout_goes_in_the_next_undo() {
    for between in EVERYWHERE {
        for kind in [OpKind::Move, OpKind::Rename] {
            let moved = Moved::new(between, kind, |v| {
                v.holding("/moved/a.jpg", all_tries(kind), busy_error())
            })
            .await;
            let report = moved.rig.rollback("op").await;
            let what = format!("{between:?} {kind:?}: {report:?}");
            assert_eq!(reasons(&report), [SkipReason::MovedCopyInUse], "{what}");
            moved.assert_both().await;
            let row = &moved.rig.read_items("op")[0];
            assert_eq!(row.outcome, ItemOutcome::Skipped, "{what}");
            assert!(row.came_home.is_some(), "{what}");
            let op = moved.rig.read_op("op");
            assert_eq!(op.rollback_state, RollbackState::PartiallyRolledBack, "{what}");
            assert!(!op.nothing_rolled_back, "the file is home: {what}");

            let report = moved.again().await;
            assert_eq!(report.final_state, RollbackState::RolledBack, "{what}: {report:?}");
            moved.assert_only_home().await;
            let row = &moved.rig.read_items("op")[0];
            assert_eq!((row.outcome, row.came_home), (ItemOutcome::RolledBack, None));
        }
    }
}

/// Missing rights are remembered the same way, and not tried again at once.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_the_server_wont_delete_is_remembered_too() {
    for between in EVERYWHERE {
        let moved = Moved::new(between, OpKind::Rename, |v| v.holding("/moved/a.jpg", 1, denied())).await;
        let report = moved.rig.rollback("op").await;
        assert_eq!(reasons(&report), [SkipReason::MovedCopyStays], "{between:?}");
        assert_eq!(moved.held.tries_at("/moved/a.jpg"), 1);
        moved.assert_both().await;

        assert_eq!(
            moved.again().await.final_state,
            RollbackState::RolledBack,
            "{between:?}"
        );
        moved.assert_only_home().await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_app_restart_between_the_two_undos_changes_nothing() {
    let moved = Moved::half_done(Between::TwoDrives, busy_error()).await;
    let moved = Moved {
        rig: moved.rig.relaunched(),
        ..moved
    };
    assert_eq!(moved.again().await.final_state, RollbackState::RolledBack);
    moved.assert_only_home().await;
}

/// ❗ A big undo dies further on, long before its page is written down: the next one still knows
/// the file it brought home.
#[tokio::test(start_paused = true)]
async fn a_crash_later_in_the_undo_keeps_the_record() {
    let refusals = Arc::new(tokio::sync::Semaphore::new(0));
    let counted = Arc::clone(&refusals);
    let moved = Moved::new(Between::TwoDrives, OpKind::Move, |v| {
        v.holding("/moved/a.jpg", 4, busy_error())
            .holding("/moved/b.jpg", 1, busy_error())
            .on_refusal(move |_, _| counted.add_permits(1))
    })
    .await;
    put(&moved.there, "/moved/b.jpg", b"other").await;
    moved.rig.seed(
        "two",
        OpKind::Move,
        "home",
        Some("there"),
        RollbackState::Rollbackable,
        vec![
            file_unit(0, "home", "/home/b.jpg", "there", "/moved/b.jpg", 5),
            file_unit(1, "home", "/home/a.jpg", "there", "/moved/a.jpg", 5),
        ],
    );

    tokio::select! {
        report = moved.rig.rollback("two") => panic!("it dies before its end: {report:?}"),
        // `a.jpg` took its four tries on the spot, and `b.jpg` just met its holder.
        _ = refusals.acquire_many(5) => {}
    }
    moved.assert_both().await;

    let report = moved.rig.rollback_as("two", "inv-2").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_only_home().await;
    // The two shared one flush, so `b.jpg` had its record too before it met the holder.
    assert_eq!(read(&moved.home, "/home/b.jpg").await, b"other");
    assert!(!exists(&moved.there, "/moved/b.jpg").await);
}

/// ❗ The file at home was edited or replaced, at any size, or only touched: both stay.
#[tokio::test(start_paused = true)]
async fn a_home_copy_that_changed_since_keeps_both() {
    for between in EVERYWHERE {
        for (what, bytes, date) in [
            ("edited at the same size", &b"mine!"[..], MT + 60),
            ("edited at the same date", b"longer than it was", MT),
            ("only saved again", b"photo", MT + 60),
        ] {
            let moved = Moved::half_done(between, busy_error()).await;
            moved
                .home
                .replace_file_from_outside(app_path!("/home/a.jpg"), bytes.to_vec(), date);
            moved
                .assert_kept_by_the_next_undo(&format!("{between:?}, {what}"))
                .await;
            assert_eq!(read(&moved.home, "/home/a.jpg").await, bytes);
        }
        // Another file under its name, the same size and date: only its node differs.
        let moved = Moved::half_done(between, busy_error()).await;
        moved.home.delete(app_path!("/home/a.jpg")).await.unwrap();
        put(&moved.home, "/home/a.jpg", b"mine!").await;
        moved
            .assert_kept_by_the_next_undo(&format!("{between:?}, another file"))
            .await;
    }
}

/// ❗ Other bytes under the very same look, at either place: the same node, size, and date. A tag
/// editor leaves that (it saves in place and puts the date back), and so does a second save in
/// the second a store dated the file by itself. Only the bytes tell, and one of them may be all
/// there is of an edit.
#[tokio::test(start_paused = true)]
async fn other_bytes_behind_the_same_look_keep_both() {
    for between in EVERYWHERE {
        for edited_at_home in [true, false] {
            let moved = Moved::half_done(between, busy_error()).await;
            let (volume, path) = if edited_at_home {
                (&moved.home, "/home/a.jpg")
            } else {
                (&moved.there, "/moved/a.jpg")
            };
            let date = volume
                .get_metadata(AppPath::from_normalized(path).unwrap())
                .await
                .unwrap()
                .modified_at
                .expect("a date");
            volume.replace_file_from_outside(AppPath::from_normalized(path).unwrap(), b"mine!".to_vec(), date);
            moved
                .assert_kept_by_the_next_undo(&format!("{between:?}, at home: {edited_at_home}"))
                .await;
            assert_eq!(read(volume, path).await, b"mine!");
        }
    }
}

/// The same, by whoever held it, between two tries of one undo.
#[tokio::test(start_paused = true)]
async fn other_bytes_saved_between_two_tries_keep_both() {
    for saved_at in [1, 4] {
        let moved = Moved::new(Between::TwoDrives, OpKind::Move, |v| {
            v.holding("/moved/a.jpg", saved_at, busy_error())
                .on_refusal(move |there, refused| {
                    if refused == saved_at {
                        there.replace_file_from_outside(app_path!("/moved/a.jpg"), b"mine!".to_vec(), MT);
                    }
                })
        })
        .await;
        let report = moved.rig.rollback("op").await;
        assert_eq!(reasons(&report), [SkipReason::BothKept], "{saved_at}: {report:?}");
        assert_eq!(read(&moved.there, "/moved/a.jpg").await, b"mine!");
        assert_eq!(read(&moved.home, "/home/a.jpg").await, b"photo");
    }
}

/// A save behind a read that has the old bytes shows in the look taken after it.
#[tokio::test(start_paused = true)]
async fn a_save_while_the_bytes_are_read_keeps_both() {
    let moved = Moved::half_done(Between::TwoDrives, busy_error()).await;
    let there = Arc::clone(&moved.there);
    moved.held.once_opened(move || {
        there.replace_file_from_outside(app_path!("/moved/a.jpg"), b"mine!".to_vec(), MT + 60);
    });
    moved.assert_kept_by_the_next_undo("saved while read").await;
    assert_eq!(read(&moved.there, "/moved/a.jpg").await, b"mine!");
}

/// ❗ Saved over while its bytes were on their way home: what came home is the version from before,
/// and the only copy of the save is the one the move back would delete.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_saved_over_while_it_is_copied_home_stays() {
    let moved = Moved::new(Between::TwoDrives, OpKind::Move, |v| v).await;
    let there = Arc::clone(&moved.there);
    moved.held.once_opened(move || {
        there.replace_file_from_outside(app_path!("/moved/a.jpg"), b"mine!".to_vec(), MT + 60);
    });

    let report = moved.rig.rollback("op").await;
    assert_eq!(reasons(&report), [SkipReason::BothKept], "{report:?}");
    assert_eq!(read(&moved.home, "/home/a.jpg").await, b"photo");
    assert_eq!(read(&moved.there, "/moved/a.jpg").await, b"mine!");
    assert!(moved.held.tried().is_empty(), "no removal tried");

    moved.assert_kept_by_the_next_undo("saved while copied").await;
}

/// ❗ A place that can't say how big the moved copy is, or when it was saved, or whose one look at
/// it failed, can't show a save made while it was copied home. So the copy stays, saved over or
/// not, and the next undo keeps both too.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_nobody_can_check_stays() {
    for blind in ["no date", "no size", "a lost look"] {
        for saved in [true, false] {
            let moved = Moved::with_row(
                Between::TwoDrives,
                OpKind::Move,
                |row| JournalItem {
                    mtime: row.mtime.filter(|_| blind != "no date"),
                    size: row.size.filter(|_| blind != "no size"),
                    ..row
                },
                |v| v,
            )
            .await;
            match blind {
                "no date" => moved.there.set_modified_at(app_path!("/moved/a.jpg"), None),
                "no size" => moved.held.tell_no_sizes(),
                _ => moved.held.lose_the_next_look(busy_error()),
            }
            if saved {
                let there = Arc::clone(&moved.there);
                moved.held.once_opened(move || {
                    there.replace_file_from_outside(app_path!("/moved/a.jpg"), b"mine!".to_vec(), MT + 60);
                    if blind == "no date" {
                        there.set_modified_at(app_path!("/moved/a.jpg"), None);
                    }
                });
            }

            let report = moved.rig.rollback("op").await;
            let what = format!("{blind}, saved: {saved}: {report:?}");
            assert!(!moved.held.has_a_look_to_lose(), "{what}");
            assert!(moved.held.tried().is_empty(), "no removal tried: {what}");
            assert_eq!(reasons(&report), [SkipReason::BothKept], "{what}");
            assert_eq!(read(&moved.home, "/home/a.jpg").await, b"photo", "{what}");
            let kept: &[u8] = if saved { b"mine!" } else { b"photo" };
            assert_eq!(read(&moved.there, "/moved/a.jpg").await, kept, "{what}");
        }
    }
}

/// The person deleted the moved copy while it was on its way home, at a place that dates nothing:
/// nothing is left there to keep, so the undo is done.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_nobody_can_check_that_is_gone_by_now_finishes_the_undo() {
    let undated = |row| JournalItem { mtime: None, ..row };
    let moved = Moved::with_row(Between::TwoDrives, OpKind::Move, undated, |v| v).await;
    moved.there.set_modified_at(app_path!("/moved/a.jpg"), None);
    let there = Arc::clone(&moved.there);
    moved.held.once_opened(move || {
        let gone = there.delete(app_path!("/moved/a.jpg")).now_or_never();
        gone.expect("nothing to wait for").expect("the person deletes it");
    });

    let report = moved.rig.rollback("op").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_only_home().await;
}

/// ❗ The disk at home took the bytes and then couldn't say they're on it: the moved copy may be
/// the only whole one, so it stays, in the next undo too. Reading both wouldn't tell, since the
/// computer's memory answers for a disk that lost them.
#[tokio::test(start_paused = true)]
async fn a_home_disk_that_refuses_the_flush_keeps_the_moved_copy() {
    let moved = Moved::new(Between::TwoDrives, OpKind::Move, |v| v).await;
    let refused = VolumeError::IoError {
        message: "Input/output error".into(),
        raw_os_error: None,
    };
    let home = FaultyVolume::wrapping(Arc::clone(&moved.home))
        .failing_call(FaultyOp::FlushWrites, 1, refused)
        .arc();
    moved.rig.vm.register("home", Arc::clone(&home) as Arc<dyn Volume>);

    let report = moved.rig.rollback("op").await;
    assert!(moved.held.tried().is_empty(), "no removal tried: {report:?}");
    assert!(home.fault_fired(FaultyOp::FlushWrites), "{report:?}");
    assert_eq!(reasons(&report), [SkipReason::BothKept], "{report:?}");
    moved.assert_both().await;
    moved.assert_kept_by_the_next_undo("not proven on disk").await;
}

/// A drive with no flush to offer isn't one that refused it: the undo finishes there, as it does
/// on a server, which has none either.
#[tokio::test(start_paused = true)]
async fn a_home_that_offers_no_flush_still_finishes_the_undo() {
    for none in [
        VolumeError::NotSupported,
        // The class every system has a code for: macOS alone has one for `OperationNotSupported`.
        VolumeError::io_of_class("not supported", OsErrorClass::Unsupported),
    ] {
        let moved = Moved::new(Between::TwoDrives, OpKind::Move, |v| v).await;
        let home = FaultyVolume::wrapping(Arc::clone(&moved.home))
            .failing_call(FaultyOp::FlushWrites, 1, none)
            .arc();
        moved.rig.vm.register("home", Arc::clone(&home) as Arc<dyn Volume>);

        let report = moved.rig.rollback("op").await;
        assert!(home.fault_fired(FaultyOp::FlushWrites), "{report:?}");
        assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
        moved.assert_only_home().await;
    }
}

/// ❗ The drive at home was pulled right after it said the bytes are on it: what came home isn't
/// there to see, so the moved copy stays.
#[tokio::test(start_paused = true)]
async fn a_home_drive_that_leaves_after_the_flush_keeps_the_moved_copy() {
    /// Everything on it is out of reach once it flushed.
    struct Pulled {
        inner: Arc<InMemoryVolume>,
    }

    crate::forward_volume_methods!(impl Volume for Pulled, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn flush_writes(&self) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + '_>> {
            Box::pin(async move { self.inner.delete(app_path!("/home/a.jpg")).await })
        }
    });

    let moved = Moved::new(Between::TwoDrives, OpKind::Move, |v| v).await;
    let inner = Arc::clone(&moved.home);
    moved
        .rig
        .vm
        .register("home", Arc::new(Pulled { inner }) as Arc<dyn Volume>);
    let report = moved.rig.rollback("op").await;
    assert!(moved.held.tried().is_empty(), "no removal tried: {report:?}");
    assert_eq!(reasons(&report), [SkipReason::BothKept], "{report:?}");
    assert_eq!(read(&moved.there, "/moved/a.jpg").await, b"photo");
}

/// The flush comes before the removal, not after: a move back that finishes ran exactly one.
#[tokio::test(start_paused = true)]
async fn a_move_back_flushes_what_came_home() {
    let moved = Moved::new(Between::TwoDrives, OpKind::Move, |v| v).await;
    let home = FaultyVolume::wrapping(Arc::clone(&moved.home)).arc();
    moved.rig.vm.register("home", Arc::clone(&home) as Arc<dyn Volume>);
    let report = moved.rig.rollback("op").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_only_home().await;
    assert_eq!(home.calls_to(FaultyOp::FlushWrites), 1);
}

/// Reading both can take minutes, so a stop ends it. Nothing is deleted, and the record stays for
/// the next undo.
#[tokio::test(start_paused = true)]
async fn a_stop_while_the_bytes_are_read_deletes_nothing_and_keeps_the_record() {
    let moved = Moved::half_done(Between::TwoDrives, busy_error()).await;
    let tries = moved.held.tries_at("/moved/a.jpg");
    let reversal = Arc::new(moved.rig.reversal("stopped-while-reading"));
    let stopper = Arc::clone(&reversal);
    moved.held.once_opened(move || stopper.stop());
    let report = moved.rig.rollback_driven_by("op", "inv-2", &reversal).await;
    assert!(report.canceled, "{report:?}");
    moved.assert_both().await;
    assert_eq!(moved.held.tries_at("/moved/a.jpg"), tries, "no removal tried");

    let report = moved.rig.rollback_as("op", "inv-3").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_only_home().await;
}

/// A holder that lets nobody read (Windows) is still a holder: the person closes that app, ❌
/// never hears that one of the two changed.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_nobody_may_read_is_in_use() {
    let moved = Moved::half_done(Between::TwoDrives, busy_error()).await;
    moved.held.refuse_reads(Some(busy_error()));
    let report = moved.again().await;
    assert_eq!(reasons(&report), [SkipReason::MovedCopyInUse], "{report:?}");
    moved.assert_both().await;

    moved.held.refuse_reads(None);
    let report = moved.rig.rollback_as("op", "inv-3").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_only_home().await;
}

#[tokio::test(start_paused = true)]
async fn a_moved_copy_that_changed_since_keeps_both() {
    for between in EVERYWHERE {
        for (bytes, date) in [(&b"mine!"[..], MT + 60), (b"longer than it was", MT)] {
            let moved = Moved::half_done(between, busy_error()).await;
            moved
                .there
                .replace_file_from_outside(app_path!("/moved/a.jpg"), bytes.to_vec(), date);
            moved.assert_kept_by_the_next_undo(&format!("{between:?}")).await;
            assert_eq!(read(&moved.there, "/moved/a.jpg").await, bytes);
        }
    }
}

/// Saved over between two tries of one undo, by whoever held it.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_saved_over_between_two_tries_keeps_both() {
    // A row without a date goes by its size alone, so only what the undo saw shows the save.
    for undated in [false, true] {
        for saved_at in [1, 4] {
            let moved = Moved::with_row(
                Between::TwoDrives,
                OpKind::Move,
                |row| JournalItem {
                    mtime: row.mtime.filter(|_| !undated),
                    ..row
                },
                |v| {
                    v.holding("/moved/a.jpg", saved_at, busy_error())
                        .on_refusal(move |there, refused| {
                            if refused == saved_at {
                                there.replace_file_from_outside(app_path!("/moved/a.jpg"), b"mine!".to_vec(), MT + 60);
                            }
                        })
                },
            )
            .await;
            let report = moved.rig.rollback("op").await;
            assert_eq!(reasons(&report), [SkipReason::BothKept], "{undated} {saved_at}");
            assert_eq!(read(&moved.there, "/moved/a.jpg").await, b"mine!");
            assert_eq!(read(&moved.home, "/home/a.jpg").await, b"photo");
            assert_eq!(moved.held.tries_at("/moved/a.jpg"), saved_at);
        }
    }
}

/// A place that dates no file can't show an edit, so the check can't be made.
#[tokio::test(start_paused = true)]
async fn a_file_without_a_date_keeps_both() {
    for home_side in [true, false] {
        let moved = Moved::with_row(
            Between::TwoDrives,
            OpKind::Move,
            |row| JournalItem { mtime: None, ..row },
            |v| v.holding("/moved/a.jpg", 5, busy_error()),
        )
        .await;
        moved.rig.rollback("op").await;
        // Undated from the start would read the same: the record needs a date to hold at all.
        let (volume, path) = if home_side {
            (&moved.home, app_path!("/home/a.jpg"))
        } else {
            (&moved.there, app_path!("/moved/a.jpg"))
        };
        volume.set_modified_at(path, None);
        moved.assert_kept_by_the_next_undo(&format!("home: {home_side}")).await;
    }
}

/// ❗ The home folder was replaced by a link to the moved copy's: "the file at home" is then
/// the moved copy itself, and deleting it would leave nothing.
#[tokio::test(start_paused = true)]
async fn a_link_that_shows_one_file_at_both_places_keeps_it() {
    let far_later = 4_000_000_000;
    let moved = Moved::half_done(Between::OneStoreByCopy, busy_error()).await;
    moved.home.delete(app_path!("/home/a.jpg")).await.unwrap();
    moved.home.plant_symlink(
        std::path::Path::new("/home/a.jpg"),
        std::path::Path::new("/moved/a.jpg"),
    );
    moved.home.set_modified_at(app_path!("/home/a.jpg"), Some(far_later));
    let report = moved.again().await;
    assert_eq!(reasons(&report), [SkipReason::BothKept], "{report:?}");
    assert_eq!(read(&moved.there, "/moved/a.jpg").await, b"photo");
}

/// The file at home is gone again: the moved copy is the only one, so it's brought home whole.
#[tokio::test(start_paused = true)]
async fn a_home_copy_deleted_since_is_brought_back_again() {
    for between in EVERYWHERE {
        let moved = Moved::half_done(between, busy_error()).await;
        moved.home.delete(app_path!("/home/a.jpg")).await.unwrap();
        assert_eq!(
            moved.again().await.final_state,
            RollbackState::RolledBack,
            "{between:?}"
        );
        moved.assert_only_home().await;
    }
}

/// The person removed the moved copy by hand: nothing is left to do.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_deleted_by_hand_finishes_the_undo() {
    let moved = Moved::half_done(Between::TwoDrives, busy_error()).await;
    moved.there.delete(app_path!("/moved/a.jpg")).await.unwrap();
    assert_eq!(moved.again().await.final_state, RollbackState::RolledBack);
    moved.assert_only_home().await;
}

/// ❗ The same two files with no record (a row an older version held back, or the person's own
/// file at home): the place is taken, as ever.
#[tokio::test(start_paused = true)]
async fn a_row_without_the_record_finds_the_place_taken() {
    for between in EVERYWHERE {
        let moved = Moved::new(between, OpKind::Move, |v| v).await;
        put(&moved.home, "/home/a.jpg", b"photo").await;
        let report = moved.rig.rollback("op").await;
        assert_eq!(reasons(&report), [SkipReason::RestoreTargetOccupied], "{between:?}");
        moved.assert_both().await;
        assert!(moved.held.tried().is_empty());
    }
}

/// A stop between two tries still writes down that the file is home, so the next undo can
/// finish.
#[tokio::test(start_paused = true)]
async fn a_stop_while_waiting_for_the_moved_copy_keeps_the_record() {
    let refusals = Arc::new(tokio::sync::Semaphore::new(0));
    let counted = Arc::clone(&refusals);
    let moved = Moved::new(Between::TwoDrives, OpKind::Move, |v| {
        v.holding("/moved/a.jpg", 1, busy_error())
            .on_refusal(move |_, _| counted.add_permits(1))
    })
    .await;
    let reversal = moved.rig.reversal("stopped-half-done");
    let stopper = async {
        let _one = refusals.acquire().await.unwrap();
        reversal.stop();
    };
    let (report, ()) = tokio::join!(moved.rig.rollback_driven_by("op", "inv-1", &reversal), stopper);
    assert!(report.canceled);
    assert_eq!(reasons(&report), [SkipReason::MovedCopyInUse]);
    moved.assert_both().await;
    // The file is back in its old place, so the operation no longer reads as untouched.
    assert_eq!(report.final_state, RollbackState::PartiallyRolledBack);
    let op = moved.rig.read_op("op");
    assert_eq!(
        (op.rollback_state, op.nothing_rolled_back),
        (RollbackState::PartiallyRolledBack, false)
    );

    assert_eq!(moved.again().await.final_state, RollbackState::RolledBack);
    moved.assert_only_home().await;
}

/// One server two places of the app lead to. It can't say which node a file is, and once
/// `linked`, its `/home` is a link to `/moved`, with that date.
struct RelinkedServer {
    inner: Arc<InMemoryVolume>,
    linked: std::sync::Mutex<Option<u64>>,
    /// Whether it has refused its one delete yet.
    refused: std::sync::atomic::AtomicBool,
}

impl RelinkedServer {
    /// Where `path` leads.
    fn led(&self, path: &AppPath) -> AppPathBuf {
        let text = path.wire().into_owned();
        let led = match self.linked.lock_ignore_poison().is_some() {
            true => text.replacen("/home/", "/moved/", 1),
            false => text,
        };
        AppPath::from_normalized(&led).expect("canonical").to_owned()
    }
}

type Reply<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

crate::forward_volume_methods!(impl Volume for RelinkedServer, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Reply<'a, ()> {
        if self.refused.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return self.inner.delete(path);
        }
        Box::pin(async { Err(denied()) })
    }

    fn node_identity<'a>(&'a self, _path: &'a AppPath) -> Reply<'a, Option<NodeIdentity>> {
        Box::pin(async { Ok(None) })
    }

    fn entry_kind<'a>(&'a self, path: &'a AppPath) -> Reply<'a, EntryKind> {
        Box::pin(async move {
            if self.linked.lock_ignore_poison().is_some() && path.wire() == "/home" {
                return Ok(EntryKind::Symlink);
            }
            self.inner.entry_kind(&self.led(path)).await
        })
    }

    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Reply<'a, FileEntry> {
        Box::pin(async move { self.inner.get_metadata(&self.led(path)).await })
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Reply<'a, Vec<FileEntry>> {
        Box::pin(async move {
            let mut listed = self.inner.list_directory(path, on_progress).await?;
            if let Some(date) = *self.linked.lock_ignore_poison() {
                for home in listed.iter_mut().filter(|entry| entry.path.wire() == "/home") {
                    home.is_symlink = true;
                    home.modified_at = Some(date);
                }
            }
            Ok(listed)
        })
    }

    fn open_read_stream_with_hint<'a>(
        &'a self,
        path: &'a AppPath,
        hint: Option<u64>,
    ) -> Reply<'a, Box<dyn VolumeReadStream>> {
        Box::pin(async move { self.inner.open_read_stream_with_hint(&self.led(path), hint).await })
    }
});

/// ❗ The person deleted the home folder on a server and put a link to the moved one in its place:
/// "the file at home" is the moved copy, the only one left. The link is older than the undo by its
/// date, since it was moved there or the server's clock is behind, and the server names no node.
/// So any link on the way keeps both, whatever its date.
#[tokio::test(start_paused = true)]
async fn an_old_link_to_the_moved_folder_on_a_server_keeps_the_only_copy() {
    let rig = Rig::on_this_runtime();
    let disk = InMemoryVolume::new("Server")
        .with_backend_kind(BackendKind::Sftp)
        .with_space_info(1_000_000, 1_000_000);
    let disk = Arc::new(disk);
    mkdir(&disk, "/home").await;
    mkdir(&disk, "/moved").await;
    put(&disk, "/moved/a.jpg", b"photo").await;
    let server = Arc::new(RelinkedServer {
        inner: Arc::clone(&disk),
        linked: std::sync::Mutex::new(None),
        refused: std::sync::atomic::AtomicBool::new(false),
    });
    for place in ["home", "there"] {
        rig.vm.register(place, Arc::clone(&server) as Arc<dyn Volume>);
    }
    rig.seed(
        "op",
        OpKind::Move,
        "home",
        Some("there"),
        RollbackState::Rollbackable,
        vec![file_unit(0, "home", "/home/a.jpg", "there", "/moved/a.jpg", 5)],
    );
    let report = rig.rollback("op").await;
    assert_eq!(reasons(&report), [SkipReason::MovedCopyStays], "{report:?}");

    *server.linked.lock_ignore_poison() = Some(1);
    let report = rig.rollback_as("op", "inv-2").await;

    assert_eq!(reasons(&report), [SkipReason::BothKept], "{report:?}");
    assert_eq!(read(&disk, "/moved/a.jpg").await, b"photo");
}
