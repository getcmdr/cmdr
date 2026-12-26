//! A Cancel while a move between two volumes removes its originals, deep inside a folder: no
//! original goes after it, the history lists exactly what moved, and an undo brings that home.
//! "Cancel is not Rollback": nothing is put back, and no landed copy is taken away (#2277).
//!
//! The stop lands at an exact removal (`WatchedSource`), ❌ never by the clock.

use cmdr_fs::testing::test_volume_id;
use std::collections::BTreeMap;

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::host::testing::FakeVolumes;
use crate::outage_slot::OutagePolicy;
use crate::rollback::Reversal;
use crate::testing::{TestOperationLog, TestOperations, app_path_buf, app_path_bufs};
use crate::transfer::volume::watched_source::{Moment, WatchedSource};
use crate::types::{ConflictResolution, StoppedMoveFiles};
use crate::{OperationIntent, journal};
use cmdr_fs::app_path::PathArithmetic;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_operation_log::rollback::{RollbackReport, execute_rollback, rollback_operation};
use cmdr_operation_log::store::{open_read_connection, read_operation, read_operation_items};
use cmdr_operation_log::types::{EntryType, ExecutionStatus, Initiator, OpKind, OperationId, RollbackState};
use std::time::Duration;

const OP: &str = "op-sweep-stop";
/// How often a share that dropped is tried again.
const CADENCE: &[Duration] = &[Duration::from_millis(10)];

/// `x\` and accents stay out: these are about WHICH files go, not about their names.
const FILES: [(&str, &[u8]); 6] = [
    ("/loose.txt", b"loose"),
    ("/d/one.txt", b"one"),
    ("/d/sub1/two.txt", b"two"),
    ("/d/sub1/deep/three.txt", b"three"),
    ("/d/sub2/four.txt", b"four"),
    ("/d/sub2/five.txt", b"five"),
];

/// A move of `/loose.txt` and `/d` from `src` to the root of `dst`, journaled for real.
pub(super) struct MoveRun {
    engine: TestOperations,
    log: TestOperationLog,
    pub(super) memory: Arc<InMemoryVolume>,
    pub(super) source: Arc<WatchedSource>,
    pub(super) dest: Arc<InMemoryVolume>,
    pub(super) events: Arc<CollectorEventSink>,
}

impl MoveRun {
    pub(super) async fn of(batch: Option<usize>) -> Self {
        let log = TestOperationLog::opened("sweep-stop");
        let memory = Arc::new(InMemoryVolume::new("Src").with_space_info(1_000_000, 900_000));
        for folder in ["/d", "/d/sub1", "/d/sub1/deep", "/d/sub2"] {
            memory.create_directory(&app_path_buf(folder)).await.expect("a folder");
        }
        for (path, bytes) in FILES {
            memory.create_file(&app_path_buf(path), bytes).await.expect("a file");
        }
        Self {
            engine: TestOperations::journaling_into(&log),
            log,
            source: WatchedSource::batching(Arc::clone(&memory) as Arc<dyn Volume>, batch),
            memory,
            dest: Arc::new(InMemoryVolume::new("Dst").with_space_info(1_000_000, 900_000)),
            events: Arc::new(CollectorEventSink::new()),
        }
    }

    /// Runs the move, cancelled the moment removal `nth` is done.
    async fn cancelled_after(&self, nth: usize, on_clash: ConflictResolution) -> Result<(), WriteFailure> {
        self.watched(on_clash, move |state, moment| {
            if moment == (Moment::Removed { nth }) {
                state.intent().set_for_test(OperationIntent::Stopped);
            }
        })
        .await
    }

    /// Runs the move, telling `act` each time the sweep looks at an original or removes one.
    pub(super) async fn watched(
        &self,
        on_clash: ConflictResolution,
        act: impl Fn(&Arc<WriteOperationState>, Moment) + Send + Sync + 'static,
    ) -> Result<(), WriteFailure> {
        let mut state = self
            .engine
            .new_operation_state(Duration::ZERO)
            .with_journal_volumes(test_volume_id("src"), test_volume_id("dst"))
            .with_outage_policy(OutagePolicy {
                budget: Duration::from_secs(30),
                cadence: CADENCE,
                poll_every: Duration::from_millis(5),
                attempt_timeout: Duration::from_secs(1),
            });
        // One batch for the whole move, so every removal comes after every copy.
        state.barriers = cmdr_fs::durable::DeviceBarriers::with_interval(Duration::MAX);
        let state = Arc::new(state);
        let watched = Arc::downgrade(&state);
        self.source.watch(move |moment| {
            if let Some(state) = watched.upgrade() {
                act(&state, moment);
            }
        });
        journal::open_volume_op(
            state.scope(),
            &OperationId::from_wire(OP),
            OpKind::Move,
            Initiator::User,
            &test_volume_id("src"),
            Some(&test_volume_id("dst")),
            2,
        );
        let ended = move_volumes_with_progress(
            Arc::clone(&self.events) as Arc<dyn OperationEventSink>,
            &OperationId::from_wire(OP),
            &state,
            Arc::clone(&self.source) as Arc<dyn Volume>,
            &app_path_bufs(["/loose.txt", "/d"]),
            Arc::clone(&self.dest) as Arc<dyn Volume>,
            &app_path_buf("/"),
            &VolumeCopyConfig {
                conflict_resolution: on_clash,
                ..VolumeCopyConfig::default()
            },
        )
        .await;
        journal::finalize_op_recorded(
            state.scope(),
            OpKind::Move,
            journal::execution_status_from_error(ended.as_ref().err().map(|failure| &failure.error)),
            &state.endings,
        );
        ended
    }

    /// Every file `volume` holds, with its bytes.
    pub(super) async fn files_on(volume: &InMemoryVolume) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut stack = vec![app_path_buf("/")];
        while let Some(dir) = stack.pop() {
            for entry in volume.list_directory(&dir, None).await.expect("a listing") {
                let path = AppPath::from_listed_row(&entry.path.wire())
                    .expect("a row")
                    .into_owned();
                if entry.is_directory {
                    stack.push(path);
                    continue;
                }
                let mut stream = volume.open_read_stream(&path).await.expect("a stream");
                let mut bytes = Vec::new();
                while let Some(chunk) = stream.next_chunk().await {
                    bytes.extend(chunk.expect("a chunk"));
                }
                files.insert(path.wire().into_owned(), bytes);
            }
        }
        files
    }

    /// Where each journaled file came from and went.
    pub(super) fn journaled_files(&self) -> Vec<(String, String)> {
        let conn = open_read_connection(self.log.db()).expect("read conn");
        let detail = cmdr_operation_log::query::get_operation(&conn, &OperationId::from_wire(OP), 1_000, 0)
            .expect("read")
            .expect("the move is in the history");
        let mut files: Vec<_> = detail
            .items
            .iter()
            .filter(|item| item.entry_type == EntryType::File)
            .map(|item| {
                (
                    item.source_path.clone(),
                    item.dest_path.clone().expect("a move names where it went"),
                )
            })
            .collect();
        files.sort();
        files
    }

    /// Undoes it the way the app does: the gate decides, then the engine runs.
    pub(super) async fn undo(&self) -> RollbackReport {
        let volumes = FakeVolumes::default();
        volumes.register(&test_volume_id("src"), Arc::clone(&self.memory) as Arc<dyn Volume>);
        volumes.register(&test_volume_id("dst"), Arc::clone(&self.dest) as Arc<dyn Volume>);
        let writer = self.log.writer();
        let plan = rollback_operation(&volumes, writer, &OperationId::from_wire(OP), |_| Ok(()))
            .expect("a half-finished move can be undone");
        let reversal = Reversal::on(&self.engine, "sweep-stop-undo");
        execute_rollback(
            &volumes,
            writer,
            &plan.original,
            &plan.inverse_op_id,
            Initiator::User,
            reversal.runner(),
        )
        .await
    }
}

/// Puts `bytes` at `path`, over what's there.
pub(super) async fn save(volume: &InMemoryVolume, path: &str, bytes: &[u8]) {
    let path = app_path_buf(path);
    let _ = volume.delete(&path).await;
    volume.create_file(&path, bytes).await.expect("a save");
}

fn everything() -> BTreeMap<String, Vec<u8>> {
    FILES
        .into_iter()
        .map(|(path, bytes)| (path.to_string(), bytes.to_vec()))
        .collect()
}

/// Stopped after every possible removal in turn, one file at a time and in an object store's
/// batches: nothing goes after the stop, the history lists what went and nothing else, and the
/// undo brings exactly that home.
async fn a_cancel_anywhere_in_the_sweep_stops_there_and_undoes(part: usize) {
    for batch in [None, Some(1_000)] {
        for nth in (1 + part..).step_by(3) {
            let what = format!("batches of {batch:?}, stopped after removal {nth}");
            let run = MoveRun::of(batch).await;

            let ended = run.cancelled_after(nth, ConflictResolution::Stop).await;

            assert_eq!(
                run.source.files_removed_after(nth),
                Vec::<String>::new(),
                "{what}: no file goes after the cancel"
            );
            assert_eq!(
                MoveRun::files_on(&run.dest).await,
                everything(),
                "{what}: every landed copy stays, whole"
            );
            let left = MoveRun::files_on(&run.memory).await;
            let expected: Vec<(String, String)> = everything()
                .into_keys()
                .filter(|path| !left.contains_key(path))
                .map(|path| (path.clone(), path))
                .collect();
            assert_eq!(run.journaled_files(), expected, "{what}: the history lists what moved");

            let picked_left =
                u32::from(run.memory.exists(&app_path_buf("/d")).await) + u32::from(left.contains_key("/loose.txt"));
            assert_eq!(
                ended.is_ok(),
                picked_left == 0,
                "{what}: a cancel that came with the last original leaves the move done"
            );
            if ended.is_ok() {
                assert!(left.is_empty(), "{what}: only a move that took everything is done");
                if run.source.requests() < nth {
                    break;
                }
                continue;
            }
            assert!(
                matches!(
                    ended,
                    Err(WriteFailure {
                        error: WriteOperationError::Cancelled { .. },
                        ..
                    })
                ),
                "{what}"
            );
            {
                let cancelled = run.events.cancelled.lock_ignore_poison();
                assert_eq!(cancelled.len(), 1, "{what}");
                // The picked folder is one item, however little of it is left.
                assert_eq!(
                    cancelled[0].rollback.originals_still_in_place,
                    Some(OriginalsStillInPlace {
                        count: picked_left,
                        files: (!left.is_empty()).then_some(StoppedMoveFiles {
                            moved: expected.len() as u32,
                            left: left.len() as u32,
                        }),
                    }),
                    "{what}"
                );
                assert_eq!(cancelled[0].files_processed, expected.len(), "{what}");
            }
            {
                let conn = open_read_connection(run.log.db()).expect("read conn");
                let row = read_operation(&conn, &OperationId::from_wire(OP))
                    .expect("read")
                    .expect("the row");
                assert_eq!(row.execution_status, ExecutionStatus::Canceled, "{what}");
                assert_eq!(row.items_done, expected.len() as u64, "{what}: as many as it lists");
                assert_eq!(row.rollback_state, RollbackState::Rollbackable, "{what}");
                assert!(
                    read_operation_items(&conn, &OperationId::from_wire(OP), 1_000)
                        .expect("items")
                        .iter()
                        .all(|item| !item.overwrote),
                    "{what}"
                );
            }

            let report = run.undo().await;

            assert_eq!(report.skipped, 0, "{what}: the undo leaves nothing behind: {report:?}");
            assert_eq!(MoveRun::files_on(&run.memory).await, everything(), "{what}: all home");
        }
    }
}

/// In three parts, each every third removal: a move and its undo per removal is a lot for a slow
/// Windows machine in one test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_anywhere_in_the_sweep_part_0() {
    a_cancel_anywhere_in_the_sweep_stops_there_and_undoes(0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_anywhere_in_the_sweep_part_1() {
    a_cancel_anywhere_in_the_sweep_stops_there_and_undoes(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_anywhere_in_the_sweep_part_2() {
    a_cancel_anywhere_in_the_sweep_stops_there_and_undoes(2).await;
}

/// Stopped while the source is asked about an original, for each such ask in turn: the answer
/// comes, and the file it cleared stays all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_the_sweep_looks_takes_nothing_more() {
    for batch in [None, Some(1_000)] {
        for nth in 1.. {
            let what = format!("batches of {batch:?}, stopped at look {nth}");
            let run = MoveRun::of(batch).await;
            // The looks from the first removal on are the sweep's.
            let looks = Arc::new(std::sync::Mutex::new(0));
            let gone_by_then = Arc::new(std::sync::Mutex::new(None::<usize>));
            let (counted, noted, source) = (
                Arc::clone(&looks),
                Arc::clone(&gone_by_then),
                Arc::downgrade(&run.source),
            );

            let ended = run
                .watched(ConflictResolution::Stop, move |state, moment| {
                    let Some(source) = source.upgrade().filter(|source| source.requests() > 0) else {
                        return;
                    };
                    let mut looks = counted.lock_ignore_poison();
                    *looks += usize::from(moment == Moment::Looks);
                    if moment == Moment::Looks && *looks == nth {
                        *noted.lock_ignore_poison() = Some(source.requests());
                        state.intent().set_for_test(OperationIntent::Stopped);
                    }
                })
                .await;

            let Some(gone_by_then) = *gone_by_then.lock_ignore_poison() else {
                assert!(
                    nth > 3 && ended.is_ok(),
                    "{what}: the sweep did look, and then it ended"
                );
                break;
            };
            assert_eq!(
                run.source.files_removed_after(gone_by_then),
                Vec::<String>::new(),
                "{what}: no file goes after the cancel"
            );
            let left = MoveRun::files_on(&run.memory).await;
            let went: Vec<(String, String)> = everything()
                .into_keys()
                .filter(|path| !left.contains_key(path))
                .map(|path| (path.clone(), path))
                .collect();
            assert_eq!(run.journaled_files(), went, "{what}: the history lists what moved");
        }
    }
}

/// A file the merge landed beside a taken name (`one (1).txt`) goes home under its OWN name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renamed_landing_comes_home_under_its_own_name() {
    for nth in 1.. {
        let run = MoveRun::of(None).await;
        let theirs = app_path_buf("/d/one.txt");
        run.dest.create_directory(&app_path_buf("/d")).await.expect("a folder");
        run.dest.create_file(&theirs, b"theirs").await.expect("a file");

        let ended = run.cancelled_after(nth, ConflictResolution::Rename).await;
        if ended.is_ok() {
            break;
        }
        let left = MoveRun::files_on(&run.memory).await;
        for (source, dest) in run.journaled_files() {
            assert!(!left.contains_key(&source), "after {nth}: {source} went");
            assert_eq!(
                dest == "/d/one (1).txt",
                source == "/d/one.txt",
                "after {nth}: {source} went to {dest}"
            );
        }

        let report = run.undo().await;

        assert_eq!(report.skipped, 0, "after {nth}: {report:?}");
        assert_eq!(
            MoveRun::files_on(&run.memory).await,
            everything(),
            "after {nth}: all home"
        );
        assert_eq!(
            MoveRun::files_on(&run.dest).await.get("/d/one.txt").map(Vec::as_slice),
            Some(b"theirs".as_slice()),
            "after {nth}: the file that was there stays"
        );
    }
}

/// The source refuses one original in the middle of a folder: the move stops with that error, and
/// what went before it, or beside it in the same folder, is in the history and comes home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_inside_a_folder_undoes_what_went() {
    use super::super::faulty_volume::{FaultyOp, FaultyVolume};

    for refused in ["/d/one.txt", "/d/sub1/deep/three.txt", "/d/sub2/four.txt"] {
        let mut run = MoveRun::of(None).await;
        let faulty = FaultyVolume::wrapping(Arc::clone(&run.memory))
            .failing_call_at(
                FaultyOp::Delete,
                refused,
                1,
                VolumeError::PermissionDenied {
                    path: refused.to_string(),
                    raw_os_error: None,
                },
            )
            // Asked again by itself, it's refused again.
            .for_good()
            .arc();
        run.source = WatchedSource::batching(Arc::clone(&faulty) as Arc<dyn Volume>, None);

        let ended = run.watched(ConflictResolution::Stop, |_, _| {}).await;

        assert!(faulty.fault_fired(FaultyOp::Delete), "{refused}");
        assert!(
            matches!(&ended, Err(failure) if matches!(failure.error, WriteOperationError::SourceNotRemoved { .. })),
            "{refused}: {ended:?}"
        );
        let left = MoveRun::files_on(&run.memory).await;
        assert!(left.contains_key(refused));
        let went: Vec<(String, String)> = everything()
            .into_keys()
            .filter(|path| !left.contains_key(path))
            .map(|path| (path.clone(), path))
            .collect();
        assert_eq!(run.journaled_files(), went, "{refused}: each once, and nothing else");

        let report = run.undo().await;

        assert_eq!(report.skipped, 0, "{refused}: {report:?}");
        assert_eq!(
            MoveRun::files_on(&run.memory).await,
            everything(),
            "{refused}: all home"
        );
    }
}

/// A server that answers a removal with a fault of its own (S3's 500, after its retries) says
/// nothing about the file, so the history lists it: had it gone, only that row brings it home. It
/// hadn't here, and the undo finds its place taken and leaves both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_nobody_knows_the_end_of_is_in_the_history() {
    use super::super::faulty_volume::{FaultyOp, FaultyVolume};

    const UNKNOWN: &str = "/d/sub2/four.txt";
    let mut run = MoveRun::of(None).await;
    let fault = VolumeError::IoError {
        message: "simulated 500".into(),
        raw_os_error: None,
    };
    let faulty = FaultyVolume::wrapping(Arc::clone(&run.memory))
        .failing_call_at(FaultyOp::Delete, UNKNOWN, 1, fault)
        .for_good()
        .arc();
    run.source = WatchedSource::batching(Arc::clone(&faulty) as Arc<dyn Volume>, None);

    run.watched(ConflictResolution::Stop, |_, _| {})
        .await
        .expect_err("the fault ends the move");

    assert!(faulty.fault_fired(FaultyOp::Delete));
    let row = (UNKNOWN.to_string(), UNKNOWN.to_string());
    assert!(run.journaled_files().contains(&row), "{:?}", run.journaled_files());

    let report = run.undo().await;

    assert!(
        report
            .skips
            .iter()
            .any(|group| group.reason == SkipReason::RestoreTargetOccupied && group.count == 1),
        "{report:?}"
    );
    assert_eq!(MoveRun::files_on(&run.memory).await, everything(), "all home, once");
}

/// A Pause deep inside a folder, a save over an original it hasn't reached, a Resume, and the
/// move's end: the saved one stays, each other file is in the history once, and the undo puts
/// everything back without touching the save.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_and_a_resume_leave_a_history_that_undoes_whole() {
    use futures_util::FutureExt;

    const SAVED: &[u8] = b"saved again while it was paused";
    for nth in 1..=8 {
        let run = MoveRun::of(None).await;
        let memory = Arc::clone(&run.memory);
        let saved = Arc::new(std::sync::Mutex::new(None::<&'static str>));
        let noted = Arc::clone(&saved);
        let ended = run
            .watched(ConflictResolution::Stop, move |state, moment| {
                if moment != (Moment::Removed { nth }) {
                    return;
                }
                state.pause_gate.pause();
                // Whatever is still there, someone saves over it. Then the Resume comes, from a
                // thread of its own, as a click does.
                for (path, _) in FILES {
                    if memory.exists(&app_path_buf(path)).now_or_never() == Some(true) {
                        save(&memory, path, SAVED).now_or_never().expect("ready");
                        *noted.lock_ignore_poison() = Some(path);
                        break;
                    }
                }
                let gate = Arc::clone(&state.pause_gate);
                std::thread::spawn(move || gate.resume());
            })
            .await;

        let what = format!("paused after removal {nth}");
        assert!(ended.is_ok(), "{what}: {ended:?}");
        let saved = *saved.lock_ignore_poison();
        let expected: BTreeMap<String, Vec<u8>> = saved
            .map(|path| (path.to_string(), SAVED.to_vec()))
            .into_iter()
            .collect();
        assert_eq!(
            MoveRun::files_on(&run.memory).await,
            expected,
            "{what}: only the save stays"
        );

        let report = run.undo().await;

        assert_eq!(report.skipped, u64::from(saved.is_some()), "{what}: {report:?}");
        let mut home = everything();
        home.extend(expected);
        assert_eq!(
            MoveRun::files_on(&run.memory).await,
            home,
            "{what}: home, the save untouched"
        );
        let still_landed: Vec<String> = MoveRun::files_on(&run.dest).await.into_keys().collect();
        assert_eq!(
            still_landed,
            saved.map(String::from).into_iter().collect::<Vec<_>>(),
            "{what}: the moved bytes of the one whose place is taken stay where they landed"
        );
    }
}

/// Between the stop and the undo, someone makes a new file under a moved one's old name, and edits
/// another where it landed: the undo leaves both, overwrites nothing, and brings the rest home. An
/// undo is offered once: the second finds nothing it may do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_after_a_stop_overwrites_nothing_and_runs_once() {
    let run = MoveRun::of(None).await;
    // Everything went but one file.
    run.cancelled_after(7, ConflictResolution::Stop)
        .await
        .expect_err("it stops");
    let went = run.journaled_files();
    assert!(went.len() >= 3, "{went:?}");
    let (taken, edited) = (went[0].0.clone(), went[1].0.clone());
    run.memory
        .create_directory_all(app_path_buf(&taken).parent().expect("a folder"))
        .await
        .expect("its old folder");
    save(&run.memory, &taken, b"somebody's new file").await;
    save(&run.dest, &edited, b"edited since, and longer").await;
    let landed = MoveRun::files_on(&run.dest).await;

    let report = run.undo().await;

    let (at_home, at_dest) = (MoveRun::files_on(&run.memory).await, MoveRun::files_on(&run.dest).await);
    let mut skips: Vec<_> = report.skips.iter().map(|group| (group.reason, group.count)).collect();
    skips.retain(|(reason, _)| *reason != SkipReason::DirNotEmpty);
    assert_eq!(
        skips,
        [(SkipReason::Drift, 1), (SkipReason::RestoreTargetOccupied, 1)],
        "beside the folders that stay for them: {report:?}"
    );
    assert_eq!(at_home[&taken], b"somebody's new file");
    assert_eq!(at_dest[&taken], landed[&taken], "the moved one waits where it landed");
    assert_eq!(at_dest[&edited], b"edited since, and longer");
    assert!(!at_home.contains_key(&edited), "{at_home:?}");
    for (path, bytes) in everything() {
        if path != taken && path != edited {
            assert_eq!(at_home.get(&path), Some(&bytes), "{path} is home");
        }
    }
}

/// Names that look like Cmdr's own second copy: both sides hold `a.txt` and `a (1).txt`, so what
/// lands is named like neither. Each comes home under its own name, whenever the move stops.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn look_alike_names_never_trade_places() {
    for nth in 1.. {
        let run = MoveRun::of(None).await;
        save(&run.memory, "/d/a.txt", b"plain").await;
        save(&run.memory, "/d/a (1).txt", b"numbered").await;
        run.dest.create_directory(&app_path_buf("/d")).await.expect("a folder");
        save(&run.dest, "/d/a.txt", b"theirs").await;
        save(&run.dest, "/d/a (1).txt", b"theirs too").await;
        let (before, theirs) = (MoveRun::files_on(&run.memory).await, MoveRun::files_on(&run.dest).await);

        let ended = run.cancelled_after(nth, ConflictResolution::Rename).await;
        let done = match &ended {
            Ok(()) => true,
            Err(failure) => {
                assert!(
                    matches!(failure.error, WriteOperationError::Cancelled { .. }),
                    "after {nth}: {failure:?}"
                );
                false
            }
        };
        let report = run.undo().await;

        assert_eq!(report.skipped, 0, "after {nth}: {report:?}");
        assert_eq!(MoveRun::files_on(&run.memory).await, before, "after {nth}: all home");
        let at_dest = MoveRun::files_on(&run.dest).await;
        for (path, bytes) in theirs {
            assert_eq!(at_dest.get(&path), Some(&bytes), "after {nth}: {path} was there first");
        }
        if done {
            break;
        }
    }
}
