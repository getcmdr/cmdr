//! Retry of what stayed (`carry_on_retry_tests.rs`) when it was headed for several folders: one operation
//! takes each item to its own (`TransferLeaves::headed`), and ❗ one whose folder isn't what the first run
//! left there stays, listed (`transfer/headed_folders.rs`).

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_filter::NameFilter;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::{Initiator, OperationId};

use crate::carry_on_retry_tests::{Drive, Volumes, put, stands};
use crate::host::{OperationEventSink, SinkDecorator};
use crate::testing::{app_path_buf, app_path_of};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::{
    ConflictResolution, LifecycleStatus, NotTransferred, TransferLeaves, VolumeCopyConfig, WriteCompleteEvent,
    WriteErrorEvent, WriteOperationError, WriteOperationPhase, WriteProgressEvent,
};
use crate::undo_test_support::{Journaled, KeepsRows, Route};

const A: &str = "/photos/a.txt";
const B: &str = "/photos/deep/b.txt";
const FILES: [&str; 4] = [A, B, "/photos/deep/c.txt", "/photos/z.txt"];

/// One in the folder, one in the folder in it.
const BOTH: [&str; 2] = [A, B];

fn into_to(path: &str) -> String {
    format!("/to{path}")
}

fn listed(complete: &WriteCompleteEvent) -> &NotTransferred {
    let list = complete.not_transferred.as_ref();
    list.unwrap_or_else(|| panic!("❗ it says what stayed: {complete:?}"))
}

/// Everything `src` holds from now on can't be read, or can be again.
fn reads(rig: &Volumes, readable: bool) {
    let volume = FaultyVolume::wrapping(Arc::clone(&rig.src)).with_max_concurrent_ops(1);
    let refused = VolumeError::PermissionDenied {
        path: "/photos".to_owned(),
        raw_os_error: None,
    };
    let volume = match readable {
        true => volume,
        false => volume.failing_call(FaultyOp::OpenReadStream, 1, refused).for_good(),
    };
    let volumes = rig.journaled.engine.volumes();
    volumes.register(&test_volume_id("src"), volume.arc() as Arc<dyn Volume>);
}

/// A copy or move of `picked` from `src` into `/to` on `dst`, told what to do about names and which files.
async fn start(rig: &Volumes, is_move: bool, picked: Vec<AppPathBuf>, config: VolumeCopyConfig) -> OperationId {
    let engine = &rig.journaled.engine;
    let (sink, from, to) = (
        rig.journaled.keeping_rows(),
        test_volume_id("src"),
        test_volume_id("dst"),
    );
    let (into, by) = ("/to".to_owned(), Initiator::User);
    let started = match is_move {
        true => {
            engine
                .start_volume_move(sink, from, picked, to, into, config, by, None)
                .await
        }
        false => {
            engine
                .start_volume_copy(sink, from, picked, to, into, config, by, None)
                .await
        }
    };
    wait_until_async(Duration::from_secs(5), "the transfer settles", || {
        !rig.journaled.events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    rig.journaled.log.writer().flush_blocking().expect("the journal drains");
    OperationId::from_wire(started.expect("it starts").operation_id)
}

fn skipping() -> VolumeCopyConfig {
    VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    }
}

// ---- Between volumes ----

/// ❗ Each to its own folder, in one operation, and Undo of that one leaves what the first run landed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_retry_takes_each_item_to_its_own_folder() {
    for is_move in [false, true] {
        let rig = Volumes::new(&FILES, FaultyOp::OpenReadStream, BOTH).await;
        let id = rig.transfer(is_move, "dst", &["/photos"]).await;
        assert!(rig.journaled.partly_done(&id).can_retry, "❗ move: {is_move}");
        for new in ["/photos/new.txt", "/photos/deep/new.txt"] {
            put(&rig.src, new).await;
        }

        let (again, complete) = rig.journaled.retry(&id).await;

        assert!(complete.not_transferred.is_none(), "move: {is_move}: {complete:?}");
        assert_eq!(complete.files_processed, 2, "❗ move: {is_move}: those two alone");
        for path in FILES {
            assert!(stands(&rig.dst, &into_to(path)).await, "move: {is_move}: {path}");
            assert_eq!(stands(&rig.src, path).await, !is_move, "❗ move: {is_move}: {path}");
        }
        for new in ["/photos/new.txt", "/photos/deep/new.txt"] {
            assert!(stands(&rig.src, new).await && !stands(&rig.dst, &into_to(new)).await);
        }
        assert!(!stands(&rig.dst, "/to/a.txt").await && !stands(&rig.dst, "/to/b.txt").await);
        assert_eq!(rig.journaled.detail(&id).retried_as.as_deref(), Some(again.as_str()));

        rig.journaled.undo(&again).await;

        for path in FILES {
            let by_the_retry = BOTH.contains(&path);
            assert_eq!(stands(&rig.dst, &into_to(path)).await, !by_the_retry, "❗ undo: {path}");
            assert_eq!(
                stands(&rig.src, path).await,
                by_the_retry || !is_move,
                "❗ undo: {path}"
            );
        }
    }
}

/// Inside one volume, where nothing but renames runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_retry_renames_each_item_into_its_own_folder() {
    let rig = Volumes::new(&FILES, FaultyOp::Rename, ["/to/photos/a.txt", "/to/photos/deep/b.txt"]).await;
    for mine in ["/to/photos/mine.txt", "/to/photos/deep/mine.txt"] {
        put(&rig.src, mine).await;
    }
    let id = rig.transfer(true, "src", &["/photos"]).await;
    assert!(rig.journaled.partly_done(&id).can_retry);

    let (_, complete) = rig.journaled.retry(&id).await;

    assert!(complete.not_transferred.is_none(), "{complete:?}");
    for path in FILES {
        assert!(
            stands(&rig.src, &into_to(path)).await && !stands(&rig.src, path).await,
            "❗ {path}"
        );
    }
    for mine in ["/to/photos/mine.txt", "/to/photos/deep/mine.txt"] {
        assert!(stands(&rig.src, mine).await, "❗ {mine}");
    }
}

/// ❗ A name taken meanwhile in one of the folders is a clash there alone, met by the person's own rule.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clash_in_one_of_the_folders_is_that_folders_own() {
    for is_move in [false, true] {
        for policy in [
            ConflictResolution::Skip,
            ConflictResolution::Rename,
            ConflictResolution::Overwrite,
        ] {
            let cell = format!("move: {is_move}, {policy:?}");
            let rig = Volumes::new(&FILES, FaultyOp::OpenReadStream, BOTH).await;
            let config = VolumeCopyConfig {
                conflict_resolution: policy,
                ..skipping()
            };
            let id = start(&rig, is_move, vec![app_path_buf("/photos")], config).await;
            let taken = app_path_buf("/to/photos/deep/b.txt");
            rig.dst.create_file(&taken, b"theirs").await.expect("a file");

            let (_, complete) = rig.journaled.retry(&id).await;

            assert!(complete.not_transferred.is_none(), "{cell}: {complete:?}");
            let theirs = rig.dst.get_metadata(&taken).await.expect("it stands").size == Some(6);
            assert_eq!(theirs, policy != ConflictResolution::Overwrite, "❗ {cell}");
            let beside = stands(&rig.dst, "/to/photos/deep/b (1).txt").await;
            assert_eq!(beside, policy == ConflictResolution::Rename, "❗ {cell}");
            assert!(stands(&rig.dst, "/to/photos/a.txt").await, "{cell}");
            let kept = !is_move || policy == ConflictResolution::Skip;
            assert_eq!(stands(&rig.src, B).await, kept, "❗ {cell}: the original");
        }
    }
}

/// ❗ Names that aren't Unicode text, for the folder and the file: each keeps its very bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn names_in_another_encoding_keep_their_bytes() {
    let path = |bytes: &[u8]| AppPathBuf::from_native_posix(bytes, PathFlavor::Posix).expect("an app path");
    for is_move in [false, true] {
        let rig = Volumes::new(&[A], FaultyOp::OpenReadStream, BOTH).await;
        rig.src
            .create_directory(&path(b"/photos/\xe9t\xe9"))
            .await
            .expect("a folder");
        let odd: [&[u8]; 2] = [b"/photos/\xe9t\xe9/caf\xe9.txt", b"/photos/caf\xe9.txt"];
        for file in odd {
            rig.src.create_file(&path(file), file).await.expect("a file");
        }
        reads(&rig, false);
        let id = start(&rig, is_move, vec![app_path_buf("/photos")], skipping()).await;
        assert_eq!(rig.journaled.partly_done(&id).not_transferred.expect("a list").files, 3);
        reads(&rig, true);

        let (_, complete) = rig.journaled.retry(&id).await;

        assert!(complete.not_transferred.is_none(), "{complete:?}");
        for file in odd {
            let landed = path(&[b"/to", file].concat());
            assert!(
                rig.dst.entry_kind(&landed).await.is_ok(),
                "❗ move: {is_move}, {landed:?}"
            );
            assert_eq!(rig.src.entry_kind(&path(file)).await.is_ok(), !is_move);
        }
    }
}

/// ❗ A folder that stayed whole is walked anew at the Retry, by the filter of the first run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_still_takes_only_the_files_the_person_asked_for() {
    let rig = Volumes::new(&FILES, FaultyOp::OpenReadStream, [A, "/none"]).await;
    let left_out = ["/photos/x.tmp", "/photos/deep/x.tmp"];
    for path in left_out {
        put(&rig.src, path).await;
    }
    rig.src.set_unreadable_folder(&app_path_buf("/photos/deep"));
    let config = VolumeCopyConfig {
        only_files: NameFilter {
            include: vec!["*.txt".to_owned()],
            exclude: Vec::new(),
        },
        ..skipping()
    };
    let id = start(&rig, false, vec![app_path_buf("/photos")], config).await;
    let row = rig.journaled.partly_done(&id);
    assert_eq!(
        row.not_transferred.expect("a list").items.len(),
        2,
        "a file and a folder"
    );
    rig.src.clear_unreadable_folders();

    let (_, complete) = rig.journaled.retry(&id).await;

    assert!(complete.not_transferred.is_none(), "{complete:?}");
    for path in FILES {
        assert!(stands(&rig.dst, &into_to(path)).await, "{path}");
    }
    for path in left_out {
        assert!(!stands(&rig.dst, &into_to(path)).await, "❗ {path}");
    }
}

/// The names chosen for a batch hold for what's in each folder, and for the item itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_with_chosen_names_goes_on_in_the_folders_it_named() {
    for is_move in [false, true] {
        let rig = Volumes::new(&[A, B, "/x.txt"], FaultyOp::OpenReadStream, BOTH).await;
        reads(&rig, false);
        let picked = ["/photos", "/x.txt"].map(app_path_buf);
        let names = [
            (picked[0].clone(), "album".to_owned()),
            (picked[1].clone(), "y.txt".to_owned()),
        ];
        let config = VolumeCopyConfig {
            leaves: TransferLeaves::per_source(names),
            ..skipping()
        };
        let id = start(&rig, is_move, picked.to_vec(), config).await;
        assert!(rig.journaled.partly_done(&id).can_retry, "move: {is_move}");
        reads(&rig, true);

        let (_, complete) = rig.journaled.retry(&id).await;

        assert!(complete.not_transferred.is_none(), "{complete:?}");
        for path in ["/to/album/a.txt", "/to/album/deep/b.txt", "/to/y.txt"] {
            assert!(stands(&rig.dst, path).await, "❗ move: {is_move}, {path}");
        }
        assert!(!stands(&rig.dst, "/to/photos").await && !stands(&rig.dst, "/to/x.txt").await);
    }
}

/// What became of the folder a file was headed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Since {
    Gone,
    AFile,
    ALink,
}

async fn replace_deep(volume: &InMemoryVolume, since: Since) {
    let deep = app_path_buf("/to/photos/deep");
    for entry in volume.list_directory(&deep, None).await.expect("lists") {
        volume.delete(entry.path.as_app_path()).await.expect("it goes");
    }
    volume.delete(&deep).await.expect("it goes");
    volume
        .create_directory_all(&app_path_buf("/elsewhere"))
        .await
        .expect("a folder");
    match since {
        Since::Gone => {}
        Since::AFile => volume.create_file(&deep, b"mine").await.expect("a file"),
        Since::ALink => {
            volume.plant_symlink(Path::new("/to/photos/deep"), Path::new("/elsewhere"));
        }
    }
}

fn says(reason: &WriteOperationError, since: Since) -> bool {
    match since {
        Since::Gone => matches!(reason, WriteOperationError::DestinationNotFound { .. }),
        _ => matches!(reason, WriteOperationError::DestinationNotAFolder { .. }),
    }
}

/// ❗ Never a folder made up for it, and never behind a link: it's listed, its original stays, and the rest
/// goes. Once the folder is back, a Retry of that Retry ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_whose_folder_changed_is_listed_and_a_second_retry_takes_it() {
    for is_move in [false, true] {
        for since in [Since::Gone, Since::AFile, Since::ALink] {
            let cell = format!("move: {is_move}, {since:?}");
            let rig = Volumes::new(&FILES, FaultyOp::OpenReadStream, BOTH).await;
            let id = rig.transfer(is_move, "dst", &["/photos"]).await;
            replace_deep(&rig.dst, since).await;

            let (second, complete) = rig.journaled.retry(&id).await;

            let list = listed(&complete);
            assert_eq!((list.files, list.items.len()), (1, 1), "❗ {cell}: {list:?}");
            assert_eq!(list.items[0].path, B, "{cell}");
            assert!(says(&list.items[0].reason, since), "{cell}: {list:?}");
            assert!(stands(&rig.dst, "/to/photos/a.txt").await, "{cell}: the rest goes");
            assert!(stands(&rig.src, B).await, "❗ {cell}: the original");
            assert!(
                !stands(&rig.dst, "/elsewhere/b.txt").await,
                "❗ {cell}: behind the link"
            );
            assert_eq!(
                stands(&rig.dst, "/to/photos/deep").await,
                since != Since::Gone,
                "❗ {cell}"
            );
            assert!(rig.journaled.partly_done(&second).can_retry, "{cell}");

            let deep = app_path_buf("/to/photos/deep");
            if since != Since::Gone {
                rig.dst.delete(&deep).await.expect("it goes");
            }
            rig.dst.create_directory(&deep).await.expect("it's back");
            let (_, complete) = rig.journaled.retry(&second).await;
            assert!(complete.not_transferred.is_none(), "{cell}: {complete:?}");
            assert!(stands(&rig.dst, &into_to(B)).await, "{cell}");
            assert_eq!(stands(&rig.src, B).await, !is_move, "❗ {cell}");
        }
    }
}

/// ❗ With every folder gone, or the destination itself, nothing is made: the Retry says so and its own row
/// offers another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_with_no_folder_left_ends_with_the_reason() {
    for is_move in [false, true] {
        for gone in ["/to/photos", "/to"] {
            let cell = format!("move: {is_move}, {gone}");
            let rig = Volumes::new(&BOTH, FaultyOp::OpenReadStream, BOTH).await;
            let id = rig.transfer(is_move, "dst", &["/photos"]).await;
            for folder in ["/to/photos/deep", "/to/photos", "/to"] {
                if folder.starts_with(gone) {
                    rig.dst.delete(&app_path_buf(folder)).await.expect("it goes");
                }
            }
            rig.journaled.events.settled.lock_ignore_poison().clear();

            let outcome = rig.journaled.engine.retry_failed_operation(&id).await;

            let again = match outcome {
                Ok(crate::types::RetryOutcome::Started { operation_id }) => OperationId::from_wire(operation_id),
                other => panic!("{cell}: {other:?}"),
            };
            wait_until_async(Duration::from_secs(5), "the retry settles", || {
                !rig.journaled.events.settled.lock_ignore_poison().is_empty()
            })
            .await;
            let errors = rig.journaled.events.errors.lock_ignore_poison().clone();
            assert!(
                matches!(
                    &errors[..],
                    [WriteErrorEvent {
                        error: WriteOperationError::DestinationNotFound { .. },
                        ..
                    }]
                ),
                "❗ {cell}: {errors:?}"
            );
            assert!(!stands(&rig.dst, gone).await, "❗ {cell}: nothing is made up");
            assert!(stands(&rig.src, A).await && stands(&rig.src, B).await, "❗ {cell}");
            let row = rig.journaled.row_of(&again).expect("its row stays");
            assert_eq!(row.status, LifecycleStatus::Failed, "{cell}");
            assert!(row.can_retry, "❗ {cell}");

            for folder in ["/to", "/to/photos", "/to/photos/deep"] {
                let _ = rig.dst.create_directory(&app_path_buf(folder)).await;
            }
            rig.journaled.events.errors.lock_ignore_poison().clear();
            rig.journaled.retry(&again).await;
            for path in BOTH {
                assert!(stands(&rig.dst, &into_to(path)).await, "❗ {cell}: {path}");
            }
        }
    }
}

/// ❗ The list shows 500, and a Retry takes them all, each to its folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_takes_the_ones_past_the_lists_cap() {
    let files: Vec<String> = (0..520).map(|n| format!("/photos/{}/{n}.txt", n % 4)).collect();
    let names: Vec<&str> = files.iter().map(String::as_str).collect();
    let rig = Volumes::new(&names, FaultyOp::OpenReadStream, ["/none", "/none"]).await;
    reads(&rig, false);
    let id = rig.transfer(false, "dst", &["/photos"]).await;
    let list = rig.journaled.partly_done(&id).not_transferred.expect("a list");
    assert_eq!((list.files, list.items.len()), (520, 500));
    reads(&rig, true);

    let (_, complete) = rig.journaled.retry(&id).await;

    assert!(complete.not_transferred.is_none(), "{complete:?}");
    assert_eq!(complete.files_processed, 520);
    for path in &files {
        assert!(stands(&rig.dst, &into_to(path)).await, "❗ {path}");
    }
}

// ---- On the disk ----

/// How a local transfer runs: a move within one disk renames, between two it stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Local {
    Copy,
    #[cfg(unix)]
    Renames,
    Stages,
}

struct OnDisk {
    journaled: Journaled,
    drive: Arc<Drive>,
    dir: TestDir,
    local: Local,
}

impl OnDisk {
    fn new(local: Local, files: &[&str], bad: &[&str]) -> Self {
        let dir = TestDir::new("carry-on-folders");
        for path in files {
            write(&dir.join("from").join(path.trim_start_matches('/')));
        }
        std::fs::create_dir(dir.join("to")).expect("mkdir");
        let spots = bad
            .iter()
            .map(|path| dir.join("from").join(path.trim_start_matches('/')));
        let drive = Arc::new(Drive(Mutex::new(spots.collect::<HashSet<_>>())));
        let journaled = Journaled::with(|engine| {
            let engine = engine.own_writes(drive.clone()).carrying_on_past_failures();
            match local {
                Local::Stages => engine.items_on_another_disk(|_| true),
                _ => engine,
            }
        });
        Self {
            journaled,
            drive,
            dir,
            local,
        }
    }

    async fn run(&self, sink: Arc<dyn OperationEventSink>) -> OperationId {
        let picked = vec![app_path_of(&self.dir.join("from/photos"))];
        let route = Route::on_the_disk(self.local != Local::Copy);
        let into = app_path_of(&self.dir.join("to"));
        let id = (self.journaled)
            .transfer(route, picked, &into, ConflictResolution::Skip, sink)
            .await;
        self.drive.0.lock_ignore_poison().clear();
        id
    }

    fn landed(&self, path: &str) -> bool {
        self.dir.join("to").join(path.trim_start_matches('/')).exists()
    }

    fn at_source(&self, path: &str) -> bool {
        self.dir.join("from").join(path.trim_start_matches('/')).exists()
    }

    fn assert_no_staging_folder(&self) {
        let left = std::fs::read_dir(self.dir.join("to")).expect("lists");
        let left: Vec<_> = left.map(|entry| entry.expect("an entry").file_name()).collect();
        assert_eq!(left, ["photos"], "{:?}", self.local);
    }
}

fn write(path: &Path) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    std::fs::write(path, "photo").expect("write");
}

/// ❗ Also into a folder the first run had no file for, so never made: the Retry makes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_disk_each_item_goes_to_its_own_folder_made_if_it_has_to_be() {
    let files = [A, B, "/photos/deep/er/c.txt", "/photos/z.txt"];
    let bad = [A, "/photos/deep/er/c.txt"];
    for (local, theirs_stands) in [
        (Local::Copy, false),
        (Local::Copy, true),
        (Local::Stages, false),
        (Local::Stages, true),
    ] {
        let rig = OnDisk::new(local, &files, &bad);
        if theirs_stands {
            std::fs::create_dir_all(rig.dir.join("to/photos/deep")).expect("mkdir");
        }
        let id = rig.run(rig.journaled.keeping_rows()).await;
        assert!(rig.journaled.partly_done(&id).can_retry, "{local:?}");

        let (again, complete) = rig.journaled.retry(&id).await;

        assert!(complete.not_transferred.is_none(), "{local:?}: {complete:?}");
        for path in bad {
            assert!(rig.landed(path), "❗ {local:?}: {path}");
            assert_eq!(rig.at_source(path), local == Local::Copy, "❗ {local:?}: {path}");
        }
        rig.assert_no_staging_folder();

        rig.journaled.undo(&again).await;
        for path in bad {
            assert!(!rig.landed(path) && rig.at_source(path), "❗ undo, {local:?}: {path}");
        }
        assert!(rig.landed(B), "❗ {local:?}: the first run's");
    }
}

/// ❗ On a disk that takes two letter cases for one name, the folder keeps the case it has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_there_in_another_letter_case_is_the_one_they_go_into() {
    for local in [Local::Copy, Local::Stages] {
        let rig = OnDisk::new(local, &FILES, &BOTH);
        std::fs::create_dir_all(rig.dir.join("to/PHOTOS/Deep")).expect("mkdir");
        if !rig.dir.join("to/photos").exists() {
            // Two folders here, and nothing to say about one.
            return;
        }
        let id = rig.run(rig.journaled.keeping_rows()).await;
        assert!(rig.journaled.partly_done(&id).can_retry, "{local:?}");

        let (_, complete) = rig.journaled.retry(&id).await;

        assert!(complete.not_transferred.is_none(), "{local:?}: {complete:?}");
        for path in FILES {
            assert!(rig.landed(path), "❗ {local:?}: {path}");
        }
        let names = std::fs::read_dir(rig.dir.join("to")).expect("lists");
        let names: Vec<_> = names.map(|entry| entry.expect("an entry").file_name()).collect();
        assert_eq!(names, ["PHOTOS"], "❗ {local:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_disk_an_item_whose_folder_changed_is_listed() {
    for local in [Local::Copy, Local::Stages] {
        for since in [Since::Gone, Since::AFile, Since::ALink] {
            let cell = format!("{local:?}, {since:?}");
            let rig = OnDisk::new(local, &FILES, &BOTH);
            let id = rig.run(rig.journaled.keeping_rows()).await;
            let deep = rig.dir.join("to/photos/deep");
            std::fs::remove_dir_all(&deep).expect("it goes");
            std::fs::create_dir(rig.dir.join("elsewhere")).expect("mkdir");
            match since {
                Since::Gone => {}
                Since::AFile => std::fs::write(&deep, "mine").expect("write"),
                #[cfg(unix)]
                Since::ALink => std::os::unix::fs::symlink(rig.dir.join("elsewhere"), &deep).expect("a link"),
                #[cfg(not(unix))]
                Since::ALink => continue,
            }

            let (second, complete) = rig.journaled.retry(&id).await;

            let list = listed(&complete);
            assert_eq!((list.files, list.items.len()), (1, 1), "❗ {cell}: {list:?}");
            assert!(says(&list.items[0].reason, since), "{cell}: {list:?}");
            assert!(rig.landed(A) && rig.at_source(B), "❗ {cell}");
            assert!(!rig.dir.join("elsewhere/b.txt").exists(), "❗ {cell}: behind the link");
            assert!(rig.journaled.partly_done(&second).can_retry, "{cell}");
            rig.assert_no_staging_folder();
        }
    }
}

/// A move within one disk, where a folder the person may not change keeps what's in it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_one_disk_each_item_is_renamed_into_its_own_folder() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = OnDisk::new(Local::Renames, &FILES, &[]);
    for mine in ["to/photos/mine.txt", "to/photos/deep/mine.txt"] {
        write(&rig.dir.join(mine));
    }
    let set_mode = |mode: u32| {
        for folder in ["from/photos", "from/photos/deep"] {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(rig.dir.join(folder), mode).expect("chmod");
        }
    };
    set_mode(0o555);
    let id = rig.run(rig.journaled.keeping_rows()).await;
    set_mode(0o755);
    let row = rig.journaled.row_of(&id).expect("its row stays");
    assert_eq!(row.not_transferred.as_ref().map(|list| list.files), Some(4), "{row:?}");
    assert!(row.can_retry);

    let (_, complete) = rig.journaled.retry(&id).await;

    assert!(complete.not_transferred.is_none(), "{complete:?}");
    for path in FILES {
        assert!(rig.landed(path) && !rig.at_source(path), "❗ {path}");
    }
    assert!(rig.landed("/photos/mine.txt") && rig.landed("/photos/deep/mine.txt"));
}

/// Keeps rows, and once told to, cancels the operation when its first file is through.
struct Cancels {
    rows: KeepsRows,
    armed: AtomicBool,
    rollback: bool,
}

impl SinkDecorator for Cancels {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.rows
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        let is_due = event.phase == WriteOperationPhase::Copying && event.files_done >= 1;
        if is_due && self.armed.swap(false, Ordering::SeqCst) {
            let id = OperationId::from_wire(event.operation_id.clone());
            self.rows.1.cancel_write_operation(&id, self.rollback);
        }
        self.inner().emit_progress(event);
    }
}

impl Cancels {
    fn on(journaled: &Journaled, rollback: bool) -> Arc<Self> {
        Arc::new(Self {
            rows: KeepsRows(Arc::clone(&journaled.events), journaled.engine.clone()),
            armed: AtomicBool::new(false),
            rollback,
        })
    }

    async fn cancel_the_retry(&self, journaled: &Journaled, id: &OperationId) {
        self.armed.store(true, Ordering::SeqCst);
        journaled.events.settled.lock_ignore_poison().clear();
        let outcome = journaled.engine.retry_failed_operation(id).await;
        outcome.expect("it starts");
        wait_until_async(Duration::from_secs(5), "the retry settles", || {
            !journaled.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        assert_eq!(
            journaled.events.cancelled.lock_ignore_poison().len(),
            1,
            "it was cancelled"
        );
    }
}

/// ❗ Every file is somewhere, and what the first run landed isn't the Retry's to take back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_cancelled_in_the_middle_loses_nothing() {
    let files = [
        A,
        B,
        "/photos/deep/c.txt",
        "/photos/m.txt",
        "/photos/other/d.txt",
        "/photos/other/e.txt",
        "/photos/z.txt",
    ];
    let bad = [B, "/photos/other/d.txt"];
    for rollback in [false, true] {
        for local in [Local::Copy, Local::Stages] {
            let cell = format!("{local:?}, rollback: {rollback}");
            let rig = OnDisk::new(local, &files, &bad);
            let sink = Cancels::on(&rig.journaled, rollback);
            let id = rig.run(sink.clone()).await;
            assert!(rig.journaled.partly_done(&id).can_retry, "{cell}");

            sink.cancel_the_retry(&rig.journaled, &id).await;

            for path in files {
                assert!(rig.landed(path) || rig.at_source(path), "❗ {cell}: {path} is gone");
                if !bad.contains(&path) {
                    assert!(rig.landed(path), "❗ {cell}: the first run's {path}");
                } else if rollback {
                    assert!(rig.at_source(path) && !rig.landed(path), "❗ {cell}: {path}");
                }
            }
            assert!(!bad.iter().all(|path| rig.landed(path)), "{cell}: in the middle");
            rig.assert_no_staging_folder();
        }
        for is_move in [false, true] {
            let cell = format!("volumes, move: {is_move}, rollback: {rollback}");
            let rig = Volumes::new(&files, FaultyOp::OpenReadStream, BOTH).await;
            reads(&rig, false);
            let sink = Cancels::on(&rig.journaled, rollback);
            let route = Route {
                is_move,
                from: "src",
                to: "dst",
            };
            let (picked, into) = (vec![app_path_buf("/photos")], app_path_buf("/to"));
            let skip = ConflictResolution::Skip;
            let id = rig.journaled.transfer(route, picked, &into, skip, sink.clone()).await;
            reads(&rig, true);

            sink.cancel_the_retry(&rig.journaled, &id).await;

            let mut landed = 0;
            for path in files {
                let (there, here) = (stands(&rig.dst, &into_to(path)).await, stands(&rig.src, path).await);
                assert!(there || here, "❗ {cell}: {path} is gone");
                // A move between volumes has nothing to roll back: what it moved stays moved.
                assert!(!rollback || is_move || (here && !there), "❗ {cell}: {path}");
                landed += usize::from(there);
            }
            assert!(landed < files.len(), "{cell}: in the middle");
            assert!(
                stands(&rig.dst, "/to/photos/deep").await,
                "❗ {cell}: the first run's folder"
            );
        }
    }
}
