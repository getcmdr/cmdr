//! An undo of a transfer between two volumes does what it says (#2453): the twins of
//! `local_undo_tests.rs`, over two in-memory volumes.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::rollback::RollbackRefusal;
use cmdr_operation_log::types::{NotRollbackableReason, OperationId};

use crate::host::OperationEventSink;
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::ConflictResolution;
use crate::undo_test_support::{Journaled, Overwrites, Route};

fn at(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}

/// Two volumes, both empty.
struct Rig {
    engine: Journaled,
    from: Arc<InMemoryVolume>,
    to: Arc<InMemoryVolume>,
}

impl Rig {
    fn new() -> Self {
        let engine = Journaled::new();
        let volume = |id: &str| {
            let volume = Arc::new(InMemoryVolume::new(id).with_space_info(10_000_000, 10_000_000));
            engine
                .engine
                .volumes()
                .register(id, Arc::clone(&volume) as Arc<dyn Volume>);
            volume
        };
        let (from, to) = (volume("undo-from"), volume("undo-to"));
        Self { engine, from, to }
    }

    async fn transfer(
        &self,
        is_move: bool,
        source: &str,
        policy: ConflictResolution,
        sink: Arc<dyn OperationEventSink>,
    ) -> OperationId {
        let route = Route {
            is_move,
            from: "undo-from",
            to: "undo-to",
        };
        let sources: Vec<AppPathBuf> = vec![at(source).to_owned()];
        self.engine.transfer(route, sources, at("/"), policy, sink).await
    }

    async fn mkdir(&self, path: &str) {
        self.from.create_directory(at(path)).await.expect("mkdir");
    }
}

async fn exists(volume: &InMemoryVolume, path: &str) -> bool {
    volume.exists(at(path)).await
}

/// A folder in a file's place, at the top and inside a merge, copied and moved: the file is gone
/// once the transfer ends, so an undo has to say it can't.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_in_a_files_place_on_a_volume_cannot_be_undone() {
    for is_move in [false, true] {
        for (source, clash) in [("/a", "/a"), ("/top", "/top/a")] {
            let rig = Rig::new();
            if source != clash {
                rig.mkdir(source).await;
                rig.to.create_directory(at(source)).await.expect("mkdir");
            }
            rig.mkdir(clash).await;
            let one = format!("{clash}/one.txt");
            rig.from.create_file(at(&one), b"new").await.expect("seed");
            rig.to.create_file(at(clash), b"theirs").await.expect("seed");

            let sink = Overwrites::on(&rig.engine);
            let id = rig.transfer(is_move, source, ConflictResolution::Stop, sink).await;

            let what = format!("move: {is_move}, {clash}");
            assert!(exists(&rig.to, &one).await, "{what}: the folder took the file's place");
            let report = rig.engine.undo(&id).await;
            assert_eq!(
                report.operations[0].refusal,
                Some(RollbackRefusal::NotRollbackable(NotRollbackableReason::Overwrote)),
                "{what}: it says all went well, and the file is gone: {report:?}"
            );
        }
    }
}

/// Empty folders are in no file's path, so nothing but their own rows brings them home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_move_between_volumes_brings_empty_folders_home() {
    for (label, folders, files) in [
        ("by itself", &["/top"][..], &[][..]),
        ("beside a file", &["/top", "/top/empty"], &["/top/a.txt"]),
        ("in folders of its own", &["/top", "/top/in", "/top/in/empty"], &[]),
    ] {
        let rig = Rig::new();
        for folder in folders {
            rig.mkdir(folder).await;
        }
        for file in files {
            rig.from.create_file(at(file), b"mine").await.expect("seed");
        }
        let id = rig
            .transfer(true, "/top", ConflictResolution::Skip, rig.engine.events.clone())
            .await;
        for path in folders.iter().chain(files) {
            assert!(
                exists(&rig.to, path).await && !exists(&rig.from, path).await,
                "{label}: {path} moved"
            );
        }

        let report = rig.engine.undo(&id).await;

        assert_eq!(report.skipped, 0, "{label}: {report:?}");
        for path in folders.iter().chain(files) {
            assert!(exists(&rig.from, path).await, "{label}: {path} is home: {report:?}");
            assert!(
                !exists(&rig.to, path).await,
                "{label}: {path} is gone there: {report:?}"
            );
        }
    }
}

/// ❗ Somebody put a file into the moved empty folder: the folder stays, with the file in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_move_leaves_a_folder_that_holds_something_by_now() {
    let rig = Rig::new();
    rig.mkdir("/empty").await;
    let id = rig
        .transfer(true, "/empty", ConflictResolution::Skip, rig.engine.events.clone())
        .await;
    rig.to
        .create_file(at("/empty/new.txt"), b"theirs")
        .await
        .expect("theirs");

    let report = rig.engine.undo(&id).await;

    assert_eq!((report.restored, report.skipped), (0, 1), "{report:?}");
    assert!(exists(&rig.to, "/empty/new.txt").await);
    assert!(!exists(&rig.from, "/empty").await, "nothing was made at home");
}

/// Somebody made a folder at the old place since, with something in it: the empty one here has
/// nothing left to bring and goes. A file at the old place keeps the folder where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_folder_whose_home_is_taken_gives_way_to_a_folder_only() {
    for (label, folder_at_home) in [("a folder", true), ("a file", false)] {
        let rig = Rig::new();
        rig.mkdir("/empty").await;
        let id = rig
            .transfer(true, "/empty", ConflictResolution::Skip, rig.engine.events.clone())
            .await;
        if folder_at_home {
            rig.mkdir("/empty").await;
            rig.from
                .create_file(at("/empty/new.txt"), b"theirs")
                .await
                .expect("theirs");
        } else {
            rig.from.create_file(at("/empty"), b"theirs").await.expect("theirs");
        }

        let report = rig.engine.undo(&id).await;

        assert_eq!(report.skipped, u64::from(!folder_at_home), "{label}: {report:?}");
        assert_eq!(exists(&rig.to, "/empty").await, !folder_at_home, "{label}: {report:?}");
        let theirs = if folder_at_home { "/empty/new.txt" } else { "/empty" };
        assert!(
            exists(&rig.from, theirs).await,
            "{label}: what's at the old place stays"
        );
    }
}

/// A move that stopped while it removed its originals: the empty folder whose original went comes
/// home, and one still in both places is left alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_stopped_among_empty_folders_brings_home_the_ones_that_went() {
    let rig = Rig::new();
    for folder in ["/top", "/top/gone", "/top/kept"] {
        rig.mkdir(folder).await;
    }
    let refusing = FaultyVolume::wrapping(Arc::clone(&rig.from))
        .failing_call_at(
            FaultyOp::Delete,
            "/top/kept",
            1,
            VolumeError::PermissionDenied {
                path: "/top/kept".into(),
                raw_os_error: None,
            },
        )
        .arc();
    let volumes = rig.engine.engine.volumes();
    volumes.register("undo-from", Arc::clone(&refusing) as Arc<dyn Volume>);

    let id = rig
        .transfer(true, "/top", ConflictResolution::Skip, rig.engine.events.clone())
        .await;

    assert!(refusing.fault_fired(FaultyOp::Delete), "the original wouldn't go");
    assert!(!exists(&rig.from, "/top/gone").await && exists(&rig.from, "/top/kept").await);
    let report = rig.engine.undo(&id).await;
    assert_eq!((report.restored, report.skipped), (1, 0), "{report:?}");
    assert!(exists(&rig.from, "/top/gone").await && !exists(&rig.to, "/top/gone").await);
    assert!(exists(&rig.from, "/top/kept").await && exists(&rig.to, "/top/kept").await);
}
