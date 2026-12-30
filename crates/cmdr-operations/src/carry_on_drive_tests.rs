//! Files the source's drive can't read (`carry_on.rs`): one bad spot is one item of the list, and a drive
//! that's dying stops the job. Through the engine's own starts, on the disk and between volumes.
//!
//! ❗ Every cell about a move names what must STILL be at the source: the original of a file nobody could
//! read is the person's only copy, and so is every file the job never got to.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::testing::{TestDir, test_volume_id};
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume, VolumeError};

use crate::host::{BAD_SPOT, OwnWrites};
use crate::testing::{app_path_buf, app_path_bufs, app_path_of};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::{ConflictResolution, NotTransferred, WriteOperationError};
use crate::undo_test_support::{Journaled, Route};

pub(crate) const FILES: [&str; 7] = [
    "photos/a.txt",
    "photos/deep/b.txt",
    "photos/deep/c.txt",
    "photos/deep/d.txt",
    "photos/e.txt",
    "photos/f.txt",
    "zeta/last.txt",
];
const PICKED: [&str; 2] = ["photos", "zeta"];

/// A drive with spots it can't read: by file, the first such byte and what the OS answers.
struct Drive(HashMap<PathBuf, (u64, i32)>);

impl OwnWrites for Drive {
    fn announce(&self, _path: &Path) {}

    fn bad_spot(&self, source: &Path) -> Option<(u64, i32)> {
        self.0.get(source).copied()
    }
}

pub(crate) struct OnDisk {
    pub(crate) journaled: Journaled,
    pub(crate) dir: TestDir,
}

impl OnDisk {
    /// `staged`: every item counts as another disk's, so a move copies first.
    pub(crate) fn new(carries_on: bool, staged: bool, unreadable: &[&str]) -> Self {
        Self::answering(carries_on, staged, unreadable, (0, BAD_SPOT))
    }

    fn answering(carries_on: bool, staged: bool, unreadable: &[&str], spot: (u64, i32)) -> Self {
        let dir = TestDir::new("carry-on-drive");
        for path in FILES {
            write(&dir.join("from").join(path), path.as_bytes());
        }
        std::fs::create_dir(dir.join("to")).expect("mkdir");
        let spots = unreadable.iter().map(|path| (dir.join("from").join(path), spot));
        let drive = Arc::new(Drive(spots.collect()));
        let journaled = Journaled::with(|engine| {
            let engine = engine.own_writes(drive);
            let engine = if carries_on {
                engine.carrying_on_past_failures()
            } else {
                engine
            };
            if staged {
                engine.items_on_another_disk(|_| true)
            } else {
                engine
            }
        });
        Self { journaled, dir }
    }

    pub(crate) async fn run(&self, is_move: bool) {
        let sources = PICKED.map(|name| app_path_of(&self.dir.join("from").join(name)));
        let (into, events) = (app_path_of(&self.dir.join("to")), self.journaled.events.clone());
        let route = Route::on_the_disk(is_move);
        let skip = ConflictResolution::Skip;
        self.journaled
            .transfer(route, sources.to_vec(), &into, skip, events)
            .await;
    }

    pub(crate) fn at_source(&self, path: &str) -> bool {
        holds(&self.dir.join("from").join(path), path.as_bytes())
    }

    pub(crate) fn at_dest(&self, path: &str) -> bool {
        holds(&self.dir.join("to").join(path), path.as_bytes())
    }
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    std::fs::write(path, bytes).expect("write");
}

fn holds(path: &Path, bytes: &[u8]) -> bool {
    std::fs::read(path).is_ok_and(|held| held == bytes)
}

pub(crate) fn finished(journaled: &Journaled) -> NotTransferred {
    let complete = journaled.events.complete.lock_ignore_poison();
    let failed = journaled.events.errors.lock_ignore_poison();
    let complete = complete
        .first()
        .unwrap_or_else(|| panic!("it goes through: {failed:?}"));
    complete
        .not_transferred
        .clone()
        .expect("❗ and lists what it couldn't read")
}

pub(crate) fn stopped(journaled: &Journaled) -> (WriteOperationError, Option<NotTransferred>) {
    let complete = journaled.events.complete.lock_ignore_poison();
    assert!(complete.is_empty(), "❗ it must not finish: {complete:?}");
    let failed = journaled.events.errors.lock_ignore_poison();
    let failed = failed.first().expect("it stops");
    (failed.error.clone(), failed.not_transferred.clone())
}

fn is_damaged(error: &WriteOperationError) -> bool {
    matches!(error, WriteOperationError::SourceDamaged { .. })
}

// ---- On the disk ----

/// ❗ The file stays with every folder above it, and everything else goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_with_a_bad_spot_is_listed_and_the_rest_goes_on() {
    let bad = "photos/deep/c.txt";
    for (is_move, staged) in [(false, false), (true, true)] {
        let rig = OnDisk::new(true, staged, &[bad]);
        rig.run(is_move).await;
        let list = finished(&rig.journaled);
        assert_eq!((list.files, list.items.len()), (1, 1), "{list:?}");
        assert!(list.items[0].path.ends_with("from/photos/deep/c.txt"), "{list:?}");
        assert!(is_damaged(&list.items[0].reason), "{list:?}");
        assert!(!list.items[0].original_stands);
        for path in FILES {
            assert_eq!(rig.at_dest(path), path != bad, "move: {is_move}, {path}");
            assert_eq!(
                rig.at_source(path),
                path == bad || !is_move,
                "❗ move: {is_move}, {path}"
            );
        }
        assert_eq!(rig.dir.join("from/zeta").exists(), !is_move);
    }
}

/// Bytes that were read fine come before the spot, so the copy fails partway, past its first chunk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_spot_deep_in_a_big_file_leaves_nothing_of_it_behind() {
    let spot = 4 * 1024 * 1024 + 500_000;
    let rig = OnDisk::answering(true, false, &["photos/big.bin"], (spot, BAD_SPOT));
    let big = vec![7u8; 5 * 1024 * 1024];
    write(&rig.dir.join("from/photos/big.bin"), &big);
    rig.run(false).await;
    let list = finished(&rig.journaled);
    assert!(is_damaged(&list.items[0].reason), "{list:?}");
    assert!(!rig.dir.join("to/photos/big.bin").exists());
    let landed = std::fs::read_dir(rig.dir.join("to/photos")).expect("lists").count();
    assert_eq!(landed, 4, "❗ no partial under any name");
    assert!(holds(&rig.dir.join("from/photos/big.bin"), &big));
}

/// ❗ A name the app spells another way than the disk does (here a character that stands for a raw byte in
/// app paths) is still that file's: the failure carries the app's spelling, the copy holds the disk's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_spot_in_a_file_whose_name_the_app_spells_its_own_way_is_listed_too() {
    let odd = "photos/odd\u{10FE80}.txt";
    for (is_move, staged) in [(false, false), (true, true)] {
        let rig = OnDisk::new(true, staged, &[odd]);
        let source = rig.dir.join("from").join(odd);
        write(&source, odd.as_bytes());
        assert_ne!(crate::wire_paths::engine_text(&source), source.to_string_lossy());
        rig.run(is_move).await;
        let list = finished(&rig.journaled);
        assert_eq!((list.files, list.items.len()), (1, 1), "{list:?}");
        assert!(is_damaged(&list.items[0].reason), "{list:?}");
        assert!(rig.at_source(odd) && !rig.at_dest(odd), "❗ move: {is_move}");
        assert!(FILES.iter().all(|path| rig.at_dest(path)), "move: {is_move}");
    }
}

/// ❗ The third file in a row that can't be read is a drive that's dying: the job stops there, and a move
/// deletes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_that_reads_nothing_any_more_stops_the_job() {
    for (is_move, staged) in [(false, false), (true, true)] {
        let rig = OnDisk::new(true, staged, &FILES);
        rig.run(is_move).await;
        let (error, list) = stopped(&rig.journaled);
        assert!(is_damaged(&error), "{error:?}");
        let list = list.expect("the ones before it");
        assert_eq!(list.files, 2, "❗ not one bad spot after another: {list:?}");
        let tally = rig.journaled.events.errors.lock_ignore_poison()[0]
            .progress_at_stop
            .clone();
        let tally = tally.and_then(|at_stop| at_stop.tally).expect("what became of each");
        assert_eq!((tally.total, tally.not_transferred), (FILES.len(), 2), "{tally:?}");
        let landed = tally.done + tally.in_both_places;
        assert_eq!(
            landed + tally.not_transferred + tally.not_reached,
            tally.total,
            "{tally:?}"
        );
        for path in FILES {
            assert!(rig.at_source(path), "❗ {path} is gone from the source");
        }
    }
}

/// Two bad spots, a file that reads, and two more: every one of them is a file's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_spots_with_a_file_that_reads_in_between_are_each_a_files_own() {
    // In the order the job takes them: folders first, each in name order.
    let bad = ["photos/deep/b.txt", "photos/deep/c.txt", "photos/a.txt", "photos/e.txt"];
    let rig = OnDisk::new(true, true, &bad);
    rig.run(true).await;
    assert_eq!(finished(&rig.journaled).files, 4);
    for path in FILES {
        assert_eq!(rig.at_source(path), bad.contains(&path), "❗ {path}");
        assert_eq!(rig.at_dest(path), !bad.contains(&path), "{path}");
    }
}

/// ❗ Any other answer isn't the file's own: a drive that left, for one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_that_fails_in_any_other_way_stops_the_job() {
    // `ENXIO` and `ERROR_DEVICE_NOT_CONNECTED`, then a code nobody knows.
    let gone = OsErrorClass::DeviceNotConfigured.host_code().expect("a code");
    for code in [gone, 99_999] {
        let rig = OnDisk::answering(true, true, &["photos/deep/b.txt"], (0, code));
        rig.run(true).await;
        let (error, list) = stopped(&rig.journaled);
        assert!(!is_damaged(&error) && list.is_none(), "{error:?}, {list:?}");
        assert!(FILES.iter().all(|path| rig.at_source(path)), "❗ an original is gone");
    }
}

/// ❗ What the app does today, which a new error type must not change: the job stops at the first of them
/// with the failure it always had, and has no list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_switch_a_bad_spot_stops_the_job_as_it_always_did() {
    for (is_move, staged) in [(false, false), (true, true)] {
        let rig = OnDisk::new(false, staged, &["photos/deep/b.txt"]);
        rig.run(is_move).await;
        let (error, list) = stopped(&rig.journaled);
        assert!(
            matches!(
                error,
                WriteOperationError::IoError { .. } | WriteOperationError::ReadError { .. }
            ),
            "{error:?}"
        );
        assert!(list.is_none());
        assert!(FILES.iter().all(|path| rig.at_source(path)) && !rig.at_dest("zeta/last.txt"));
    }
}

// ---- Between volumes ----

pub(crate) type Faulty = FaultyVolume<InMemoryVolume>;

pub(crate) struct Between {
    pub(crate) journaled: Journaled,
    pub(crate) source: Arc<Faulty>,
    pub(crate) dest: Arc<InMemoryVolume>,
}

fn unread() -> VolumeError {
    VolumeError::io_of_class("the drive couldn't read it", OsErrorClass::Io)
}

impl Between {
    pub(crate) async fn new(
        carries_on: bool,
        kind: BackendKind,
        ops: usize,
        faults: impl FnOnce(Faulty) -> Faulty,
    ) -> Self {
        let journaled = Journaled::with(|engine| {
            let engine = engine.barrier_interval(Duration::ZERO);
            if carries_on {
                engine.carrying_on_past_failures()
            } else {
                engine
            }
        });
        let volume = |name: &str| InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000);
        let from = Arc::new(volume("From").with_backend_kind(kind));
        for path in FILES {
            let path = app_path_buf(&format!("/{path}"));
            let folder = cmdr_fs::app_path::PathArithmetic::parent(&*path).expect("a folder");
            from.create_directory_all(folder).await.expect("a folder");
            from.create_file(&path, path.wire().as_bytes()).await.expect("a file");
        }
        let source = faults(FaultyVolume::wrapping(from).with_max_concurrent_ops(ops)).arc();
        let dest = Arc::new(volume("To"));
        let volumes = journaled.engine.volumes();
        volumes.register(&test_volume_id("src"), source.clone() as Arc<dyn Volume>);
        volumes.register(&test_volume_id("dst"), dest.clone() as Arc<dyn Volume>);
        Self {
            journaled,
            source,
            dest,
        }
    }

    pub(crate) async fn run(&self, is_move: bool) {
        let route = Route {
            is_move,
            from: "src",
            to: "dst",
        };
        let picked = app_path_bufs(["/photos", "/zeta"]);
        let (into, events) = (app_path_buf("/"), self.journaled.events.clone());
        let skip = ConflictResolution::Skip;
        self.journaled.transfer(route, picked, &into, skip, events).await;
    }

    pub(crate) async fn at_source(&self, path: &str) -> bool {
        has(self.source.inner(), path).await
    }

    pub(crate) async fn at_dest(&self, path: &str) -> bool {
        has(&self.dest, path).await
    }

    pub(crate) async fn all_at_source(&self) -> bool {
        for path in FILES {
            if !self.at_source(path).await {
                return false;
            }
        }
        true
    }
}

async fn has(volume: &InMemoryVolume, path: &str) -> bool {
    let path = app_path_buf(&format!("/{path}"));
    let Ok(mut stream) = volume.open_read_stream(&path).await else {
        return false;
    };
    let mut bytes = Vec::new();
    while let Some(Ok(chunk)) = stream.next_chunk().await {
        bytes.extend(chunk);
    }
    bytes == path.wire().as_bytes()
}

/// ❗ The same between volumes: a file that won't open, and one that breaks off as it's read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_spot_between_volumes_is_listed_and_the_rest_goes_on() {
    let bad = "photos/deep/c.txt";
    for (is_move, ops) in [(false, 1), (false, 4), (true, 1), (true, 4)] {
        for op in [FaultyOp::OpenReadStream, FaultyOp::ReadStream] {
            let faults = |source: Faulty| source.failing_call_at(op, format!("/{bad}"), 1, unread()).for_good();
            let rig = Between::new(true, BackendKind::Local, ops, faults).await;
            rig.run(is_move).await;
            assert!(rig.source.fault_fired(op));
            let list = finished(&rig.journaled);
            assert_eq!(
                (list.files, &*list.items[0].path),
                (1, "/photos/deep/c.txt"),
                "{list:?}"
            );
            assert!(is_damaged(&list.items[0].reason), "{list:?}");
            for path in FILES {
                assert_eq!(rig.at_dest(path).await, path != bad, "{op:?} {path}");
                assert_eq!(rig.at_source(path).await, path == bad || !is_move, "❗ {op:?} {path}");
            }
        }
    }
}

/// ❗ And a dying drive there: from its first failure on it reads nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dying_drive_between_volumes_stops_the_job() {
    for (is_move, ops) in [(false, 1), (false, 4), (true, 1), (true, 4)] {
        let faults = |source: Faulty| source.failing_call(FaultyOp::ReadStream, 1, unread()).for_good();
        let rig = Between::new(true, BackendKind::Local, ops, faults).await;
        rig.run(is_move).await;
        let (error, list) = stopped(&rig.journaled);
        assert!(
            is_damaged(&error) || matches!(error, WriteOperationError::IoError { .. }),
            "{error:?}"
        );
        assert_eq!(list.expect("the ones before it").files, 2);
        assert!(rig.all_at_source().await, "❗ an original is gone");
    }
}

/// ❗ A server and a phone pass on an I/O failure for reasons of their own, so theirs stops the job.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_servers_io_failure_stops_the_job() {
    for kind in [BackendKind::Nfs, BackendKind::Smb, BackendKind::Adb] {
        let faults = |source: Faulty| {
            source
                .failing_call_at(FaultyOp::OpenReadStream, "/photos/deep/c.txt", 1, unread())
                .for_good()
        };
        let rig = Between::new(true, kind, 1, faults).await;
        rig.run(true).await;
        let (error, list) = stopped(&rig.journaled);
        assert!(
            matches!(error, WriteOperationError::IoError { .. }),
            "{kind:?}: {error:?}"
        );
        assert!(list.is_none(), "{kind:?}: {list:?}");
        assert!(rig.at_source("photos/deep/c.txt").await);
    }
}

/// ❗ A write the DESTINATION couldn't do, with the very same code, is no spot on the source.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_destinations_io_failure_stops_the_job() {
    let rig = Between::new(true, BackendKind::Local, 1, |source| source).await;
    let dest = FaultyVolume::wrapping(Arc::clone(&rig.dest)).failing_call(FaultyOp::WriteFromStream, 2, unread());
    let volumes = rig.journaled.engine.volumes();
    volumes.register(&test_volume_id("dst"), dest.for_good().arc() as Arc<dyn Volume>);
    rig.run(true).await;
    let (error, list) = stopped(&rig.journaled);
    assert!(!is_damaged(&error) && list.is_none(), "{error:?}, {list:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_switch_a_bad_spot_between_volumes_stops_the_job_as_it_always_did() {
    for is_move in [false, true] {
        let faults = |source: Faulty| {
            source
                .failing_call_at(FaultyOp::ReadStream, "/photos/deep/b.txt", 1, unread())
                .for_good()
        };
        let rig = Between::new(false, BackendKind::Local, 1, faults).await;
        rig.run(is_move).await;
        let (error, list) = stopped(&rig.journaled);
        assert!(matches!(error, WriteOperationError::IoError { .. }), "{error:?}");
        assert!(list.is_none() && rig.all_at_source().await);
        assert!(!rig.at_dest("zeta/last.txt").await);
    }
}
