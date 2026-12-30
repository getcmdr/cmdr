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
use crate::transfer::volume::faulty_volume::forward_volume_methods;
use crate::types::SourceItemOutcome;
use crate::types::{ClashAnswer, ConflictResolution, DestinationEntry, SkipCause, StartAnswers, WriteOperationError};
use cmdr_fs::app_path;
use cmdr_fs::app_path::PathArithmetic as _;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{BatchScanResult, InMemoryVolume, ScanBoundary};
use std::future::Future;
use std::pin::Pin;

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
        &OperationId::from_wire("op-move-by-copy"),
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
        engine
            .volumes()
            .register(&test_volume_id(&id), Arc::clone(&volume) as Arc<dyn Volume>);
        let events = Arc::new(CollectorEventSink::new());

        engine
            .start_rename_by_move(
                events.clone(),
                test_volume_id(&id),
                vec![(
                    AppPath::from_listed_row("/a/foo/")
                        .expect("a row spelling")
                        .into_owned(),
                    "bar".to_string(),
                )],
                "/a".to_string(),
                VolumeCopyConfig::default(),
                Initiator::User,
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
        &OperationId::from_wire("op-move-across"),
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

/// A store that says which folders were listed, a scan's walk included, and lets a cell act
/// right as the scan starts.
struct Listed {
    inner: Arc<InMemoryVolume>,
    folders: std::sync::Mutex<Vec<AppPathBuf>>,
    /// Made the moment a scan starts: a folder that appears after the first check.
    appears_at_the_scan: Option<AppPathBuf>,
    /// A path whose stat answers with a timeout.
    unanswered: Option<AppPathBuf>,
}

impl Listed {
    fn over(inner: Arc<InMemoryVolume>) -> Self {
        Self {
            inner,
            folders: std::sync::Mutex::default(),
            appears_at_the_scan: None,
            unanswered: None,
        }
    }

    fn under(&self, folder: &AppPath) -> Vec<AppPathBuf> {
        self.folders
            .lock_ignore_poison()
            .iter()
            .filter(|listed| listed.strip_prefix(folder).is_some())
            .cloned()
            .collect()
    }
}

forward_volume_methods!(impl Volume for Listed, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<cmdr_fs::entry::FileEntry>, VolumeError>> + Send + 'a>> {
        self.folders.lock_ignore_poison().push(path.to_owned());
        self.inner.list_directory(path, on_progress)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::entry::FileEntry, VolumeError>> + Send + 'a>> {
        if self.unanswered.as_deref() == Some(path) {
            return Box::pin(async { Err(VolumeError::ConnectionTimeout("no answer".into())) });
        }
        self.inner.get_metadata(path)
    }

    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.get_metadata(path).await.map(|entry| EntryKind::of(&entry)) })
    }

    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a ScanBoundary<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<BatchScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(appears) = &self.appears_at_the_scan {
                self.inner.create_directory(appears).await?;
            }
            // The walk lists every folder it's given.
            self.folders.lock_ignore_poison().extend(paths.iter().cloned());
            self.inner.scan_for_copy_batch_with_boundary(paths, boundary).await
        })
    }
});

async fn agents_move(
    volume: &Arc<Listed>,
    sources: &[&str],
) -> (
    Result<(), WriteOperationError>,
    Arc<WriteOperationState>,
    Arc<CollectorEventSink>,
) {
    let engine = TestOperations::new();
    let state = answering(&engine, StartAnswers::skipping_clashes());
    let events = Arc::new(CollectorEventSink::new());
    let result = move_within_same_volume_with_progress(
        events.clone(),
        &OperationId::from_wire("op-listed"),
        &state,
        volume.clone(),
        &crate::testing::app_path_bufs(sources),
        app_path!("/dst"),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution: ConflictResolution::Skip,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    (result, state, events)
}

fn verdict_of(events: &CollectorEventSink, source: &str) -> Option<(SourceItemOutcome, bool)> {
    events
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .rfind(|item| item.source_path == source)
        .map(|item| (item.outcome, item.source_removed))
}

/// A folder that stays because a folder has its name is never listed, and still gets its
/// verdict, its row in the skip list, its place in the counts, and its row in the tree (#2249).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_move_lists_nothing_in_a_folder_it_leaves_where_it_is() {
    for sources in [&["/src/album", "/src/solo"][..], &["/src/album"][..]] {
        let store = store();
        seed_tree(&store, "/src/album").await;
        seed_tree(&store, "/src/solo").await;
        store.create_directory(app_path!("/dst/album")).await.unwrap();
        let volume = Arc::new(Listed::over(Arc::clone(&store)));

        let (result, state, events) = agents_move(&volume, sources).await;

        assert!(result.is_ok(), "{sources:?}: got {result:?}");
        let listed = volume.under(app_path!("/src/album"));
        assert!(listed.is_empty(), "{sources:?}: listed for nothing: {listed:?}");
        assert_eq!(read(&store, "/src/album/sub/c.txt").await, b"charlie");
        assert_eq!(
            verdict_of(&events, "/src/album"),
            Some((SourceItemOutcome::Skipped, false)),
            "{sources:?}"
        );
        let skipped = state.skips.snapshot();
        assert_eq!(skipped.total, 1, "{sources:?}: named once: {skipped:?}");
        assert_eq!(skipped.items[0].path, "/src/album");
        let moved = if sources.len() == 2 { 3 } else { 0 };
        let complete = events.complete.lock_ignore_poison()[0].clone();
        assert_eq!(
            (complete.files_processed, complete.files_skipped),
            (moved + 1, 1),
            "{sources:?}"
        );
        assert_eq!(store.exists(app_path!("/dst/solo/sub/c.txt")).await, moved > 0);
        let rows = state
            .transfer_tree
            .get()
            .expect("the scan installed a tree")
            .read(crate::transfer_tree::test_support::row_states)
            .expect("the tree is on");
        assert!(rows.contains(&"album/ skipped".to_string()), "{sources:?}: {rows:?}");
        if let Some(last) = events.progress.lock_ignore_poison().last() {
            assert_eq!(
                (last.files_done, last.bytes_done),
                (last.files_total, last.bytes_total),
                "{sources:?}: both bars end full"
            );
        }
    }
}

/// ❗ The check inside the loop still stands: a folder that appears after the first one, here as
/// the scan starts, is never merged into.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_appears_after_the_first_check_is_never_merged_into() {
    let store = store();
    seed_tree(&store, "/src/album").await;
    store.create_directory(app_path!("/dst")).await.unwrap();
    let volume = Arc::new(Listed {
        appears_at_the_scan: Some(app_path!("/dst/album").to_owned()),
        ..Listed::over(Arc::clone(&store))
    });

    let (result, state, events) = agents_move(&volume, &["/src/album"]).await;

    assert!(result.is_ok(), "got {result:?}");
    assert_eq!(read(&store, "/src/album/a.txt").await, b"alpha");
    assert!(!store.exists(app_path!("/dst/album/a.txt")).await);
    assert_eq!(state.skips.snapshot().total, 1);
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1);
}

/// ❗ A destination that won't say whether a folder is there fails the item, and nothing merges
/// on a guess.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_that_gets_no_answer_fails_the_move_and_merges_nothing() {
    let store = store();
    seed_tree(&store, "/src/album").await;
    store.create_directory(app_path!("/dst")).await.unwrap();
    store.create_directory(app_path!("/dst/album")).await.unwrap();
    let volume = Arc::new(Listed {
        unanswered: Some(app_path!("/dst/album").to_owned()),
        ..Listed::over(Arc::clone(&store))
    });

    let (result, _, _) = agents_move(&volume, &["/src/album"]).await;

    assert!(result.is_err(), "got {result:?}");
    assert_eq!(read(&store, "/src/album/a.txt").await, b"alpha");
    assert!(!store.exists(app_path!("/dst/album/a.txt")).await);
}

/// A folder holding an entry protected where it sits still goes without it when it moves: only
/// a folder that stays is left unlisted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_goes_still_leaves_its_protected_entries_behind() {
    use crate::agent_landing_tests::AgentRules;

    let engine = TestOperations::with(|builder| builder.protected_entries(Arc::new(AgentRules)));
    let volume = store();
    for album in ["/src/album", "/src/solo"] {
        seed_tree(&volume, album).await;
        let keys = AppPath::from_normalized(&format!("{album}/.ssh"))
            .expect("canonical")
            .to_owned();
        volume.create_directory(&keys).await.unwrap();
        let key = AppPath::from_normalized(&format!("{album}/.ssh/id_ed25519"))
            .expect("canonical")
            .to_owned();
        volume.create_file(&key, b"PRIVATE").await.unwrap();
    }
    volume.create_directory(app_path!("/dst/album")).await.unwrap();
    let state = Arc::new(
        Arc::try_unwrap(make_state_with_interval_ms(&engine, 0))
            .unwrap_or_else(|_| panic!("a fresh state has one owner"))
            .answering(Some(StartAnswers::skipping_clashes()))
            .leaving_out_protected(),
    );

    let (result, _) = run_move_with(
        &volume,
        &state,
        &["/src/album", "/src/solo"],
        "/dst",
        ConflictResolution::Skip,
    )
    .await;

    assert!(result.is_ok(), "got {result:?}");
    assert_eq!(read(&volume, "/dst/solo/sub/c.txt").await, b"charlie");
    assert!(
        !volume.exists(app_path!("/dst/solo/.ssh")).await,
        "the key never landed"
    );
    assert_eq!(read(&volume, "/src/solo/.ssh/id_ed25519").await, b"PRIVATE");
    let skipped = state.skips.snapshot();
    assert!(
        skipped
            .items
            .iter()
            .any(|item| item.reason == SkipCause::Protected && item.path.starts_with("/src/solo/.ssh")),
        "{skipped:?}"
    );
}
