//! ❗ The app dies, or the drive goes, at any step of a batch rename or of its undo. After the
//! next launch, or once the drive is back, no item is under a rotation's private name, none is
//! lost or replaced, and the person was told which one got its name back. Undoing the rename
//! afterwards takes home what the history knows, and claims nothing else.

use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::root_volume_id;
use std::path::{Path, PathBuf};

use cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX;
use cmdr_operation_log::OperationLog;
use cmdr_operation_log::rollback::execute_rollback;
use cmdr_operation_log::store::read_operation_items;
use cmdr_operation_log::types::OperationId;

use super::dying_drive::{DyingDrive, no_answer};
use super::stuck_undo_tests::{assert_each_is_findable, case_changes, cycles, swaps};
use super::*;
use crate::Operations;
use crate::rollback::UndoReport;

/// The ledger's file in the app's data folder.
const LEDGER: &str = "in-flight-temps.log";

/// Whether the drive is there when the app starts again, or comes back later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drive {
    ThereAtLaunch,
    BackLater,
}

/// Where the drive is after a death. The state one leaves right after a step is the one the next
/// leaves right before its own, so each of the two ways of dying takes one.
fn drive_after(made: bool) -> Drive {
    match made {
        true => Drive::ThereAtLaunch,
        false => Drive::BackLater,
    }
}

/// The app that dies: its engine, its history, and the data folder it leaves behind.
struct FirstApp<'a> {
    engine: TestOperations,
    /// ❗ One history for all of a test's apps, which run one after the other: making its
    /// database is most of what a cell costs on Windows.
    log: &'a TestOperationLog,
    /// What was on disk as it died, ❗ copied in that very moment: a line still queued is lost.
    left: TestDir,
    _data: TestDir,
}

impl<'a> FirstApp<'a> {
    fn on(drive: &Arc<DyingDrive>, log: &'a TestOperationLog) -> Self {
        let engine = TestOperations::journaling_into(log);
        let data = TestDir::new("cut-off-data");
        let left = TestDir::new("cut-off-left");
        engine.claim_ledger(Some(&data)).expect("the first claim").wait();
        engine
            .volumes()
            .register(&test_volume_id(DRIVE), Arc::clone(drive) as Arc<dyn Volume>);
        let (ledger, kept) = (data.join(LEDGER), left.join(LEDGER));
        drive.on_death(move || {
            std::fs::copy(&ledger, &kept).expect("the ledger is there");
        });
        Self {
            engine,
            log,
            left,
            _data: data,
        }
    }

    async fn start(&self, rows: Vec<BulkRenameRow>, events: &Arc<CollectorEventSink>) -> String {
        self.engine
            .start_renames(events.clone(), test_volume_id(DRIVE), rows, Initiator::User, None)
            .await
            .expect("the batch starts")
            .operation
            .operation_id
    }

    /// The next launch, in the app's own order: the leftover ledger, then the history. Answers
    /// once every leftover is settled.
    async fn next_launch(&self, volume: &Arc<InMemoryVolume>, drive: Drive) -> NextApp {
        self.log.writer().flush_blocking().expect("the journal drains");
        let log = OperationLog::detached();
        let builder_log = log.clone();
        let engine = TestOperations::with(|builder| builder.operation_log(builder_log));
        let register = || {
            engine
                .volumes()
                .register(&test_volume_id(DRIVE), Arc::clone(volume) as Arc<dyn Volume>)
        };
        if drive == Drive::ThereAtLaunch {
            register();
        }
        engine.claim_ledger(Some(&self.left)).expect("the claim").wait();
        log.open(self.log.db(), &|_| None).expect("the history opens");
        if drive == Drive::BackLater {
            register();
        }
        let app = NextApp { engine, log };
        app.settled_every_leftover().await;
        app
    }
}

struct NextApp {
    engine: TestOperations,
    log: OperationLog,
}

impl NextApp {
    async fn settled_every_leftover(&self) {
        no_leftovers(&self.engine).await;
    }

    /// What the person was told: `(before, now)` per item.
    fn told(&self) -> Vec<(String, String)> {
        told(&self.engine)
    }

    async fn undo(&self, operation: &str) -> UndoReport {
        undo(&self.engine, operation).await
    }
}

async fn no_leftovers(engine: &Operations) {
    wait_until_async(WAIT, "the ledger to have settled everything", || {
        engine.stores().ledger().live_paths().is_empty()
    })
    .await;
}

fn told(engine: &TestOperations) -> Vec<(String, String)> {
    let told = engine.events().renamed_items_back.lock_ignore_poison();
    told.iter()
        .map(|item| (item.name_before.clone(), item.name_now.clone()))
        .collect()
}

async fn undo(engine: &Operations, operation: &str) -> UndoReport {
    let sink: Arc<dyn OperationEventSink> = Arc::new(CollectorEventSink::new());
    engine
        .undo_operations(&[OperationId::from_wire(operation)], Initiator::User, sink)
        .await
}

fn hidden(held: &[String]) -> Option<&String> {
    held.iter().find(|entry| entry.starts_with(BULK_RENAME_TEMP_PREFIX))
}

/// Who an entry of [`holds`] is.
fn who(entry: &str) -> &str {
    entry.split_once('=').expect("name=was").1
}

/// Every item of `batch` is there once, under its old name, its new one, or a recovered one.
fn assert_all_there(batch: &Batch, held: &[String], what: &str) {
    assert_eq!(hidden(held), None, "{what}: hidden: {held:?}");
    let recovered: Vec<&String> = held.iter().filter(|entry| entry.contains(" (recovered)")).collect();
    assert!(recovered.len() <= 1, "{what}: {held:?}");
    let named: Vec<String> = held
        .iter()
        .map(|entry| match entry.contains(" (recovered)") {
            true => format!("{0}={0}", who(entry)),
            false => entry.clone(),
        })
        .collect();
    assert_each_is_findable(batch, &named, what);
}

/// The person hears of the item that was hidden as the app died, and of nothing else.
fn assert_told(told: &[(String, String)], stuck: Option<&String>, held: &[String], what: &str) {
    match stuck {
        None => assert_eq!(told, [], "{what}: told of nothing that happened"),
        Some(stuck) => {
            let [(_, now)] = told else {
                panic!("{what}: one item, one notice: {told:?}");
            };
            let entry = format!("{now}={}", who(stuck));
            assert!(held.contains(&entry), "{what}: told {told:?}, but it holds {held:?}");
        }
    }
}

/// Runs `batch` on a drive that dies at its first rename, on a fresh one that dies at its
/// second, and so on until one survives. How many deaths left an item hidden.
async fn die_at_every_step(batch: &Batch, made: bool) -> usize {
    let drive_is = drive_after(made);
    let log = TestOperationLog::opened("cut-off");
    let mut were_hidden = 0;
    for at_rename in 1.. {
        let what = format!(
            "{}, died at rename {at_rename} (made: {made}), {drive_is:?}",
            batch.label
        );
        let volume = seeded(Renames::InOneCall, batch.before).await;
        let drive = Arc::new(DyingDrive::over(&volume));
        let app = FirstApp::on(&drive, &log);
        let rows = rows(volume.as_ref(), batch.renames).await;
        let events = Arc::new(CollectorEventSink::new());
        drive.dies_at(at_rename, made);
        let operation = app.start(rows, &events).await;
        let outlived = tokio::select! {
            () = settled(&events) => true,
            () = drive.died() => false,
        };
        if outlived {
            assert_eq!(holds(&volume).await, batch.after, "{what}");
            assert_eq!(
                told(&app.engine),
                [],
                "{what}: a rename that went through says nothing new"
            );
            return were_hidden;
        }
        let at_death = holds(&volume).await;
        let stuck = hidden(&at_death);
        were_hidden += usize::from(stuck.is_some());

        let next = app.next_launch(&volume, drive_is).await;

        let held = holds(&volume).await;
        assert_all_there(batch, &held, &what);
        assert_told(&next.told(), stuck, &held, &what);
        // So few steps were all still in memory: the history has none of them, says so, and
        // moves nothing.
        let report = next.undo(&operation).await;
        assert_eq!((report.restored, report.skipped), (0, 0), "{what}: {report:?}");
        assert_eq!(holds(&volume).await, held, "{what}: after undo");
    }
    unreachable!("a batch has an end")
}

/// [`die_at_every_step`] for the undo of a `batch` that went through.
async fn die_at_every_step_of_the_undo(batch: &Batch, made: bool) -> usize {
    let drive_is = drive_after(made);
    let log = TestOperationLog::opened("cut-off");
    let mut were_hidden = 0;
    for at_rename in 1.. {
        let what = format!(
            "{}, its undo died at rename {at_rename} (made: {made}), {drive_is:?}",
            batch.label
        );
        let volume = seeded(Renames::InOneCall, batch.before).await;
        let before = holds(&volume).await;
        let drive = Arc::new(DyingDrive::over(&volume));
        let app = FirstApp::on(&drive, &log);
        let rows = rows(volume.as_ref(), batch.renames).await;
        let events = Arc::new(CollectorEventSink::new());
        let operation = app.start(rows, &events).await;
        settled(&events).await;
        let writer = app.log.writer();
        writer.flush_blocking().expect("the journal drains");
        let conn = open_read_connection(app.log.db()).expect("a read connection");
        let row = read_operation(&conn, &OperationId::from_wire(&operation))
            .expect("read")
            .expect("a row");
        let id = OperationId::from_wire(&operation);
        writer
            .set_rollback_state(&id, RollbackState::RollingBack)
            .expect("rolling back");
        let reversal = crate::rollback::Reversal::on(&app.engine, "dying");
        drive.dies_at(at_rename, made);
        let inverse = cmdr_operation_log::new_operation_id();
        let outlived = tokio::select! {
            _ = execute_rollback(&**app.engine.volumes(), writer, &row, &inverse, Initiator::User, reversal.runner()) => true,
            () = drive.died() => false,
        };
        if outlived {
            return were_hidden;
        }
        let at_death = holds(&volume).await;
        let stuck = hidden(&at_death);
        were_hidden += usize::from(stuck.is_some());

        let next = app.next_launch(&volume, drive_is).await;

        let held = holds(&volume).await;
        assert_all_there(batch, &held, &what);
        assert_told(&next.told(), stuck, &held, &what);
        // ❗ The next undo finishes, whatever name the item got: two folders that are home
        // already never swap again.
        let report = next.undo(&operation).await;
        assert_eq!(holds(&volume).await, before, "{what}: {report:?}");
        assert_eq!(report.skipped, 0, "{what}: {report:?}");
        let conn = open_read_connection(app.log.db()).expect("a read connection");
        let row = read_operation(&conn, &OperationId::from_wire(&operation))
            .expect("read")
            .expect("a row");
        assert_eq!(row.rollback_state, RollbackState::RolledBack, "{what}");
    }
    unreachable!("an undo has an end")
}

/// One module per batch, with a test per way to die, of the rename and of its undo: together they
/// would outlast the time a test may take on Windows. On Linux a change of case is one rename, so
/// nothing is ever hidden there (`rename/bulk/case_only_tests.rs` covers its two steps).
macro_rules! cut_off_at_every_step_of {
    ($($name:ident: $batch:expr, hides $hides:expr;)*) => {$(
        mod $name {
            use super::*;

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn before_a_step_hides_nothing() {
                assert_eq!(die_at_every_step(&$batch, false).await, $hides);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn after_a_step_hides_nothing() {
                assert_eq!(die_at_every_step(&$batch, true).await, $hides);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn before_a_step_of_its_undo_hides_nothing_and_the_next_undo_finishes() {
                assert_eq!(die_at_every_step_of_the_undo(&$batch, false).await, $hides);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn after_a_step_of_its_undo_hides_nothing_and_the_next_undo_finishes() {
                assert_eq!(die_at_every_step_of_the_undo(&$batch, true).await, $hides);
            }
        }
    )*};
}

/// How many deaths catch the item of one change of case on its private name.
const CASE: usize = if cfg!(target_os = "linux") { 0 } else { 1 };

cut_off_at_every_step_of! {
    a_change_of_case_of_a_folder_and_a_file: case_changes()[0], hides 2 * CASE;
    a_change_of_case_beside_another_rename: case_changes()[1], hides CASE;
    a_swap_of_a_folder_and_a_file: swaps()[0], hides 2;
    a_swap_of_two_folders: swaps()[1], hides 2;
    a_three_way_cycle: cycles()[0], hides 3;
}

/// ❗ The drive goes at any step of the rename and is back later in the same run: the item gets
/// a name without a restart, and undoing the rename, whose steps the history has this time,
/// takes everything home.
async fn the_drive_goes_at_every_step(batch: &Batch) {
    let log = TestOperationLog::opened("cut-off");
    let mut were_hidden = 0;
    for made in [false, true] {
        for at_rename in 1.. {
            let what = format!("{}, left at rename {at_rename} (made: {made})", batch.label);
            let volume = seeded(Renames::InOneCall, batch.before).await;
            let before = holds(&volume).await;
            let drive = Arc::new(DyingDrive::over(&volume));
            let app = FirstApp::on(&drive, &log);
            let rows = rows(volume.as_ref(), batch.renames).await;
            let events = Arc::new(CollectorEventSink::new());
            drive.leaves_at(at_rename, made);
            let operation = app.start(rows, &events).await;
            settled(&events).await;
            if !drive.is_gone() {
                break;
            }
            let gone_with = holds(&volume).await;
            let stuck = hidden(&gone_with);
            were_hidden += usize::from(stuck.is_some());

            drive.lives_on();
            app.engine.volumes().reconnected(&test_volume_id(DRIVE));
            no_leftovers(&app.engine).await;

            let held = holds(&volume).await;
            assert_all_there(batch, &held, &what);
            assert_told(&told(&app.engine), stuck, &held, &what);
            app.log.writer().flush_blocking().expect("the journal drains");
            let conn = open_read_connection(app.log.db()).expect("a read connection");
            let row = read_operation(&conn, &OperationId::from_wire(&operation))
                .expect("read")
                .expect("a row");
            if gone_with != before {
                let nothing = Some(NotRollbackableReason::NothingToUndo);
                assert_ne!(row.not_rollbackable_reason, nothing, "{what}: it left {gone_with:?}");
            }
            let report = undo(&app.engine, &operation).await;
            let after = holds(&volume).await;
            if made {
                // The drive made one rename it never said so about, so the history lacks it.
                assert_all_there(batch, &after, &format!("{what}, undone: {report:?}"));
            } else {
                assert_eq!(after, before, "{what}: {report:?}");
            }
        }
    }
    assert!(were_hidden >= 4, "too few to prove much: {were_hidden}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_that_goes_in_a_swap_and_comes_back_hides_nothing_and_undo_goes_home() {
    the_drive_goes_at_every_step(&swaps()[1]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_that_goes_in_a_cycle_and_comes_back_hides_nothing_and_undo_goes_home() {
    the_drive_goes_at_every_step(&cycles()[0]).await;
}

/// ❗ What's at the new name after a rename whose answer was lost is the item itself, so the row
/// never says that something else has the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_whose_answer_was_lost_is_never_called_a_taken_name() {
    let log = TestOperationLog::opened("cut-off");
    // The second is a server asked again after the drop, the third a share the OS mounted.
    let answers: [fn() -> VolumeError; 3] = [
        no_answer,
        || VolumeError::NotFound("a".into()),
        || VolumeError::IoError {
            message: "the host is down".into(),
            raw_os_error: OsErrorClass::HostDown
                .host_code()
                .or(OsErrorClass::TimedOut.host_code()),
        },
    ];
    // (the new name, which of its renames is the last one)
    let names = [("b", 1), ("A", CASE + 1)];
    for ((to, last), reads_as) in names.into_iter().flat_map(|name| answers.map(|answer| (name, answer))) {
        let volume = seeded(Renames::InOneCall, &["a"]).await;
        let drive = Arc::new(DyingDrive::over(&volume));
        let app = FirstApp::on(&drive, &log);
        let rows = rows(volume.as_ref(), &[("a", to)]).await;
        let events = Arc::new(CollectorEventSink::new());
        drive.blinks_at(last, reads_as);
        app.start(rows, &events).await;
        settled(&events).await;
        assert_eq!(holds(&volume).await, [format!("{to}=a")]);
        let complete = events.complete.lock_ignore_poison();
        let reasons: Vec<_> = complete[0].skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
        assert_eq!(reasons, [(SkipReason::Failed, 1)], "to {to}");
    }
}

/// The history writes every 512 steps down, so a long batch that dies has the start of a swap
/// in there and not its end. ❗ The step that gave the item its name joins them, and undo then
/// swaps the two back; where the step before it is lost too, it says it couldn't, and hides
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn undoing_a_long_batch_that_died_inside_a_swap_goes_home_or_says_it_cant() {
    for (others, knows_both) in [(510_usize, true), (511, false)] {
        let what = format!("a swap, with this many before it: {others}");
        let volume = seeded(Renames::InOneCall, &["a", "b"]).await;
        let mut renames = vec![("a".to_string(), "b".to_string()), ("b".to_string(), "a".to_string())];
        for index in 0..others {
            let name = format!("x{index}");
            let path = at(&format!("/d/{name}"));
            volume.create_file(&path, name.as_bytes()).await.expect("seed");
            renames.push((name, format!("y{index}")));
        }
        let before = holds(&volume).await;
        let drive = Arc::new(DyingDrive::over(&volume));
        let log = TestOperationLog::opened("cut-off");
        let app = FirstApp::on(&drive, &log);
        let named: Vec<(&str, &str)> = renames.iter().map(|(from, to)| (from.as_str(), to.as_str())).collect();
        let rows = rows(volume.as_ref(), &named).await;
        let events = Arc::new(CollectorEventSink::new());
        // Right before the last step of the swap, which runs last.
        drive.dies_at(others + 3, false);
        let operation = app.start(rows, &events).await;
        drive.died().await;

        let next = app.next_launch(&volume, Drive::ThereAtLaunch).await;

        assert_eq!(next.told(), [("a".to_string(), "b".to_string())], "{what}");
        let held = holds(&volume).await;
        assert_eq!(held[..2], ["a=b", "b=a"], "{what}: the swap is done");
        let conn = open_read_connection(app.log.db()).expect("a read connection");
        let items = read_operation_items(&conn, &OperationId::from_wire(&operation), 1_000).expect("the rows");
        let last = items.last().expect("rows");
        assert!(
            last.source_name.starts_with(BULK_RENAME_TEMP_PREFIX),
            "{what}: {last:?}"
        );
        assert_eq!(last.dest_name.as_deref(), Some("b"), "{what}");

        let report = next.undo(&operation).await;

        if knows_both {
            assert_eq!(holds(&volume).await, before, "{what}: {report:?}");
            assert_eq!(report.skipped, 0, "{what}: {report:?}");
        } else {
            let after = holds(&volume).await;
            assert_eq!(after[..2], ["a=b", "b=a"], "{what}: {report:?}");
            assert_eq!(report.skipped, 1, "{what}: {report:?}");
        }
        assert!(next.log.writer().is_some(), "{what}");
    }
}

/// ❗ Without a record there's no step: a data folder that takes no more lines keeps a swap from
/// starting, and every item stays where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swap_that_cant_be_written_down_doesnt_start() {
    let volume = seeded(Renames::InOneCall, &["a", "b", "x"]).await;
    let drive = Arc::new(DyingDrive::over(&volume));
    let log = TestOperationLog::opened("cut-off");
    let app = FirstApp::on(&drive, &log);
    app.engine.stores().ledger().loses_its_log();
    let rows = rows(volume.as_ref(), &[("a", "b"), ("b", "a"), ("x", "y")]).await;
    let events = Arc::new(CollectorEventSink::new());

    app.start(rows, &events).await;
    settled(&events).await;

    assert_eq!(holds(&volume).await, ["a=a", "b=b", "y=x"]);
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 2);
    assert_eq!(told(&app.engine), []);
}

/// The app dies on the startup disk as it announces a write, which it does right before each
/// step, twice (where from, where to).
struct DyingWrites {
    left: std::sync::atomic::AtomicUsize,
    ledger: PathBuf,
    kept: PathBuf,
    died: tokio::sync::Notify,
}

impl crate::host::OwnWrites for DyingWrites {
    fn announce(&self, _path: &Path) {
        if self.left.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) != 1 {
            return;
        }
        std::fs::copy(&self.ledger, &self.kept).expect("the ledger is there");
        self.died.notify_one();
        loop {
            std::thread::park();
        }
    }
}

/// ❗ The same on the startup disk, whose engine is another one: the next launch gives the item
/// its name before any drive is there, and says so, though the disk has no name to say.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn on_the_startup_disk_a_rename_cut_off_at_any_step_hides_nothing() {
    let mut were_hidden = 0;
    for batch in case_changes().iter().chain(swaps()).chain(cycles()) {
        for at_step in 1.. {
            let what = format!("{}, died before step {at_step}", batch.label);
            let dir = TestDir::new("cut_off_disk");
            seed_on_disk(&dir, batch.before);
            let (data, left) = (TestDir::new("cut-off-data"), TestDir::new("cut-off-left"));
            let dying = Arc::new(DyingWrites {
                left: (2 * at_step - 1).into(),
                ledger: data.join(LEDGER),
                kept: left.join(LEDGER),
                died: tokio::sync::Notify::new(),
            });
            let writes = Arc::clone(&dying);
            let engine = TestOperations::with(|builder| builder.own_writes(writes));
            engine.register_local_root();
            engine.claim_ledger(Some(&data)).expect("the first claim").wait();
            let events = Arc::new(CollectorEventSink::new());
            engine
                .start_renames(
                    events.clone(),
                    root_volume_id(),
                    rows_on_disk(&dir, batch.renames),
                    Initiator::User,
                    None,
                )
                .await
                .expect("the batch starts");
            let outlived = tokio::select! {
                () = settled(&events) => true,
                () = dying.died.notified() => false,
            };
            if outlived {
                assert_eq!(held_on_disk(&dir), batch.after, "{what}");
                assert_eq!(told(&engine), [], "{what}: a rename that went through says nothing new");
                break;
            }
            let at_death = held_on_disk(&dir);
            let stuck = hidden(&at_death);
            were_hidden += usize::from(stuck.is_some());

            let next = TestOperations::new();
            next.claim_ledger(Some(&left)).expect("the claim").wait();

            let held = held_on_disk(&dir);
            assert_all_there(batch, &held, &what);
            assert_told(&told(&next), stuck, &held, &what);
        }
    }
    assert!(were_hidden >= 7, "too few to prove much: {were_hidden}");
}

/// The drive is pulled from under a mounted folder and plugged in at another place: its record
/// names no place, only the drive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mounted_drives_record_is_the_drives_own() {
    let dir = TestDir::new("cut_off_mounted");
    let (data, left) = (TestDir::new("cut-off-data"), TestDir::new("cut-off-left"));
    seed_on_disk(&dir, &["a", "b"]);
    let dying = Arc::new(DyingWrites {
        left: 3.into(),
        ledger: data.join(LEDGER),
        kept: left.join(LEDGER),
        died: tokio::sync::Notify::new(),
    });
    let writes = Arc::clone(&dying);
    let engine = TestOperations::with(|builder| builder.own_writes(writes));
    engine.volumes().register(
        &test_volume_id("mounted-drive"),
        crate::host::testing::scratch_disk_root(),
    );
    engine.claim_ledger(Some(&data)).expect("the first claim").wait();
    let rows = rows_on_disk(&dir, &[("a", "b"), ("b", "a")]);
    let events = Arc::new(CollectorEventSink::new());
    engine
        .start_renames(
            events.clone(),
            test_volume_id("mounted-drive"),
            rows,
            Initiator::User,
            None,
        )
        .await
        .expect("the batch starts");
    dying.died.notified().await;
    assert!(hidden(&held_on_disk(&dir)).is_some());
    let line = std::fs::read_to_string(left.join(LEDGER)).expect("the ledger");
    assert!(line.contains("\"mount\"") && line.contains("mounted-drive"), "{line}");

    let next = TestOperations::new();
    next.claim_ledger(Some(&left)).expect("the claim").wait();
    assert!(hidden(&held_on_disk(&dir)).is_some(), "it waits for its drive");
    next.volumes().register(
        &test_volume_id("mounted-drive"),
        crate::host::testing::scratch_disk_root(),
    );
    no_leftovers(&next).await;

    assert_eq!(held_on_disk(&dir), ["a=a", "b=b"]);
    assert_eq!(told(&next), [("a".to_string(), "a".to_string())]);
}
