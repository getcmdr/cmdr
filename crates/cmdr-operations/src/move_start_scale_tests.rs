//! How long a same-disk move of a huge flat selection takes to START, and how
//! long a Cancel pressed right after the start takes to land (#1952). Ignored:
//! it builds 200,000 files, so it runs by hand, in a release build:
//!
//! `cargo test --release -p cmdr-operations --lib move_start_scale -- --ignored --nocapture --test-threads 1`
//!
//! `CMDR_SCALE_FILES` sets the count. Every log record is rendered and written
//! to a file the way the app's Debug file target does (a debug line per source
//! is a real cost there), and the `move start:` timing lines also go to stderr.
//! The engine journals into a real operation log, as the app's does (#1968).
#![cfg(unix)] // The local POSIX disk the starts run on.
#![expect(
    clippy::print_stderr,
    reason = "a by-hand harness: its numbers are what it's run for, on the terminal it's run in"
)]

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cmdr_fs::testing::TestDir;
use cmdr_operation_log::types::{Initiator, OperationId};

use super::conflict_slot::ArmedConflict;
use super::event_sinks::OperationEventSink;
use super::testing::{TestOperationLog, TestOperations, app_path_of, app_paths_of};
use super::types::{
    ConflictInfo, DryRunResult, ScanProgressEvent, WriteCancelledEvent, WriteCompleteEvent, WriteConflictResolvedEvent,
    WriteErrorEvent, WriteOperationConfig, WriteProgressEvent, WriteSettledEvent, WriteSourceItemDoneEvent,
};

fn file_count() -> usize {
    std::env::var("CMDR_SCALE_FILES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(200_000)
}

/// Renders every record, writes it to a file, and echoes the timing lines.
struct FileLogger(Mutex<std::io::BufWriter<std::fs::File>>);

impl log::Log for FileLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Debug
    }
    fn log(&self, record: &log::Record) {
        let line = format!("{} {} {}\n", record.level(), record.target(), record.args());
        if line.contains("move start:") || line.contains("preflight:") {
            eprint!("{line}");
        }
        let _ = self.0.lock().map(|mut out| out.write_all(line.as_bytes()));
    }
    fn flush(&self) {
        let _ = self.0.lock().map(|mut out| out.flush());
    }
}

fn install_logger() {
    static LOGGER: OnceLock<()> = OnceLock::new();
    LOGGER.get_or_init(|| {
        // allowed-fixed-temp-dir: a by-hand harness's log, read after the run, which a fixture dir would delete
        let path = std::env::temp_dir().join("cmdr-move-start-scale.log");
        let file = std::fs::File::create(&path).expect("the log file");
        let logger = Box::leak(Box::new(FileLogger(Mutex::new(std::io::BufWriter::new(file)))));
        log::set_logger(logger).expect("one logger");
        log::set_max_level(log::LevelFilter::Debug);
        eprintln!("full log: {}", path.display());
    });
}

/// When each milestone event arrived, measured from `start`.
struct Timings {
    start: Instant,
    first_progress: OnceLock<Duration>,
    first_item_done: OnceLock<Duration>,
    items_done: AtomicUsize,
    terminal: OnceLock<(Duration, &'static str)>,
    settled: OnceLock<Duration>,
}

impl Timings {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            first_progress: OnceLock::new(),
            first_item_done: OnceLock::new(),
            items_done: AtomicUsize::new(0),
            terminal: OnceLock::new(),
            settled: OnceLock::new(),
        }
    }
    fn end(&self, what: &'static str) {
        let _ = self.terminal.set((self.start.elapsed(), what));
    }
}

impl OperationEventSink for Timings {
    fn emit_progress(&self, _event: WriteProgressEvent) {
        let _ = self.first_progress.set(self.start.elapsed());
    }
    fn emit_complete(&self, _event: WriteCompleteEvent) {
        self.end("complete");
    }
    fn emit_cancelled(&self, _event: WriteCancelledEvent) {
        self.end("cancelled");
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        eprintln!("error: {event:?}");
        self.end("error");
    }
    fn emit_conflict(&self, _event: ArmedConflict) {}
    fn emit_conflict_resolved(&self, _event: WriteConflictResolvedEvent) {}
    fn emit_source_item_done(&self, _event: WriteSourceItemDoneEvent) {
        let _ = self.first_item_done.set(self.start.elapsed());
        self.items_done.fetch_add(1, Ordering::Relaxed);
    }
    fn emit_scan_progress(&self, _event: ScanProgressEvent) {}
    fn emit_scan_conflict(&self, _conflict: ConflictInfo) {}
    fn emit_dry_run_complete(&self, _result: DryRunResult) {}
    fn emit_settled(&self, _event: WriteSettledEvent) {
        let _ = self.settled.set(self.start.elapsed());
    }
}

/// `count` empty files in `big/`, and an empty `dest/`.
fn flat_folder(count: usize) -> (TestDir, Vec<PathBuf>, PathBuf) {
    let dir = TestDir::new("move_start_scale");
    let big = dir.join("big");
    let dest = dir.join("dest");
    std::fs::create_dir_all(&big).expect("source folder");
    std::fs::create_dir_all(&dest).expect("dest folder");
    let built = Instant::now();
    let files: Vec<PathBuf> = (0..count)
        .map(|i| {
            let path = big.join(format!("file-{i:06}.txt"));
            std::fs::File::create(&path).expect("a fixture file");
            path
        })
        .collect();
    // allowed-pluralize-noun: a by-hand harness's stderr, never user text
    eprintln!("fixture: {count} files in {:.1?}", built.elapsed());
    (dir, files, dest)
}

async fn wait_settled(timings: &Timings) {
    cmdr_fs::testing::wait_until_async(Duration::from_secs(600), "the move to settle", || {
        timings.settled.get().is_some()
    })
    .await;
}

fn report(label: &str, timings: &Timings, returned: Duration, cancel_at: Option<Duration>) {
    // The logger is leaked, so nothing flushes its buffer at exit.
    log::logger().flush();
    let ms = |d: Option<&Duration>| d.map_or("-".to_owned(), |d| format!("{:.0} ms", d.as_secs_f64() * 1000.0));
    let (terminal_at, terminal) = timings.terminal.get().copied().unwrap_or_default();
    eprintln!(
        "{label}: returned {}, first progress {}, first item done {}, {terminal} {}, settled {}, items done {}",
        ms(Some(&returned)),
        ms(timings.first_progress.get()),
        ms(timings.first_item_done.get()),
        ms(Some(&terminal_at)),
        ms(timings.settled.get()),
        timings.items_done.load(Ordering::Relaxed),
    );
    if let (Some(cancel_at), Some(settled)) = (cancel_at, timings.settled.get()) {
        eprintln!(
            "{label}: cancel landed {:.0} ms after it was pressed",
            (*settled - cancel_at).as_secs_f64() * 1000.0
        );
    }
}

/// An engine journaling into a real database, as the app's does: the journal
/// row per moved item is part of what a move costs.
fn engine() -> (TestOperations, TestOperationLog) {
    let log = TestOperationLog::new("move_start_scale_log");
    let engine = TestOperations::journaling_into(&log);
    engine.register_local_root();
    (engine, log)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "builds 200,000 files; run by hand in a release build"]
async fn move_start_scale_runs_to_the_end() {
    install_logger();
    let (_dir, files, dest) = flat_folder(file_count());
    let (engine, _log) = engine();
    let timings = Arc::new(Timings::new());
    let started = engine
        .move_files_start(
            Arc::clone(&timings) as Arc<dyn OperationEventSink>,
            app_paths_of(&files),
            app_path_of(&dest),
            WriteOperationConfig::default(),
            vec![],
            None,
            Initiator::User,
            None,
            None,
        )
        .await
        .expect("the move starts");
    let returned = timings.start.elapsed();
    let _ = started;
    wait_settled(&timings).await;
    report("full move", &timings, returned, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "builds 200,000 files; run by hand in a release build"]
async fn move_start_scale_cancelled_right_after_the_start() {
    install_logger();
    let (_dir, files, dest) = flat_folder(file_count());
    let (engine, _log) = engine();
    let timings = Arc::new(Timings::new());
    let started = engine
        .move_files_start(
            Arc::clone(&timings) as Arc<dyn OperationEventSink>,
            app_paths_of(&files),
            app_path_of(&dest),
            WriteOperationConfig::default(),
            vec![],
            None,
            Initiator::User,
            None,
            None,
        )
        .await
        .expect("the move starts");
    let returned = timings.start.elapsed();
    // The person presses Cancel 100 ms after the dialog shows.
    // allowed-test-sleep: the person's reaction time is the subject
    tokio::time::sleep(Duration::from_millis(100)).await;
    let cancel_at = timings.start.elapsed();
    engine.cancel_write_operation(&OperationId::from_wire(started.operation_id), false);
    wait_settled(&timings).await;
    report("cancelled move", &timings, returned, Some(cancel_at));
}
