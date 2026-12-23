//! ❗ Batch renames whose names depend on each other, end to end: a chain (`a → b, b → c`), a
//! swap, a three-way cycle, and a case-only change, on a volume that renames in one call and on
//! one that copies (an object store), on the disk, and stopped partway, then undone. Every item carries its own old name as its
//! content, so an item that's lost, merged into another, or under the wrong name shows.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, OperationId, RollbackState};

use super::bulk::BulkRenameRow;
use super::tests::{names_in, remote_row};
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::host::SinkDecorator;
use crate::testing::{TestOperationLog, TestOperations, app_path_of};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::WriteSourceItemDoneEvent;

mod random_batches_tests;
mod stuck_undo_tests;

const WAIT: Duration = Duration::from_secs(6);
const DRIVE: &str = "batch-order-drive";

fn at(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("canonical").to_owned()
}

/// Which way a rename runs on the volume under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Renames {
    /// `Volume::rename`, one call: the batch executor runs the batch.
    InOneCall,
    /// Copy, then delete: the batch runs as one move.
    ByCopying,
}

fn empty_volume(renames: Renames) -> InMemoryVolume {
    let volume = InMemoryVolume::new(DRIVE).with_space_info(10_000_000, 10_000_000);
    match renames {
        Renames::InOneCall => volume,
        Renames::ByCopying => volume
            .with_whole_publish()
            .with_renames_by_copy()
            .with_composed_new_names(),
    }
}

/// `/d` holding `names`: one ending in `/` is a folder with the one file `was <name>`, anything
/// else a file. Both say the name they started with.
async fn seeded(renames: Renames, names: &[&str]) -> Arc<InMemoryVolume> {
    let volume = Arc::new(empty_volume(renames));
    volume.create_directory(&at("/d")).await.expect("seed");
    for name in names {
        match name.strip_suffix('/') {
            Some(folder) => {
                volume
                    .create_directory(&at(&format!("/d/{folder}")))
                    .await
                    .expect("seed");
                let inner = at(&format!("/d/{folder}/was {folder}"));
                volume.create_file(&inner, folder.as_bytes()).await.expect("seed");
            }
            None => volume
                .create_file(&at(&format!("/d/{name}")), name.as_bytes())
                .await
                .expect("seed"),
        }
    }
    volume
}

/// What `/d` holds, sorted: `name=<the name it started with>` each, and `name=?` for a folder
/// that lost its file or holds another's too.
async fn holds(volume: &InMemoryVolume) -> Vec<String> {
    let mut held = Vec::new();
    for name in names_in(volume, "/d").await {
        let path = at(&format!("/d/{name}"));
        let was = if volume.is_directory(&path).await.expect("a kind") {
            match &names_in(volume, &format!("/d/{name}")).await[..] {
                [only] => only.strip_prefix("was ").unwrap_or("?").to_string(),
                _ => "?".to_string(),
            }
        } else {
            let mut stream = volume.open_read_stream(&path).await.expect("a file reads");
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next_chunk().await {
                bytes.extend_from_slice(&chunk.expect("a chunk"));
            }
            String::from_utf8(bytes).expect("text")
        };
        held.push(format!("{name}={was}"));
    }
    held
}

async fn rows(volume: &dyn Volume, renames: &[(&str, &str)]) -> Vec<BulkRenameRow> {
    let mut rows = Vec::new();
    for (index, (from, to)) in renames.iter().enumerate() {
        let (from, to) = (format!("/d/{from}"), format!("/d/{to}"));
        rows.push(remote_row(volume, &index.to_string(), &from, &to).await);
    }
    rows
}

/// [`rows`] for a folder on the disk.
fn rows_on_disk(dir: &Path, renames: &[(&str, &str)]) -> Vec<BulkRenameRow> {
    renames
        .iter()
        .enumerate()
        .map(|(index, (from, to))| BulkRenameRow {
            row_id: index.to_string(),
            expected_fingerprint: crate::SourceFingerprint::capture_local(&dir.join(from)).expect("a fingerprint"),
            source: app_path_of(&dir.join(from)),
            destination: app_path_of(&dir.join(to)),
        })
        .collect()
}

/// An engine and the journal it writes, as the app has them for as long as it's open. A test that
/// runs many rounds one after another runs them all on one: each journal is a few files to make,
/// open, and delete, and dozens per test, in tests side by side, took minutes on a slow Windows
/// disk. Rounds that run at the same time need one each, since a relaunch
/// (`reconcile_rolling_back_on_open`) settles every undo in its journal.
#[derive(Clone)]
struct Desk {
    engine: Arc<TestOperations>,
    log: Arc<TestOperationLog>,
}

impl Desk {
    fn new() -> Self {
        let log = TestOperationLog::opened("batch-order");
        Self {
            engine: Arc::new(TestOperations::journaling_into(&log)),
            log: Arc::new(log),
        }
    }

    /// Runs `renames` (names in `/d`) over `drive`, rows read before it's registered.
    async fn run(&self, drive: Arc<dyn Volume>, renames: &[(&str, &str)]) -> Ran {
        let rows = rows(drive.as_ref(), renames).await;
        self.engine.volumes().register(DRIVE, drive);
        self.run_rows(DRIVE, rows).await
    }

    /// Runs `renames` (names in `dir`) on the disk, as the volume `volume_id`.
    async fn run_on_disk(&self, volume_id: &str, dir: &Path, renames: &[(&str, &str)]) -> Ran {
        self.run_rows_on_disk(volume_id, rows_on_disk(dir, renames)).await
    }

    async fn run_rows_on_disk(&self, volume_id: &str, rows: Vec<BulkRenameRow>) -> Ran {
        self.engine
            .volumes()
            .register(volume_id, crate::host::testing::scratch_disk_root());
        self.run_rows(volume_id, rows).await
    }

    /// Runs `rows` over the drive registered as `volume_id`.
    async fn run_rows(&self, volume_id: &str, rows: Vec<BulkRenameRow>) -> Ran {
        let events = Arc::new(CollectorEventSink::new());
        let started = self
            .engine
            .start_renames(events.clone(), volume_id.to_string(), rows, Initiator::User, None)
            .await
            .expect("the batch starts");
        settled(&events).await;
        Ran {
            engine: Arc::clone(&self.engine),
            log: Arc::clone(&self.log),
            events,
            operation: started.operation.operation_id,
            swaps_left_out: started.swaps_left_out,
        }
    }
}

/// A batch that ran to its end, and the engine and journal to undo it with.
struct Ran {
    engine: Arc<TestOperations>,
    log: Arc<TestOperationLog>,
    events: Arc<CollectorEventSink>,
    operation: String,
    swaps_left_out: usize,
}

/// [`Desk::run`] on a desk of its own.
async fn run(drive: Arc<dyn Volume>, renames: &[(&str, &str)]) -> Ran {
    Desk::new().run(drive, renames).await
}

async fn settled(events: &Arc<CollectorEventSink>) {
    wait_until_async(WAIT, "the batch to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

impl Ran {
    /// Undoes the batch, answering how many items it left.
    async fn undo(&self) -> usize {
        self.log.writer().flush_blocking().expect("the journal drains");
        let conn = open_read_connection(self.log.db()).expect("a read connection");
        let row = read_operation(&conn, &self.operation).expect("read").expect("a row");
        assert_eq!(
            row.rollback_state,
            RollbackState::Rollbackable,
            "the batch can be undone"
        );
        let sink: Arc<dyn OperationEventSink> = Arc::new(CollectorEventSink::new());
        let report = self
            .engine
            .undo_operations(&[OperationId::from_wire(&self.operation)], Initiator::User, sink)
            .await;
        assert!(
            report.operations.iter().all(|undone| undone.refusal.is_none()),
            "{report:?}"
        );
        report.skipped as usize
    }
}

/// One batch: what's there, the renames, and what each kind of volume holds after.
struct Batch {
    label: &'static str,
    before: &'static [&'static str],
    renames: &'static [(&'static str, &'static str)],
    after: &'static [&'static str],
    /// How many rows are part of a swap, which a volume that copies leaves where they are.
    swapped: usize,
}

const BATCHES: &[Batch] = &[
    Batch {
        label: "a chain, first link first",
        before: &["a/", "b/", "c", "e/"],
        renames: &[("a", "b"), ("b", "c"), ("c", "e"), ("e", "f")],
        after: &["b=a", "c=b", "e=c", "f=e"],
        swapped: 0,
    },
    Batch {
        label: "a chain whose names sort the other way",
        before: &["3", "2/", "1"],
        renames: &[("2", "1"), ("1", "0"), ("3", "2")],
        after: &["0=1", "1=2", "2=3"],
        swapped: 0,
    },
    Batch {
        label: "a case-only change of a folder and a file",
        before: &["Photos/", "Note", "other/"],
        renames: &[("Photos", "photos"), ("Note", "NOTE")],
        after: &["NOTE=Note", "other=other", "photos=Photos"],
        swapped: 0,
    },
    Batch {
        label: "a name another row's case-only change frees nothing for",
        before: &["Photos/", "x/"],
        renames: &[("x", "y"), ("Photos", "photos")],
        after: &["photos=Photos", "y=x"],
        swapped: 0,
    },
    Batch {
        label: "a swap",
        before: &["a/", "b", "x"],
        renames: &[("a", "b"), ("b", "a"), ("x", "y")],
        after: &["a=b", "b=a", "y=x"],
        swapped: 2,
    },
    Batch {
        label: "a swap of two folders, which no row can tell apart",
        before: &["a/", "b/", "x"],
        renames: &[("a", "b"), ("b", "a"), ("x", "y")],
        after: &["a=b", "b=a", "y=x"],
        swapped: 2,
    },
    Batch {
        label: "a three-way cycle",
        before: &["a/", "b/", "c", "x"],
        renames: &[("a", "b"), ("b", "c"), ("c", "a"), ("x", "y")],
        after: &["a=c", "b=a", "c=b", "y=x"],
        swapped: 3,
    },
];

/// ❗ Every link lands under its own new name, a swap a move can't do stays where it was, and
/// undo puts every name back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn names_that_depend_on_each_other_land_and_undo_puts_each_one_back() {
    let desk = Desk::new();
    for renames in [Renames::InOneCall, Renames::ByCopying] {
        for batch in BATCHES {
            let what = format!("{renames:?}: {}", batch.label);
            let volume = seeded(renames, batch.before).await;
            let before = holds(&volume).await;

            let ran = desk.run(Arc::clone(&volume) as Arc<dyn Volume>, batch.renames).await;

            assert!(ran.events.errors.lock_ignore_poison().is_empty(), "{what}");
            if renames == Renames::ByCopying && batch.swapped > 0 {
                assert_eq!(ran.swaps_left_out, batch.swapped, "{what}");
                let unswapped: Vec<String> = before.iter().map(|entry| entry.replace("x=x", "y=x")).collect();
                assert_eq!(holds(&volume).await, unswapped, "{what}");
            } else {
                assert_eq!(ran.swaps_left_out, 0, "{what}");
                assert_eq!(holds(&volume).await, batch.after, "{what}");
            }

            let left = ran.undo().await;
            assert_eq!(left, 0, "{what}: undo left something");
            assert_eq!(holds(&volume).await, before, "{what}: after undo");
        }
    }
}

/// The chain `a → b, b → c, c → e` with a fault in the middle of it.
const CHAIN: &[(&str, &str)] = &[("a", "b"), ("b", "c"), ("c", "e")];

/// ❗ A chain that stops partway loses nothing and mixes nothing: every item is under its old
/// name, its new one, or (a landed copy whose original wouldn't go) both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chain_that_fails_partway_keeps_every_item_apart() {
    let refused = || VolumeError::PermissionDenied {
        path: "/d".into(),
        raw_os_error: None,
    };
    for (label, op, path, nth) in [
        // `c` landed as `e`, then its original won't go: `b` must not take the name.
        ("the first original won't go", FaultyOp::Delete, Some("/d/c/was c"), 1),
        ("the second original won't go", FaultyOp::Delete, Some("/d/b/was b"), 1),
        ("the barrier refuses", FaultyOp::FlushWrites, None, 1),
        ("the second barrier refuses", FaultyOp::FlushWrites, None, 2),
        ("the second link won't land", FaultyOp::CreateDirectory, Some("/d/c"), 1),
    ] {
        let volume = seeded(Renames::ByCopying, &["a/", "b/", "c/"]).await;
        let faulty = FaultyVolume::wrapping(Arc::clone(&volume));
        let faulty = match path {
            Some(path) => faulty.failing_call_at(op, path, nth, refused()),
            None => faulty.failing_call(op, nth, refused()),
        }
        .arc();

        let ran = run(Arc::clone(&faulty) as Arc<dyn Volume>, CHAIN).await;

        assert!(faulty.fault_fired(op), "{label}");
        assert_eq!(ran.events.errors.lock_ignore_poison().len(), 1, "{label}");
        let held = holds(&volume).await;
        for (own, next) in [("a", "b"), ("b", "c"), ("c", "e")] {
            assert!(
                held.contains(&format!("{own}={own}")) || held.contains(&format!("{next}={own}")),
                "{label}: {own} is under its old or its new name: {held:?}"
            );
        }
        assert!(held.iter().all(|entry| !entry.ends_with('?')), "{label}: {held:?}");
    }
}

/// Cancels the batch the moment it reports its `at`th item.
struct CancelsAt {
    engine: crate::Operations,
    inner: Arc<CollectorEventSink>,
    at: usize,
}

impl SinkDecorator for CancelsAt {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        self.inner.emit_source_item_done(event.clone());
        if self.inner.source_items_done.lock_ignore_poison().len() == self.at {
            self.engine
                .cancel_write_operation(&OperationId::from_wire(event.operation_id.as_str()), false);
        }
    }
}

/// How often a chain of three reports an item: each lands, then its original goes.
const REPORTS: usize = 6;

/// ❗ A chain cancelled at any step keeps every item apart, under its old or its new name, and
/// undo puts back each link that had moved. A copy whose original the cancel kept stays beside
/// it, as any cancelled move's does. At the last step there's nothing left to cancel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chain_cancelled_partway_keeps_every_item_apart_and_undoes() {
    for at_item in 1..=REPORTS {
        let volume = seeded(Renames::ByCopying, &["a/", "b", "c/"]).await;
        let before = holds(&volume).await;
        let rows = rows(volume.as_ref(), CHAIN).await;
        let log = TestOperationLog::opened("batch-order-cancel");
        let engine = TestOperations::journaling_into(&log);
        engine.volumes().register(DRIVE, Arc::clone(&volume) as Arc<dyn Volume>);
        let events = Arc::new(CollectorEventSink::new());
        let cancelling = Arc::new(CancelsAt {
            engine: (*engine).clone(),
            inner: events.clone(),
            at: at_item,
        });
        let started = engine
            .start_renames(cancelling, DRIVE.to_string(), rows, Initiator::User, None)
            .await
            .expect("the batch starts");
        settled(&events).await;

        let cancelled = events.cancelled.lock_ignore_poison().len();
        assert_eq!(cancelled, usize::from(at_item < REPORTS), "cancelled at {at_item}");
        let held = holds(&volume).await;
        for (own, next) in CHAIN {
            assert!(
                held.contains(&format!("{own}={own}")) || held.contains(&format!("{next}={own}")),
                "cancelled at {at_item}: {held:?}"
            );
        }
        assert!(
            held.iter().all(|entry| !entry.ends_with('?')),
            "cancelled at {at_item}: {held:?}"
        );

        let ran = Ran {
            engine: Arc::new(engine),
            log: Arc::new(log),
            events,
            operation: started.operation.operation_id,
            swaps_left_out: 0,
        };
        let left = ran.undo().await;
        let after = holds(&volume).await;
        if at_item % 2 == 0 {
            // Every link that had landed was all the way through.
            assert_eq!(left, 0, "cancelled at {at_item}");
            assert_eq!(after, before, "cancelled at {at_item}: after undo");
        } else {
            // The cancel kept one landed copy beside its original, which undo knows nothing of.
            for (own, next) in CHAIN {
                assert!(
                    after.contains(&format!("{own}={own}")) || after.contains(&format!("{next}={own}")),
                    "cancelled at {at_item}, undone: {after:?}"
                );
            }
        }
    }
}

/// The same batches through the disk's own renames, undone too: the names a chain, a swap, or a
/// cycle shares belong to real files and folders there. On the startup disk, and on a drive or
/// share mounted beside it, whose items a caller fingerprints the same way (`read_on`): the
/// engine once re-read those another way, took every item for changed, and renamed nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_disk_names_that_depend_on_each_other_land_and_undo_puts_each_one_back() {
    let desk = Desk::new();
    for (volume_id, batch) in ["root", "mounted-drive"]
        .into_iter()
        .flat_map(|id| BATCHES.iter().map(move |b| (id, b)))
    {
        let what = format!("{} on {volume_id}", batch.label);
        let dir = seeded_on_disk(batch.before);
        let before = held_on_disk(&dir);

        let ran = desk.run_on_disk(volume_id, &dir, batch.renames).await;
        assert_eq!(held_on_disk(&dir), batch.after, "{what}");

        assert_eq!(ran.undo().await, 0, "{what}: undo left something");
        assert_eq!(held_on_disk(&dir), before, "{what}: after undo");
    }
}

/// [`seeded`] for a folder on the disk.
fn seeded_on_disk(names: &[&str]) -> TestDir {
    let dir = TestDir::new("batch_order_disk");
    for name in names {
        match name.strip_suffix('/') {
            Some(folder) => {
                std::fs::create_dir(dir.join(folder)).expect("seed");
                std::fs::write(dir.join(folder).join(format!("was {folder}")), folder).expect("seed");
            }
            None => std::fs::write(dir.join(name), name).expect("seed"),
        }
    }
    dir
}

/// A batch that gives two items one new name, and what each route leaves.
struct SharedName {
    label: &'static str,
    before: &'static [&'static str],
    renames: &'static [(&'static str, &'static str)],
    after: &'static [&'static str],
    skipped: usize,
    /// How many rows a volume that copies leaves out as a swap. It holds `before` then.
    swapped: usize,
}

const SHARED_NAMES: &[SharedName] = &[
    SharedName {
        label: "a swap, then a third onto one of its names",
        before: &["a/", "b", "c"],
        renames: &[("a", "b"), ("b", "a"), ("c", "a")],
        after: &["a=b", "b=a", "c=c"],
        skipped: 1,
        swapped: 2,
    },
    SharedName {
        label: "a third onto a name of the swap after it",
        before: &["a/", "b", "c"],
        renames: &[("c", "a"), ("a", "b"), ("b", "a")],
        after: &["a=b", "b=a", "c=c"],
        skipped: 1,
        swapped: 2,
    },
    SharedName {
        label: "a folder onto a folder of the swap after it",
        before: &["a/", "b/", "c/"],
        renames: &[("c", "a"), ("a", "b"), ("b", "a")],
        after: &["a=b", "b=a", "c=c"],
        skipped: 1,
        swapped: 2,
    },
    SharedName {
        label: "a folder onto a file of a swap",
        before: &["a/", "b", "c/"],
        renames: &[("a", "b"), ("b", "a"), ("c", "b")],
        after: &["a=b", "b=a", "c=c"],
        skipped: 1,
        swapped: 2,
    },
    SharedName {
        label: "a chain onto a name of a swap",
        before: &["a/", "b", "c", "d/"],
        renames: &[("d", "c"), ("c", "a"), ("a", "b"), ("b", "a")],
        after: &["a=b", "b=a", "c=c", "d=d"],
        skipped: 2,
        swapped: 2,
    },
    SharedName {
        label: "two onto a free name",
        before: &["a", "b"],
        renames: &[("a", "x"), ("b", "x")],
        after: &["b=b", "x=a"],
        skipped: 1,
        swapped: 0,
    },
    SharedName {
        label: "two folders onto a free name",
        before: &["a/", "b/"],
        renames: &[("a", "x"), ("b", "x")],
        after: &["b=b", "x=a"],
        skipped: 1,
        swapped: 0,
    },
    SharedName {
        label: "one onto the name another keeps",
        before: &["a", "b"],
        renames: &[("b", "a"), ("a", "a")],
        after: &["a=a", "b=b"],
        skipped: 1,
        swapped: 0,
    },
];

/// ❗ Two rows with one new name end like any taken name: one row gets it, the others keep their
/// own and count as skipped. A swap in the batch still swaps, and planning it ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rows_that_share_a_new_name_leave_the_extra_ones_where_they_are() {
    let desk = Desk::new();
    for batch in SHARED_NAMES {
        let what = batch.label;
        let volume = seeded(Renames::InOneCall, batch.before).await;

        let ran = desk.run(Arc::clone(&volume) as Arc<dyn Volume>, batch.renames).await;

        assert_eq!(skipped(&ran), batch.skipped, "{what}");
        assert_eq!(holds(&volume).await, batch.after, "{what}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_batch_as_a_move_rows_that_share_a_new_name_leave_the_extra_ones_where_they_are() {
    let desk = Desk::new();
    for batch in SHARED_NAMES {
        let what = batch.label;
        let volume = seeded(Renames::ByCopying, batch.before).await;
        let before = holds(&volume).await;

        let ran = desk.run(Arc::clone(&volume) as Arc<dyn Volume>, batch.renames).await;

        assert_eq!(skipped(&ran), batch.skipped, "{what}");
        assert_eq!(ran.swaps_left_out, batch.swapped, "{what}");
        if batch.swapped > 0 {
            assert_eq!(holds(&volume).await, before, "{what}");
        } else {
            assert_eq!(holds(&volume).await, batch.after, "{what}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_disk_rows_that_share_a_new_name_leave_the_extra_ones_where_they_are() {
    let desk = Desk::new();
    for (volume_id, batch) in ["root", "mounted-drive"]
        .into_iter()
        .flat_map(|id| SHARED_NAMES.iter().map(move |b| (id, b)))
    {
        let what = format!("{} on {volume_id}", batch.label);
        let dir = seeded_on_disk(batch.before);

        let ran = desk.run_on_disk(volume_id, &dir, batch.renames).await;

        assert_eq!(skipped(&ran), batch.skipped, "{what}");
        assert_eq!(held_on_disk(&dir), batch.after, "{what}");
    }
}

/// How many items a batch that ended without an error left where they were.
fn skipped(ran: &Ran) -> usize {
    assert!(ran.events.errors.lock_ignore_poison().is_empty());
    ran.events.complete.lock_ignore_poison()[0].files_skipped
}

/// ❗ A drive or share the OS mounted refuses what the startup disk refuses: an item saved over
/// since the review, and a name taken since. The rest of the
/// batch goes through, and the ending counts the ones that stayed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_the_disk_an_edited_item_and_a_taken_name_stay_and_are_counted() {
    for volume_id in ["root", "mounted-drive"] {
        let dir = TestDir::new("batch_refusals_disk");
        for name in ["edited", "first", "fine"] {
            std::fs::write(dir.join(name), name).expect("seed");
        }
        let rows = [("edited", "edited 2"), ("first", "taken"), ("fine", "fine 2")]
            .iter()
            .enumerate()
            .map(|(index, (from, to))| BulkRenameRow {
                row_id: index.to_string(),
                expected_fingerprint: crate::SourceFingerprint::capture_local(&dir.join(from)).expect("a fingerprint"),
                source: app_path_of(&dir.join(from)),
                destination: app_path_of(&dir.join(to)),
            })
            .collect();
        std::fs::write(dir.join("edited"), "saved over").expect("an edit");
        std::fs::write(dir.join("taken"), "a newcomer").expect("a newcomer");
        let engine = TestOperations::new();
        engine
            .volumes()
            .register(volume_id, crate::host::testing::scratch_disk_root());
        let events = Arc::new(CollectorEventSink::new());

        engine
            .start_renames(events.clone(), volume_id.to_string(), rows, Initiator::User, None)
            .await
            .expect("the batch starts");
        settled(&events).await;

        assert_eq!(
            held_on_disk(&dir),
            ["edited=saved over", "fine 2=fine", "first=first", "taken=a newcomer"],
            "{volume_id}"
        );
        let complete = events.complete.lock_ignore_poison();
        assert_eq!(
            (complete[0].files_processed, complete[0].files_skipped),
            (3, 2),
            "{volume_id}"
        );
    }
}

/// [`holds`] for a folder on the disk.
fn held_on_disk(dir: &Path) -> Vec<String> {
    let names = |dir: &Path| -> Vec<String> {
        std::fs::read_dir(dir)
            .expect("it lists")
            .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
            .collect()
    };
    let mut held: Vec<String> = names(dir)
        .into_iter()
        .map(|name| {
            let path = dir.join(&name);
            let was = if path.is_dir() {
                match &names(&path)[..] {
                    [only] => only.strip_prefix("was ").unwrap_or("?").to_string(),
                    _ => "?".to_string(),
                }
            } else {
                std::fs::read_to_string(&path).expect("a file")
            };
            format!("{name}={was}")
        })
        .collect();
    held.sort_unstable();
    held
}

/// ❗ On a volume whose names are exact, `Note` and `NOTE` are two items: a case-only rename onto
/// the other one keeps both apart, as any taken name does, and nothing lands under a third name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_case_only_rename_onto_another_item_leaves_both() {
    for (before, renames) in [
        (&["Note", "NOTE", "x/"][..], &[("Note", "NOTE"), ("x", "y")][..]),
        (&["Photos/", "photos/", "x/"], &[("Photos", "photos"), ("x", "y")]),
        (&["Photos/", "photos", "x/"], &[("Photos", "photos"), ("x", "y")]),
    ] {
        for how in [Renames::InOneCall, Renames::ByCopying] {
            let volume = seeded(how, before).await;
            let expected: Vec<String> = holds(&volume)
                .await
                .iter()
                .map(|entry| entry.replace("x=x", "y=x"))
                .collect();

            let ran = run(Arc::clone(&volume) as Arc<dyn Volume>, renames).await;

            assert_eq!(holds(&volume).await, expected, "{how:?}: {renames:?}");
            assert!(
                ran.events.errors.lock_ignore_poison().is_empty(),
                "{how:?}: {renames:?}"
            );
        }
    }
}
