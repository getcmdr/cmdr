//! A same-volume move on a volume whose renames copy (an object store's
//! folders and big files, `Volume::rename_work`).
//!
//! The move must never call `rename` for such an entry: it runs through the
//! copy-then-delete engine on the one volume (server-side copy where the
//! backend has one), and deletes the sources in batches only after
//! everything copied. `InMemoryVolume::with_renames_by_copy` refuses `rename`
//! outright, so a move that forgot to route fails loudly here.
//!
//! The rename-as-a-move cells give a source a NAME at the destination
//! (`target_names.rs`): F2 on an S3 folder is a move into its own parent under
//! the new name.

use super::super::move_same::move_within_same_volume_with_progress;
use super::test_support::make_state_with_interval_ms;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::state::{OperationIntent, WriteOperationState};
use crate::target_names::TargetNames;
use crate::testing::TestOperations;
use crate::types::{ClashAnswer, ConflictResolution, DestinationEntry, SkipCause, StartAnswers, WriteOperationError};
use cmdr_fs::app_path;
use cmdr_fs::volume::InMemoryVolume;

fn store() -> Arc<InMemoryVolume> {
    Arc::new(
        InMemoryVolume::new("Bucket")
            .with_whole_publish()
            .with_renames_by_copy()
            .with_space_info(10_000_000, 10_000_000),
    )
}

async fn read(volume: &Arc<InMemoryVolume>, path: &str) -> Vec<u8> {
    let mut stream = volume
        .open_read_stream(AppPath::from_normalized(path).expect("a canonical path"))
        .await
        .unwrap();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.unwrap());
    }
    bytes
}

async fn seed_tree(volume: &Arc<InMemoryVolume>, root: &str) {
    // Spelled as app text: a `std::path` join puts Windows' `\` into it, one name on the double.
    let under = |tail: &str| {
        AppPath::from_normalized(&format!("{root}/{tail}"))
            .expect("a canonical path")
            .to_owned()
    };
    volume
        .create_directory(AppPath::from_normalized(root).expect("a canonical path"))
        .await
        .unwrap();
    volume.create_directory(&under("sub")).await.unwrap();
    volume.create_file(&under("a.txt"), b"alpha").await.unwrap();
    volume.create_file(&under("b.txt"), b"bravo").await.unwrap();
    volume.create_file(&under("sub/c.txt"), b"charlie").await.unwrap();
}

fn state_with(engine: &TestOperations, target_names: TargetNames) -> Arc<WriteOperationState> {
    let state = make_state_with_interval_ms(engine, 0);
    Arc::new(
        Arc::try_unwrap(state)
            .unwrap_or_else(|_| panic!("a fresh state has one owner"))
            .with_target_names(target_names),
    )
}

/// A state that answers by itself, as an agent's start does.
fn answering(engine: &TestOperations, answers: StartAnswers) -> Arc<WriteOperationState> {
    let state = make_state_with_interval_ms(engine, 0);
    Arc::new(
        Arc::try_unwrap(state)
            .unwrap_or_else(|_| panic!("a fresh state has one owner"))
            .answering(Some(answers)),
    )
}

async fn run_move(
    volume: &Arc<InMemoryVolume>,
    state: &Arc<WriteOperationState>,
    sources: &[&str],
    dest: &str,
) -> (Result<(), WriteOperationError>, Arc<CollectorEventSink>) {
    run_move_with(volume, state, sources, dest, ConflictResolution::default()).await
}

async fn run_move_with(
    volume: &Arc<InMemoryVolume>,
    state: &Arc<WriteOperationState>,
    sources: &[&str],
    dest: &str,
    conflict_resolution: ConflictResolution,
) -> (Result<(), WriteOperationError>, Arc<CollectorEventSink>) {
    let events = Arc::new(CollectorEventSink::new());
    let as_volume: Arc<dyn Volume> = volume.clone();
    let result = move_within_same_volume_with_progress(
        events.clone(),
        "op-move-by-copy",
        state,
        as_volume,
        &crate::testing::app_path_bufs(sources),
        &crate::testing::app_path_buf(dest),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    (result, events)
}

/// ❗ A folder that can't rename in one call moves by copy, then delete: every
/// file arrives, the source goes, and `rename` is never asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_renames_by_copy_moves_by_copy_then_delete() {
    let engine = TestOperations::new();
    let volume = store();
    seed_tree(&volume, "/src/tree").await;
    volume.create_directory(app_path!("/dst")).await.unwrap();
    let state = state_with(&engine, TargetNames::default());

    let (result, events) = run_move(&volume, &state, &["/src/tree"], "/dst").await;

    assert!(result.is_ok(), "got {result:?}");
    assert_eq!(read(&volume, "/dst/tree/a.txt").await, b"alpha");
    assert_eq!(read(&volume, "/dst/tree/b.txt").await, b"bravo");
    assert_eq!(read(&volume, "/dst/tree/sub/c.txt").await, b"charlie");
    assert!(!volume.exists(app_path!("/src/tree")).await, "the source is gone");
    assert!(!events.complete.lock().unwrap().is_empty(), "the move completed");
}

/// The source sweep deletes in batches (S3's `DeleteObjects`), one per folder
/// level it clears, never a request per file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_source_sweep_deletes_files_in_batches() {
    let engine = TestOperations::new();
    let volume = store();
    volume.create_directory(app_path!("/src/many")).await.unwrap();
    for n in 0..30 {
        volume
            .create_file(&crate::testing::app_path_buf(&format!("/src/many/f{n:02}.txt")), b"x")
            .await
            .unwrap();
    }
    let state = state_with(&engine, TargetNames::default());

    let (result, _) = run_move(&volume, &state, &["/src/many"], "/dst").await;

    assert!(result.is_ok(), "got {result:?}");
    assert_eq!(volume.delete_batches(), vec![30], "one batch for the level's 30 files");
    assert!(!volume.exists(app_path!("/src/many")).await);
}

/// F2 on such a folder: a move into its own parent under the new name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_that_copies_moves_the_folder_to_its_new_name() {
    let engine = TestOperations::new();
    let volume = store();
    seed_tree(&volume, "/a/foo").await;
    let state = state_with(
        &engine,
        TargetNames::new([(cmdr_fs::app_path!("/a/foo").to_owned(), "bar".to_string())]).unwrap(),
    );

    let (result, _) = run_move(&volume, &state, &["/a/foo"], "/a").await;

    assert!(result.is_ok(), "got {result:?}");
    assert_eq!(read(&volume, "/a/bar/a.txt").await, b"alpha");
    assert_eq!(read(&volume, "/a/bar/sub/c.txt").await, b"charlie");
    assert!(!volume.exists(app_path!("/a/foo")).await, "the old name is gone");
}

/// A rename-as-move whose source arrives with a trailing `/` (`/a/foo/`, as a raw IPC
/// caller can send it) still takes its new name: the start keys the name by the source the
/// drivers carry (`/a/foo`). Keyed as sent, it missed, landed under its own name, counted as
/// already in place, and reported done having renamed nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_by_move_of_a_source_sent_with_a_trailing_slash_takes_its_new_name() {
    use cmdr_fs::testing::wait_until_async;
    use cmdr_operation_log::types::Initiator;
    let one_call = Arc::new(InMemoryVolume::new("Disk").with_space_info(10_000_000, 10_000_000));
    for (label, volume) in [("by copy", store()), ("one call", one_call)] {
        let engine = TestOperations::new();
        seed_tree(&volume, "/a/foo").await;
        let id = format!("trailing-rename-{}-{label}", std::process::id());
        engine.volumes().register(&id, Arc::clone(&volume) as Arc<dyn Volume>);
        let events = Arc::new(CollectorEventSink::new());

        engine
            .start_rename_by_move(
                events.clone(),
                id,
                vec![(
                    AppPath::from_listed_row("/a/foo/")
                        .expect("a row spelling")
                        .into_owned(),
                    "bar".to_string(),
                )],
                "/a".to_string(),
                VolumeCopyConfig::default(),
                Initiator::User,
                None,
            )
            .await
            .expect("starts");
        wait_until_async(std::time::Duration::from_secs(10), "the rename to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;

        assert_eq!(read(&volume, "/a/bar/a.txt").await, b"alpha", "{label}");
        assert!(
            !volume.exists(app_path!("/a/foo")).await,
            "{label}: the old name is gone"
        );
    }
}

/// The same target names work on a volume whose renames are one call: the
/// rename-merge path renames straight to the new name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_target_name_renames_in_one_call_where_the_volume_can() {
    let engine = TestOperations::new();
    let volume = Arc::new(InMemoryVolume::new("Disk").with_space_info(10_000_000, 10_000_000));
    seed_tree(&volume, "/a/foo").await;
    let state = state_with(
        &engine,
        TargetNames::new([(cmdr_fs::app_path!("/a/foo").to_owned(), "bar".to_string())]).unwrap(),
    );

    let (result, _) = run_move(&volume, &state, &["/a/foo"], "/a").await;

    assert!(result.is_ok(), "got {result:?}");
    assert_eq!(read(&volume, "/a/bar/b.txt").await, b"bravo");
    assert!(!volume.exists(app_path!("/a/foo")).await);
}

/// ❗ An agent's move leaves a folder that meets a same-named folder where it is, whole, on an
/// object store as on every other volume: the question it was approved on says so, and the
/// per-file engine used to merge it (#2164). Everything else in the move still goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_move_by_copy_leaves_a_folder_that_meets_a_folder_whole() {
    for on_clash in [ClashAnswer::Skip, ClashAnswer::KeepBoth] {
        let engine = TestOperations::new();
        let volume = store();
        seed_tree(&volume, "/src/album").await;
        seed_tree(&volume, "/src/solo").await;
        volume.create_directory(app_path!("/dst/album")).await.unwrap();
        volume
            .create_file(app_path!("/dst/album/a.txt"), b"theirs")
            .await
            .unwrap();
        let state = answering(
            &engine,
            StartAnswers {
                on_clash,
                requires_rollbackable: true,
                ..StartAnswers::skipping_clashes()
            },
        );

        let (result, events) =
            run_move_with(&volume, &state, &["/src/album", "/src/solo"], "/dst", on_clash.policy()).await;

        assert!(result.is_ok(), "{on_clash:?}: got {result:?}");
        for (path, bytes) in [
            ("a.txt", b"alpha".as_slice()),
            ("b.txt", b"bravo"),
            ("sub/c.txt", b"charlie"),
        ] {
            assert_eq!(
                read(&volume, &format!("/src/album/{path}")).await,
                bytes,
                "{on_clash:?}: the folder stays whole"
            );
        }
        assert_eq!(read(&volume, "/dst/album/a.txt").await, b"theirs");
        let landed: Vec<String> = volume
            .list_directory(app_path!("/dst/album"), None)
            .await
            .unwrap()
            .into_iter()
            .map(|entry| entry.name.as_str().to_owned())
            .collect();
        assert_eq!(landed, ["a.txt"], "{on_clash:?}: nothing of it landed in its twin");
        assert_eq!(read(&volume, "/dst/solo/sub/c.txt").await, b"charlie");
        assert!(!volume.exists(app_path!("/src/solo")).await, "the rest of the move ran");

        let skipped = state.skips.snapshot();
        assert_eq!(skipped.total, 1, "{on_clash:?}: one skip, the folder: {skipped:?}");
        assert_eq!(skipped.items[0].path, "/src/album");
        assert!(matches!(
            skipped.items[0].reason,
            SkipCause::Conflict {
                destination: DestinationEntry::Folder,
                ..
            }
        ));
        let complete = events.complete.lock_ignore_poison();
        assert_eq!(complete.len(), 1);
        assert_eq!(
            complete[0].files_skipped, 1,
            "{on_clash:?}: counted as the one item it is"
        );
        assert_eq!(
            complete[0].files_processed, 4,
            "{on_clash:?}: three files moved, one item skipped"
        );
        let progress = events.progress.lock_ignore_poison();
        let last = progress.last().expect("the move reported");
        assert_eq!(
            (last.files_done, last.bytes_done),
            (last.files_total, last.bytes_total),
            "{on_clash:?}: the folder that stayed leaves neither bar short"
        );
    }
}

/// The bit decides, ❌ never the answers being there: a windowless move that isn't an agent's
/// merges its folders, as a person's does (no answers at all).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_by_copy_that_skips_no_folder_merges_still_merges() {
    let merging = StartAnswers {
        skips_folder_merges: false,
        ..StartAnswers::skipping_clashes()
    };
    for answers in [None, Some(merging)] {
        let engine = TestOperations::new();
        let volume = store();
        seed_tree(&volume, "/src/album").await;
        volume.create_directory(app_path!("/dst/album")).await.unwrap();
        volume
            .create_file(app_path!("/dst/album/keep.txt"), b"theirs")
            .await
            .unwrap();
        let state = match answers {
            Some(answers) => answering(&engine, answers),
            None => state_with(&engine, TargetNames::default()),
        };

        let (result, _) = run_move_with(&volume, &state, &["/src/album"], "/dst", ConflictResolution::Skip).await;

        assert!(result.is_ok(), "got {result:?}");
        assert_eq!(read(&volume, "/dst/album/a.txt").await, b"alpha", "its files merged in");
        assert_eq!(read(&volume, "/dst/album/keep.txt").await, b"theirs");
        assert!(!volume.exists(app_path!("/src/album")).await, "and the source went");
    }
}

/// Across two volumes an agent's move still merges, file by file, and its question says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_move_between_two_volumes_still_merges_folders() {
    let engine = TestOperations::new();
    let (source, dest) = (store(), store());
    seed_tree(&source, "/src/album").await;
    dest.create_directory(app_path!("/dst/album")).await.unwrap();
    let state = answering(&engine, StartAnswers::skipping_clashes());

    let result = move_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-move-across",
        &state,
        source.clone(),
        &crate::testing::app_path_bufs(["/src/album"]),
        dest.clone(),
        &crate::testing::app_path_buf("/dst"),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution: ConflictResolution::Skip,
            ..VolumeCopyConfig::default()
        },
    )
    .await;

    assert!(result.is_ok(), "the move runs");
    assert_eq!(read(&dest, "/dst/album/a.txt").await, b"alpha");
    assert!(!source.exists(app_path!("/src/album")).await);
}

/// ❗ A stopped move leaves every source where it was: nothing is deleted
/// before everything copied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_move_by_copy_keeps_every_source() {
    let engine = TestOperations::new();
    let volume = store();
    seed_tree(&volume, "/src/tree").await;
    let state = state_with(&engine, TargetNames::default());
    state.intent().set_for_test(OperationIntent::Stopped);

    let (result, _) = run_move(&volume, &state, &["/src/tree"], "/dst").await;

    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "got {result:?}"
    );
    assert_eq!(read(&volume, "/src/tree/a.txt").await, b"alpha");
    assert_eq!(read(&volume, "/src/tree/sub/c.txt").await, b"charlie");
    assert!(volume.delete_batches().is_empty(), "nothing was deleted");
}
