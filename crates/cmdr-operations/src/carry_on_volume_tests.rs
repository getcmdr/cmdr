//! Copies and moves between volumes that carry on past an item that fails (`carry_on.rs`), through the
//! engine's own starts, journaled and undone the way the app does it. The local routes:
//! `carry_on_local_tests.rs`. Out of archives: `carry_on_archive_tests.rs`.
//!
//! ❗ Every cell about a move names what must STILL be at the source: a wrong delete there is the
//! person's only copy.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::{ItemOutcome, OperationId};

use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_buf, app_path_bufs};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::{ConflictResolution, NotTransferred, SourceItemOutcome, VolumeCopyConfig, WriteOperationError};
use crate::undo_test_support::{Clicks, Journaled, Route, landed};

type Faulty = FaultyVolume<InMemoryVolume>;

/// Every file of the source, each holding its own path. `deep/er` is two folders down on purpose.
const FILES: [&str; 7] = [
    "/photos/a.txt",
    "/photos/deep/er/bad.txt",
    "/photos/deep/er/ok.txt",
    "/photos/deep/side.txt",
    "/photos/z.txt",
    "/later/last.txt",
    "/loose.txt",
];
const PICKED: [&str; 3] = ["/photos", "/later", "/loose.txt"];
const BAD: &str = "/photos/deep/er/bad.txt";

const COPY: Route = Route {
    is_move: false,
    from: "src",
    to: "dst",
};
const MOVE: Route = Route { is_move: true, ..COPY };

struct Rig {
    journaled: Journaled,
    source: Arc<Faulty>,
    dest: Arc<Faulty>,
}

fn denied(path: &str) -> VolumeError {
    VolumeError::PermissionDenied {
        path: path.to_owned(),
        raw_os_error: None,
    }
}

fn unarmed(volume: Faulty) -> Faulty {
    volume
}

/// The source's bytes for `path` can't be read, however often anybody tries.
fn unreadable(path: &'static str) -> impl FnOnce(Faulty) -> Faulty {
    move |source| {
        source
            .failing_call_at(FaultyOp::OpenReadStream, path, 1, denied(path))
            .for_good()
    }
}

impl Rig {
    /// `ops`: how many files go at once. 1 keeps every driver serial.
    async fn new(ops: usize, source: impl FnOnce(Faulty) -> Faulty, dest: impl FnOnce(Faulty) -> Faulty) -> Self {
        Self::on(true, ops, source, dest).await
    }

    async fn on(
        carries_on: bool,
        ops: usize,
        source: impl FnOnce(Faulty) -> Faulty,
        dest: impl FnOnce(Faulty) -> Faulty,
    ) -> Self {
        let journaled = Journaled::with(|engine| {
            let engine = engine.barrier_interval(Duration::ZERO);
            match carries_on {
                true => engine.carrying_on_past_failures(),
                false => engine,
            }
        });
        let volume = |name: &str| Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000));
        let (from, to) = (volume("From"), volume("To"));
        for path in FILES {
            put(&from, path, path).await;
        }
        to.create_directory(&app_path_buf("/to"))
            .await
            .expect("the destination");
        let source = source(FaultyVolume::wrapping(from).with_max_concurrent_ops(ops)).arc();
        let dest = dest(FaultyVolume::wrapping(to).with_max_concurrent_ops(ops)).arc();
        let volumes = journaled.engine.volumes();
        volumes.register(&test_volume_id("src"), source.clone() as Arc<dyn Volume>);
        volumes.register(&test_volume_id("dst"), dest.clone() as Arc<dyn Volume>);
        Self {
            journaled,
            source,
            dest,
        }
    }

    async fn run(&self, route: Route, picked: &[&str], policy: ConflictResolution) -> OperationId {
        let into = if route.to == "src" { "/later" } else { "/to" };
        self.journaled
            .transfer(
                route,
                app_path_bufs(picked),
                &app_path_buf(into),
                policy,
                self.journaled.events.clone(),
            )
            .await
    }

    /// The list of an operation that went through.
    fn finished(&self) -> NotTransferred {
        let complete = self.journaled.events.complete.lock_ignore_poison();
        let failed = self.journaled.events.errors.lock_ignore_poison();
        let complete = complete
            .first()
            .unwrap_or_else(|| panic!("it goes through: {failed:?}"));
        complete
            .not_transferred
            .clone()
            .expect("❗ and says what it couldn't transfer")
    }

    /// The failure of an operation that stopped.
    fn stopped(&self) -> WriteOperationError {
        let complete = self.journaled.events.complete.lock_ignore_poison();
        assert!(complete.is_empty(), "❗ it must not finish: {complete:?}");
        let failed = self.journaled.events.errors.lock_ignore_poison();
        failed.first().expect("it stops on the failure").error.clone()
    }

    fn outcome_of(&self, picked: &str) -> SourceItemOutcome {
        let done = self.journaled.events.source_items_done.lock_ignore_poison();
        let mut of_it = done.iter().filter(|event| event.source_path == picked);
        of_it.next_back().expect("a verdict").outcome
    }

    async fn at_dest(&self, path: &str) -> bool {
        holds(&**self.dest.inner(), &format!("/to{path}"), path).await
    }

    /// ❗ With its own bytes, and so with every folder above it.
    async fn at_source(&self, path: &str) -> bool {
        holds(&**self.source.inner(), path, path).await
    }

    async fn is_a_folder_at_source(&self, path: &str) -> bool {
        self.source
            .inner()
            .is_directory(&app_path_buf(path))
            .await
            .unwrap_or(false)
    }
}

async fn put(volume: &InMemoryVolume, path: &str, text: &str) {
    let path = app_path_buf(path);
    if let Some(folder) = cmdr_fs::app_path::PathArithmetic::parent(&*path) {
        volume.create_directory_all(folder).await.expect("a folder");
    }
    volume.create_file(&path, text.as_bytes()).await.expect("a file");
}

async fn holds(volume: &dyn Volume, path: &str, text: &str) -> bool {
    read(volume, &app_path_buf(path))
        .await
        .is_some_and(|bytes| bytes == text.as_bytes())
}

async fn read(volume: &dyn Volume, path: &AppPath) -> Option<Vec<u8>> {
    let mut stream = volume.open_read_stream(path).await.ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.ok()?);
    }
    Some(bytes)
}

// ---- Copy ----

/// Serial and concurrent: the one file is listed with its reason, and everything else lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_lists_the_file_it_cant_read_and_lands_the_rest() {
    for ops in [1, 4] {
        let rig = Rig::new(ops, unreadable(BAD), unarmed).await;
        let id = rig.run(COPY, &PICKED, ConflictResolution::Skip).await;

        assert!(rig.source.fault_fired(FaultyOp::OpenReadStream));
        let list = rig.finished();
        assert_eq!((list.files, list.items.len()), (1, 1), "{ops}: {list:?}");
        assert_eq!(list.items[0].path, BAD);
        assert!(matches!(
            list.items[0].reason,
            WriteOperationError::PermissionDenied { .. }
        ));
        assert!(!list.items[0].original_stands);
        for path in FILES {
            assert_eq!(rig.at_dest(path).await, path != BAD, "{ops}: {path}");
        }
        assert_eq!(
            rig.outcome_of("/photos"),
            SourceItemOutcome::Failed,
            "❗ not all of it came"
        );
        assert_eq!(rig.outcome_of("/later"), SourceItemOutcome::Done);
        let complete = rig.journaled.events.complete.lock_ignore_poison()[0].clone();
        assert_eq!((complete.files_processed, complete.files_skipped), (7, 1));
        assert_eq!(rig.journaled.row(&id).items_done, 6, "the history counts what came");
    }
}

/// The switch is the whole difference: without it the same copy stops at the same file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_switch_the_same_copy_stops_at_that_file() {
    for route in [COPY, MOVE] {
        let rig = Rig::on(false, 1, unreadable(BAD), unarmed).await;
        rig.run(route, &PICKED, ConflictResolution::Skip).await;
        assert!(matches!(rig.stopped(), WriteOperationError::PermissionDenied { .. }));
        assert!(
            rig.journaled.events.errors.lock_ignore_poison()[0]
                .not_transferred
                .is_none()
        );
        assert!(!rig.at_dest("/loose.txt").await, "the rest never came");
    }
}

/// A picked file that fails is one listed item, under both drivers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_file_that_fails_is_listed_and_the_rest_goes_on() {
    for ops in [1, 4] {
        let rig = Rig::new(ops, unreadable("/loose.txt"), unarmed).await;
        rig.run(COPY, &["/loose.txt", "/photos", "/later"], ConflictResolution::Skip)
            .await;
        let list = rig.finished();
        assert_eq!((list.files, &*list.items[0].path), (1, "/loose.txt"));
        assert_eq!(rig.outcome_of("/loose.txt"), SourceItemOutcome::Failed);
        assert!(rig.at_dest(BAD).await && rig.at_dest("/later/last.txt").await);
    }
}

/// A folder the destination won't make is listed once, with the files it holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_cant_be_made_is_listed_whole_with_its_files_counted() {
    for (folder, files) in [("/to/photos/deep", 3), ("/to/photos", 5)] {
        let refuse = |dest: Faulty| dest.failing_call_at(FaultyOp::CreateDirectory, folder, 1, denied(folder));
        let rig = Rig::new(1, unarmed, refuse).await;
        rig.run(COPY, &PICKED, ConflictResolution::Skip).await;
        assert!(rig.dest.fault_fired(FaultyOp::CreateDirectory));
        let list = rig.finished();
        assert_eq!((list.files, list.items.len()), (files, 1), "{list:?}");
        assert!(list.items[0].is_folder);
        assert_eq!(format!("/to{}", list.items[0].path), folder);
        let complete = rig.journaled.events.complete.lock_ignore_poison()[0].clone();
        assert_eq!((complete.files_processed, complete.files_skipped), (7, files));
        assert!(rig.at_dest("/loose.txt").await && rig.at_dest("/later/last.txt").await);
    }
}

/// ❗ A folder with no file in it is still something that never came: the event and the history count it,
/// or a job that left it out reads as one that did everything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_folder_that_failed_counts_as_one_left_out() {
    for route in [COPY, MOVE] {
        let place = "/to/photos/empty";
        let refuse = |dest: Faulty| dest.failing_call_at(FaultyOp::CreateDirectory, place, 1, denied(place));
        let rig = Rig::new(1, unarmed, refuse).await;
        rig.source
            .inner()
            .create_directory(&app_path_buf("/photos/empty"))
            .await
            .expect("an empty folder");
        let id = rig.run(route, &PICKED, ConflictResolution::Skip).await;
        let list = rig.finished();
        assert_eq!((list.files, &*list.items[0].path), (1, "/photos/empty"), "{list:?}");
        let complete = rig.journaled.events.complete.lock_ignore_poison()[0].clone();
        assert_eq!(complete.files_skipped, 1, "{complete:?}");
        let row = rig.journaled.row(&id);
        assert_eq!((row.items_done, row.items_skipped), (7, Some(1)), "{row:?}");
        assert!(rig.is_a_folder_at_source("/photos/empty").await);
    }
}

/// ❗ A folder that can't be listed was made at the destination by then, and that's no original of the
/// person's. One that was there before is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_the_operation_made_itself_is_no_original() {
    let folder = "/photos/deep";
    for was_there in [false, true] {
        for (route, picked) in [(COPY, "/photos"), (MOVE, "/photos"), (COPY, folder), (MOVE, folder)] {
            let refuse = |source: Faulty| {
                source
                    .failing_call_at(FaultyOp::ListDirectory, folder, 1, denied(folder))
                    .for_good()
            };
            // The scan reads around the fault: it's the walk that can't list the folder.
            let rig = Rig::new(1, refuse, unarmed).await;
            let place = if picked == folder {
                "/to/deep"
            } else {
                "/to/photos/deep"
            };
            if was_there {
                put(rig.dest.inner(), &format!("{place}/theirs.txt"), "theirs").await;
            }
            rig.run(route, &[picked, "/later"], ConflictResolution::Skip).await;
            let list = rig.finished();
            assert_eq!((list.items.len(), &*list.items[0].path), (1, folder), "{list:?}");
            assert_eq!(list.items[0].original_stands, was_there, "{picked}: {list:?}");
            assert!(rig.at_source(BAD).await);
        }
    }
}

/// A name the destination refuses joins the list, and nobody is asked about it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_name_joins_the_list_without_a_question() {
    let rig = Rig::new(1, unarmed, |dest| dest.refusing_names_longer_than(120)).await;
    let long = format!("/photos/{}.txt", "n".repeat(130));
    put(rig.source.inner(), &long, "long").await;
    rig.run(COPY, &PICKED, ConflictResolution::Skip).await;
    assert!(rig.dest.names_refused() > 0);
    let list = rig.finished();
    assert_eq!((list.files, &*list.items[0].path), (1, &*long));
    assert!(
        rig.journaled.events.conflicts.lock_ignore_poison().is_empty(),
        "nobody was asked"
    );
}

/// The undo takes back what landed, and only that: the history has no row for the failed file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_partial_copy_takes_back_exactly_what_landed() {
    let rig = Rig::new(1, unreadable(BAD), unarmed).await;
    put(rig.dest.inner(), "/to/mine.txt", "mine").await;
    let id = rig.run(COPY, &PICKED, ConflictResolution::Skip).await;
    let rows = rig.journaled.items(&id);
    assert!(rows.iter().all(|row| row.outcome == ItemOutcome::Done));
    let names_bad = |row: &cmdr_operation_log::query::OperationItemView| format!("{row:?}").contains("bad.txt");
    assert!(!rows.iter().any(names_bad), "❗ it never landed: {rows:?}");

    let report = rig.journaled.undo(&id).await;
    assert!(report.operations[0].refusal.is_none(), "{report:?}");
    for path in FILES {
        assert!(!rig.at_dest(path).await, "{path}");
        assert!(rig.at_source(path).await, "{path}");
    }
    assert!(holds(&**rig.dest.inner(), "/to/mine.txt", "mine").await);
    assert!(
        !rig.dest.inner().exists(&app_path_buf("/to/photos")).await,
        "nor an empty folder"
    );
}

// ---- Move rule 1: a failed file never counts as carried ----

/// ❗ The heart of it: the failed file and every folder above it stay, and nothing else does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_keeps_the_failed_file_and_all_its_folders_at_the_source() {
    for ops in [1, 4] {
        let rig = Rig::new(ops, unreadable(BAD), unarmed).await;
        let id = rig.run(MOVE, &PICKED, ConflictResolution::Skip).await;
        assert_eq!(rig.finished().items[0].path, BAD);
        for path in FILES {
            assert_eq!(rig.at_source(path).await, path == BAD, "{ops}: {path}");
            assert_eq!(rig.at_dest(path).await, path != BAD, "{ops}: {path}");
        }
        assert!(
            !rig.is_a_folder_at_source("/later").await,
            "a folder that moved whole is gone"
        );
        assert_eq!(rig.outcome_of("/photos"), SourceItemOutcome::Failed);
        assert_eq!(rig.journaled.row(&id).items_done, 6);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_keeps_a_picked_file_and_a_whole_folder_that_failed() {
    let folder = "/to/photos/deep";
    let refuse = |dest: Faulty| dest.failing_call_at(FaultyOp::CreateDirectory, folder, 1, denied(folder));
    let rig = Rig::new(1, unreadable("/loose.txt"), refuse).await;
    rig.run(MOVE, &PICKED, ConflictResolution::Skip).await;
    assert!(rig.dest.fault_fired(FaultyOp::CreateDirectory) && rig.source.fault_fired(FaultyOp::OpenReadStream));
    assert_eq!(rig.finished().files, 4);
    for path in FILES {
        let stays = path.starts_with("/photos/deep") || path == "/loose.txt";
        assert_eq!(rig.at_source(path).await, stays, "{path}");
        assert_eq!(rig.at_dest(path).await, !stays, "{path}");
    }
}

/// An undo of a partial move brings back what moved, beside the file that never left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_partial_move_brings_back_what_moved() {
    let rig = Rig::new(1, unreadable(BAD), unarmed).await;
    let id = rig.run(MOVE, &PICKED, ConflictResolution::Skip).await;
    let report = rig.journaled.undo(&id).await;
    assert!(report.operations[0].refusal.is_none(), "{report:?}");
    // The one file nobody can read is read around its fault.
    for path in FILES {
        assert!(rig.at_source(path).await, "{path}: {report:?}");
        assert!(!rig.at_dest(path).await, "{path}");
    }
}

// ---- Move rule 2: a barrier or a source delete is nobody's own failure ----

/// ❗ A barrier that isn't confirmed stops the move, a failed file beside it or not: every original it
/// covered stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_barrier_that_isnt_confirmed_stops_the_move_and_deletes_nothing() {
    // `PermissionDenied`, which for a file alone would be carried on past.
    let refuse = |dest: Faulty| dest.failing_call(FaultyOp::FlushWrites, 1, denied("/to")).for_good();
    let rig = Rig::new(1, unreadable("/later/last.txt"), refuse).await;
    rig.run(MOVE, &PICKED, ConflictResolution::Skip).await;
    assert!(rig.dest.fault_fired(FaultyOp::FlushWrites));
    let error = rig.stopped();
    assert!(
        matches!(error, WriteOperationError::SourceNotRemoved { .. }),
        "{error:?}"
    );
    for path in FILES {
        assert!(rig.at_source(path).await, "❗ {path} is gone from the source");
    }
    let listed = rig.journaled.events.errors.lock_ignore_poison()[0]
        .not_transferred
        .clone();
    assert_eq!(
        listed.expect("and it still says what had failed").items[0].path,
        "/later/last.txt"
    );
}

/// ❗ An original that won't go stops the move: the next picked item isn't touched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_that_wont_go_stops_the_move() {
    let keep = "/photos/a.txt";
    let source = |source: Faulty| {
        source
            .failing_call_at(FaultyOp::Delete, keep, 1, denied(keep))
            .for_good()
    };
    let rig = Rig::new(1, source, unarmed).await;
    rig.run(MOVE, &["/photos", "/later"], ConflictResolution::Skip).await;
    assert!(rig.source.fault_fired(FaultyOp::Delete));
    // Folders go in tree order, so `/later` is through by then and `/photos` is the last one.
    assert!(matches!(rig.stopped(), WriteOperationError::SourceNotRemoved { .. }));
    assert!(rig.at_source(keep).await);

    let source = |source: Faulty| {
        let last = "/later/last.txt";
        source
            .failing_call_at(FaultyOp::Delete, last, 1, denied(last))
            .for_good()
    };
    let rig = Rig::new(1, source, unarmed).await;
    rig.run(MOVE, &["/photos", "/later"], ConflictResolution::Skip).await;
    assert!(matches!(rig.stopped(), WriteOperationError::SourceNotRemoved { .. }));
    assert!(!rig.at_dest(keep).await, "❗ nothing after it is moved");
    assert!(rig.at_source(keep).await);
}

// ---- Move rule 3: a failed Overwrite leaves the original at the destination ----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_overwrite_leaves_the_original_and_says_so() {
    for route in [COPY, MOVE] {
        for (victim, picked) in [("/loose.txt", "/loose.txt"), (BAD, "/photos")] {
            let rig = Rig::new(1, unreadable(victim), unarmed).await;
            let taken = format!("/to{victim}");
            put(rig.dest.inner(), &taken, "the person's own").await;
            rig.run(route, &[picked, "/later"], ConflictResolution::Overwrite).await;
            let list = rig.finished();
            assert_eq!(list.items[0].path, victim);
            assert!(list.items[0].original_stands, "{list:?}");
            assert!(holds(&**rig.dest.inner(), &taken, "the person's own").await);
            assert!(rig.at_source(victim).await);
            assert!(rig.at_dest("/later/last.txt").await);
        }
    }
}

/// A folder that is to replace the person's FILE has set it aside: its first failure stops the
/// operation, which puts the file back where it can.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_in_a_folder_replacing_a_file_stops_and_the_file_is_kept() {
    let rig = Rig::new(1, unreadable(BAD), unarmed).await;
    put(rig.dest.inner(), "/to/photos", "the person's file").await;
    let sink = crate::undo_test_support::Overwrites::on(&rig.journaled);
    rig.journaled
        .transfer(
            COPY,
            app_path_bufs(["/photos"]),
            &app_path_buf("/to"),
            ConflictResolution::Stop,
            sink,
        )
        .await;
    let error = rig.stopped();
    let WriteOperationError::OriginalsKeptAside { recovered, .. } = error else {
        panic!("it names where the file is: {error:?}");
    };
    let kept_at = &recovered[0].kept_at;
    assert!(holds(&**rig.dest.inner(), kept_at, "the person's file").await);
}

// ---- Move rule 4: moving the rest later lands in the same subfolders ----

/// The Retry of a later slice is a second move of what stayed. The engine's half of it: the rest lands
/// in the folders the first one made, and the source's are gone then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_again_takes_the_rest_into_the_same_folders() {
    let once = |source: Faulty| source.failing_call_at(FaultyOp::OpenReadStream, BAD, 1, denied(BAD));
    let rig = Rig::new(1, once, unarmed).await;
    rig.run(MOVE, &["/photos"], ConflictResolution::Skip).await;
    assert_eq!(rig.finished().files, 1);
    rig.journaled.events.complete.lock_ignore_poison().clear();
    rig.run(MOVE, &["/photos"], ConflictResolution::Skip).await;
    let complete = rig.journaled.events.complete.lock_ignore_poison()[0].clone();
    assert!(complete.not_transferred.is_none());
    assert!(rig.at_dest(BAD).await && rig.at_dest("/photos/a.txt").await);
    assert!(!rig.is_a_folder_at_source("/photos").await);
}

// ---- A move inside one volume ----

/// A rename-merge keeps the child it couldn't rename, and every folder above it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_inside_one_volume_keeps_the_failed_child_and_its_folders() {
    let place = "/later/photos/deep/er/bad.txt";
    let refuse = |volume: Faulty| {
        volume
            .failing_call_at(FaultyOp::Rename, place, 1, denied(BAD))
            .for_good()
    };
    let rig = Rig::new(1, refuse, unarmed).await;
    // Folders of the same names on the way, so it merges down to the file.
    put(rig.source.inner(), "/later/photos/deep/er/theirs.txt", "theirs").await;
    let within = Route { to: "src", ..MOVE };
    rig.run(within, &["/photos", "/loose.txt"], ConflictResolution::Skip)
        .await;
    assert!(rig.source.fault_fired(FaultyOp::Rename));
    let list = rig.finished();
    assert_eq!((list.files, &*list.items[0].path), (1, BAD));
    assert!(rig.at_source(BAD).await, "❗ the only copy");
    for path in [
        "/photos/a.txt",
        "/photos/deep/er/ok.txt",
        "/photos/deep/side.txt",
        "/loose.txt",
    ] {
        assert!(!rig.at_source(path).await, "{path}");
        assert!(
            holds(&**rig.source.inner(), &format!("/later{path}"), path).await,
            "{path}"
        );
    }
    assert_eq!(rig.outcome_of("/photos"), SourceItemOutcome::Failed);
}

/// A folder that would be renamed whole and isn't stays whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_cant_be_renamed_whole_stays_whole() {
    let place = "/later/photos";
    let refuse = |volume: Faulty| volume.failing_call_at(FaultyOp::Rename, place, 1, denied("/photos"));
    let rig = Rig::new(1, refuse, unarmed).await;
    let within = Route { to: "src", ..MOVE };
    rig.run(within, &["/photos", "/loose.txt"], ConflictResolution::Skip)
        .await;
    let list = rig.finished();
    assert_eq!((&*list.items[0].path, list.items[0].is_folder), ("/photos", true));
    for path in FILES.iter().filter(|path| path.starts_with("/photos")) {
        assert!(rig.at_source(path).await, "{path}");
    }
    assert!(holds(&**rig.source.inner(), "/later/loose.txt", "/loose.txt").await);
}

// ---- What stops everything at once ----

/// ❗ Each of these on the second file ends the operation there, serial and concurrent, copy and move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_that_dooms_the_rest_stops_the_operation() {
    type Doom = (&'static str, fn() -> VolumeError);
    let dooms: [Doom; 6] = [
        ("full", || VolumeError::StorageFull { message: "full".into() }),
        ("read-only", || VolumeError::ReadOnly("/to".into())),
        ("gone", || VolumeError::DeviceDisconnected("gone".into())),
        ("not confirmed", || VolumeError::WriteNotConfirmed("no answer".into())),
        ("switched off", || VolumeError::DirectConnectionOff("nas".into())),
        ("unclassified", || VolumeError::IoError {
            message: "odd".into(),
            raw_os_error: None,
        }),
    ];
    for (what, error) in dooms {
        for (route, ops) in [(COPY, 1), (COPY, 2), (MOVE, 1)] {
            let refuse = |dest: Faulty| dest.failing_call(FaultyOp::WriteFromStream, 2, error()).for_good();
            let rig = Rig::new(ops, unarmed, refuse).await;
            let loose: Vec<String> = (0..12).map(|at| format!("/many/{at:02}.txt")).collect();
            for path in &loose {
                put(rig.source.inner(), path, path).await;
            }
            let picked: Vec<&str> = loose.iter().map(String::as_str).collect();
            rig.run(route, &picked, ConflictResolution::Skip).await;
            assert!(rig.dest.fault_fired(FaultyOp::WriteFromStream));
            rig.stopped();
            let read = rig
                .source
                .journal()
                .into_iter()
                .filter(|(op, _)| *op == FaultyOp::OpenReadStream);
            let read: std::collections::HashSet<_> = read.map(|(_, path)| path).collect();
            assert!(read.len() <= 4, "{what}: ❗ {} files tried it all the same", read.len());
            assert!(rig.at_source("/many/11.txt").await);
            // None is a file's own failure, and only the unconfirmed write leaves anybody unsure.
            let list = rig.journaled.events.errors.lock_ignore_poison()[0]
                .not_transferred
                .clone();
            assert_eq!(list.is_some(), what == "not confirmed", "{what}: {list:?}");
            assert!(list.is_none_or(|list| list.files == 0));
        }
    }
}

/// ❗ A server that stays away past the budget is lost for good: the operation stops on the file it was
/// on, ❌ not one wait after another for the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_lost_for_good_stops_the_operation() {
    use crate::outage_slot::OutagePolicy;
    use crate::transfer::outage_volume_test_support::OutageVolume;

    const CADENCE: &[Duration] = &[Duration::from_millis(10)];
    for is_move in [false, true] {
        let engine = TestOperations::new();
        let source = Arc::new(InMemoryVolume::new("From").with_space_info(10_000_000, 10_000_000));
        let files: Vec<String> = (0..6).map(|at| format!("/{at}.txt")).collect();
        for path in &files {
            put(&source, path, path).await;
        }
        let inner = Arc::new(InMemoryVolume::new("Testnas").with_space_info(10_000_000, 10_000_000));
        let nas = OutageVolume::wrap(Arc::clone(&inner), &format!("carry-on-lost-{is_move}"));
        nas.drop_at_write(1);
        let policy = OutagePolicy {
            budget: Duration::from_millis(200),
            cadence: CADENCE,
            poll_every: Duration::from_millis(5),
            attempt_timeout: Duration::from_secs(1),
        };
        let state = engine.new_operation_state(Duration::ZERO).with_outage_policy(policy);
        let state = Arc::new(state.carrying_on());
        let (id, events) = (OperationId::from_wire("lost"), Arc::new(CollectorEventSink::new()));
        let (from, to) = (source.clone() as Arc<dyn Volume>, nas.clone() as Arc<dyn Volume>);
        let (picked, into, config) = (app_path_bufs(&files), app_path_buf("/"), VolumeCopyConfig::default());
        let ended = match is_move {
            true => crate::move_volumes_with_progress(events, &id, &state, from, &picked, to, &into, &config).await,
            false => crate::copy_volumes_with_progress(events, &id, &state, from, &picked, to, &into, &config).await,
        };
        let error = ended.expect_err("it stops").error;
        assert!(
            matches!(error, WriteOperationError::ServerConnectionLost { .. }),
            "{error:?}"
        );
        let list = state.carry_on.not_transferred();
        assert!(list.is_none_or(|list| list.files == 0), "it's no file's own failure");
        assert!(holds(&*source, "/5.txt", "/5.txt").await);
    }
}

/// ❗ A folder that vanished under the copy is a source that's gone, ❌ not one missing file after another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_file_goes_on_and_a_missing_folder_stops() {
    let missing = || VolumeError::NotFound(BAD.to_owned());
    let open_fails = move |source: Faulty| {
        source
            .failing_call_at(FaultyOp::OpenReadStream, BAD, 1, missing())
            .for_good()
    };

    // The read says it's missing while the file still stands: nobody can tell what that means.
    let rig = Rig::new(1, open_fails, unarmed).await;
    rig.run(MOVE, &PICKED, ConflictResolution::Skip).await;
    rig.stopped();
    assert!(rig.at_source(BAD).await);

    // Really gone, by itself, once the walk has listed it: `bad.txt` comes before it.
    let rig = Rig::new(1, unarmed, unarmed).await;
    let ok = "/photos/deep/er/ok.txt";
    let inner = Arc::clone(rig.source.inner());
    let takes_it = Clicks::on(&rig.journaled).then(landed(2), move |_, _| {
        let gone = app_path_buf(ok);
        let gone = futures_util::FutureExt::now_or_never(inner.delete(&gone));
        gone.expect("at once").expect("it goes");
    });
    let (picked, into) = (app_path_bufs(PICKED), app_path_buf("/to"));
    let skip = ConflictResolution::Skip;
    rig.journaled
        .transfer(COPY, picked, &into, skip, Arc::new(takes_it))
        .await;
    let list = rig.finished();
    assert_eq!((list.files, &*list.items[0].path), (1, ok));
    assert!(
        matches!(list.items[0].reason, WriteOperationError::SourceNotFound { .. }),
        "{list:?}"
    );
    assert!(rig.at_dest(BAD).await && rig.at_dest("/loose.txt").await);
}

/// A Cancel after a failed file is a cancel, keeps every original that hasn't gone, and says what had
/// failed by then: a copy that keeps what landed or takes it back, and a move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_after_a_failure_is_still_a_cancel_and_lists_it() {
    for (route, rolls_back) in [(COPY, false), (COPY, true), (MOVE, false)] {
        let rig = Rig::new(1, unreadable("/later/last.txt"), unarmed).await;
        let cancels = Clicks::on(&rig.journaled).then_cancel(landed(2), rolls_back);
        rig.journaled
            .transfer(
                route,
                app_path_bufs(["/later", "/photos"]),
                &app_path_buf("/to"),
                ConflictResolution::Skip,
                Arc::new(cancels),
            )
            .await;
        let events = &rig.journaled.events;
        let cancelled = events.cancelled.lock_ignore_poison().clone();
        assert_eq!(cancelled.len(), 1);
        assert!(events.complete.lock_ignore_poison().is_empty() && events.errors.lock_ignore_poison().is_empty());
        let list = cancelled[0].not_transferred.clone().expect("❗ what had failed");
        assert_eq!((list.files, &*list.items[0].path), (1, "/later/last.txt"), "{list:?}");
        assert!(rig.at_source("/later/last.txt").await && rig.at_source("/photos/z.txt").await);
    }
}

/// The same inside one volume, where a move renames.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_rename_lists_what_had_failed() {
    let place = "/later/loose.txt";
    let refuse = |volume: Faulty| volume.failing_call_at(FaultyOp::Rename, place, 1, denied(place));
    let rig = Rig::new(1, refuse, unarmed).await;
    for path in ["/one.txt", "/two.txt"] {
        put(rig.source.inner(), path, path).await;
    }
    let cancels = Clicks::on(&rig.journaled).then_cancel(landed(1), false);
    rig.journaled
        .transfer(
            Route { to: "src", ..MOVE },
            app_path_bufs(["/loose.txt", "/one.txt", "/two.txt"]),
            &app_path_buf("/later"),
            ConflictResolution::Skip,
            Arc::new(cancels),
        )
        .await;
    let cancelled = rig.journaled.events.cancelled.lock_ignore_poison().clone();
    let list = cancelled.first().expect("it's canceled").not_transferred.clone();
    assert_eq!(list.expect("❗ what had failed").items[0].path, "/loose.txt");
    assert!(rig.at_source("/loose.txt").await);
}

/// ❗ An engine that stops at its first failure has nothing to list, a cancel included.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_switch_a_cancel_has_no_list() {
    let rig = Rig::on(false, 1, unarmed, unarmed).await;
    let cancels = Clicks::on(&rig.journaled).then_cancel(landed(2), false);
    rig.journaled
        .transfer(
            COPY,
            app_path_bufs(PICKED),
            &app_path_buf("/to"),
            ConflictResolution::Skip,
            Arc::new(cancels),
        )
        .await;
    let cancelled = rig.journaled.events.cancelled.lock_ignore_poison();
    assert!(cancelled.first().expect("it's canceled").not_transferred.is_none());
}
