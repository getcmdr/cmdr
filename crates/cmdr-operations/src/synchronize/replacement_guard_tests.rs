//! What a mirror never does to make room holds inside a type replacement too (#2350): a file no
//! path reaches stays with everything around it, only what the person reviewed goes, and what a
//! link leads to is asked about again right before the old entry moves.

use std::sync::Arc;

use cmdr_fs::app_path::RelativeAppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{PlayedTwin, symlink, test_volume_id};
use cmdr_fs::volume::{InMemoryVolume, root_volume_id};
use cmdr_operation_log::types::SkipReason;

use super::replacement_test_support::{PLACE, Shape, Swap, WORLDS, copy_into};
use super::staged_volume_test_support::StagedVolume;
use super::test_support::{Rig, both_on_this_machine, in_memory, in_replacement, settled, verdict_for};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::target_binding::TargetExpectation;
use crate::types::{KeptAsideReason, SourceItemOutcome, WriteCompleteEvent, WriteErrorEvent, WriteOperationError};

use SyncSide::{Left, Right};

/// What a mounted share lists for a server's `café.txt`, in either form.
const ROW: &str = "photos/cafe\u{301}.txt";
const ROW_NAME: &str = "cafe\u{301}.txt";
/// The disk's name for the file only its listing shows.
const HIDDEN: &str = "photos/the-other-one";

fn completion(events: &CollectorEventSink) -> WriteCompleteEvent {
    if let Some(error) = events.errors.lock_ignore_poison().first() {
        panic!("it stopped: {:?}", error.error);
    }
    let complete = events.complete.lock_ignore_poison();
    complete.first().cloned().expect("it completes")
}

/// The names in `side`'s root, sorted.
async fn names(rig: &Rig, side: SyncSide) -> Vec<String> {
    let listed = rig.volume(side).list_directory(&rig.path(side, ""), None).await;
    let mut names: Vec<String> = listed
        .expect("listed")
        .iter()
        .map(|e| e.name.shown().into_owned())
        .collect();
    names.sort();
    names
}

/// The old folder is on a mounted share and lists a file no lookup finds, alone or beside one that
/// does open under that name. Its removal would claim the first is gone and could take the wrong
/// one of the two, so the whole folder stays where it is, and the run says what it can't reach.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_folder_holding_a_file_no_path_reaches_stays_whole() {
    for with_its_twin in [false, true] {
        let what = format!("with a twin that opens: {with_its_twin}");
        let rig = Rig::local_mem().await;
        rig.file(Left, HIDDEN, b"decomposed").await;
        rig.file(Left, "photos/plain.txt", b"plain").await;
        let _twin = PlayedTwin::of(&rig.native(Left, PLACE), "the-other-one", ROW_NAME);
        if with_its_twin {
            rig.file(Left, ROW, b"composed").await;
        }
        rig.file(Right, PLACE, b"the new file").await;
        // The comparison pairs one row, by the date and size the listing gave it.
        let listed = rig.left.list_directory(&rig.path(Left, PLACE), None).await;
        let listed = listed.expect("listed");
        let row = listed.iter().find(|e| e.name.shown() == ROW_NAME).expect("it's listed");
        let row = SyncStep::Delete {
            side: Left,
            rel_path: ROW.into(),
            how: SyncDeleteHow::Permanent,
            target: TargetExpectation::of_entry(row),
            size_hint: None,
            replacement: None,
        };
        let steps = vec![
            in_replacement(row, PLACE),
            in_replacement(
                rig.delete(Left, "photos/plain.txt", SyncDeleteHow::Permanent).await,
                PLACE,
            ),
            in_replacement(rig.delete(Left, PLACE, SyncDeleteHow::Permanent).await, PLACE),
            copy_into(&rig, Right, PLACE).await,
        ];

        let (events, _) = rig.run(steps).await;

        let complete = completion(&events);
        assert_eq!(names(&rig, Left).await, [PLACE], "{what}");
        assert_eq!(
            std::fs::read(rig.native(Left, HIDDEN)).expect("it's there"),
            b"decomposed",
            "{what}"
        );
        assert_eq!(
            rig.read(Left, "photos/plain.txt").await.as_deref(),
            Some(&b"plain"[..]),
            "{what}"
        );
        assert_eq!(
            verdict_for(&events, &rig.path(Left, ROW)),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::UnverifiablePrecondition))),
            "{what}"
        );
        let said = complete
            .out_of_reach
            .unwrap_or_else(|| panic!("{what}: it says what stayed"));
        assert_eq!(said.unreached.map(|items| items.item_count), Some(1), "{what}");
    }
}

/// The folder around the old entry is a link somewhere else by the time of the run, to a folder that
/// holds just what the person reviewed. That one was never theirs to replace anything in: nothing in
/// it moves, not even aside and back.
#[cfg(unix)] // Making a link needs Developer Mode on Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_entry_behind_a_folder_that_became_a_link_never_moves() {
    const NESTED: &str = "trip/photos";
    let rig = Rig::local_mem().await;
    rig.file(Left, "trip/photos/one.jpg", b"old one").await;
    rig.file(Right, NESTED, b"the new file").await;
    let mut copy = rig.copy(Right, NESTED, false).await;
    if let SyncStep::Copy {
        target, replacement, ..
    } = &mut copy
    {
        (*target, *replacement) = (TargetExpectation::Absent, Some(NESTED.into()));
    }
    let mut steps = Vec::new();
    for rel in [NESTED, "trip/photos/one.jpg"] {
        steps.push(in_replacement(
            rig.delete(Left, rel, SyncDeleteHow::Permanent).await,
            NESTED,
        ));
    }
    steps.push(copy);
    let (trip, elsewhere) = (rig.native(Left, "trip"), rig.native(Left, "elsewhere"));
    std::fs::rename(&trip, &elsewhere).expect("moved");
    symlink("elsewhere", &trip).expect("a link");
    let touched = || std::fs::metadata(&elsewhere).and_then(|m| m.modified()).expect("stat");
    let before = touched();

    let (events, _) = rig.run(steps).await;

    completion(&events);
    assert_eq!(touched(), before, "nothing in it was renamed");
    assert_eq!(
        std::fs::read(elsewhere.join("photos/one.jpg")).expect("it's there"),
        b"old one"
    );
    for at in [rig.path(Left, NESTED), rig.path(Right, NESTED)] {
        assert_eq!(
            verdict_for(&events, &at),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::TargetChanged)))
        );
    }
}

/// The same when a link would take the old entry's place. Whether a link works from its new place is
/// asked with a scratch link beside the old entry, and that folder isn't theirs to write in either.
#[cfg(unix)] // Making a link needs Developer Mode on Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_scratch_link_is_made_in_a_folder_that_became_a_link() {
    const NESTED: &str = "trip/photos";
    let dated = SyncDeleteHow::MoveAside {
        folder_rel_path: "kept".into(),
    };
    for how in [SyncDeleteHow::Permanent, dated] {
        let rig = both_on_this_machine(true).await;
        rig.file(Left, "trip/photos/one.jpg", b"old one").await;
        rig.file(Left, "real/new.jpg", b"new").await;
        rig.file(Right, "real/new.jpg", b"new").await;
        rig.mkdir(Right, "trip").await;
        symlink("../real", rig.native(Right, NESTED)).expect("a link that works from both places");
        let mut copy = rig.copy(Right, NESTED, false).await;
        if let SyncStep::Copy {
            target, replacement, ..
        } = &mut copy
        {
            (*target, *replacement) = (TargetExpectation::Absent, Some(NESTED.into()));
        }
        let mut steps = Vec::new();
        for rel in [NESTED, "trip/photos/one.jpg"] {
            steps.push(in_replacement(rig.delete(Left, rel, how.clone()).await, NESTED));
        }
        steps.push(copy);
        let (trip, elsewhere) = (rig.native(Left, "trip"), rig.native(Left, "elsewhere"));
        std::fs::rename(&trip, &elsewhere).expect("moved");
        symlink("elsewhere", &trip).expect("a link");
        let touched = || std::fs::metadata(&elsewhere).and_then(|m| m.modified()).expect("stat");
        let before = touched();

        let (events, _) = rig.run(steps).await;

        completion(&events);
        assert_eq!(touched(), before, "nothing was made or renamed in it");
        assert_eq!(
            std::fs::read(elsewhere.join("photos/one.jpg")).expect("it's there"),
            b"old one"
        );
        for at in [rig.path(Left, NESTED), rig.path(Right, NESTED)] {
            assert_eq!(
                verdict_for(&events, &at),
                Some((SourceItemOutcome::Skipped, Some(SkipReason::TargetChanged)))
            );
        }
    }
}

/// The twin turned up after the run started, so only the look right before the set-aside can see
/// it: one path, listed twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_alike_that_turned_up_during_the_run_keeps_the_old_folder_too() {
    let mut rig = Rig::local_mem().await;
    rig.file(Left, ROW, b"composed").await;
    rig.file(Right, PLACE, b"the new file").await;
    rig.file(Right, "first.txt", b"first").await;
    let steps = vec![
        rig.copy(Right, "first.txt", false).await,
        in_replacement(rig.delete(Left, ROW, SyncDeleteHow::Permanent).await, PLACE),
        in_replacement(rig.delete(Left, PLACE, SyncDeleteHow::Permanent).await, PLACE),
        copy_into(&rig, Right, PLACE).await,
    ];
    let first = rig.path(Right, "first.txt");
    let held = Arc::new(StagedVolume::over(Arc::clone(&rig.right)).holding_open(first, 1));
    rig.right = Arc::clone(&held) as _;
    rig.engine
        .volumes()
        .register(&test_volume_id("right"), Arc::clone(&rig.right));
    let (events, _) = rig.start(steps).await;
    held.reached().await;

    rig.file(Left, HIDDEN, b"decomposed").await;
    let _twin = PlayedTwin::of(&rig.native(Left, PLACE), "the-other-one", ROW_NAME);
    held.release();
    settled(&events).await;

    completion(&events);
    assert_eq!(names(&rig, Left).await, ["first.txt", PLACE]);
    assert_eq!(
        std::fs::read(rig.native(Left, HIDDEN)).expect("it's there"),
        b"decomposed"
    );
    assert_eq!(rig.read(Left, ROW).await.as_deref(), Some(&b"composed"[..]));
}

/// The new folder comes off a mounted share and holds one file no path reaches. The rest of it is
/// as full as it can get there, so it replaces the file, and the run names what it left out: held
/// to that file, no run could ever finish.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_lands_but_for_a_file_no_path_reaches_replaces_the_file() {
    let rig = Rig::local_mem().await;
    rig.file(Left, HIDDEN, b"decomposed").await;
    rig.file(Left, "photos/plain.txt", b"plain").await;
    let _twin = PlayedTwin::of(&rig.native(Left, PLACE), "the-other-one", ROW_NAME);
    rig.file(Right, PLACE, b"the old file").await;
    let mut copy = rig.copy(Left, PLACE, false).await;
    if let SyncStep::Copy { target, .. } = &mut copy {
        *target = TargetExpectation::Absent;
    }
    let steps = vec![
        in_replacement(rig.delete(Right, PLACE, SyncDeleteHow::Permanent).await, PLACE),
        in_replacement(copy, PLACE),
    ];

    let (events, _) = rig.run(steps).await;

    let complete = completion(&events);
    assert_eq!(names(&rig, Right).await, [PLACE]);
    assert_eq!(
        rig.read(Right, "photos/plain.txt").await.as_deref(),
        Some(&b"plain"[..])
    );
    let said = complete.out_of_reach.expect("it says what stayed");
    assert_eq!(said.unreached.map(|items| items.item_count), Some(1));
    assert_eq!(complete.kept_aside, []);
}

/// What a link leads to is asked at the start of the run, and its replacement may come hours
/// later. By then the folder it led to is a link to the old one: following it would lose the photos
/// for nothing, and storing it would, for a link that leads to itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_to_the_old_folder_by_the_time_its_turn_comes_keeps_it() {
    for apart in [false, true] {
        let what = format!("volumes apart: {apart}");
        let mut rig = Rig::local_mem().await;
        let under = |folder: &str| {
            let folder = RelativeAppPath::new(folder).expect("a plain name");
            rig.left_root.join_relative(folder).expect("joins")
        };
        let (left_root, right_root) = (under("l"), under("r"));
        (rig.left_root, rig.right_root) = (left_root, right_root);
        // The link is stored as a link either way.
        rig.right = crate::host::testing::scratch_disk_root();
        rig.engine
            .volumes()
            .register(&test_volume_id("right"), Arc::clone(&rig.right));
        if !apart {
            rig.right = Arc::clone(&rig.left);
            rig.right_id = "root";
        }
        rig.mkdir(Left, "").await;
        rig.mkdir(Right, "").await;
        rig.file(Left, "first.txt", b"first").await;
        rig.file(Left, "real/new.jpg", b"new").await;
        rig.file(Right, "photos/one.jpg", b"the only copy").await;
        symlink(rig.native(Left, "real"), rig.native(Left, PLACE)).expect("a link");
        let steps = vec![
            rig.copy(Left, "first.txt", false).await,
            in_replacement(
                rig.delete(Right, "photos/one.jpg", SyncDeleteHow::Permanent).await,
                PLACE,
            ),
            in_replacement(rig.delete(Right, PLACE, SyncDeleteHow::Permanent).await, PLACE),
            copy_into(&rig, Left, PLACE).await,
        ];
        let first = rig.path(Left, "first.txt");
        let held = Arc::new(StagedVolume::over(Arc::clone(&rig.left)).holding_open(first, 1));
        rig.left = Arc::clone(&held) as _;
        if !apart {
            rig.right = Arc::clone(&held) as _;
        }
        rig.engine.volumes().register(&root_volume_id(), Arc::clone(&rig.left));
        let (events, _) = rig.start(steps).await;
        held.reached().await;

        std::fs::rename(rig.native(Left, "real"), rig.native(Left, "real-moved")).expect("moved");
        symlink(rig.native(Right, PLACE), rig.native(Left, "real")).expect("a link to the old folder");
        held.release();
        settled(&events).await;

        completion(&events);
        assert_eq!(
            rig.read(Right, "photos/one.jpg").await.as_deref(),
            Some(&b"the only copy"[..]),
            "{what}, beside {:?}",
            names(&rig, Right).await
        );
        assert_eq!(names(&rig, Right).await, ["first.txt", PLACE], "{what}");
        assert_eq!(
            verdict_for(&events, &rig.path(Left, PLACE)),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::LinkToDestination))),
            "{what}"
        );
    }
}

/// Something else takes the name while the new file is on its way. It isn't a part of any
/// replacement, so it keeps its name and nobody calls it unfinished: the old folder is what gets
/// the other name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_somebody_else_put_at_the_name_meanwhile_keeps_it() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let mut swap = Swap::new(world, Shape::FileForAFolder).await;
        let held = swap.hold_the_last_file();
        let (events, started) = swap.rig.start(swap.steps.clone()).await;
        held.reached().await;
        swap.rig.file(swap.to, PLACE, b"somebody else's").await;
        held.release();
        settled(&events).await;

        swap.assert_reads(PLACE, b"somebody else's", &what).await;
        assert_eq!(swap.names().await, [PLACE, "photos (recovered)"], "{what}");
        swap.assert_reads("photos (recovered)/one.jpg", b"old one", &what).await;
        swap.assert_reads("photos (recovered)/deep/two.jpg", b"old two", &what)
            .await;
        // The name was free when the copy looked, so it ends the run, as a taken name does.
        let errors = events.errors.lock_ignore_poison().clone();
        let [
            WriteErrorEvent {
                error: WriteOperationError::OriginalsKeptAside { recovered: kept, .. },
                ..
            },
        ] = &errors[..]
        else {
            panic!("{what}: it doesn't say where the old folder is: {errors:?}");
        };
        assert_eq!(
            *kept,
            swap.kept("photos (recovered)", KeptAsideReason::NameTaken),
            "{what}"
        );
        // Nothing landed, and the old folder has another name now.
        assert!(!swap.says_nothing_changed(&started.part_operation_ids), "{what}");
    }
}

/// An object store moves the old folder aside one object at a time. One saved over with the same
/// number of bytes after the look and before its own turn isn't what the person reviewed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_object_saved_over_while_the_folder_moves_aside_survives() {
    let store = in_memory("Right").with_object_store_renames().with_copy_within();
    let mut rig = Rig::with(in_memory("Left"), store).await;
    rig.file(Left, PLACE, b"the new file").await;
    rig.file(Right, "photos/one.jpg", b"old one").await;
    rig.file(Right, "photos/deep/two.jpg", b"old two").await;
    let store = rig.right.as_any().downcast_ref::<InMemoryVolume>().expect("the store");
    // Saved long before the run, so a save during it always has another date.
    store.set_modified_at(&rig.path(Right, "photos/deep/two.jpg"), Some(1_000));
    let mut steps = Vec::new();
    for rel in ["photos/deep/two.jpg", "photos/one.jpg", "photos/deep", PLACE] {
        steps.push(in_replacement(
            rig.delete(Right, rel, SyncDeleteHow::Permanent).await,
            PLACE,
        ));
    }
    steps.push(copy_into(&rig, Left, PLACE).await);
    // The first file on its way; `deep/two.jpg` goes after it.
    let held = Arc::new(StagedVolume::over(Arc::clone(&rig.right)).holding_rename_of("one.jpg"));
    rig.right = Arc::clone(&held) as _;
    rig.engine
        .volumes()
        .register(&test_volume_id("right"), Arc::clone(&rig.right));
    let (events, _) = rig.start(steps).await;
    held.reached().await;
    rig.file(Right, "photos/deep/two.jpg", b"NEW TWO").await;
    held.release();
    settled(&events).await;

    let complete = completion(&events);
    let saved = rig.read(Right, "photos/deep/two.jpg").await;
    assert_eq!(
        saved.as_deref(),
        Some(&b"NEW TWO"[..]),
        "beside {:?}",
        names(&rig, Right).await
    );
    assert_eq!(
        rig.read(Right, "photos/one.jpg").await.as_deref(),
        Some(&b"old one"[..])
    );
    assert_eq!(names(&rig, Right).await, [PLACE]);
    assert_eq!(complete.kept_aside, []);
}

/// The names in the old folder differ from the reviewed ones in case alone, on a server that tells
/// them apart: nobody reviewed them, so nothing goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_that_differs_in_case_or_accents_alone_was_never_reviewed() {
    for (reviewed, now) in [
        ("photos/one.jpg", "photos/ONE.jpg"),
        ("photos/\u{e9}.jpg", "photos/e\u{301}.jpg"),
    ] {
        let rig = Rig::with(in_memory("Left"), in_memory("Right")).await;
        rig.file(Left, PLACE, b"the new file").await;
        rig.file(Right, reviewed, b"old one").await;
        let steps = vec![
            in_replacement(rig.delete(Right, reviewed, SyncDeleteHow::Permanent).await, PLACE),
            in_replacement(rig.delete(Right, PLACE, SyncDeleteHow::Permanent).await, PLACE),
            copy_into(&rig, Left, PLACE).await,
        ];
        rig.right.delete(&rig.path(Right, reviewed)).await.expect("gone");
        rig.file(Right, now, b"unseen!").await;

        let (events, _) = rig.run(steps).await;

        completion(&events);
        assert_eq!(rig.read(Right, now).await.as_deref(), Some(&b"unseen!"[..]), "{now}");
        assert_eq!(names(&rig, Right).await, [PLACE], "{now}");
    }
}

/// A link and a second name of a file elsewhere go as the names they are: what the link leads to
/// and the other name stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_and_a_hard_link_in_the_old_folder_take_nothing_else_along() {
    let rig = Rig::local_mem().await;
    rig.file(Left, "keep/target.txt", b"behind the link").await;
    rig.file(Left, "keep/other-name.txt", b"two names").await;
    rig.mkdir(Left, PLACE).await;
    symlink(rig.native(Left, "keep"), rig.native(Left, "photos/link")).expect("a link");
    std::fs::hard_link(
        rig.native(Left, "keep/other-name.txt"),
        rig.native(Left, "photos/hard.txt"),
    )
    .expect("a hard link");
    rig.file(Right, PLACE, b"the new file").await;
    let mut steps = Vec::new();
    for rel in ["photos/link", "photos/hard.txt", PLACE] {
        steps.push(in_replacement(
            rig.delete(Left, rel, SyncDeleteHow::Permanent).await,
            PLACE,
        ));
    }
    steps.push(copy_into(&rig, Right, PLACE).await);

    let (events, _) = rig.run(steps).await;

    completion(&events);
    assert_eq!(rig.read(Left, PLACE).await.as_deref(), Some(&b"the new file"[..]));
    assert_eq!(
        rig.read(Left, "keep/target.txt").await.as_deref(),
        Some(&b"behind the link"[..])
    );
    assert_eq!(
        rig.read(Left, "keep/other-name.txt").await.as_deref(),
        Some(&b"two names"[..])
    );
    assert_eq!(names(&rig, Left).await, ["keep", PLACE]);
}
