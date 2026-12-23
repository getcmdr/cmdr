//! Something else holds an item the undo wants: it's tried again, the whole item each time
//! (`crates/cmdr-operation-log/DETAILS.md` § "An item something else holds").

use std::sync::{Arc, Mutex, OnceLock};

use super::test_support::*;
use crate::reversal_test_support::{wait_line, wait_lines};
use crate::rollback::Reversal;
use crate::transfer::volume::held_volume::{HeldVolume, busy_error};
use crate::transfer::volume::stats_through_links::StatsThroughLinks;
use crate::types::TransferWaitReason;
use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::rollback::RollbackReport;
use cmdr_operation_log::types::{ItemOutcome, OpKind, RollbackState, SkipReason};
use cmdr_operation_log::writer::JournalItem;

/// A finished copy of `/a.jpg`, `/b.jpg`, and `/c.jpg` into the new folder `/photos` on the
/// disk, which answers through `hold`. `/photos/c.jpg` is newest, so it's undone first.
async fn copied(hold: impl FnOnce(HeldVolume) -> HeldVolume) -> (Rig, Arc<InMemoryVolume>, Arc<HeldVolume>) {
    let rig = Rig::new();
    let disk = Arc::new(InMemoryVolume::new("Disk"));
    mkdir(&disk, "/photos").await;
    let mut rows = vec![dir_unit(0, "disk", "/photos")];
    for (seq, name) in (1..).zip(["a", "b", "c"]) {
        let landed = format!("/photos/{name}.jpg");
        put(&disk, &landed, b"photo").await;
        rows.push(file_unit(seq, "card", &format!("/{name}.jpg"), "disk", &landed, 5));
    }
    let held = Arc::new(hold(HeldVolume::over(&disk)));
    rig.register("card", Arc::new(InMemoryVolume::new("Card")));
    rig.vm.register("disk", Arc::clone(&held) as Arc<dyn Volume>);
    rig.seed(
        "op",
        OpKind::Copy,
        "card",
        Some("disk"),
        RollbackState::Rollbackable,
        rows,
    );
    rig.put_originals("op").await;
    (rig, disk, held)
}

fn count_of(report: &RollbackReport, reason: SkipReason) -> u64 {
    report
        .skips
        .iter()
        .filter(|s| s.reason == reason)
        .map(|s| s.count)
        .sum()
}

#[tokio::test(start_paused = true)]
async fn a_copy_in_use_for_a_moment_still_goes_and_its_folder_with_it() {
    for tries in [1, 4] {
        let (rig, disk, held) = copied(|v| v.holding("/photos/c.jpg", tries, busy_error())).await;

        let report = rig.rollback("op").await;

        assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
        assert_eq!(report.reversed, 4);
        assert!(!exists(&disk, "/photos").await);
        assert_eq!(held.tries_at("/photos/c.jpg"), tries + 1);
        // One that stays held goes to the end of the line, still before the folder.
        let last_file = if tries == 1 { "/photos/a.jpg" } else { "/photos/c.jpg" };
        let tried = held.tried();
        assert_eq!(tried[tried.len() - 2..], [last_file, "/photos"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_copy_in_use_throughout_is_recorded_as_in_use() {
    let (rig, disk, held) = copied(|v| v.holding_for_good("/photos/c.jpg")).await;
    let reversal = rig.reversal("in-use");

    let report = rig.rollback_driven_by("op", "inv-1", &reversal).await;

    assert_eq!(held.tries_at("/photos/c.jpg"), 5, "four on the spot, one at the end");
    assert_eq!(report.final_state, RollbackState::PartiallyRolledBack);
    assert_eq!(report.skips[0].reason, SkipReason::InUse);
    assert_eq!(report.skips[0].example_name, "c.jpg");
    assert_eq!(count_of(&report, SkipReason::Failed), 0);
    assert!(exists(&disk, "/photos/c.jpg").await);
    let items = rig.read_items("op");
    assert_eq!(items[3].outcome, ItemOutcome::Skipped);
    assert_eq!(items[3].rollback_skip_reason, Some(SkipReason::InUse));
    let last = reversal.frames().pop().expect("a frame");
    assert_eq!(last.files_done, last.files_total, "the bar ends full");
}

/// "Roll back the rest" picks it up once it's free.
#[tokio::test(start_paused = true)]
async fn a_later_rollback_takes_what_was_in_use() {
    let (rig, disk, _held) = copied(|v| v.holding("/photos/c.jpg", 5, busy_error())).await;
    assert_eq!(rig.rollback("op").await.final_state, RollbackState::PartiallyRolledBack);

    let report = rig.rollback_as("op", "inv-2").await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!exists(&disk, "/photos").await);
}

#[tokio::test(start_paused = true)]
async fn a_folder_in_use_is_tried_again_then_recorded() {
    let (rig, disk, _held) = copied(|v| v.holding("/photos", 1, busy_error())).await;
    assert_eq!(rig.rollback("op").await.final_state, RollbackState::RolledBack);
    assert!(!exists(&disk, "/photos").await);

    let (rig, _disk, held) = copied(|v| v.holding_for_good("/photos")).await;
    let report = rig.rollback("op").await;
    assert_eq!(
        (report.reversed, count_of(&report, SkipReason::InUse)),
        (3, 1),
        "{report:?}"
    );
    assert_eq!(held.tries_at("/photos"), 4);
}

/// Saved over at the same size before it was let go: every check runs again before each
/// try, the last one included, so it stays.
#[tokio::test(start_paused = true)]
async fn a_copy_replaced_between_tries_stays() {
    for replaced_at in [1, 4] {
        let (rig, disk, held) = copied(|v| {
            v.holding("/photos/c.jpg", replaced_at, busy_error())
                .on_refusal(move |disk, refused| {
                    if refused == replaced_at {
                        disk.replace_file_from_outside(app_path!("/photos/c.jpg"), b"mine!".to_vec(), MT + 60);
                    }
                })
        })
        .await;

        let report = rig.rollback("op").await;

        assert_eq!(count_of(&report, SkipReason::Drift), 1, "{report:?}");
        assert_eq!(read(&disk, "/photos/c.jpg").await, b"mine!");
        assert_eq!(held.tries_at("/photos/c.jpg"), replaced_at, "never tried on theirs");
    }
}

/// A copy on a server that stats through links and dates no landed file, held for
/// `refusals` tries, with `meanwhile` done right after the last of them.
async fn undo_on_a_server(
    refusals: usize,
    landed_modified: Option<i64>,
    meanwhile: impl Fn(&InMemoryVolume) + Send + Sync + 'static,
) -> (RollbackReport, Arc<InMemoryVolume>, usize) {
    let rig = Rig::new();
    let server = Arc::new(InMemoryVolume::new("NAS"));
    for folder in ["/old", "/new"] {
        mkdir(&server, folder).await;
        put(&server, &format!("{folder}/a.jpg"), b"photo").await;
    }
    let held = Arc::new(
        HeldVolume::over(&server)
            .holding("/new/a.jpg", refusals, busy_error())
            .on_refusal(move |server, refused| {
                if refused == refusals {
                    meanwhile(server);
                }
            }),
    );
    let deletes = Arc::clone(&held) as Arc<dyn Volume>;
    rig.vm
        .register("nas", StatsThroughLinks::deleting_through(&server, deletes));
    let row = JournalItem {
        source_mtime: Some(MT as i64),
        mtime: landed_modified,
        ..file_unit(0, "nas", "/old/a.jpg", "nas", "/new/a.jpg", 5)
    };
    rig.seed(
        "op",
        OpKind::Copy,
        "nas",
        Some("nas"),
        RollbackState::Rollbackable,
        vec![row],
    );
    let report = rig.rollback("op").await;
    let tries = held.tried().len();
    (report, server, tries)
}

/// While the copy was held, the original's folder was deleted and linked to the copy's, or
/// the other way around. Either way one file is left, so nothing may go. The first try had
/// found both ways free of links a moment before, which says nothing about now.
#[tokio::test(start_paused = true)]
async fn a_copy_linked_with_its_original_between_tries_stays() {
    for refusals in [1, 4] {
        for (link, target, reason, left) in [
            ("/old", "/new", SkipReason::OriginalGone, "/new/a.jpg"),
            ("/new", "/old", SkipReason::Drift, "/old/a.jpg"),
        ] {
            let (report, server, tries) = undo_on_a_server(refusals, Some(MT as i64), move |server| {
                server.plant_symlink(std::path::Path::new(link), std::path::Path::new(target));
                let link = AppPath::from_normalized(link).expect("a canonical path");
                server.set_modified_at(link, Some(SEEDED_AT + 60));
            })
            .await;

            let what = format!("{link} -> {target} after {refusals}: {report:?}");
            assert_eq!(count_of(&report, reason), 1, "{what}");
            assert_eq!(read(&server, left).await, b"photo", "{what}");
            assert_eq!(tries, refusals, "{what}");
        }
    }
}

/// A row with no landed date goes by its size, so a save at the same size between two tries
/// shows only against what the earlier try saw.
#[tokio::test(start_paused = true)]
async fn an_undated_copy_saved_over_at_the_same_size_between_tries_stays() {
    for refusals in [1, 4] {
        let (report, server, tries) = undo_on_a_server(refusals, None, |server| {
            server.replace_file_from_outside(app_path!("/new/a.jpg"), b"mine!".to_vec(), MT + 60);
        })
        .await;

        assert_eq!(count_of(&report, SkipReason::Drift), 1, "{refusals}: {report:?}");
        assert_eq!(read(&server, "/new/a.jpg").await, b"mine!");
        assert_eq!(tries, refusals);
    }
}

/// A stop ends the tries at once. What was already found in use is recorded as that, what
/// the stop interrupted as nothing, and the run can be finished later.
#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_tries_and_keeps_what_was_found() {
    let refusals = Arc::new(tokio::sync::Semaphore::new(0));
    let counted = Arc::clone(&refusals);
    let (rig, disk, held) = copied(|v| {
        v.holding_for_good("/photos/c.jpg")
            .holding_for_good("/photos/b.jpg")
            .on_refusal(move |_, _| counted.add_permits(1))
    })
    .await;
    let reversal = rig.reversal("stopped-in-use");
    let stopper = async {
        // Four tries on `c`, then the first on `b`.
        let _five = refusals.acquire_many(5).await.unwrap();
        reversal.stop();
    };

    let (report, ()) = tokio::join!(rig.rollback_driven_by("op", "inv-1", &reversal), stopper);

    assert!(report.canceled);
    assert_eq!((held.tries_at("/photos/c.jpg"), held.tries_at("/photos/b.jpg")), (4, 1));
    assert_eq!((report.reversed, report.skipped), (0, 1), "{report:?}");
    assert_eq!(report.final_state, RollbackState::Rollbackable);
    let items = rig.read_items("op");
    assert_eq!(items[3].rollback_skip_reason, Some(SkipReason::InUse));
    assert_eq!(items[2].rollback_skip_reason, None);
    assert!(exists(&disk, "/photos/a.jpg").await);
}

/// A moved item goes home once it's let go; one on another drive isn't run again, because
/// the try that met the holder may have copied the file home already.
#[tokio::test(start_paused = true)]
async fn a_move_back_is_tried_again_on_one_drive_and_not_across_two() {
    let rig = Rig::new();
    let disk = Arc::new(InMemoryVolume::new("Disk"));
    put(&disk, "/landed.txt", b"photo").await;
    let held = Arc::new(HeldVolume::over(&disk).holding("/landed.txt", 2, busy_error()));
    rig.vm.register("disk", Arc::clone(&held) as Arc<dyn Volume>);
    rig.seed(
        "one",
        OpKind::Move,
        "disk",
        Some("disk"),
        RollbackState::Rollbackable,
        vec![file_unit(0, "disk", "/home.txt", "disk", "/landed.txt", 5)],
    );
    assert_eq!(rig.rollback("one").await.final_state, RollbackState::RolledBack);
    assert!(exists(&disk, "/home.txt").await);

    let nas = Arc::new(InMemoryVolume::new("Nas"));
    put(&nas, "/landed.txt", b"photo").await;
    let held = Arc::new(HeldVolume::over(&nas).holding_for_good("/landed.txt"));
    rig.vm.register("nas", Arc::clone(&held) as Arc<dyn Volume>);
    rig.seed(
        "two",
        OpKind::Move,
        "disk",
        Some("nas"),
        RollbackState::Rollbackable,
        vec![file_unit(0, "disk", "/back.txt", "nas", "/landed.txt", 5)],
    );
    let report = rig.rollback_as("two", "inv-2").await;
    assert_eq!(report.skips[0].reason, SkipReason::InUse, "{report:?}");
    assert_eq!(held.tries_at("/landed.txt"), 1);
    assert!(exists(&nas, "/landed.txt").await);
}

/// Undoing a compress checks every original before each try, which can take minutes, so a
/// held archive gets one more try, not four.
#[tokio::test(start_paused = true)]
async fn an_archive_in_use_is_tried_once_more_at_the_end() {
    let rig = Rig::new();
    let disk = Arc::new(InMemoryVolume::new("Disk"));
    put(&disk, "/a.jpg", b"photo").await;
    put(&disk, "/a.zip", b"ZIP").await;
    let held = Arc::new(HeldVolume::over(&disk).holding("/a.zip", 1, busy_error()));
    rig.vm.register("disk", Arc::clone(&held) as Arc<dyn Volume>);
    rig.seed(
        "op",
        OpKind::ArchiveEdit,
        "disk",
        Some("disk"),
        RollbackState::Rollbackable,
        vec![file_unit(0, "disk", "/a.zip", "disk", "/a.zip", 3)],
    );
    rig.record_packed("op", vec![file_unit(0, "disk", "/a.jpg", "disk", "/a.jpg", 5)]);

    let report = rig.rollback("op").await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert_eq!(held.tries_at("/a.zip"), 2);
}

/// A copy held past the half second is named while the undo waits for it, and a shorter hold
/// says nothing. A second one turns the line into a count, so names never flicker past. The
/// second and third are waited for three times each on the spot, then all of them once.
#[tokio::test(start_paused = true)]
async fn what_the_undo_waits_for_is_told_until_the_wait_is_over() {
    /// How many tries each copy is held for, and what the line says meanwhile.
    struct Case {
        held_for: &'static [(&'static str, usize)],
        says: &'static [&'static str],
    }
    let case = |held_for, says| Case { held_for, says };
    for Case { held_for, says } in [
        case(&[("c", 1)], &[]),
        case(&[("c", 3)], &[]),
        case(&[("c", 4)], &["c.jpg", "-"]),
        case(
            &[("c", 4), ("b", 4), ("a", 4)],
            &["2", "-", "2", "-", "2", "-", "3", "-", "3", "-", "3", "-", "3", "-"],
        ),
    ] {
        let (rig, _disk, _held) = copied(|volume| {
            held_for.iter().fold(volume, |volume, (name, tries)| {
                volume.holding(&format!("/photos/{name}.jpg"), *tries, busy_error())
            })
        })
        .await;
        let reversal = rig.reversal("telling");

        let report = rig.rollback_driven_by("op", "inv-1", &reversal).await;

        assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
        assert_eq!(wait_lines(&reversal.frames()), says, "{held_for:?}");
    }
}

/// Cancel, pressed while the line is up: the undo stops there and then, not when the wait
/// would have been over.
#[tokio::test(start_paused = true)]
async fn cancel_works_while_a_copy_in_use_is_named() {
    let (rig, disk, held) = copied(|v| v.holding_for_good("/photos/c.jpg")).await;
    let reversal = rig.reversal("canceled-while-named");
    let canceler = async {
        while !reversal.frames().iter().any(|frame| wait_line(frame).is_some()) {
            // allowed-test-sleep: a tick of the paused clock, which takes no real time.
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        reversal.stop();
        tokio::time::Instant::now()
    };

    let (report, pressed_at) = tokio::join!(rig.rollback_driven_by("op", "inv-1", &reversal), canceler);

    assert!(
        pressed_at.elapsed() <= std::time::Duration::from_millis(25),
        "stopped at once"
    );
    assert!(report.canceled);
    assert_eq!(held.tries_at("/photos/c.jpg"), 4, "no last try after the stop");
    assert_eq!(wait_lines(&reversal.frames()), ["c.jpg", "-"]);
    assert!(exists(&disk, "/photos/c.jpg").await);
}

/// The line is about the WAIT. Each try after one can take a while on a slow server, and
/// nothing is waited for then, so the line is down before the item is touched again.
#[tokio::test(start_paused = true)]
async fn no_line_is_up_while_an_item_is_tried_again() {
    let reversal: Arc<OnceLock<Reversal>> = Arc::default();
    let up_during_a_try = Arc::new(Mutex::new(Vec::new()));
    let (looked_at, noted) = (Arc::clone(&reversal), Arc::clone(&up_during_a_try));
    let (rig, _disk, _held) = copied(|v| {
        v.holding("/photos/c.jpg", 4, busy_error())
            .holding("/photos/b.jpg", 3, busy_error())
            .on_refusal(move |_, _| {
                let frames = looked_at.get().expect("the undo runs").frames();
                noted.lock_ignore_poison().extend(frames.last().and_then(wait_line));
            })
    })
    .await;
    let reversal = reversal.get_or_init(|| rig.reversal("trying-again"));

    let report = rig.rollback_driven_by("op", "inv-1", reversal).await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!wait_lines(&reversal.frames()).is_empty(), "test setup: a line came up");
    assert_eq!(*up_during_a_try.lock_ignore_poison(), Vec::<String>::new());
}

/// Paused while the line is up: the undo parks at the end of that wait, and a paused undo
/// waits for the person, ❌ not for a file. Resumed, it finishes.
#[tokio::test(start_paused = true)]
async fn a_pause_takes_the_line_down() {
    let (rig, disk, _held) = copied(|v| {
        v.holding("/photos/c.jpg", 4, busy_error())
            .holding("/photos/b.jpg", 2, busy_error())
    })
    .await;
    let reversal = rig.reversal("paused-while-named");
    let tick = || async {
        // allowed-test-sleep: a tick of the paused clock, which takes no real time.
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    };
    let person = async {
        while !reversal.frames().iter().any(|frame| wait_line(frame).is_some()) {
            tick().await;
        }
        reversal.pause();
        // Longer than any one wait.
        let pressed_at = tokio::time::Instant::now();
        while pressed_at.elapsed() < std::time::Duration::from_secs(5) {
            tick().await;
        }
        let last = reversal.frames().pop().expect("a frame");
        reversal.resume();
        last
    };

    let (report, while_paused) = tokio::join!(rig.rollback_driven_by("op", "inv-1", &reversal), person);

    let activity = while_paused.activity.expect("it says what it waits for");
    assert_eq!(activity.waiting_on, TransferWaitReason::Paused);
    assert_eq!(activity.items_in_use, None);
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!exists(&disk, "/photos").await);
}
