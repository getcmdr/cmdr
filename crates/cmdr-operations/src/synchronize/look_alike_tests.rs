//! A run over a mounted share that lists two files under one name (#2283): it leaves out the steps
//! no path can carry out, does the rest, and its completion names what it left and why. The mount
//! is played (`cmdr_fs::testing::PlayedTwin`); the real thing: `mounted_twins_test.rs`.

use std::path::PathBuf;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::PlayedTwin;
use cmdr_operation_log::types::SkipReason;

use super::test_support::{Rig, in_replacement, verdict_for};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::target_binding::TargetExpectation;
use crate::types::{OutOfReachItems, SourceItemOutcome, WriteCompleteEvent};

use SyncSide::{Left, Right};

/// What the mount lists for a server's `café.txt`, in either form.
const ROW: &str = "old/cafe\u{301}.txt";
const ROW_NAME: &str = "cafe\u{301}.txt";
/// The disk's name for the file only its listing shows.
const HIDDEN: &str = "old/the-other-one";

/// The share on the left, its `old` holding a file that lists as [`ROW`] and that no lookup finds;
/// a server that keeps names byte for byte on the right.
struct Share {
    rig: Rig,
    _twin: PlayedTwin,
}

impl Share {
    async fn unreachable() -> Self {
        let rig = Rig::local_mem().await;
        rig.file(Left, HIDDEN, b"decomposed").await;
        rig.file(Left, "old/plain.txt", b"plain").await;
        let old: PathBuf = rig.native(Left, "old");
        let twin = PlayedTwin::of(&old, "the-other-one", ROW_NAME);
        Self { rig, _twin: twin }
    }

    /// With another file that lookups of [`ROW`] do find.
    async fn twins() -> Self {
        let share = Self::unreachable().await;
        share.rig.file(Left, ROW, b"composed").await;
        share
    }

    async fn assert_the_other_one_stayed(&self) {
        let other = std::fs::read(self.rig.native(Left, HIDDEN)).expect("the other file is still there");
        assert_eq!(other, b"decomposed");
    }
}

/// The completion, whose skips are all items out of reach.
fn completed(events: &CollectorEventSink, unreached: u32, taken: u32) -> WriteCompleteEvent {
    if let Some(error) = events.errors.lock_ignore_poison().first() {
        panic!("it stopped: {:?}", error.error);
    }
    let complete = events
        .complete
        .lock_ignore_poison()
        .first()
        .cloned()
        .expect("it completes");
    let said = complete.out_of_reach.clone().expect("it says what stayed");
    let count = |items: &Option<OutOfReachItems>| items.as_ref().map_or(0, |items| items.item_count);
    assert_eq!((count(&said.unreached), count(&said.names_taken)), (unreached, taken));
    for item in [&said.unreached, &said.names_taken]
        .into_iter()
        .flatten()
        .flat_map(|items| &items.named)
    {
        assert_eq!((item.name.as_str(), item.folder_name.as_str()), (ROW_NAME, "old"));
    }
    assert_eq!(said.skipped_files, complete.files_skipped, "each skip is one of these");
    complete
}

fn left_alone() -> Option<(SourceItemOutcome, Option<SkipReason>)> {
    Some((SourceItemOutcome::Skipped, Some(SkipReason::UnverifiablePrecondition)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_delete_takes_a_name_two_files_share_and_the_rest_goes_on() {
    for how in [
        SyncDeleteHow::Permanent,
        SyncDeleteHow::MoveAside {
            folder_rel_path: "aside".into(),
        },
    ] {
        let share = Share::twins().await;
        let rig = &share.rig;
        let steps = vec![
            rig.delete(Left, ROW, how.clone()).await,
            rig.delete(Left, "old/plain.txt", how).await,
            rig.delete(Left, "old", SyncDeleteHow::Permanent).await,
        ];
        let (events, _) = rig.run(steps).await;

        assert_eq!(rig.read(Left, ROW).await.as_deref(), Some(&b"composed"[..]));
        share.assert_the_other_one_stayed().await;
        assert!(rig.read(Left, "old/plain.txt").await.is_none(), "the rest went");
        assert_eq!(verdict_for(&events, &rig.path(Left, ROW)), left_alone());
        assert_eq!(
            verdict_for(&events, &rig.path(Left, "old")),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::DirNotEmpty)))
        );
        let complete = events
            .complete
            .lock_ignore_poison()
            .first()
            .cloned()
            .expect("it completes");
        let said = complete.out_of_reach.expect("it says what stayed");
        assert_eq!((said.unreached.expect("one").item_count, said.skipped_files), (1, 1));
        assert_eq!(complete.files_skipped, 2, "the pair and its folder");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_takes_the_reachable_twin_once_and_says_what_it_left_out() {
    let share = Share::twins().await;
    let rig = &share.rig;
    // Twice, as a comparison that paired neither row would plan it.
    let steps = vec![
        rig.copy(Left, ROW, false).await,
        rig.copy(Left, ROW, false).await,
        rig.copy(Left, "old/plain.txt", false).await,
    ];
    let (events, _) = rig.run(steps).await;

    share.assert_the_other_one_stayed().await;
    assert_eq!(rig.read(Right, ROW).await.as_deref(), Some(&b"composed"[..]));
    assert!(rig.read(Right, "old/plain.txt").await.is_some());
    completed(&events, 1, 0);
}

/// Two copy steps in a row meet a pair each: the second counts its own alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_copied_whole_names_what_it_left_out_once() {
    let share = Share::twins().await;
    let rig = &share.rig;
    rig.file(Left, "new.txt", b"new").await;
    rig.file(Right, "new.txt", b"now").await;
    let steps = vec![
        rig.copy(Left, "old", false).await,
        rig.copy(Left, "new.txt", true).await,
    ];
    let (events, _) = rig.run(steps).await;

    share.assert_the_other_one_stayed().await;
    assert_eq!(rig.read(Right, ROW).await.as_deref(), Some(&b"composed"[..]));
    assert_eq!(rig.read(Right, "new.txt").await.as_deref(), Some(&b"new"[..]));
    completed(&events, 1, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_no_lookup_finds_is_never_reported_gone() {
    let share = Share::unreachable().await;
    let rig = &share.rig;
    // As planned while the file still opened: the mount says it's there, and nothing opens it.
    let source = rig.fingerprint(Left, "old/plain.txt").await;
    let delete = SyncStep::Delete {
        side: Left,
        rel_path: ROW.into(),
        how: SyncDeleteHow::Permanent,
        target: TargetExpectation::File {
            size: None,
            modified: None,
        },
        size_hint: None,
        replacement: None,
    };
    let copy = SyncStep::Copy {
        from: Left,
        rel_path: ROW.into(),
        landing_rel_path: None,
        overwrite: false,
        source,
        target: TargetExpectation::Absent,
        size_hint: None,
        replacement: None,
    };
    for step in [delete, copy] {
        let (events, _) = rig.run(vec![step]).await;

        share.assert_the_other_one_stayed().await;
        let reported = events.source_items_done.lock_ignore_poison().clone();
        assert!(reported.len() == 1 && !reported[0].source_removed, "{reported:?}");
        assert_eq!(verdict_for(&events, &rig.path(Left, ROW)), left_alone());
        completed(&events, 1, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_copy_lands_beside_a_file_no_lookup_finds() {
    let share = Share::unreachable().await;
    let rig = &share.rig;
    rig.file(Right, ROW, b"incoming").await;
    rig.file(Right, "old/more.txt", b"more").await;
    let steps = vec![
        rig.copy(Right, ROW, false).await,
        rig.copy(Right, "old/more.txt", false).await,
    ];
    let (events, _) = rig.run(steps).await;

    share.assert_the_other_one_stayed().await;
    assert!(rig.read(Left, ROW).await.is_none(), "no second one beside it");
    assert_eq!(rig.read(Left, "old/more.txt").await.as_deref(), Some(&b"more"[..]));
    assert_eq!(verdict_for(&events, &rig.path(Right, ROW)), left_alone());
    completed(&events, 0, 1);
}

/// A folder would take a file's place, and all it holds is a file no lookup finds: nothing of it
/// would arrive, so the file on the other side stays, ❌ never gone for an empty folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_a_folder_with_nothing_in_reach_would_replace_stays() {
    let rig = Rig::local_mem().await;
    rig.file(Left, HIDDEN, b"decomposed").await;
    rig.file(Left, "zz.txt", b"the rest").await;
    let _twin = PlayedTwin::of(&rig.native(Left, "old"), "the-other-one", ROW_NAME);
    rig.file(Right, "old", b"the old file").await;
    let mut copy = rig.copy(Left, "old", false).await;
    if let SyncStep::Copy { target, .. } = &mut copy {
        *target = TargetExpectation::Absent;
    }
    let steps = vec![
        in_replacement(rig.delete(Right, "old", SyncDeleteHow::Permanent).await, "old"),
        in_replacement(copy, "old"),
        rig.copy(Left, "zz.txt", false).await,
    ];

    let (events, _) = rig.run(steps).await;

    assert_eq!(rig.read(Right, "old").await.as_deref(), Some(&b"the old file"[..]));
    assert!(rig.read(Right, "zz.txt").await.is_some(), "the rest goes on");
    assert_eq!(verdict_for(&events, &rig.path(Right, "old")), left_alone());
    assert_eq!(verdict_for(&events, &rig.path(Left, "old")), left_alone());
}
