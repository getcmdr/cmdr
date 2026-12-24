//! An undo on the local disk does what it says (#2453): real transfers through the engine's own
//! starts, journaled, then undone the way the app does it. What a random program of copies, moves,
//! and undos found (#881).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, symlink};
use cmdr_operation_log::types::{OperationId, RollbackState};

use crate::host::OperationEventSink;
use crate::testing::app_path_of;
use crate::types::ConflictResolution;
use crate::undo_test_support::{Clicks, Journaled, Overwrites, Route, landed};

/// A disk with `from/` and `to/`.
struct Rig {
    engine: Journaled,
    dir: TestDir,
}

impl Rig {
    fn new() -> Self {
        Self::over(Journaled::new())
    }

    fn over(engine: Journaled) -> Self {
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

    async fn run(&self, is_move: bool, name: &str) -> OperationId {
        self.transfer(is_move, name, ConflictResolution::Skip, self.engine.events.clone())
            .await
    }
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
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

#[tokio::test]
async fn undoing_a_folder_merge_cancelled_midway_brings_back_what_moved_or_says_it_cannot() {
    let rig = Rig::over(Journaled::stopping_at(|path| {
        path.parent().is_some_and(|folder| folder.ends_with("to/album"))
    }));
    for name in ["one", "two", "three"] {
        rig.write(&format!("from/album/{name}"), name);
    }
    std::fs::create_dir(rig.at("to/album")).unwrap();

    let id = rig.run(true, "album").await;

    assert_eq!(rig.engine.events.cancelled.lock_ignore_poison().len(), 1);
    let moved = std::fs::read_dir(rig.at("to/album")).unwrap().count();
    assert_eq!(moved, 1, "one file moved before the cancel");
    let report = rig.engine.undo(&id).await;
    let home = std::fs::read_dir(rig.at("to/album")).unwrap().count() == 0;
    assert!(
        home || report.operations[0].refusal.is_some() || report.skipped > 0,
        "{report:?}"
    );
}

/// A merge stopped before it moved anything has nothing an undo could get wrong.
#[tokio::test]
async fn a_folder_merge_cancelled_before_its_first_file_is_no_reason_against_an_undo() {
    let rig = Rig::over(Journaled::stopping_at(|path| path.ends_with("to/album")));
    rig.write("from/album/one", "one");
    std::fs::create_dir(rig.at("to/album")).unwrap();

    let id = rig.run(true, "album").await;

    assert_eq!(rig.engine.events.cancelled.lock_ignore_poison().len(), 1);
    assert!(rig.at("from/album/one").is_file(), "nothing moved");
    assert_eq!(rig.engine.row(&id).rollback_state, RollbackState::Rollbackable);
}

#[tokio::test]
async fn undoing_a_move_brings_a_link_home() {
    let rig = Rig::new();
    rig.write("from/a.txt", "a");
    symlink("a.txt", rig.at("from/link")).unwrap();
    let id = rig.run(true, "link").await;
    let report = rig.engine.undo(&id).await;
    assert!(
        is_link(&rig.at("from/link")),
        "the link stays where it was moved: {report:?}"
    );
}

/// ❗ The date and the node still tell the moved link from another one at its name.
#[tokio::test]
async fn undoing_a_move_leaves_a_link_that_replaced_the_moved_one() {
    let rig = Rig::new();
    symlink("mine", rig.at("from/link")).unwrap();
    let id = rig.run(true, "link").await;
    symlink("somebody's", rig.at("to/other")).unwrap();
    std::fs::rename(rig.at("to/other"), rig.at("to/link")).unwrap();

    let report = rig.engine.undo(&id).await;

    assert_eq!(report.skipped, 1, "{report:?}");
    assert!(is_link(&rig.at("to/link")) && !is_link(&rig.at("from/link")));
}

#[tokio::test]
async fn an_undo_of_a_move_already_rolled_back_leaves_a_later_move_alone() {
    let rig = Rig::new();
    rig.write("from/a.txt", "a");
    let clicks = Clicks::on(&rig.engine).then_cancel(landed(1), true);
    let first = rig
        .transfer(true, "a.txt", ConflictResolution::Skip, Arc::new(clicks))
        .await;
    assert_eq!(rig.engine.events.cancelled.lock_ignore_poison().len(), 1);
    assert!(rig.at("from/a.txt").exists(), "rolled back");
    rig.run(true, "a.txt").await;
    let report = rig.engine.undo(&first).await;
    assert!(
        rig.at("to/a.txt").exists(),
        "the undo took the second move back: {report:?}"
    );
}
