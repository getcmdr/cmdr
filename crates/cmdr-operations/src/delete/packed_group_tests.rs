//! "Move into the archive" on a server takes a few originals side by side. One of them being slow,
//! busy, refused, or cut off costs none of the others: each goes on its own answer, right after it,
//! and the history says which ones went.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::store::{open_read_connection, read_operation, read_operation_items};
use cmdr_operation_log::types::{EntryType, ExecutionStatus, OperationId};
use tokio_util::sync::CancellationToken;

use super::packed_sweep_tests::{ActOn, Cell, REMOTE, WAIT, an_hour_ago, counts, posix, unix};
use crate::testing::{TestOperationLog, TestOperations};
use crate::transfer::outage_volume_test_support::{OutageVolume, RenameDrop};
use crate::types::WriteOperationError;

const FILES: [&str; 4] = ["a.txt", "b.txt", "c.txt", "d.txt"];
/// Turns the other files get while one waits: far more than any of these calls takes.
const TURNS: usize = 1_000;

/// What goes wrong while the four files of `/docs` go together.
enum Trouble {
    /// `d.txt`'s answer takes long, and someone saves `a.txt` right before it comes.
    SlowAnswer,
    /// It takes one delete at a time, and answers "in use" to a second one (a locking WebDAV
    /// server's `423`).
    OneDeleteAtATime,
    /// It won't delete `b.txt`, however often it's asked.
    Refuses,
    /// The person cancels while it's asked about the files.
    CancelledWhileAsked(Mutex<Option<Box<dyn FnOnce() + Send>>>),
}

struct TroubledServer {
    inner: Arc<InMemoryVolume>,
    trouble: Trouble,
    armed: AtomicBool,
    deleting: AtomicUsize,
    saved: AtomicBool,
}

impl TroubledServer {
    async fn on(cell: &Cell, trouble: Trouble) -> Arc<Self> {
        let server = Arc::new(Self {
            inner: docs().await,
            trouble,
            armed: AtomicBool::new(false),
            deleting: AtomicUsize::new(0),
            saved: AtomicBool::new(false),
        });
        cell.engine
            .volumes()
            .register(REMOTE, Arc::clone(&server) as Arc<dyn Volume>);
        server
    }

    /// From now on: the compress before it meets a healthy server.
    fn start_trouble(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn troubled(&self) -> bool {
        self.armed.load(Ordering::SeqCst)
    }

    async fn left(&self) -> Vec<&'static str> {
        left_on(&self.inner).await
    }
}

/// A server that takes four requests side by side, with [`FILES`] in `/docs`, saved an hour ago.
async fn docs() -> Arc<InMemoryVolume> {
    let inner = InMemoryVolume::new("Testnas")
        .with_lane_key("test-server-lane")
        .with_remote_window(FILES.len());
    inner.create_directory(app_path!("/docs")).await.expect("mkdir");
    for name in FILES {
        inner.create_file(&in_docs(name), b"old!").await.expect("seed");
        inner.set_modified_at(&*in_docs(name), Some(unix(an_hour_ago())));
    }
    Arc::new(inner)
}

async fn left_on(server: &InMemoryVolume) -> Vec<&'static str> {
    let mut left = Vec::new();
    for name in FILES {
        if server.exists(&in_docs(name)).await {
            left.push(name);
        }
    }
    left
}

fn in_docs(name: &str) -> AppPathBuf {
    posix(&format!("/docs/{name}"))
}

crate::forward_volume_methods!(impl Volume for TroubledServer, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let row = self.inner.get_metadata(path).await;
            match &self.trouble {
                Trouble::SlowAnswer if self.troubled() && *path == *in_docs("d.txt") => {
                    let saved = in_docs("a.txt");
                    for _ in 0..TURNS {
                        tokio::task::yield_now().await;
                    }
                    if self.inner.exists(&saved).await {
                        self.inner.replace_file_from_outside(&saved, b"new!".to_vec(), unix(an_hour_ago()) + 60);
                        self.saved.store(true, Ordering::SeqCst);
                    }
                }
                Trouble::CancelledWhileAsked(cancel) if self.troubled() && *path == *in_docs("b.txt") => {
                    if let Some(cancel) = cancel.lock_ignore_poison().take() {
                        cancel();
                    }
                }
                _ => {}
            }
            row
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let others = self.deleting.fetch_add(1, Ordering::SeqCst);
            // On the wire, where the other files' requests are too.
            tokio::task::yield_now().await;
            let refused = match self.trouble {
                Trouble::OneDeleteAtATime => others > 0,
                Trouble::Refuses => *path == *in_docs("b.txt"),
                _ => false,
            };
            let answer = if refused {
                Err(VolumeError::FileInUse(path.wire().into_owned()))
            } else {
                self.inner.delete(path).await
            };
            self.deleting.fetch_sub(1, Ordering::SeqCst);
            answer
        })
    }
    fn delete_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        _cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.delete(path)
    }
});

/// The delete's end in the history: how it ended, and the files it says went.
async fn history(log: &TestOperationLog, op_id: &str) -> (ExecutionStatus, Vec<String>) {
    let db = log.db().to_path_buf();
    let ended = || {
        let conn = open_read_connection(&db).ok()?;
        let row = read_operation(&conn, &OperationId::from_wire(op_id)).ok().flatten()?;
        (!matches!(row.execution_status, ExecutionStatus::Queued | ExecutionStatus::Running))
            .then_some((conn, row.execution_status))
    };
    wait_until_async(WAIT, "the delete to be journaled", || ended().is_some()).await;
    let (conn, status) = ended().expect("just seen");
    let mut went: Vec<String> = read_operation_items(&conn, &OperationId::from_wire(op_id), 100)
        .expect("items")
        .into_iter()
        .filter(|item| item.entry_type == EntryType::File)
        .map(|item| item.source_name)
        .collect();
    went.sort();
    (status, went)
}

/// ❗ A file goes on its own answer, right after it. If the group waited for its slowest answer,
/// the others' would be as old as that one took, and a save in that time would be lost.
#[tokio::test]
async fn a_slow_answer_about_one_file_ages_no_other_files_answer() {
    let cell = Cell::new();
    let server = TroubledServer::on(&cell, Trouble::SlowAnswer).await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    server.start_trouble();

    cell.delete(REMOTE, &sources, &packed_by).await;

    let saved = server.saved.load(Ordering::SeqCst);
    let kept = server.inner.exists(&in_docs("a.txt")).await;
    assert_eq!(kept, saved, "the version saved during the wait stays");
}

/// A server that locks while it deletes answers "in use" to the files beside the one it's on. That
/// says nothing about them, so each is tried again by itself.
#[tokio::test]
async fn a_server_that_is_busy_with_one_delete_loses_none_of_the_others() {
    let cell = Cell::new();
    let server = TroubledServer::on(&cell, Trouble::OneDeleteAtATime).await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    server.start_trouble();

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    assert!(server.left().await.is_empty());
    assert_eq!(done.files_processed, FILES.len());
    assert_eq!(counts(done.appeared_during_move), (0, 0, 0));
}

/// One file the server won't let go ends the delete and is named. The history lists exactly the
/// ones that went beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_file_ends_the_delete_and_the_history_has_the_ones_that_went() {
    let log = TestOperationLog::opened("packed-group-refused");
    let cell = Cell::on(TestOperations::journaling_into(&log));
    let server = TroubledServer::on(&cell, Trouble::Refuses).await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    server.start_trouble();

    let events = ActOn::quiet();
    let op_id = cell.start_delete(REMOTE, &sources, &packed_by, &events).await;
    events.ended().await;

    assert_eq!(server.left().await, ["b.txt"]);
    let errors = events.inner.errors.lock_ignore_poison().clone();
    assert!(
        matches!(&errors[..], [event] if matches!(&event.error, WriteOperationError::FileInUse { path } if path.ends_with("b.txt"))),
        "{errors:?}"
    );
    let went = ["a.txt", "c.txt", "d.txt"].map(String::from).to_vec();
    assert_eq!(history(&log, &op_id).await, (ExecutionStatus::Failed, went));
}

/// A Cancel that lands while the server is asked about a group: none of it goes after that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_a_group_is_asked_about_keeps_what_has_not_gone() {
    let cell = Cell::new();
    let (tell, told) = std::sync::mpsc::channel::<String>();
    let engine: crate::Operations = (*cell.engine).clone();
    let cancel = Box::new(move || {
        let id = told.recv_timeout(WAIT).expect("the delete's id");
        engine.cancel_write_operation(&OperationId::from_wire(id), false);
    });
    let server = TroubledServer::on(&cell, Trouble::CancelledWhileAsked(Mutex::new(Some(cancel)))).await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    server.start_trouble();

    let events = ActOn::quiet();
    let op_id = cell.start_delete(REMOTE, &sources, &packed_by, &events).await;
    tell.send(op_id).expect("the server waits for it");
    events.ended().await;

    assert_eq!(events.inner.cancelled.lock_ignore_poison().len(), 1);
    // `a.txt` had its answer before the Cancel, so its delete may have been out already.
    let left = server.left().await;
    assert!(left.ends_with(&["b.txt", "c.txt", "d.txt"]), "{left:?}");
}

/// The connection drops with four deletes out, and the server had performed one of them. That one
/// went by this delete's hand, so it's counted and in the history like the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_whose_answer_was_cut_off_is_in_the_history() {
    let log = TestOperationLog::opened("packed-group-cut-off");
    let cell = Cell::on(TestOperations::journaling_into(&log));
    let inner = docs().await;
    let nas = OutageVolume::wrap(Arc::clone(&inner), "test-server-lane");
    cell.engine.volumes().register(REMOTE, nas.clone() as Arc<dyn Volume>);
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    nas.drop_at_delete_of(Path::new("/docs/b.txt"), RenameDrop::AfterTheServerPerformsIt);

    let events = ActOn::quiet();
    let op_id = cell.start_delete(REMOTE, &sources, &packed_by, &events).await;
    let id = OperationId::from_wire(op_id.clone());
    wait_until_async(WAIT, "the delete to wait for the server", || {
        (cell.engine.registry().get(&id)).is_some_and(|state| state.outage.waiting_for().is_some())
    })
    .await;
    nas.become_reachable();
    let done = events.completed().await;

    assert!(left_on(&inner).await.is_empty());
    assert_eq!(done.files_processed, FILES.len());
    let all = FILES.map(String::from).to_vec();
    assert_eq!(history(&log, &op_id).await, (ExecutionStatus::Done, all));
}
