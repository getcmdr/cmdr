//! Retry on the row of a job that left files behind (`stayed.rs`, `routing/retry.rs`): it transfers those
//! files alone, each to where it was headed, as a new operation the history ties to the old one. Several
//! folders at once: `carry_on_several_folders_tests.rs`.
//!
//! ❗ Every cell has a file at the source that the first run never saw: a Retry that took the whole job
//! again would take it along.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic as _};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::host::{BAD_SPOT, OwnWrites};
use crate::testing::{app_path_buf, app_path_of};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::{
    ConflictResolution, LifecycleStatus, OperationSnapshot, RetryOutcome, TransferLeaves, VolumeCopyConfig,
    WriteCompleteEvent, WriteOperationError,
};
use crate::undo_test_support::{Journaled, KeepsRows, Route};

impl Journaled {
    pub(crate) fn keeping_rows(&self) -> Arc<KeepsRows> {
        Arc::new(KeepsRows(Arc::clone(&self.events), self.engine.clone()))
    }

    pub(crate) fn row_of(&self, id: &OperationId) -> Option<OperationSnapshot> {
        let mut rows = self.engine.list_operations().into_iter();
        rows.find(|row| row.operation_id == id.as_str())
    }

    /// The kept row of the job `id`, which ended with files left behind.
    pub(crate) fn partly_done(&self, id: &OperationId) -> OperationSnapshot {
        let row = self.row_of(id).expect("❗ its row stays");
        assert_eq!(row.status, LifecycleStatus::PartlyDone, "{row:?}");
        row
    }

    /// Clicks Retry on the row of `id` and runs it to its end.
    pub(crate) async fn retry(&self, id: &OperationId) -> (OperationId, WriteCompleteEvent) {
        self.events.settled.lock_ignore_poison().clear();
        self.events.complete.lock_ignore_poison().clear();
        let outcome = self.engine.retry_failed_operation(id).await.expect("it starts");
        let RetryOutcome::Started { operation_id } = outcome else {
            panic!("❗ the row offered a Retry");
        };
        wait_until_async(Duration::from_secs(5), "the retry settles", || {
            !self.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        self.log.writer().flush_blocking().expect("the journal drains");
        let errors = self.events.errors.lock_ignore_poison();
        let complete = self.events.complete.lock_ignore_poison().first().cloned();
        let complete = complete.unwrap_or_else(|| panic!("it goes through: {errors:?}"));
        (OperationId::from_wire(operation_id), complete)
    }
}

pub(crate) async fn put(volume: &InMemoryVolume, path: &str) {
    let path = app_path_buf(path);
    volume
        .create_directory_all(path.parent().expect("a folder"))
        .await
        .expect("a folder");
    volume.create_file(&path, path.wire().as_bytes()).await.expect("a file");
}

pub(crate) async fn stands(volume: &InMemoryVolume, path: &str) -> bool {
    volume.entry_kind(&app_path_buf(path)).await.is_ok()
}

/// `files` on `src`, and an empty `/to` on both volumes. The first time anybody does `op` at each of
/// `refused`, it's denied.
pub(crate) struct Volumes {
    pub(crate) journaled: Journaled,
    pub(crate) src: Arc<InMemoryVolume>,
    pub(crate) dst: Arc<InMemoryVolume>,
}

impl Volumes {
    pub(crate) async fn new(files: &[&str], op: FaultyOp, refused: [&str; 2]) -> Self {
        let journaled = Journaled::with(|engine| engine.barrier_interval(Duration::ZERO).carrying_on_past_failures());
        let make = |name: &str| Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000));
        let (src, dst) = (make("src"), make("dst"));
        for file in files {
            put(&src, file).await;
        }
        for (id, volume) in [("src", &src), ("dst", &dst)] {
            volume.create_directory(&app_path_buf("/to")).await.expect("a folder");
            let refusing = |at: &str| VolumeError::PermissionDenied {
                path: at.to_owned(),
                raw_os_error: None,
            };
            // A double holds one fault for each act, so a second one goes around the first.
            let [first, second] = refused;
            let faulty = FaultyVolume::wrapping(Arc::clone(volume)).with_max_concurrent_ops(1);
            let faulty = faulty.failing_call_at(op, first, 1, refusing(first)).arc();
            let faulty = FaultyVolume::wrapping(faulty).with_max_concurrent_ops(1);
            let faulty = faulty.failing_call_at(op, second, 1, refusing(second)).arc();
            let volumes = journaled.engine.volumes();
            volumes.register(&test_volume_id(id), faulty as Arc<dyn Volume>);
        }
        Self { journaled, src, dst }
    }

    pub(crate) async fn transfer(&self, is_move: bool, to: &'static str, picked: &[&str]) -> OperationId {
        let route = Route {
            is_move,
            from: "src",
            to,
        };
        let picked: Vec<AppPathBuf> = picked.iter().map(|path| app_path_buf(path)).collect();
        let (into, sink) = (app_path_buf("/to"), self.journaled.keeping_rows());
        self.journaled
            .transfer(route, picked, &into, ConflictResolution::Skip, sink)
            .await
    }
}

/// `volume`, which denies a file each of the names `refused` the first time it's to land there.
pub(crate) fn refusing_names_once(volume: &Arc<InMemoryVolume>, refused: [&str; 2]) -> Arc<dyn Volume> {
    let denied = |at: &str| VolumeError::PermissionDenied {
        path: at.to_owned(),
        raw_os_error: None,
    };
    let [first, second] = refused;
    let faulty = FaultyVolume::wrapping(Arc::clone(volume)).failing_call_at(FaultyOp::Rename, first, 1, denied(first));
    FaultyVolume::wrapping(faulty.arc())
        .failing_call_at(FaultyOp::Rename, second, 1, denied(second))
        .arc()
}

const PHOTOS: [&str; 4] = [
    "/photos/a.txt",
    "/photos/deep/b.txt",
    "/photos/deep/c.txt",
    "/photos/deep/d.txt",
];

/// ❗ Into the same subfolder, and as what the job was: a move takes the original, a copy leaves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_takes_just_what_stayed_to_where_it_was_headed() {
    for (is_move, to, op, refused) in [
        (
            false,
            "dst",
            FaultyOp::OpenReadStream,
            ["/photos/deep/b.txt", "/photos/deep/c.txt"],
        ),
        (
            true,
            "dst",
            FaultyOp::OpenReadStream,
            ["/photos/deep/b.txt", "/photos/deep/c.txt"],
        ),
    ] {
        let cell = format!("move: {is_move}, to {to}");
        let rig = Volumes::new(&PHOTOS, op, refused).await;
        let id = rig.transfer(is_move, to, &["/photos"]).await;
        let row = rig.journaled.partly_done(&id);
        assert!(row.can_retry, "❗ {cell}: both were headed for one folder");
        let tally = row
            .not_transferred
            .and_then(|list| list.tally)
            .expect("the whole job's numbers");
        let total = PHOTOS.len();
        assert_eq!(
            (tally.total, tally.done, tally.not_transferred),
            (total, total - 2, 2),
            "{cell}"
        );
        let said = rig.journaled.events.complete.lock_ignore_poison()[0]
            .not_transferred
            .clone();
        let said = said
            .and_then(|list| list.tally)
            .expect("❗ the summary has the row's numbers");
        assert_eq!((said.total, said.done), (tally.total, tally.done), "{cell}");
        put(&rig.src, "/photos/deep/new.txt").await;

        let (again, complete) = rig.journaled.retry(&id).await;

        assert!(complete.not_transferred.is_none(), "{cell}: {complete:?}");
        assert_eq!(complete.files_processed, 2, "❗ {cell}: those two alone");
        for path in PHOTOS {
            assert!(stands(&rig.dst, &format!("/to{path}")).await, "{cell}: {path}");
            assert_eq!(stands(&rig.src, path).await, !is_move, "❗ {cell}: {path}");
        }
        assert!(stands(&rig.src, "/photos/deep/new.txt").await, "❗ {cell}");
        assert!(!stands(&rig.dst, "/to/photos/deep/new.txt").await, "❗ {cell}");
        assert!(
            rig.journaled.row_of(&id).is_none(),
            "{cell}: the new operation takes its place"
        );
        let retried_as = rig.journaled.detail(&id).retried_as;
        assert_eq!(retried_as.as_deref(), Some(again.as_str()), "{cell}");
    }
}

/// Inside one volume, where the failure is a rename's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_of_a_rename_goes_into_the_folder_that_was_there() {
    let rig = Volumes::new(
        &["/photos/a.txt", "/photos/b.txt"],
        FaultyOp::Rename,
        ["/to/photos/b.txt", "/to/photos/none.txt"],
    )
    .await;
    put(&rig.src, "/to/photos/mine.txt").await;
    let id = rig.transfer(true, "src", &["/photos"]).await;
    assert!(rig.journaled.partly_done(&id).can_retry);
    put(&rig.src, "/photos/new.txt").await;

    let (_, complete) = rig.journaled.retry(&id).await;

    assert!(complete.not_transferred.is_none(), "{complete:?}");
    for path in [
        "/to/photos/a.txt",
        "/to/photos/b.txt",
        "/to/photos/mine.txt",
        "/photos/new.txt",
    ] {
        assert!(stands(&rig.src, path).await, "❗ {path}");
    }
    assert!(!stands(&rig.src, "/photos/b.txt").await);
}

/// ❗ One that's gone by then isn't there to transfer, and the new operation says so: it's never "all done".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_says_what_was_gone_and_takes_the_rest() {
    let refused = ["/photos/deep/b.txt", "/photos/deep/c.txt"];
    for is_move in [false, true] {
        let rig = Volumes::new(&PHOTOS, FaultyOp::OpenReadStream, refused).await;
        let id = rig.transfer(is_move, "dst", &["/photos"]).await;
        let gone = app_path_buf("/photos/deep/b.txt");
        rig.src.delete(&gone).await.expect("it goes");

        let (again, complete) = rig.journaled.retry(&id).await;

        let list = complete.not_transferred.clone();
        let list = list.unwrap_or_else(|| panic!("❗ move: {is_move}, the one that was gone: {complete:?}"));
        assert_eq!((list.files, list.items.len()), (1, 1), "move: {is_move}, {list:?}");
        assert_eq!(list.items[0].path, gone.wire());
        assert!(stands(&rig.dst, "/to/photos/deep/c.txt").await, "move: {is_move}");
        let row = rig.journaled.partly_done(&again);
        let whole = row
            .not_transferred
            .and_then(|list| list.retry_of)
            .expect("whose rest it took");
        let total = PHOTOS.len();
        assert_eq!((whole.total, whole.done), (total, total - 2), "move: {is_move}");
    }
}

/// ❗ With nothing left to transfer there's no new operation, and the row stays with its list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_of_what_is_all_gone_is_refused() {
    let refused = ["/photos/deep/b.txt", "/photos/deep/c.txt"];
    for is_move in [false, true] {
        let rig = Volumes::new(&PHOTOS, FaultyOp::OpenReadStream, refused).await;
        let id = rig.transfer(is_move, "dst", &["/photos"]).await;
        for gone in refused {
            rig.src.delete(&app_path_buf(gone)).await.expect("it goes");
        }

        let outcome = rig.journaled.engine.retry_failed_operation(&id).await;

        assert!(
            matches!(outcome, Err(WriteOperationError::SourceNotFound { .. })),
            "move: {is_move}, {outcome:?}"
        );
        assert!(rig.journaled.partly_done(&id).can_retry, "❗ move: {is_move}");
        assert_eq!(rig.journaled.detail(&id).retried_as, None, "move: {is_move}");
    }
}

/// ❗ Of a batch with a name chosen for each item, some moved before it stopped. The names of those are
/// nobody's now, and a start refuses a name that has no item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_of_a_batch_with_chosen_names_goes_on_once_some_moved() {
    let journaled = Journaled::with(|engine| engine.barrier_interval(Duration::ZERO));
    let make = |name: &str| Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000));
    let (src, dst) = (make("src"), make("dst"));
    for file in ["/a.txt", "/b.txt"] {
        put(&src, file).await;
    }
    dst.create_directory(&app_path_buf("/to")).await.expect("a folder");
    let refused = VolumeError::PermissionDenied {
        path: "/b.txt".to_owned(),
        raw_os_error: None,
    };
    let faulty = FaultyVolume::wrapping(Arc::clone(&src)).with_max_concurrent_ops(1);
    let faulty = faulty
        .failing_call_at(FaultyOp::OpenReadStream, "/b.txt", 1, refused)
        .arc();
    let volumes = journaled.engine.volumes();
    volumes.register(&test_volume_id("src"), faulty as Arc<dyn Volume>);
    volumes.register(&test_volume_id("dst"), Arc::clone(&dst) as Arc<dyn Volume>);
    let sources = ["/a.txt", "/b.txt"].map(app_path_buf);
    let names = [
        (sources[0].clone(), "one.txt".to_owned()),
        (sources[1].clone(), "two.txt".to_owned()),
    ];
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: ConflictResolution::Skip,
        leaves: TransferLeaves::per_source(names),
        ..VolumeCopyConfig::default()
    };
    let started = journaled
        .engine
        .start_volume_move(
            journaled.keeping_rows(),
            test_volume_id("src"),
            sources.to_vec(),
            test_volume_id("dst"),
            "/to".to_owned(),
            config,
            Initiator::User,
            None,
        )
        .await
        .expect("it starts");
    wait_until_async(Duration::from_secs(5), "the move settles", || {
        !journaled.events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let id = OperationId::from_wire(started.operation_id);
    let row = journaled.row_of(&id).expect("its row stays");
    assert_eq!(row.status, LifecycleStatus::Failed);
    assert!(
        stands(&dst, "/to/one.txt").await && !stands(&src, "/a.txt").await,
        "one moved"
    );
    journaled.events.errors.lock_ignore_poison().clear();

    journaled.retry(&id).await;

    assert!(stands(&dst, "/to/two.txt").await, "❗ under its own name");
    assert!(!stands(&dst, "/to/b.txt").await);
    assert!(!stands(&src, "/b.txt").await);
}

/// A disk whose bad spots a test can heal.
pub(crate) struct Drive(pub(crate) Mutex<HashSet<PathBuf>>);

impl OwnWrites for Drive {
    fn announce(&self, _path: &Path) {}

    fn bad_spot(&self, source: &Path) -> Option<(u64, i32)> {
        self.0.lock_ignore_poison().contains(source).then_some((0, BAD_SPOT))
    }
}

/// The local engines: a copy, and a move that stages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_on_the_disk_goes_to_the_end_place_never_the_staging_folder() {
    for (is_move, one_goes) in [(false, false), (false, true), (true, false), (true, true)] {
        let cell = format!("move: {is_move}, one goes: {one_goes}");
        let dir = TestDir::new("carry-on-retry");
        let from = dir.join("from");
        for path in PHOTOS {
            let path = from.join(path.trim_start_matches('/'));
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
            std::fs::write(&path, "photo").expect("write");
        }
        std::fs::create_dir(dir.join("to")).expect("mkdir");
        let (bad, other) = (from.join("photos/deep/c.txt"), from.join("photos/deep/b.txt"));
        let drive = Arc::new(Drive(Mutex::new(HashSet::from([bad.clone(), other.clone()]))));
        let journaled = Journaled::with(|engine| {
            engine
                .own_writes(drive.clone())
                .carrying_on_past_failures()
                .items_on_another_disk(|_| true)
        });
        let picked = vec![app_path_of(&from.join("photos"))];
        let (into, sink) = (app_path_of(&dir.join("to")), journaled.keeping_rows());
        let route = Route::on_the_disk(is_move);
        let id = journaled
            .transfer(route, picked, &into, ConflictResolution::Skip, sink)
            .await;
        assert!(journaled.partly_done(&id).can_retry, "{cell}");
        std::fs::write(from.join("photos/deep/new.txt"), "new").expect("write");
        drive.0.lock_ignore_poison().clear();
        if one_goes {
            std::fs::remove_file(&other).expect("it goes");
        }

        let (_, complete) = journaled.retry(&id).await;

        let missing = complete.not_transferred.as_ref().map_or(0, |list| list.files);
        assert_eq!(missing, usize::from(one_goes), "❗ {cell}: {complete:?}");
        assert_eq!(dir.join("to/photos/deep/b.txt").exists(), !one_goes, "{cell}");
        assert!(dir.join("to/photos/deep/c.txt").exists(), "{cell}");
        assert_eq!(bad.exists(), !is_move, "❗ {cell}");
        assert!(from.join("photos/deep/new.txt").exists(), "❗ {cell}");
        assert!(!dir.join("to/photos/deep/new.txt").exists(), "❗ {cell}");
        let landed = std::fs::read_dir(dir.join("to")).expect("lists").count();
        assert_eq!(landed, 1, "no staging folder is left");
    }
}
