//! An undo on the local disk does what it says (#2453): real transfers through the engine's own
//! starts, journaled, then undone the way the app does it. What a random program of copies, moves,
//! and undos found (#881).

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::testing::TestDir;
use cmdr_operation_log::types::OperationId;

use crate::host::OperationEventSink;
use crate::testing::app_path_of;
use crate::types::ConflictResolution;
use crate::undo_test_support::{Journaled, Overwrites, Route};

/// A disk with `from/` and `to/`.
struct Rig {
    engine: Journaled,
    dir: TestDir,
}

impl Rig {
    fn new() -> Self {
        let engine = Journaled::new();
        let dir = TestDir::new("undo");
        for side in ["from", "to"] {
            std::fs::create_dir(dir.join(side)).expect("mkdir");
        }
        Self { engine, dir }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.join(path)
    }

    fn write(&self, path: &str, bytes: &str) {
        std::fs::create_dir_all(self.at(path).parent().expect("a parent")).expect("mkdir");
        std::fs::write(self.at(path), bytes).expect("write");
    }

    async fn transfer(
        &self,
        is_move: bool,
        name: &str,
        policy: ConflictResolution,
        sink: Arc<dyn OperationEventSink>,
    ) -> OperationId {
        let sources = vec![app_path_of(&self.at("from").join(name))];
        let into = app_path_of(&self.at("to"));
        self.engine
            .transfer(Route::on_the_disk(is_move), sources, &into, policy, sink)
            .await
    }
}

#[tokio::test]
async fn a_copy_that_put_a_folder_in_a_files_place_cannot_be_undone() {
    let rig = Rig::new();
    rig.write("from/a/one.txt", "new");
    rig.write("to/a", "the person's file");

    let id = rig
        .transfer(false, "a", ConflictResolution::Stop, Overwrites::on(&rig.engine))
        .await;

    assert!(rig.at("to/a/one.txt").is_file(), "the folder took the file's place");
    let report = rig.engine.undo(&id).await;
    assert!(
        report.operations[0].refusal.is_some(),
        "it says all went well, and the file is gone: {report:?}"
    );
}
