//! Runs a [`Program`] end to end on the real disk: a scratch folder and an
//! engine of its own, then each step through the same managed start a click
//! reaches, waited on until it settles, and judged by the step oracle against
//! what the disk held before and after it. Why each choice: `DETAILS.md`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::UnreadableFolder;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{DEFAULT_VOLUME_ID, VolumeId, root_volume_id};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::super::judge::Terminal;
use super::super::picks::pick_from;
use super::super::run::{alone_with_ordered_names, canonical};
use super::super::sink::{EventLog, StepSink};
use super::fence::{Fence, assert_links_stay_inside};
use super::fenced_volume::FencedVolume;
use super::program::{Cancel, Fault, Program, Step, StepKind};
use super::world::{CLEANED_BY, DISK, Disk};
use crate::Operations;
use crate::conflict_slot::ArmedConflict;
use crate::host::testing::{FakeVolumes, PaneOrderListings, RecordingEngineEvents};
use crate::host::{OperationEventSink, SinkDecorator};
use crate::testing::TestOperationLog;
use crate::transfer::volume::messages::NEVER_SETTLED;
use crate::transfer::volume::{
    Leniency, Node, ProgramWatch, Snapshot, StepAct, Transfer, UndoTransferAct, assert_step_was_safe,
};
use crate::types::{
    VolumeCopyConfig, WriteOperationError, WriteOperationStartResult, WriteProgressEvent, WriteSourceItemDoneEvent,
};

/// How often a settle wait looks whether the operation is still there at all.
const LOOK: Duration = Duration::from_millis(20);

/// How long a transfer may run before it counts as stuck. Far past any real
/// step (nextest's own cap comes first in the suite), so a slow machine never meets it.
const STUCK: Duration = Duration::from_secs(60);

/// What one program did.
#[derive(Debug)]
pub(super) struct Ran {
    pub(super) steps: Vec<StepRecord>,
    /// Every moment, every event, and what the disk held at the end, with the scratch folder's
    /// own path and every id replaced: two runs of one program read the same.
    pub(super) transcript: Vec<String>,
}

/// One step, as it ran.
#[derive(Debug)]
pub(super) struct StepRecord {
    /// Its operands, as they resolved against the disk before it.
    pub(super) resolved: String,
    pub(super) outcome: StepOutcome,
    /// Whether its cancel fired (`false` when it drew none, or `k` was past its last moment).
    pub(super) cancelled: bool,
    /// Whether something went wrong as its fault says.
    pub(super) faulted: bool,
    /// How many files it listed as not transferred.
    pub(super) listed: usize,
    /// How many items it isn't sure of.
    pub(super) not_sure: usize,
}

/// How a step ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum StepOutcome {
    /// `write-complete`.
    Completed,
    /// `write-cancelled`.
    Cancelled,
    /// `write-error`, or a start that refused.
    Failed,
    /// Nothing to act on.
    NothingToDo,
    Touched,
    /// An undo ran and put back `restored` items, leaving `skipped`.
    Undone {
        restored: u64,
        skipped: u64,
    },
    /// The log refused the undo (the transfer replaced something, or was undone already).
    UndoRefused,
}

/// Every moment a transfer can be stopped at, counted: each write it announces
/// (right before the write) and each progress tick, prompt, and finished item
/// it reports. The engine calls in on its own thread, so a cancel at the `k`th
/// lands at the same point every run.
// DEFAULT-OK: no moment has passed and none is armed before the first step.
#[derive(Default)]
pub(super) struct Moments {
    state: Mutex<Count>,
}

// DEFAULT-OK: as `Moments`.
#[derive(Default)]
struct Count {
    /// Every moment so far, for the transcript.
    seen: Vec<String>,
    /// The engine, the cancel, and how many moments are left before it.
    armed: Option<(Weak<crate::Inner>, bool, usize)>,
    fired: bool,
    fault: Trouble,
    /// What was there before the step, from the scratch folder, each with whether it's a folder.
    there: HashMap<String, bool>,
}

/// Where a step's fault is.
// DEFAULT-OK: a step without one.
#[derive(Default)]
enum Trouble {
    #[default]
    None,
    /// Not before so many more moments.
    Waiting(Fault, usize),
    /// Another program took the name at this path (from the scratch folder), with these bytes.
    Took(String, Vec<u8>),
    /// The disk refused one, and has been asked so many times since.
    Refusing(usize),
    /// The disk can't read the file at this path.
    BadSpot(PathBuf),
    /// Nor any other.
    Dying,
    /// This folder won't list while the guard lives.
    Closed { _until: UnreadableFolder },
    /// A rename went unanswered.
    Lost,
}

impl Moments {
    /// Arms a step's fault, or none, on the disk as it is `before` the step.
    fn arm_fault(&self, fault: Fault, before: &Snapshot) {
        let mut count = self.state.lock_ignore_poison();
        let there = before.entries(DISK);
        count.there = there
            .map(|(path, node)| (path.to_owned(), matches!(node, Node::Dir)))
            .collect();
        count.fault = match fault {
            Fault::Never => Trouble::None,
            // The step closes it itself, since only it knows the folders (`close_a_folder`).
            Fault::ClosedFolder(_) => Trouble::None,
            Fault::NameTaken(k)
            | Fault::Refused(k)
            | Fault::BadSpot(k)
            | Fault::DyingDrive(k)
            | Fault::LostUndone(k)
            | Fault::LostDone(k) => Trouble::Waiting(fault, usize::from(k)),
        };
    }

    /// The folder at `path` won't list until the fault is disarmed.
    fn close_a_folder(&self, path: &Path) {
        let _until = UnreadableFolder::at(path);
        self.state.lock_ignore_poison().fault = Trouble::Closed { _until };
    }

    /// Whether the disk can't read the file at `source`, as it's about to be read.
    pub(super) fn cant_read(&self, source: &Path) -> bool {
        let mut count = self.state.lock_ignore_poison();
        match &count.fault {
            Trouble::BadSpot(bad) => return bad == source,
            Trouble::Dying => return true,
            Trouble::Waiting(Fault::BadSpot(_), 0) => count.fault = Trouble::BadSpot(source.to_path_buf()),
            Trouble::Waiting(Fault::DyingDrive(_), 0) => count.fault = Trouble::Dying,
            _ => return false,
        }
        true
    }

    /// Whether the rename that is about to go out gets no answer, and then whether it's done.
    pub(super) fn lose_the_answer(&self) -> Option<bool> {
        let mut count = self.state.lock_ignore_poison();
        let is_done = match count.fault {
            Trouble::Waiting(Fault::LostUndone(_), 0) => false,
            Trouble::Waiting(Fault::LostDone(_), 0) => true,
            _ => return None,
        };
        count.fault = Trouble::Lost;
        Some(is_done)
    }

    /// Ends the step's fault, and answers what it did.
    fn disarm_fault(&self) -> Trouble {
        std::mem::take(&mut self.state.lock_ignore_poison().fault)
    }

    /// Puts another program's file at `path`, the next name the transfer is about to take, when that's
    /// what the step has go wrong and nothing is there. `shown` is the path from the scratch folder.
    /// ❗ Only at a free name in a folder that was there before: the judge takes the file for one the
    /// transfer found.
    pub(super) fn take_the_name(&self, path: &Path, shown: &Path) {
        let mut count = self.state.lock_ignore_poison();
        let shown = format!("/{}", crate::wire_paths::engine_text(shown).replace('\\', "/"));
        let folder = shown.rsplit_once('/').map_or("", |(folder, _)| folder);
        let is_scratch = shown.split('/').any(cmdr_fs::staging::is_cmdr_scratch_name);
        let is_theirs = count.there.get(folder) == Some(&true) && !count.there.contains_key(&shown) && !is_scratch;
        if !matches!(count.fault, Trouble::Waiting(Fault::NameTaken(_), 0)) || !is_theirs || taken(path) {
            return;
        }
        let bytes = format!("taken at {shown}|somebody else's file").into_bytes();
        if cmdr_fs::disk::create_new(path)
            .and_then(|mut file| std::io::Write::write_all(&mut file, &bytes))
            .is_ok()
        {
            count.fault = Trouble::Took(shown, bytes);
        }
    }

    /// Whether the disk refuses the write that is about to happen.
    pub(super) fn refuse(&self) -> bool {
        let mut count = self.state.lock_ignore_poison();
        let asked = match count.fault {
            Trouble::Waiting(Fault::Refused(_), 0) => 0,
            Trouble::Refusing(asked) => asked + 1,
            _ => return false,
        };
        count.fault = Trouble::Refusing(asked);
        asked.is_multiple_of(3)
    }

    /// Arms the step's cancel, or none.
    fn arm(&self, engine: &Operations, cancel: Cancel) {
        let mut count = self.state.lock_ignore_poison();
        let armed = |k: u8, rollback| Some((Arc::downgrade(&engine.inner), rollback, usize::from(k)));
        count.fired = false;
        count.armed = match cancel {
            Cancel::Never => None,
            Cancel::Keep(k) => armed(k, false),
            Cancel::RollBack(k) => armed(k, true),
        };
    }

    /// Disarms, answering whether the cancel fired.
    fn disarm(&self) -> bool {
        let mut count = self.state.lock_ignore_poison();
        count.armed = None;
        count.fired
    }

    /// One moment passed: the armed cancel goes out at its count. Answers whether this was it.
    pub(super) fn pass(&self, what: &str) -> bool {
        let due = {
            let mut count = self.state.lock_ignore_poison();
            count.seen.push(what.to_owned());
            if let Trouble::Waiting(_, left) = &mut count.fault {
                *left = left.saturating_sub(1);
            }
            match &mut count.armed {
                Some((_, _, left)) if *left > 0 => {
                    *left -= 1;
                    None
                }
                _ => count.armed.take(),
            }
        };
        let Some((engine, rollback, _)) = due else { return false };
        // Outside the lock: a cancel wakes the engine, which may call in here again.
        if let Some(engine) = engine.upgrade().map(|inner| Operations { inner }) {
            for id in engine.live_operation_ids() {
                engine.cancel_write_operation(&id, rollback);
            }
        }
        self.state.lock_ignore_poison().fired = true;
        true
    }
}

/// Whether something has the name at `path`, a link that leads nowhere too.
fn taken(path: &Path) -> bool {
    cmdr_fs::disk::symlink_metadata(path).is_ok()
}

/// The shared sink, with each event a moment first. A cancel at a prompt goes
/// out instead of an answer, as a person's click on Cancel does.
struct LocalSink {
    inner: Arc<StepSink>,
    moments: Arc<Moments>,
}

impl SinkDecorator for LocalSink {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        self.moments.pass("progress");
        self.inner.emit_progress(event);
    }
    fn emit_conflict(&self, event: ArmedConflict) {
        if !self.moments.pass("prompt") {
            self.inner.emit_conflict(event);
        }
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        self.moments.pass("item done");
        self.inner.emit_source_item_done(event);
    }
}

/// Runs `program` in a scratch folder of its own, judging every step. Panics
/// on a finding, with the clause it breaks first.
pub(super) fn run_program(program: &Program) -> Ran {
    run_patiently(program, CLEANED_BY)
}

/// [`run_program`], giving a stopped transfer's background cleanup `patience`.
pub(super) fn run_patiently(program: &Program, patience: Duration) -> Ran {
    // One program at a time in a process, minting its scratch names in order:
    // two temps of one name then list the same way every run.
    let _alone = alone_with_ordered_names();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(run(program, patience))
}

/// A transfer the program ran: what an undo step can pick.
struct Transferred {
    id: OperationId,
    asked: Transfer,
    before: Snapshot,
    after: Snapshot,
    /// Its step's index.
    at: usize,
    /// Whether an undo of it ran already.
    undone: bool,
    /// See [`Done::between_disks`].
    between_disks: bool,
    /// Whether one of its renames went unanswered.
    lost_an_answer: bool,
}

/// What a step reaches while it runs.
struct Rig {
    // Declared before the disk, so the engine is gone before the scratch folder is.
    engine: Operations,
    volume: Arc<FencedVolume>,
    journal: TestOperationLog,
    disk: Disk,
    log: Arc<EventLog>,
    moments: Arc<Moments>,
    /// Whether its engine goes on past an item that fails.
    carries_on: bool,
}

/// Which picked items the harness puts on another disk: a link that leads nowhere.
fn is_on_another_disk(path: &Path) -> bool {
    cmdr_fs::disk::metadata(path).is_err()
}

async fn run(program: &Program, patience: Duration) -> Ran {
    let disk = Disk::build(&program.world);
    let moments = Arc::new(Moments::default());
    let fence = Arc::new(Fence::around(disk.root(), Arc::clone(&moments)));
    let journal = TestOperationLog::opened("local-sequences");
    let host = VolumeHost::builder()
        .runtime(tokio::runtime::Handle::current())
        .listings(Arc::new(PaneOrderListings::new()))
        .build();
    let volumes = Arc::new(FakeVolumes::default());
    let volume = FencedVolume::around(Arc::clone(&fence), host.clone());
    volumes.register(
        &root_volume_id(),
        Arc::clone(&volume) as Arc<dyn cmdr_fs::volume::Volume>,
    );
    let engine = Operations::builder(volumes, Arc::new(RecordingEngineEvents::default()))
        .own_writes(Arc::clone(&fence) as Arc<dyn crate::host::OwnWrites>)
        .volume_host(host)
        // What sends a program's move through staging: a picked link that leads nowhere.
        .items_on_another_disk(is_on_another_disk)
        .operation_log(journal.log().clone());
    let engine = match program.world.carries_on {
        true => engine.carrying_on_past_failures(),
        false => engine,
    }
    .build();
    let rig = Rig {
        engine,
        volume,
        journal,
        disk,
        log: Arc::new(EventLog::default()),
        moments,
        carries_on: program.world.carries_on,
    };
    let mut transfers: Vec<Transferred> = Vec::new();
    let mut steps = Vec::new();
    let mut touches = 0;
    let mut before = rig.disk.snapshot();
    let mut watch = ProgramWatch::new(before.clone());
    // The last step that did anything.
    let mut last = 0;
    for (at, step) in program.steps.iter().enumerate() {
        // ❗ Before anything runs: a link a step could follow out of the folder stops the program.
        assert_links_stay_inside(rig.disk.root());
        let done = match step.kind {
            StepKind::Copy | StepKind::Move => {
                let done = rig.transfer(step, &fence, &before).await;
                if done.record.outcome != StepOutcome::Completed {
                    rig.disk.wait_for_cleanups(&before, patience);
                }
                done
            }
            StepKind::Undo => rig.undo(step, &mut transfers, last).await,
            StepKind::Touch => {
                touches += 1;
                rig.touch(step, touches)
            }
        };
        fence.assert_unbroken();
        // Before the judge, whose own finding would end the program first.
        rig.disk.assert_neighbors_untouched();
        let after = rig.disk.snapshot();
        if let Some((path, bytes)) = done.took {
            // It was there before the transfer took anything to that name, and owes it what it owes
            // every file it found.
            before.insert(DISK, &path, Node::File { bytes, modified: None });
        }
        if let Some(act) = &done.act {
            last = at;
            let outcome = Terminal::outcome(done.terminal.as_ref(), done.id.is_some());
            let judged = assert_step_was_safe(&before, &after, act, outcome, &Leniency::default());
            watch.observe(&judged);
        }
        if let (Some(id), Some(StepAct::Transfer(asked))) = (done.id, done.act) {
            transfers.push(Transferred {
                id,
                asked,
                before,
                after: after.clone(),
                at,
                undone: false,
                between_disks: done.between_disks,
                lost_an_answer: matches!(step.fault, Fault::LostUndone(_) | Fault::LostDone(_)) && done.record.faulted,
            });
        }
        before = after;
        steps.push(done.record);
    }
    watch.assert_nothing_lost(&before);
    let transcript = rig.transcript(&before);
    Ran { steps, transcript }
}

/// A step that ran, before it's judged.
struct Done {
    record: StepRecord,
    /// What it asked for, as the oracle judges it (`None`: nothing ran).
    act: Option<StepAct>,
    terminal: Option<Terminal>,
    /// A transfer's operation, once one ran.
    id: Option<OperationId>,
    /// Whether it moved files and links between two disks, so an undo finds them there. Not with a
    /// folder picked: the engine asks the real disk whether one rename carries that, which says yes.
    between_disks: bool,
    /// Another program's file at a name the transfer was about to take: its path, and its bytes.
    took: Option<(String, Vec<u8>)>,
}

impl Done {
    fn without_operation(resolved: String, outcome: StepOutcome, act: Option<StepAct>) -> Self {
        Self {
            record: StepRecord {
                resolved,
                outcome,
                cancelled: false,
                faulted: false,
                listed: 0,
                not_sure: 0,
            },
            act,
            terminal: None,
            id: None,
            between_disks: false,
            took: None,
        }
    }
}

impl Rig {
    async fn transfer(&self, step: &Step, fence: &Fence, before: &Snapshot) -> Done {
        let mut entries = self.disk.entries(step.from);
        let first = usize::from(step.first) % entries.len().max(1);
        entries.rotate_left(first);
        let sources = pick_from(&entries, step.sources);
        let folders = self.disk.folders(step.into);
        let dest = &folders[usize::from(step.to) % folders.len()];
        let resolved = format!("{:?} {sources:?} -> {dest:?}, {:?}", step.kind, step.policy);
        if sources.is_empty() {
            return Done::without_operation(resolved, StepOutcome::NothingToDo, None);
        }
        let paths: Vec<AppPathBuf> = sources.iter().map(|path| self.disk.start_path(path)).collect();
        let dest_path = self.disk.start_path(dest);
        for path in paths.iter().chain([&dest_path]) {
            fence.assert_holds(&crate::testing::start_native_of(path));
        }
        let is_move = step.kind == StepKind::Move;
        let picked: Vec<_> = paths.iter().map(|path| crate::testing::start_native_of(path)).collect();
        let between_disks = is_move
            && picked.iter().any(|path| is_on_another_disk(path))
            && !picked.iter().any(|path| crate::validation::is_real_directory(path));
        let sink = Arc::new(StepSink::answering(
            &self.engine,
            step.answer,
            step.apply_to_all,
            Arc::clone(&self.log),
        ));
        let events = Arc::new(LocalSink {
            inner: Arc::clone(&sink),
            moments: Arc::clone(&self.moments),
        });
        let config = VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution: step.policy,
            ..VolumeCopyConfig::default()
        };
        self.moments.arm(&self.engine, step.cancel);
        // An engine that stops takes the item it finds at the name for a clash, and says it left it out.
        let fault = match step.fault {
            Fault::LostDone(k) if !self.carries_on => Fault::LostUndone(k),
            fault => fault,
        };
        self.moments.arm_fault(fault, before);
        if let Fault::ClosedFolder(k) = step.fault {
            // The side's own folder is no item of it.
            let folders = self.disk.folders(step.from);
            if let Some(folder) = folders[1..].get(usize::from(k) % folders.len().saturating_sub(1).max(1)) {
                let closed = crate::testing::start_native_of(&self.disk.start_path(folder));
                self.moments.close_a_folder(&closed);
            }
        }
        let (from, into, dest_text) = (
            DEFAULT_VOLUME_ID.to_owned(),
            DEFAULT_VOLUME_ID.to_owned(),
            dest_path.wire().into_owned(),
        );
        let started = if is_move {
            self.engine
                .start_volume_move(
                    events,
                    VolumeId::from_wire(from),
                    paths,
                    VolumeId::from_wire(into),
                    dest_text,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        } else {
            self.engine
                .start_volume_copy(
                    events,
                    VolumeId::from_wire(from),
                    paths,
                    VolumeId::from_wire(into),
                    dest_text,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        };
        let id = self.settle(&sink, started).await;
        let cancelled = self.moments.disarm();
        let (faulted, took) = match self.moments.disarm_fault() {
            Trouble::None | Trouble::Waiting(..) => (false, None),
            Trouble::Refusing(_) | Trouble::BadSpot(_) | Trouble::Dying | Trouble::Closed { .. } | Trouble::Lost => {
                (true, None)
            }
            Trouble::Took(path, bytes) => (true, Some((path, bytes))),
        };
        let terminal = sink
            .terminal()
            .map(|terminal| terminal.spelled_from(&self.disk.root_text()));
        let outcome = match &terminal {
            Some(Terminal::Complete(_)) => StepOutcome::Completed,
            Some(Terminal::Cancelled(_)) => StepOutcome::Cancelled,
            Some(Terminal::Failed(_)) | None => StepOutcome::Failed,
        };
        Done {
            record: StepRecord {
                resolved,
                outcome,
                cancelled,
                faulted,
                listed: terminal.as_ref().map_or(0, Terminal::files_listed),
                not_sure: terminal.as_ref().map_or(0, Terminal::not_sure),
            },
            act: Some(StepAct::Transfer(Transfer {
                is_move,
                source_volume: DISK.to_owned(),
                sources: sources.iter().map(|path| path.wire().into_owned()).collect(),
                dest_volume: DISK.to_owned(),
                dest_folder: dest.wire().into_owned(),
                policy: step.policy,
                answer: step.answer,
                rewrites: None,
                skips_folder_merges: false,
                carries_on: self.carries_on,
            })),
            terminal,
            id,
            between_disks,
            took,
        }
    }

    /// Waits for a started transfer to settle, then for its cleanups, and
    /// asserts clause 9's two settle arms. `None`: the start refused.
    async fn settle(
        &self,
        sink: &StepSink,
        started: Result<WriteOperationStartResult, WriteOperationError>,
    ) -> Option<OperationId> {
        let id = OperationId::from_wire(started.ok()?.operation_id);
        let mut settles = sink.settles.subscribe();
        let since = std::time::Instant::now();
        while crate::rt::time::timeout(LOOK, settles.wait_for(|count| *count >= 1))
            .await
            .is_err()
        {
            // An operation leaves the engine and settles in one go, on this
            // very thread, so one that's gone and hasn't settled never will.
            let gone = self.engine.live_operation_ids().is_empty();
            assert!(
                (!gone || sink.settles() > 0) && since.elapsed() < STUCK,
                "{NEVER_SETTLED}"
            );
        }
        self.engine.leftover_cleanups_settled().await;
        sink.assert_settled_at_most_once();
        Some(id)
    }

    /// An undo of one of the program's transfers, through History's `undo_operations`.
    /// `last` is the last step that did anything.
    async fn undo(&self, step: &Step, transfers: &mut [Transferred], last: usize) -> Done {
        let which = usize::from(step.sources) % transfers.len().max(1);
        let Some(transfer) = transfers.get_mut(which) else {
            return Done::without_operation("Undo (nothing ran)".to_owned(), StepOutcome::NothingToDo, None);
        };
        // The log writes on a thread of its own; History opens on what it wrote.
        self.journal.writer().flush_blocking().expect("the log flushes");
        let sink = Arc::new(StepSink::answering(
            &self.engine,
            step.answer,
            step.apply_to_all,
            Arc::clone(&self.log),
        ));
        let ids = [transfer.id.clone()];
        self.volume.set_folders_apart(transfer.between_disks);
        let undone = self.engine.undo_operations(&ids, Initiator::User, sink);
        let report = crate::rt::time::timeout(STUCK, undone).await.expect(NEVER_SETTLED);
        self.volume.set_folders_apart(false);
        self.journal.writer().flush_blocking().expect("the log flushes");
        let refused = report.operations.iter().any(|op| op.refusal.is_some());
        let why: Vec<_> = report.operations.iter().map(|op| (&op.refusal, &op.skips)).collect();
        let said = format!("{why:?}");
        let act = StepAct::UndoTransfer(Box::new(UndoTransferAct {
            volume: DISK.to_owned(),
            asked: transfer.asked.clone(),
            before: transfer.before.clone(),
            after: transfer.after.clone(),
            // Nobody knows where an item is whose rename went unanswered, its undo included: it's no row
            // of the history, so neither clause can ask for it back (`again` turns off the other).
            right_after: transfer.at == last && !transfer.lost_an_answer,
            again: std::mem::replace(&mut transfer.undone, true) || transfer.lost_an_answer,
            skipped: report.skipped,
            refused,
            said: said.clone(),
        }));
        let outcome = if refused {
            StepOutcome::UndoRefused
        } else {
            StepOutcome::Undone {
                restored: report.restored,
                skipped: report.skipped,
            }
        };
        Done::without_operation(format!("Undo transfer #{which}: {said}"), outcome, Some(act))
    }

    /// Another program saves over a file on the step's side.
    fn touch(&self, step: &Step, n: u8) -> Done {
        let files = self.disk.files(step.from);
        let Some(path) = files.get(usize::from(step.sources) % files.len().max(1)) else {
            return Done::without_operation("Touch (no file)".to_owned(), StepOutcome::NothingToDo, None);
        };
        self.disk.touch(path, n);
        let act = StepAct::Touch {
            volume: DISK.to_owned(),
            path: path.wire().into_owned(),
        };
        Done::without_operation(format!("Touch {path:?}"), StepOutcome::Touched, Some(act))
    }

    fn transcript(&self, end: &Snapshot) -> Vec<String> {
        let root = self.disk.root_text();
        let mut ids = Vec::new();
        let mut lines = self.moments.state.lock_ignore_poison().seen.clone();
        lines.extend(self.log.events.lock_ignore_poison().iter().cloned());
        lines.push(end.listing());
        lines
            .iter()
            .map(|line| canonical(&line.replace(&root, "<scratch>"), &mut ids))
            .collect()
    }
}
