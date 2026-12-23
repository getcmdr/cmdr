//! What a mirror never does to make room holds inside a type replacement too (#2350): a file no
//! path reaches stays with everything around it, only what the person reviewed goes, and what a
//! link leads to is asked about again right before the old entry moves.

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::symlink;
use cmdr_fs::volume::InMemoryVolume;

use super::replacement_test_support::{PLACE, copy_into};
use super::staged_volume_test_support::StagedVolume;
use super::test_support::{Rig, in_memory, in_replacement, settled};
use super::{SyncDeleteHow, SyncSide};
use crate::event_sinks::CollectorEventSink;
use crate::types::WriteCompleteEvent;

use SyncSide::{Left, Right};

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
    rig.engine.volumes().register("right", Arc::clone(&rig.right));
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
