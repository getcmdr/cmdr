//! What a launch does with a ledger file: the engine's one claim, which opens
//! the data dir's log, replays what an earlier run left, starts it over with
//! just that, and hands the leftovers to the sweep. The only code that reads a ledger file.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::host::{EngineHost, OperationErrorReport};
use super::super::sync_primitives::thread;
use super::log_writer::{LogWriter, OpenLog, open_as_it_is, open_holding};
use super::records::LineSpelling;
use super::{Ledger, Record, RecordedTemp, STORE_FILENAME, SweepHandle, TrackedItem, append, sweep, whole_log};
use cmdr_fs::log_private::LogPrivate;

/// Why [`Operations::claim_ledger`](super::super::Operations::claim_ledger) refused:
/// this engine already claimed its ledger. A second claim would replay the
/// first one's LIVE records and delete its temps mid-copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyClaimed;

impl super::super::Operations {
    /// Points this engine's in-flight ledger at `data_dir` and settles whatever
    /// an earlier run left behind: the one path that reads, starts over, or
    /// sweeps a ledger file, and it takes this engine's one claim.
    ///
    /// Call it once, at startup, on the engine the host installed, after the
    /// data dir is locked to this process (`instance_lock.rs`) and before any
    /// copy can start. ❌ Never on any other engine (a test's, a detached one,
    /// a duplicate that lost the install), and ❌ never inside `build()`.
    ///
    /// `None` (no data dir resolved) leaves the ledger unpersisted, recording
    /// into memory as every unclaimed engine's does, and raises an error
    /// report: the only unpersisted production path.
    ///
    /// Only the data-dir work happens inline. **The disk work goes to its own
    /// thread** (see [`SweepHandle`] for why nothing on the
    /// launch path waits on it): every record it acts on names a path of its own,
    /// so a new copy can start underneath it safely. Each stays in the log until
    /// it's settled, so a launch that ends early leaves the rest to the next one.
    /// A record naming a volume that isn't in the registry yet is held pending.
    pub fn claim_ledger(&self, data_dir: Option<&Path>) -> Result<SweepHandle, AlreadyClaimed> {
        if !self.stores().take_ledger_claim() {
            return Err(AlreadyClaimed);
        }
        let Some(data_dir) = data_dir else {
            self.host()
                .events()
                .error_report(OperationErrorReport::LedgerUnpersisted);
            return Ok(SweepHandle(None));
        };
        Ok(self.stores().ledger().init_and_sweep(data_dir, self.host_arc()))
    }

    /// Waits for every record this engine's ledger queued to reach the kernel,
    /// so the next launch's sweep can see it. The quit teardown's last act
    /// before the process ends.
    ///
    /// Records are written by the ledger's own thread a moment after they're
    /// queued, so without this a quit could end the process with the last few
    /// still in the queue. Bounded by [`FLUSH_WAIT`](super::FLUSH_WAIT): a wedged
    /// disk costs those records, never the quit. Deliberately NOT an `fsync`;
    /// see the `in_flight_temps` module docs on why a power loss is the
    /// directory scan's problem, not this ledger's.
    pub fn flush_in_flight_temps(&self) {
        self.stores().ledger().flush_log();
    }
}

impl Ledger {
    /// Opens `data_dir`'s log, started over with what it still claims, and settles
    /// that, the sweep running on `host`. Only a claim calls this (and the tests'
    /// `launch_in`, on a ledger of their own).
    pub(super) fn init_and_sweep(&self, data_dir: &Path, host: &Arc<EngineHost>) -> SweepHandle {
        // allowed-std-join: the app's own data dir
        let path = data_dir.join(STORE_FILENAME);
        let read = read_recorded(&path);
        // Before the open: a log that won't open is a ledger that couldn't
        // keep its records, ❌ never one that didn't mean to.
        self.store().keeps_a_log = true;
        let (recorded, unread) = match read {
            Ok(recorded) => (recorded, false),
            Err(e) => {
                log::warn!(target: "copy", "couldn't read the in-flight temp ledger, so the next launch tries again: {e}");
                (Vec::new(), true)
            }
        };

        // Started over, so a log never only grows. ❗ With every record still in it, ❌ never
        // empty: each goes once the sweep has settled it (`Ledger::retire_record`), so a
        // launch that dies in between leaves the next one everything that's still open.
        let contents = whole_log(&recorded);
        let opened = match unread {
            true => open_as_it_is(&path),
            false => open_holding(&path, &contents),
        };
        match opened {
            Ok(log) => match self.writer_on(log, path) {
                Ok(writer) => {
                    let mut store = self.store();
                    store.log = Some(writer);
                    store.logged_bytes = contents.len() as u64;
                    store.holds_unread_records = unread;
                }
                Err(e) => log::warn!(
                    target: "copy",
                    "couldn't start the in-flight temp ledger's writer: {e}. A copy interrupted this session \
                     will leave its leftovers for the next transfer into that directory to reap."
                ),
            },
            Err(e) => log::warn!(
                target: "copy",
                "couldn't open the in-flight temp ledger at {}: {e}. A copy interrupted this session will \
                 leave its leftovers for the next transfer into that directory to reap.",
                LogPrivate::file_path(&path)
            ),
        }

        if recorded.is_empty() {
            return SweepHandle(None);
        }

        self.store().recorded.extend(recorded.iter().cloned());
        // Split by path space. The local ones this thread can act on directly; a
        // volume's can only be reached once that volume is registered, which at
        // this point in the launch it usually isn't.
        let (on_volumes, locals): (Vec<Record>, Vec<Record>) =
            recorded.into_iter().partition(|record| record.volume_id().is_some());
        if !on_volumes.is_empty() {
            self.defer(on_volumes);
            self.ensure_arrival_listener(host);
        }

        let ledger = self.clone();
        let host = Arc::clone(host);
        match thread::Builder::new()
            .name("cmdr-temp-sweep".to_string())
            .spawn(move || sweep::persisted_orphans(&ledger, &host, &locals))
        {
            Ok(sweep) => SweepHandle(Some(sweep)),
            Err(e) => {
                log::warn!(target: "copy", "couldn't start the orphaned-leftover sweep: {e}");
                SweepHandle(None)
            }
        }
    }

    /// The writer of the log just opened at `path`.
    fn writer_on(&self, log: OpenLog, path: PathBuf) -> std::io::Result<LogWriter> {
        #[cfg(feature = "fuzzing")]
        if let Some(tape) = self.store().tape.take() {
            // What the file really holds now, so the tape can't be better than it.
            tape.start_over(cmdr_fs::disk::read(&path)?);
            return Ok(LogWriter::on_tape(tape));
        }
        LogWriter::spawn(log, path)
    }

    /// Keeps `records` in the ledger, and holds the ones with a volume to wait for.
    ///
    /// A record the sweep couldn't act on has to outlive the launch that replayed it, or a NAS
    /// orphan is forgotten by the one ledger that knew about it. A LOCAL record isn't held pending:
    /// nothing is going to arrive for it, so the next launch is when it gets another look.
    pub(super) fn defer(&self, records: Vec<Record>) {
        let mut store = self.store();
        for record in records {
            // One that's recorded is in the log already.
            if store.recorded.insert(record.clone()) {
                append(&mut store, record.add_op(), &record);
            }
            if record.volume_id().is_some() {
                store.pending.insert(record);
            }
        }
    }
}

/// Replays the log and returns what an earlier session left behind.
///
/// A missing file is the normal clean-exit case. ❗ One that's there and won't read is an error, ❌
/// never an empty log: what it holds is unknown, so nothing may write over it. A
/// line that doesn't parse is skipped rather than aborting the replay — the
/// last one can be a torn `write` from the process dying, which is exactly the
/// case this whole ledger exists for. An op byte from a NEWER build is skipped
/// the same way, which is what lets a rollback forget those records instead of
/// acting on them with the wrong rules.
pub(super) fn read_recorded(path: &Path) -> std::io::Result<Vec<Record>> {
    match cmdr_fs::disk::read(path) {
        Ok(contents) => Ok(replay(&contents)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// The records a log holding `contents` still claims. ❗ Text line by line, ❌ never as a whole: a line
/// a full disk cut inside a letter is no text, and would take every other record with it.
pub(super) fn replay(contents: &[u8]) -> Vec<Record> {
    let mut live: BTreeSet<Record> = BTreeSet::new();
    let lines = contents.split(|byte| *byte == b'\n');
    for line in lines.filter_map(|line| std::str::from_utf8(line).ok()) {
        let Some((op, encoded)) = line.split_at_checked(1) else {
            continue;
        };
        // A tagged line is this build's, an untagged one an earlier build's (`LineSpelling`).
        let (spelling, json) = LineSpelling::of_line(encoded);
        let record = match op {
            "+" | "-" => RecordedTemp::from_line(json, spelling).map(Record::Legacy),
            "A" | "a" => TrackedItem::from_line(json, spelling).map(Record::Tracked),
            _ => None,
        };
        let Some(record) = record else {
            continue;
        };
        if op == "+" || op == "A" {
            live.insert(record);
        } else {
            live.remove(&record);
        }
    }
    live.into_iter().collect()
}
