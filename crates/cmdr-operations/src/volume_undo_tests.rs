//! An undo of a transfer between two volumes does what it says (#2453): the twins of
//! `local_undo_tests.rs`, over two in-memory volumes.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::rollback::RollbackRefusal;
use cmdr_operation_log::types::{NotRollbackableReason, OperationId};

use crate::host::OperationEventSink;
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
