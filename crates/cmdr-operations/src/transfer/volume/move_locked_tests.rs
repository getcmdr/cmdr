//! A cross-volume move off a LOCAL source holding Locked items (#408): asked
//! once before any byte moves, then the sweep unlocks each original right before
//! deleting it (Move anyway), or the walk leaves it out whole (Skip). The local
//! engines' cells: `../metadata_matrix_tests.rs`.

use super::test_support::make_state;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::{LockedKept, LockedSourcesAnswer, SkipReasonCount};
use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::metadata_fixture::{LOCKED_FLAG, MetadataFixture, flags, set_flags};
use cmdr_fs::volume::InMemoryVolume;
use cmdr_local::LocalVolume;
use std::path::Path;
use std::path::PathBuf;

fn local_source(fixture: &MetadataFixture) -> Arc<dyn Volume> {
    Arc::new(LocalVolume::local_folder(
        "Source",
        fixture.join(""),
        crate::host::testing::pane_order_host(),
    ))
}

fn dest() -> Arc<dyn Volume> {
    Arc::new(InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000))
}

fn answering(state: &Arc<WriteOperationState>, answer: LockedSourcesAnswer) -> Arc<CollectorEventSink> {
    let events = Arc::new(CollectorEventSink::new());
    let state = Arc::clone(state);
    events.answer_locked_with(move |_| {
        state.locked_sources.answer(answer);
    });
    events
}

async fn run(
    state: &Arc<WriteOperationState>,
    events: &Arc<CollectorEventSink>,
    source: Arc<dyn Volume>,
    sources: &[PathBuf],
    dest: &Arc<dyn Volume>,
) {
    move_volumes_with_progress(
        Arc::clone(events) as Arc<dyn OperationEventSink>,
        "op-move-locked",
        state,
        source,
        &crate::testing::app_paths_of(sources),
        Arc::clone(dest),
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("the move completes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn move_anyway_deletes_each_locked_original_once_its_copy_landed() {
    let engine = TestOperations::new();
    let fixture = MetadataFixture::new("volume_move_locked");
    let folder = fixture.join("album");
    std::fs::create_dir(&folder).expect("create the folder");
    fixture.locked_file("album/locked.txt");
    fixture.deny_delete_file("album/acl.txt");
    let top = fixture.locked_file("top.txt");
    let dest = dest();
    let state = make_state(&engine);
    let events = answering(&state, LockedSourcesAnswer::MoveAnyway);

    run(
        &state,
        &events,
        local_source(&fixture),
        &[folder.clone(), top.clone()],
        &dest,
    )
    .await;

    for landed in ["/album/locked.txt", "/album/acl.txt", "/top.txt"] {
        assert!(
            dest.exists(AppPath::from_normalized(landed).expect("a canonical path"))
                .await,
            "{landed} landed"
        );
    }
    assert!(!folder.exists() && !top.exists(), "every original is gone");
    let asked = events.locked_sources.lock_ignore_poison().clone();
    assert_eq!(asked.len(), 1, "asked once for the whole move");
    assert_eq!(asked[0].locked_count, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skip_leaves_each_locked_item_out_and_moves_the_rest() {
    let engine = TestOperations::new();
    let fixture = MetadataFixture::new("volume_move_locked_skip");
    let folder = fixture.join("album");
    std::fs::create_dir(&folder).expect("create the folder");
    let inner = fixture.locked_file("album/locked.txt");
    std::fs::write(folder.join("plain.txt"), b"plain").expect("write");
    let top = fixture.locked_file("top.txt");
    let dest = dest();
    let state = make_state(&engine);
    let events = answering(&state, LockedSourcesAnswer::Skip);

    run(
        &state,
        &events,
        local_source(&fixture),
        &[folder.clone(), top.clone()],
        &dest,
    )
    .await;

    assert!(dest.exists(app_path!("/album/plain.txt")).await, "the rest moved");
    assert!(!folder.join("plain.txt").exists());
    assert!(
        !dest.exists(app_path!("/album/locked.txt")).await,
        "the Locked file stayed out"
    );
    assert!(!dest.exists(app_path!("/top.txt")).await);
    assert_eq!(flags(&inner) & LOCKED_FLAG, LOCKED_FLAG, "it stays, still Locked");
    assert_eq!(flags(&top) & LOCKED_FLAG, LOCKED_FLAG);
    let complete = events.complete.lock_ignore_poison().clone();
    assert_eq!(complete.len(), 1);
    assert_eq!(complete[0].files_skipped, 2);
    let locked = SkipReasonCount {
        reason: SkipReason::Locked,
        count: 2,
    };
    assert_eq!(complete[0].skip_reasons, [locked], "neither was at the destination");
    assert_eq!(
        complete[0].locked_kept,
        Some(LockedKept {
            skipped: 2,
            system_locked: 0
        })
    );
}

/// A Locked folder left out whole still counts every file in it, and only once: both bars run up
/// to their totals and never past them or back. (`files_skipped` counts it as the one item it is.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_locked_folder_fills_both_bars_once() {
    let engine = TestOperations::new();
    let fixture = MetadataFixture::new("volume_move_locked_folder_bars");
    let folder = fixture.join("album");
    std::fs::create_dir_all(folder.join("sub")).expect("create the folder");
    for (name, content) in [
        ("a.bin", vec![1u8; 700]),
        ("b.bin", vec![2; 300]),
        ("sub/c.bin", vec![3; 5_000]),
    ] {
        std::fs::write(folder.join(name), content).expect("write");
    }
    set_flags(&folder, LOCKED_FLAG);
    let plain = fixture.join("plain.bin");
    std::fs::write(&plain, vec![4u8; 1_000]).expect("write");
    let dest = dest();
    let state = make_state(&engine);
    let events = answering(&state, LockedSourcesAnswer::Skip);

    run(
        &state,
        &events,
        local_source(&fixture),
        &[folder.clone(), plain.clone()],
        &dest,
    )
    .await;

    assert!(folder.join("sub/c.bin").exists(), "the Locked folder stays whole");
    assert!(dest.exists(app_path!("/plain.bin")).await);
    let ticks = events.progress.lock_ignore_poison().clone();
    let (mut files, mut bytes) = (0, 0);
    for tick in ticks.iter().filter(|tick| tick.phase == WriteOperationPhase::Copying) {
        assert!(
            tick.files_done >= files && tick.bytes_done >= bytes,
            "a bar went back: {tick:?}"
        );
        assert!(
            tick.files_done <= tick.files_total && tick.bytes_done <= tick.bytes_total,
            "a bar went past its end: {tick:?}"
        );
        (files, bytes) = (tick.files_done, tick.bytes_done);
    }
    // The stage after it counts the originals it removes, by what was picked.
    let last = ticks
        .iter()
        .rfind(|tick| tick.phase == WriteOperationPhase::Copying)
        .expect("the copy reported");
    assert_eq!((last.files_done, last.bytes_done), (4, 7_000), "every file counted");
    assert_eq!((last.files_total, last.bytes_total), (4, 7_000));
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1);
    set_flags(&folder, 0);
}

/// A source that isn't local can't wear Locked: nothing is walked, nobody asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_isnt_local_asks_nothing() {
    let engine = TestOperations::new();
    let source: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000));
    source.create_file(app_path!("/a.txt"), b"alpha").await.unwrap();
    let dest = dest();
    let state = make_state(&engine);
    let events = Arc::new(CollectorEventSink::new());

    run(&state, &events, source, &[PathBuf::from("/a.txt")], &dest).await;

    assert!(events.locked_sources.lock_ignore_poison().is_empty());
    assert!(dest.exists(app_path!("/a.txt")).await);
}
