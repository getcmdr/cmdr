//! What the history keeps of a job that left files behind (`journal.rs::with_what_stayed`), over every
//! kind of transfer that carries on: its status, its counts, and its list. And what an undo says of an
//! item nobody can tell about.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::{TestDir, test_volume_id};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::query::OperationDetail;
use cmdr_operation_log::types::{ExecutionStatus, LoggedNotTransferred, NotTransferredReason, OperationId};

use crate::host::OwnWrites;
use crate::testing::{app_path_buf, app_path_bufs, app_path_of};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::ConflictResolution;
use crate::undo_test_support::{Clicks, Journaled, Route, landed};

const NAMES: [&str; 3] = ["a.txt", "b.txt", "c.txt"];

fn carrying_on() -> Journaled {
    Journaled::with(|engine| engine.barrier_interval(Duration::ZERO).carrying_on_past_failures())
}

fn denied(path: &str) -> VolumeError {
    VolumeError::PermissionDenied {
        path: path.to_owned(),
        raw_os_error: None,
    }
}

/// `/a.txt`, `/b.txt`, and `/c.txt` on `src`, and an empty `/to` on both volumes. Every act on `b.txt`
/// that `op` is about is refused.
async fn volumes(journaled: &Journaled, op: FaultyOp, at: &str) {
    for id in ["src", "dst"] {
        let volume = Arc::new(InMemoryVolume::new(id).with_space_info(10_000_000, 10_000_000));
        volume.create_directory(&app_path_buf("/to")).await.expect("a folder");
        if id == "src" {
            for name in NAMES {
                let path = app_path_buf(&format!("/{name}"));
                volume.create_file(&path, name.as_bytes()).await.expect("a file");
            }
        }
        let volume = FaultyVolume::wrapping(volume)
            .with_max_concurrent_ops(1)
            .failing_call_at(op, at, 1, denied(at))
            .for_good()
            .arc();
        let volumes = journaled.engine.volumes();
        volumes.register(&test_volume_id(id), volume as Arc<dyn Volume>);
    }
}

fn list_of(detail: &OperationDetail) -> &LoggedNotTransferred {
    detail.not_transferred.as_ref().expect("❗ the history has the list")
}

/// ❗ Two of three, and the history never says that such a job is done.
fn assert_partly_done(detail: &OperationDetail, cell: &str) {
    let row = &detail.operation;
    assert_eq!(row.execution_status, ExecutionStatus::PartlyDone, "{cell}");
    assert_eq!((row.items_done, row.item_count), (2, 3), "{cell}");
    let list = list_of(detail);
    assert_eq!((list.files, list.items.len()), (1, 1), "{cell}: {list:?}");
    assert!(list.items[0].path.ends_with("b.txt"), "{cell}: {list:?}");
    assert_eq!(list.items[0].reason, NotTransferredReason::PermissionDenied, "{cell}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transfer_between_or_inside_volumes_that_left_a_file_is_partly_done() {
    for (is_move, to, op, at) in [
        (false, "dst", FaultyOp::OpenReadStream, "/b.txt"),
        (true, "dst", FaultyOp::OpenReadStream, "/b.txt"),
        (true, "src", FaultyOp::Rename, "/to/b.txt"),
    ] {
        let cell = format!("move: {is_move}, to {to}");
        let journaled = carrying_on();
        volumes(&journaled, op, at).await;
        let route = Route {
            is_move,
            from: "src",
            to,
        };
        let events = journaled.events.clone();
        let picked = app_path_bufs(["/a.txt", "/b.txt", "/c.txt"]);
        let id = journaled
            .transfer(route, picked, &app_path_buf("/to"), ConflictResolution::Skip, events)
            .await;
        assert_partly_done(&journaled.detail(&id), &cell);

        let report = journaled.undo(&id).await;
        assert_eq!(report.restored, 2, "❗ {cell}: exactly what landed: {report:?}");
        assert!(report.operations[0].not_sure.is_empty(), "{cell}");
        assert_partly_done(&journaled.detail(&id), "undone, it still says what it was");
    }
}

/// Stopped, it stays canceled, and the history has what had failed by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canceled_transfer_stays_canceled_and_keeps_its_list() {
    let journaled = carrying_on();
    volumes(&journaled, FaultyOp::OpenReadStream, "/b.txt").await;
    let cancels = Clicks::on(&journaled).then_cancel(landed(2), false);
    let route = Route {
        is_move: false,
        from: "src",
        to: "dst",
    };
    let picked = app_path_bufs(["/b.txt", "/a.txt", "/c.txt"]);
    let id = journaled
        .transfer(
            route,
            picked,
            &app_path_buf("/to"),
            ConflictResolution::Skip,
            Arc::new(cancels),
        )
        .await;
    let detail = journaled.detail(&id);
    assert_eq!(detail.operation.execution_status, ExecutionStatus::Canceled);
    assert_eq!(list_of(&detail).files, 1);
}

/// A disk that takes the file `b.txt` away as `a.txt` is written, or loses the answer to the rename that
/// names it.
struct TroubleWithB {
    from: std::path::PathBuf,
    loses_the_answer: bool,
}

impl OwnWrites for TroubleWithB {
    fn announce(&self, _path: &Path) {
        if !self.loses_the_answer {
            let _ = std::fs::remove_file(self.from.join("b.txt"));
        }
    }

    fn loses_the_answer(&self, to: &Path) -> Option<bool> {
        (self.loses_the_answer && to.ends_with("to/b.txt")).then_some(true)
    }
}

struct OnDisk {
    journaled: Journaled,
    dir: TestDir,
    id: OperationId,
}

async fn on_the_disk(is_move: bool, staged: bool, loses_the_answer: bool) -> OnDisk {
    let dir = TestDir::new("carry-on-history");
    let (from, to) = (dir.join("from"), dir.join("to"));
    for folder in [&from, &to] {
        std::fs::create_dir(folder).expect("mkdir");
    }
    for name in NAMES {
        std::fs::write(from.join(name), name).expect("write");
    }
    let trouble = Arc::new(TroubleWithB {
        from: from.clone(),
        loses_the_answer,
    });
    let journaled = Journaled::with(|engine| {
        let engine = engine.own_writes(trouble).carrying_on_past_failures();
        match staged {
            true => engine.items_on_another_disk(|_| true),
            false => engine,
        }
    });
    let sources = NAMES.map(|name| app_path_of(&from.join(name))).to_vec();
    let (route, skip) = (Route::on_the_disk(is_move), ConflictResolution::Skip);
    let events = journaled.events.clone();
    let id = journaled
        .transfer(route, sources, &app_path_of(&to), skip, events)
        .await;
    OnDisk { journaled, dir, id }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_transfer_that_left_a_file_is_partly_done() {
    for (is_move, staged) in [(false, false), (true, true)] {
        let cell = format!("move: {is_move}, staged: {staged}");
        let ran = on_the_disk(is_move, staged, false).await;
        let detail = ran.journaled.detail(&ran.id);
        let row = &detail.operation;
        assert_eq!(row.execution_status, ExecutionStatus::PartlyDone, "{cell}");
        assert_eq!((row.items_done, row.item_count), (2, 3), "{cell}");
        assert_eq!(
            list_of(&detail).items[0].reason,
            NotTransferredReason::SourceGone,
            "{cell}"
        );
    }
}

/// ❗ It's in no row, so the undo never touches it: whoever undoes the job has to hear that it may still
/// be there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_names_the_item_nobody_can_tell_about() {
    let ran = on_the_disk(false, false, true).await;
    let detail = ran.journaled.detail(&ran.id);
    assert_eq!(detail.operation.execution_status, ExecutionStatus::Failed);
    let list = list_of(&detail);
    assert_eq!((list.files, list.not_sure.len()), (0, 1), "{list:?}");

    let report = ran.journaled.undo(&ran.id).await;
    let not_sure = &report.operations[0].not_sure;
    assert_eq!(not_sure, &list.not_sure, "{report:?}");
    assert_eq!(not_sure[0].place, app_path_of(&ran.dir.join("to/b.txt")).wire());
    assert!(!ran.dir.join("to/a.txt").exists(), "what landed is taken back");
    assert!(ran.dir.join("to/b.txt").exists(), "❗ and this one is left alone");
}
