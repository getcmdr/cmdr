//! What's real stays: a mirror never replaces a file or folder with a link that leads nowhere,
//! also where the other side could store that link (#2388). What stays is counted and named, a
//! link that works still replaces, and one with nothing in its place arrives, broken as it is.
//!
//! Both sides are this machine's disk, as two volumes, so links are carried and lead where the OS
//! says. `broken_link_tests.rs` has the sides that can't hold links, and the cells that play a server.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppName, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, symlink};
use cmdr_fs::volume::VolumeError;
use cmdr_operation_log::types::{Initiator, OperationId, SkipReason};

use super::staged_volume_test_support::StagedVolume;
use super::test_support::{Rig, both_on_this_machine, in_replacement, reasons, settled, verdict_for, verdicts};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::in_flight_temps::Ledger;
use crate::target_binding::TargetExpectation;
use crate::testing::TestOperations;
use crate::types::SourceItemOutcome;

use SyncSide::{Left, Right};

const DATED_FOLDER: &str = ".cmdr-sync/deleted/2026-12-23 120000";

/// Both ways an old entry makes room here: for good, and into the dated folder, which runs the
/// same steps as the trash does.
fn routes() -> [SyncDeleteHow; 2] {
    [
        SyncDeleteHow::Permanent,
        SyncDeleteHow::MoveAside {
            folder_rel_path: DATED_FOLDER.into(),
        },
    ]
}

/// The right folder two levels below the left one's, so `..` on one side is another folder than on
/// the other.
async fn at_two_depths() -> Rig {
    let mut rig = both_on_this_machine(true).await;
    let beside = rig.left_root.parent().expect("a scratch folder").to_owned();
    rig.right_root = ["drive", "backup"].iter().fold(beside, |folder, name| {
        folder
            .join(&AppName::from_listed_text(name).expect("a plain name"))
            .expect("joins")
    });
    rig.mkdir(Right, "").await;
    rig
}

/// Each link of a case, where it is and what it holds.
type Links = &'static [(&'static str, &'static str)];

/// A link at `rel` on the left. Windows opens only a target spelled with `\`.
fn link(rig: &Rig, target: impl AsRef<Path>, rel: &str) {
    let target: PathBuf = target.as_ref().components().collect();
    symlink(target, rig.native(Left, rel)).expect("a link");
}

/// The old entry at `place` on the right: a folder holding a file, or a file.
async fn old_entry(rig: &Rig, place: &str, folder: bool) -> String {
    let only_copy = if folder {
        format!("{place}/in/one.jpg")
    } else {
        place.to_string()
    };
    rig.file(Right, &only_copy, b"the only copy").await;
    only_copy
}

/// The steps that make room at `place` by `how`, and copy each of `copies` into it.
async fn replacing(rig: &Rig, place: &str, only_copy: &str, how: &SyncDeleteHow, copies: &[&str]) -> Vec<SyncStep> {
    let mut steps = Vec::new();
    let mut rel = Some(only_copy);
    while let Some(at) = rel.filter(|at| at.starts_with(place)) {
        steps.push(in_replacement(rig.delete(Right, at, how.clone()).await, place));
        rel = at.rsplit_once('/').map(|(folder, _)| folder);
    }
    for copy in copies {
        steps.push(SyncStep::Copy {
            from: Left,
            rel_path: (*copy).into(),
            landing_rel_path: None,
            overwrite: false,
            source: rig.fingerprint(Left, copy).await,
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: Some(place.into()),
        });
    }
    steps
}

fn completed(events: &CollectorEventSink, what: &str) {
    let errors = events.errors.lock_ignore_poison();
    assert!(errors.is_empty(), "{what}: the run stopped: {errors:?}");
    assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{what}");
}

/// The names in the right root, sorted.
fn names(rig: &Rig) -> Vec<String> {
    let listed = std::fs::read_dir(rig.native(Right, "")).expect("listed");
    let mut names: Vec<String> = listed
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `only_copy` is where it was, nothing else turned up beside it, and every step of the
/// replacement says it was skipped for `why`.
async fn assert_stayed(
    rig: &Rig,
    events: &CollectorEventSink,
    (place, only_copy): (&str, &str),
    (steps, why): (usize, SkipReason),
    what: &str,
) {
    completed(events, what);
    assert_eq!(
        rig.read(Right, only_copy).await.as_deref(),
        Some(&b"the only copy"[..]),
        "{what}: {:?}",
        verdicts(events)
    );
    assert_eq!(names(rig), [place], "{what}: nothing else is there");
    assert_eq!(reasons(events), [(why, steps)], "{what}");
    assert_eq!(
        verdict_for(events, &rig.path(Right, place)),
        Some((SourceItemOutcome::Skipped, Some(why))),
        "{what}"
    );
}

/// Links that lead nowhere where they are: the target is gone, the link leads back up its own
/// path, or to itself. As the replacing entry, and as all there is in the folder that replaces,
/// copied row by row or as one step.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_nowhere_never_takes_a_real_entrys_place() {
    let cases: [(Links, &[&str], SkipReason); 9] = [
        (&[("x", "no/such/target")], &["x"], SkipReason::BrokenLink),
        (&[("x", "x")], &["x"], SkipReason::BrokenLink),
        (&[("x", ".")], &["x"], SkipReason::NoContent),
        (&[("x", "..")], &["x"], SkipReason::NoContent),
        (&[("x/a", "gone"), ("x/in/b", "gone")], &["x"], SkipReason::BrokenLink),
        (
            &[("x/a", "gone"), ("x/b", "gone")],
            &["x/a", "x/b"],
            SkipReason::BrokenLink,
        ),
        (&[("x/up", "..")], &["x"], SkipReason::NoContent),
        (&[("x/up", "../..")], &["x/up"], SkipReason::NoContent),
        // One leads to the other, so neither leads anywhere.
        (&[("x/a", "b"), ("x/b", "a")], &["x"], SkipReason::BrokenLink),
    ];
    for (links, copies, why) in cases {
        for replaces_folder in [true, false] {
            for how in routes() {
                let what = format!("{links:?} as {copies:?}, replacing a folder: {replaces_folder}, {how:?}");
                let rig = both_on_this_machine(true).await;
                for (rel, target) in links {
                    if let Some((folder, _)) = rel.rsplit_once('/') {
                        rig.mkdir(Left, folder).await;
                    }
                    link(&rig, target, rel);
                }
                let only_copy = old_entry(&rig, "x", replaces_folder).await;
                let steps = replacing(&rig, "x", &only_copy, &how, copies).await;
                let count = steps.len();

                let (events, _) = rig.run(steps).await;

                assert_stayed(&rig, &events, ("x", &only_copy), (count, why), &what).await;
            }
        }
    }
}

/// A link that works on the left, and stored as it is would lead nowhere on the right: its target
/// is beside the left folder and not beside the right one, or its text names the very entry it
/// would replace. As the replacing entry, and in the folder that replaces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_nowhere_from_its_new_place_keeps_the_real_entry() {
    for (at, copied, target, why) in [
        ("x", "x", "../outside/real.txt", SkipReason::BrokenLink),
        ("x", "x", "../outside", SkipReason::BrokenLink),
        // In the folder, which copies as one step or row by row.
        ("x/a", "x", "../../outside", SkipReason::BrokenLink),
        ("x/a", "x/a", "../../outside", SkipReason::BrokenLink),
        // `backup` is what the right folder is called, so this is the entry itself there.
        ("x", "x", "../backup/x", SkipReason::LinkToDestination),
        ("x/a", "x", "../../backup/x", SkipReason::LinkToDestination),
        ("x/a", "x/a", "../../backup/x", SkipReason::LinkToDestination),
    ] {
        for replaces_folder in [true, false] {
            for how in routes() {
                let what =
                    format!("{at} -> {target}, copied as {copied}, replacing a folder: {replaces_folder}, {how:?}");
                let rig = at_two_depths().await;
                let beside = rig.native(Left, "").parent().expect("a scratch folder").to_owned();
                for made in ["outside", "backup/x"] {
                    std::fs::create_dir_all(beside.join(made)).expect("a folder beside the left one");
                    std::fs::write(beside.join(made).join("real.txt"), b"real").expect("a file in it");
                }
                if at != "x" {
                    rig.mkdir(Left, "x").await;
                }
                link(&rig, target, at);
                let only_copy = old_entry(&rig, "x", replaces_folder).await;
                let steps = replacing(&rig, "x", &only_copy, &how, &[copied]).await;
                let count = steps.len();

                let (events, _) = rig.run(steps).await;

                assert_stayed(&rig, &events, ("x", &only_copy), (count, why), &what).await;
            }
        }
    }
}

/// A link whose way leads through the very entry it would replace: it ends somewhere else that's
/// real, and once the entry is gone it leads to itself. By a full path, by a relative one that only
/// says so from its new place, through a second link, and in the folder that replaces. Windows reads
/// `..` by the text, so its way never goes through the entry.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_through_what_it_would_replace_keeps_it() {
    for (at, copied, target) in [
        ("x", "x", "FULL/x/../other"),
        ("x", "x", "FULL/x/in/../../other"),
        ("x", "x", "../backup/x/../other"),
        ("x", "x", "FULL/way"),
        ("x/a", "x", "FULL/x/../other"),
        ("x/a", "x/a", "../../backup/x/../other"),
    ] {
        for how in routes() {
            let what = format!("{at} -> {target}, copied as {copied}, {how:?}");
            let rig = at_two_depths().await;
            // What the relative ones lead to from the left, so each works where it is.
            let beside = rig.native(Left, "").parent().expect("a scratch folder").to_owned();
            std::fs::create_dir_all(beside.join("backup/x")).expect("a folder beside the left one");
            std::fs::create_dir_all(beside.join("backup/other")).expect("a folder beside the left one");
            if at != "x" {
                rig.mkdir(Left, "x").await;
            }
            let full = rig.native(Right, "");
            let full = full.to_str().expect("text").trim_end_matches('/');
            link(&rig, target.replace("FULL", full), at);
            let only_copy = old_entry(&rig, "x", true).await;
            rig.file(Right, "other/real.txt", b"real").await;
            symlink("x/../other", rig.native(Right, "way")).expect("a second link");
            let steps = replacing(&rig, "x", &only_copy, &how, &[copied]).await;
            let count = steps.len();

            let (events, _) = rig.run(steps).await;

            completed(&events, &what);
            assert_eq!(
                rig.read(Right, &only_copy).await.as_deref(),
                Some(&b"the only copy"[..]),
                "{what}: {:?}",
                verdicts(&events)
            );
            assert_eq!(reasons(&events), [(SkipReason::LinkToDestination, count)], "{what}");
        }
    }
}

/// A link that leads somewhere from its new place still replaces: a full path, and a relative one
/// whose target is on the right too, or gets there in this very run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_works_from_its_new_place_still_replaces() {
    for (at, copied, relative) in [
        ("x", "x", None),
        ("x", "x", Some("real")),
        ("x", "x", Some("real/new.jpg")),
        ("x/a", "x", Some("../real")),
        ("x/a", "x/a", Some("../real")),
    ] {
        for replaces_folder in [true, false] {
            for how in routes() {
                let what =
                    format!("{at} -> {relative:?}, copied as {copied}, replacing a folder: {replaces_folder}, {how:?}");
                let rig = at_two_depths().await;
                rig.file(Left, "real/new.jpg", b"new").await;
                if at != "x" {
                    rig.mkdir(Left, "x").await;
                }
                let target = relative.map_or_else(|| rig.native(Left, "real"), Into::into);
                link(&rig, target, at);
                let only_copy = old_entry(&rig, "x", replaces_folder).await;
                let mut steps = replacing(&rig, "x", &only_copy, &how, &[copied]).await;
                let count = steps.len();
                // After the replacement in the plan, and in the run before it.
                steps.push(rig.copy(Left, "real", false).await);

                let (events, _) = rig.run(steps).await;

                completed(&events, &what);
                assert_eq!(reasons(&events), [], "{what}");
                assert_eq!(verdicts(&events).len(), count + 1, "{what}");
                let stored = rig.right.read_link_target(&rig.path(Right, at)).await;
                assert!(stored.expect("readable").is_some(), "{what}: the link is there");
                let leads_to = if relative == Some("real/new.jpg") {
                    at.to_string()
                } else {
                    format!("{at}/new.jpg")
                };
                assert_eq!(rig.read(Right, &leads_to).await.as_deref(), Some(&b"new"[..]), "{what}");
            }
        }
    }
}

/// Where a link leads is asked at the start, and its replacement may come hours later. A target
/// that's gone by then keeps the real entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_target_that_goes_during_the_run_keeps_the_real_entry() {
    for how in routes() {
        let what = format!("{how:?}");
        let mut rig = at_two_depths().await;
        rig.file(Left, "first.txt", b"first").await;
        rig.file(Left, "real.txt", b"real").await;
        link(&rig, rig.native(Left, "real.txt"), "x");
        let only_copy = old_entry(&rig, "x", true).await;
        let mut steps = replacing(&rig, "x", &only_copy, &how, &["x"]).await;
        let count = steps.len();
        steps.push(rig.copy(Left, "first.txt", false).await);
        let first = rig.path(Left, "first.txt");
        let held = Arc::new(StagedVolume::over(Arc::clone(&rig.left)).holding_open(first, 1));
        rig.left = Arc::clone(&held) as _;
        rig.engine.volumes().register("root", Arc::clone(&rig.left));
        let (events, _) = rig.start(steps).await;
        held.reached().await;

        std::fs::remove_file(rig.native(Left, "real.txt")).expect("gone");
        held.release();
        settled(&events).await;

        std::fs::remove_file(rig.native(Right, "first.txt")).expect("the plain copy landed");
        assert_stayed(&rig, &events, ("x", &only_copy), (count, SkipReason::BrokenLink), &what).await;
    }
}

/// The scratch link that answers for a new place, and the one that proves the drive holds links, are
/// gone by the run's end also when the drive turned a delete down.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scratch_link_the_drive_would_not_remove_at_once_still_goes() {
    for nth in 1..=SCRATCH_LINKS {
        let mut rig = at_two_depths().await;
        rig.file(Left, "real/new.jpg", b"new").await;
        link(&rig, rig.native(Left, "real"), "x");
        let only_copy = old_entry(&rig, "x", true).await;
        let steps = replacing(&rig, "x", &only_copy, &SyncDeleteHow::Permanent, &["x"]).await;
        let refused = VolumeError::FileInUse("the scratch link".into());
        let drive = Arc::new(StagedVolume::over(Arc::clone(&rig.right)).failing_scratch_delete(nth, refused));
        rig.right = Arc::clone(&drive) as _;
        rig.engine.volumes().register("right", Arc::clone(&rig.right));

        let (events, _) = rig.run(steps).await;

        drive.reached().await;
        completed(&events, &format!("scratch link {nth}"));
        assert_eq!(names(&rig), ["x"], "scratch link {nth}: nothing else is there");
    }
}

/// The person cancels while a scratch link stands beside the old entry: it goes, and the entry stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_a_scratch_link_stands_leaves_only_the_old_entry() {
    for how in routes() {
        for nth in 1..=SCRATCH_LINKS {
            let what = format!("scratch link {nth}, {how:?}");
            let mut rig = at_two_depths().await;
            rig.file(Left, "real/new.jpg", b"new").await;
            link(&rig, rig.native(Left, "real"), "x");
            let only_copy = old_entry(&rig, "x", true).await;
            let steps = replacing(&rig, "x", &only_copy, &how, &["x"]).await;
            let drive = Arc::new(StagedVolume::over(Arc::clone(&rig.right)).holding_scratch_delete(nth));
            rig.right = Arc::clone(&drive) as _;
            rig.engine.volumes().register("right", Arc::clone(&rig.right));
            let (events, started) = rig.start(steps).await;
            drive.reached().await;

            let id = OperationId::from_wire(started.operation_id);
            rig.engine.cancel_write_operation(&id, false);
            drive.release();
            settled(&events).await;

            assert_eq!(events.cancelled.lock_ignore_poison().len(), 1, "{what}");
            assert_eq!(names(&rig), ["x"], "{what}: nothing else is there");
            assert_eq!(
                rig.read(Right, &only_copy).await.as_deref(),
                Some(&b"the only copy"[..]),
                "{what}"
            );
        }
    }
}

/// How many links one replacement by a link makes on the other side before the old entry goes.
const SCRATCH_LINKS: usize = 3;

/// The process dies while a scratch link stands beside the old entry. The next launch takes it
/// away, and never what it leads to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scratch_link_a_crash_left_behind_goes_at_the_next_launch() {
    for nth in 1..=SCRATCH_LINKS {
        let what = format!("scratch link {nth}");
        let mut rig = at_two_depths().await;
        rig.file(Left, "real/new.jpg", b"new").await;
        link(&rig, rig.native(Left, "real"), "x");
        let only_copy = old_entry(&rig, "x", true).await;
        let steps = replacing(&rig, "x", &only_copy, &SyncDeleteHow::Permanent, &["x"]).await;
        let data_dir = TestDir::new("synchronize_scratch_link");
        let ledger = rig.engine.stores().ledger().clone();
        let _ = ledger.launch_in(&data_dir, &rig.engine).wait();
        let plain = Arc::clone(&rig.right);
        let drive = Arc::new(StagedVolume::over(Arc::clone(&plain)).holding_scratch_delete(nth));
        rig.right = Arc::clone(&drive) as _;
        rig.engine.volumes().register("right", Arc::clone(&rig.right));
        let _ = rig.start(steps).await;
        drive.reached().await;
        ledger.die();
        assert_eq!(names(&rig).len(), 2, "{what}: it stands beside the old entry");

        let next = TestOperations::new();
        next.volumes().register("right", plain);
        let _ = Ledger::for_test().launch_in(&data_dir, &next).wait();

        assert_eq!(names(&rig), ["x"], "{what}");
        assert_eq!(
            rig.read(Right, &only_copy).await.as_deref(),
            Some(&b"the only copy"[..])
        );
        assert_eq!(rig.read(Left, "real/new.jpg").await.as_deref(), Some(&b"new"[..]));
    }
}

/// A link that works on the left and, stored as it is, would lead back up its own path on the
/// right: it would land the folder it sits in, not what it leads to now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_back_up_from_its_new_place_keeps_the_real_entry() {
    for (at, copied, target) in [
        ("x", "x", "../backup"),
        ("x/a", "x", "../../backup"),
        ("x/a", "x/a", "../../backup"),
    ] {
        for how in routes() {
            let what = format!("{at} -> {target}, copied as {copied}, {how:?}");
            let rig = at_two_depths().await;
            // `backup` is what the right folder is called too.
            let beside = rig.native(Left, "").parent().expect("a scratch folder").join("backup");
            std::fs::create_dir(&beside).expect("a folder beside the left one");
            if at != "x" {
                rig.mkdir(Left, "x").await;
            }
            link(&rig, target, at);
            let only_copy = old_entry(&rig, "x", true).await;
            let steps = replacing(&rig, "x", &only_copy, &how, &[copied]).await;
            let count = steps.len();

            let (events, _) = rig.run(steps).await;

            assert_stayed(&rig, &events, ("x", &only_copy), (count, SkipReason::NoContent), &what).await;
        }
    }
}

/// Dates what's at `rel` on the left itself, a link too, `at` as `touch -t` takes it.
#[cfg(unix)]
fn date(rig: &Rig, rel: &str, at: &str) {
    let touched = std::process::Command::new("touch")
        .args(["-h", "-t", at])
        .arg(rig.native(Left, rel))
        .status()
        .expect("touch runs");
    assert!(touched.success(), "{rel} itself is dated");
}

/// Undone from History, a replacement by way of the dated folder takes the link away again and
/// puts the old entry back, whole, beside what the same run copied. The link is older than its
/// copy, as any link is that wasn't made in the second of the run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_replacement_by_a_link_brings_the_old_entry_back() {
    let rig = at_two_depths().await;
    rig.file(Left, "real/new.jpg", b"new").await;
    link(&rig, "real/new.jpg", "x");
    #[cfg(unix)]
    date(&rig, "x", "202001010000");
    let only_copy = old_entry(&rig, "x", true).await;
    let [_, aside] = routes();
    let mut steps = replacing(&rig, "x", &only_copy, &aside, &["x"]).await;
    steps.push(rig.copy(Left, "real", false).await);
    let (events, started) = rig.run(steps).await;
    completed(&events, "the run");
    assert_eq!(rig.read(Right, "x").await.as_deref(), Some(&b"new"[..]));

    rig.log.writer().flush_blocking().expect("the journal flushes");
    let ids: Vec<OperationId> = (started.part_operation_ids.iter())
        .map(|id| OperationId::from_wire(id.as_str()))
        .collect();
    let undoing = Arc::new(CollectorEventSink::new());
    let undo = rig.engine.undo_operations(&ids, Initiator::User, undoing as _).await;

    assert_eq!(undo.skipped, 0, "{undo:?}");
    assert_eq!(
        rig.read(Right, &only_copy).await.as_deref(),
        Some(&b"the only copy"[..])
    );
    assert!(!names(&rig).contains(&"real".to_string()), "{:?}", names(&rig));
}

/// A copied link goes with the undo only while its original is still that link: with a file there
/// by now, or a link made since, the copy is the only one that says where it led.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_mirror_keeps_a_link_whose_original_is_something_else_by_now() {
    for now_a_link in [false, true] {
        let rig = at_two_depths().await;
        rig.file(Left, "real/new.jpg", b"new").await;
        link(&rig, "real/new.jpg", "x");
        date(&rig, "x", "202001010000");
        let steps = vec![rig.copy(Left, "x", false).await, rig.copy(Left, "real", false).await];
        let (events, started) = rig.run(steps).await;
        completed(&events, "the run");
        std::fs::remove_file(rig.native(Left, "x")).expect("the link goes");
        if now_a_link {
            link(&rig, "real", "x");
        } else {
            rig.file(Left, "x", b"a file").await;
        }
        date(&rig, "x", "203001010000");

        rig.log.writer().flush_blocking().expect("the journal flushes");
        let ids: Vec<OperationId> = (started.part_operation_ids.iter())
            .map(|id| OperationId::from_wire(id.as_str()))
            .collect();
        let undoing = Arc::new(CollectorEventSink::new());
        let undo = rig.engine.undo_operations(&ids, Initiator::User, undoing as _).await;

        let skips: Vec<SkipReason> = (undo.operations.iter())
            .flat_map(|operation| operation.skips.iter().map(|skip| skip.reason))
            .collect();
        assert_eq!(skips, [SkipReason::OriginalGone], "a link now: {now_a_link}, {undo:?}");
        assert!(names(&rig).contains(&"x".to_string()), "{:?}", names(&rig));
    }
}

/// A link to something inside another entry this run replaces: what it leads to is only there once
/// that one is done, whichever comes first in the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_into_another_replacement_still_replaces() {
    for how in routes() {
        let what = format!("{how:?}");
        let rig = at_two_depths().await;
        rig.file(Left, "z/new.jpg", b"new").await;
        link(&rig, "z/new.jpg", "x");
        let old_x = old_entry(&rig, "x", true).await;
        let old_z = old_entry(&rig, "z", false).await;
        let mut steps = replacing(&rig, "x", &old_x, &how, &["x"]).await;
        steps.extend(replacing(&rig, "z", &old_z, &how, &["z"]).await);

        let (events, _) = rig.run(steps).await;

        completed(&events, &what);
        assert_eq!(reasons(&events), [], "{what}");
        assert_eq!(rig.read(Right, "x").await.as_deref(), Some(&b"new"[..]), "{what}");
    }
}

/// With nothing in its place a broken link arrives as the link it is, alone and in a folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_link_with_nothing_in_its_place_still_arrives() {
    let rig = both_on_this_machine(true).await;
    rig.mkdir(Left, "d").await;
    link(&rig, "no/such/target", "x");
    link(&rig, "..", "d/up");
    link(&rig, "gone", "d/a");
    let steps = vec![rig.copy(Left, "x", false).await, rig.copy(Left, "d", false).await];

    let (events, _) = rig.run(steps).await;

    completed(&events, "nothing in the way");
    assert_eq!(reasons(&events), []);
    for (rel, target) in [("x", "no/such/target"), ("d/up", ".."), ("d/a", "gone")] {
        let stored = rig
            .right
            .read_link_target(&rig.path(Right, rel))
            .await
            .expect("readable");
        assert_eq!(stored.as_deref(), Some(Path::new(target)), "{rel}");
    }
}

/// Beside one real file, a folder is worth the trade, dead links and all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_with_one_real_file_among_dead_links_still_replaces() {
    let rig = both_on_this_machine(true).await;
    rig.file(Left, "x/in/real.txt", b"real").await;
    link(&rig, "gone", "x/a");
    link(&rig, "..", "x/up");
    let only_copy = old_entry(&rig, "x", false).await;
    let steps = replacing(&rig, "x", &only_copy, &SyncDeleteHow::Permanent, &["x"]).await;

    let (events, _) = rig.run(steps).await;

    completed(&events, "one real file");
    assert_eq!(rig.read(Right, "x/in/real.txt").await.as_deref(), Some(&b"real"[..]));
    let stored = rig.right.read_link_target(&rig.path(Right, "x/a")).await;
    assert_eq!(stored.expect("readable").as_deref(), Some(Path::new("gone")));
}

/// Nobody can say whether the target is there: it won't open, and the volume can't name its place.
/// The real entry stays, and the run goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_nobody_can_look_up_keeps_the_real_entry() {
    for how in routes() {
        let mut rig = both_on_this_machine(true).await;
        link(&rig, "locked/away", "x");
        let only_copy = old_entry(&rig, "x", true).await;
        let steps = replacing(&rig, "x", &only_copy, &how, &["x"]).await;
        let count = steps.len();
        let at = rig.path(Left, "x");
        let refusal = VolumeError::PermissionDenied {
            path: at.wire().into_owned(),
            raw_os_error: None,
        };
        rig.left = Arc::new(StagedVolume::over(Arc::clone(&rig.left)).failing_open(at, 1, refusal)) as _;
        rig.engine.volumes().register("root", Arc::clone(&rig.left));

        let (events, _) = rig.run(steps).await;

        let why = SkipReason::UnverifiablePrecondition;
        assert_stayed(&rig, &events, ("x", &only_copy), (count, why), &format!("{how:?}")).await;
    }
}

/// The target is there and nobody may read it: the link still leads to it, so it replaces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_to_a_file_nobody_may_read_still_replaces() {
    let mut rig = both_on_this_machine(true).await;
    rig.file(Left, "real.txt", b"real").await;
    link(&rig, rig.native(Left, "real.txt"), "x");
    let only_copy = old_entry(&rig, "x", true).await;
    let steps = replacing(&rig, "x", &only_copy, &SyncDeleteHow::Permanent, &["x"]).await;
    let at = rig.path(Left, "x");
    let refusal = VolumeError::PermissionDenied {
        path: at.wire().into_owned(),
        raw_os_error: None,
    };
    let refused = Arc::new(StagedVolume::over(Arc::clone(&rig.left)).failing_open(at, 1, refusal));
    rig.left = Arc::clone(&refused) as _;
    rig.engine.volumes().register("root", Arc::clone(&rig.left));

    let (events, _) = rig.run(steps).await;

    refused.reached().await;
    completed(&events, "an unreadable target");
    assert_eq!(reasons(&events), []);
    assert_eq!(rig.read(Right, "x").await.as_deref(), Some(&b"real"[..]));
}
