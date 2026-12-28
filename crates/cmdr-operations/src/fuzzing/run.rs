//! Runs a [`Program`] end to end: one paused `current_thread` runtime, an
//! engine of its own on it, the world built, then each step through the same
//! managed start a click reaches, waited on until it settles and its cleanups
//! are done. What it returns ([`Ran`]) is everything a replay compares. Why each
//! choice holds determinism: `DETAILS.md` § "Determinism".

use std::borrow::Cow;
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::staging::is_cmdr_scratch_name;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_operation_log::types::Initiator;

use super::interrupt::{Armed, Fired, Script, SideHooks, taken_name_bytes};
use super::judge::{self, Tamper, Terminal};
use super::personality::{Backend, FROZEN_CLOCK, Pair, SideStack};
use super::picks::{folders, pick_from, pick_sources, user_entries};
use super::program::{InterruptKind, Preview, Program, Step, StepKind};
use super::scripted_volume::{Call, CallHook, CallTrace, Side, Turnstile};
use super::sink::{EventLog, StepSink};
use super::world::{self, Sides, app};
use crate::host::OperationEventSink;
use crate::scan_cache::CachedScanResult;
use crate::testing::TestOperations;
use crate::transfer::volume::messages::NEVER_SETTLED;
use crate::transfer::volume::{Judged, Node, ProgramWatch, Snapshot, StepAct, Transfer, assert_step_was_safe};
use crate::types::{ScanPreviewPurpose, VolumeCopyConfig, WriteOperationConfig, WriteOperationError};

/// How long a settle wait lasts in virtual time. Under the paused clock a
/// wedged operation leaves the runtime idle, so the clock jumps here at once
/// and the wait fails instead of hanging the fuzzer's unit.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// The bytes the fuzz build seeds tokio's RNG with, so `select!`'s branch
/// order is the same on every run of an input.
#[cfg(tokio_unstable)]
const TOKIO_RNG_SEED: &[u8] = b"cmdr-write-sequences";

/// What one program did.
#[derive(Debug)]
pub(crate) struct Ran {
    /// Every volume call both sides took, in order.
    pub(crate) calls: Vec<Call>,
    /// The calls that ran on neither the runtime's thread nor its blocking
    /// pool: work off the runtime, which the paused clock doesn't wait for.
    pub(crate) off_runtime: Vec<Call>,
    /// One record per step, in order.
    pub(crate) steps: Vec<StepRecord>,
    /// A hash of [`transcript`](Self::transcript).
    pub(crate) digest: u64,
    /// The calls, the events, and the final state, one line each, every uuid
    /// canonicalized: what the digest hashes, what a mismatch is read in, and
    /// where a cell reads what the stores held at the end.
    #[cfg_attr(
        not(any(test, tokio_unstable)),
        expect(
            dead_code,
            reason = "only the seeded build compares digests (`DETAILS.md` § \"Determinism\")"
        )
    )]
    pub(crate) transcript: Vec<String>,
}

/// One step, as it ran.
#[derive(Debug)]
pub(crate) struct StepRecord {
    /// The step's operands as they resolved against the state before it.
    pub(crate) resolved: String,
    /// What came of it.
    pub(crate) outcome: StepOutcome,
    /// What happened to its interrupt.
    pub(crate) interrupt: InterruptFate,
    /// What the step asked for, as the oracle judges it (`None`: nothing ran).
    pub(crate) act: Option<StepAct>,
    /// The operation's terminal event.
    pub(crate) terminal: Option<Terminal>,
    /// What the oracle made of it.
    pub(crate) judged: Judged,
    /// Its calls: their indexes in [`Ran::calls`].
    pub(crate) calls: std::ops::Range<usize>,
    /// Every entry a person would see on either side before it (side, path,
    /// whether a folder), which a route's detector reads (`routes.rs`).
    pub(crate) held_before: Vec<(Side, String, bool)>,
    /// A copy or move between plain sides: how many top-level sources the
    /// engine runs at once (`transfer_concurrency`), read off the stack.
    pub(crate) concurrency: Option<usize>,
}

/// How a step ended.
#[derive(Debug)]
pub(crate) enum StepOutcome {
    /// An operation started and settled.
    Settled,
    /// The start refused before any operation existed.
    Refused(WriteOperationError),
    /// Nothing to act on (no source to pick, no file to touch).
    NothingToDo,
    /// An outside writer changed a file.
    Touched,
    /// An undo ran through History: a reversal reports its tally, never a terminal event
    /// or a settle.
    Undone,
}

/// What became of a step's interrupt.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InterruptFate {
    /// The step drew none.
    NoneDrawn,
    /// It fired, at this call.
    Fired(Fired),
    /// Its `k` was past the step's last call where it could fire, so the
    /// step ran uninterrupted.
    NeverFired,
}

/// Runs `program` on a fresh paused runtime and engine, judging every step.
pub(crate) fn run_program(program: &Program) -> Ran {
    run_program_tampered(program, None)
}

/// [`run_program`], with the world broken by hand after one step settles, so
/// a cell can prove a clause fires on a real run.
pub(crate) fn run_program_tampered(program: &Program, tamper: Option<&Tamper>) -> Ran {
    let _alone = alone_with_ordered_names();
    // An archive edit dates the folder entries it adds by the wall clock, and
    // a nested archive's bytes carry them: frozen with the stores' clocks.
    // Thawed on the way out, a caught panic's included (the shrinker's).
    struct Thaw;
    impl Drop for Thaw {
        fn drop(&mut self) {
            cmdr_fs::rt::freeze_wall_clock(None);
        }
    }
    cmdr_fs::rt::freeze_wall_clock(Some(std::time::UNIX_EPOCH + Duration::from_secs(FROZEN_CLOCK)));
    let _thaw = Thaw;
    run_on_a_fresh_runtime(program, tamper)
}

/// Serializes programs within a process.
static ONE_PROGRAM_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Holds every other program in this process off while the guard lives (the
/// uuid count and the wall clock a run sets are process-wide, and a `cargo
/// test` runs cells side by side), and restarts the scratch names: two temps of
/// one name list by their uuids, so ordered they list in mint order, and
/// restarted, every run of one program mints the same names.
pub(super) fn alone_with_ordered_names() -> std::sync::MutexGuard<'static, ()> {
    let alone = ONE_PROGRAM_AT_A_TIME.lock_ignore_poison();
    cmdr_fs::staging::restart_scratch_uuids_in_order();
    alone
}

/// The program on a fresh paused runtime of its own.
fn run_on_a_fresh_runtime(program: &Program, tamper: Option<&Tamper>) -> Ran {
    let pool_threads: Arc<Mutex<HashSet<ThreadId>>> = Arc::default();
    let turnstile = Arc::new(Turnstile::new(std::thread::current().id()));
    let mut builder = tokio::runtime::Builder::new_current_thread();
    builder
        .enable_all()
        .start_paused(true)
        .on_thread_start({
            let pool_threads = Arc::clone(&pool_threads);
            move || {
                pool_threads.lock_ignore_poison().insert(std::thread::current().id());
            }
        })
        .on_thread_park({
            let turnstile = Arc::clone(&turnstile);
            move || turnstile.parking()
        })
        .on_thread_unpark({
            let turnstile = Arc::clone(&turnstile);
            move || turnstile.unparked()
        });
    #[cfg(tokio_unstable)]
    builder.rng_seed(tokio::runtime::RngSeed::from_bytes(TOKIO_RNG_SEED));
    let runtime = builder.build().expect("a current-thread runtime");
    // On the way out of a finding too, whose panic drops the runtime.
    struct Over(Arc<Turnstile>);
    impl Drop for Over {
        fn drop(&mut self) {
            self.0.over();
        }
    }
    let over = Over(Arc::clone(&turnstile));
    let (calls, steps, transcript) = runtime.block_on(run(program, tamper, turnstile));
    drop(over);
    drop(runtime);
    let runtime_thread = std::thread::current().id();
    let pool_threads = pool_threads.lock_ignore_poison();
    let off_runtime = calls
        .iter()
        .filter(|call| call.thread != runtime_thread && !pool_threads.contains(&call.thread))
        .cloned()
        .collect();
    Ran {
        calls,
        off_runtime,
        steps,
        digest: digest(&transcript),
        transcript,
    }
}

/// The program on the current runtime.
async fn run(
    program: &Program,
    tamper: Option<&Tamper>,
    turnstile: Arc<Turnstile>,
) -> (Vec<Call>, Vec<StepRecord>, Vec<String>) {
    let host = VolumeHost::builder().runtime(tokio::runtime::Handle::current()).build();
    let journal = attribute_run::journal_for(program);
    let engine = TestOperations::with(|builder| {
        let builder = builder
            .volume_host(host.clone())
            .barrier_interval(program.world.barriers.interval());
        let builder = match program.world.carries_on {
            true => builder.carrying_on_past_failures(),
            false => builder,
        };
        match &journal {
            Some(log) => builder.operation_log(log.log().clone()),
            None => builder,
        }
    });
    let mut attribute_runs = Vec::new();
    let script = Arc::new(Script::default());
    let trace = Arc::new(CallTrace::hooked(Arc::clone(&script) as Arc<dyn CallHook>).admitting_through(turnstile));
    let sides = world::build(&program.world, &trace, host).await;
    for (side, stack) in sides.all() {
        engine.volumes().register(
            &VolumeId::from_wire(sides.id(side)),
            Arc::clone(&stack.volume) as Arc<dyn Volume>,
        );
    }
    let log = Arc::new(EventLog::default());
    let mut sinks = Vec::new();
    let mut steps = Vec::new();
    let mut touches = 0u8;
    let leniency = judge::leniency(&program.world, &sides);
    let mut before = judge::snapshot(&sides).await;
    let mut watch = ProgramWatch::new(before.clone());
    for (at, step) in program.steps.iter().enumerate() {
        // Links meet a change only while it runs: planted after the last snapshot, so the
        // before snapshot is taken again, and taken off once it's judged.
        let links = attribute_run::plant_links(program, step, &sides);
        if !links.is_empty() {
            before = judge::snapshot(&sides).await;
        }
        let mut ctx = StepContext {
            engine: &engine,
            sides: &sides,
            log: &log,
            sinks: &mut sinks,
            before: &before,
            agent: program.world.agent,
            carries_on: program.world.carries_on,
        };
        let first_call = trace.len();
        let held_before = held_by_a_person(&sides);
        // Somebody else's file at a free name is judged only where the engine renames onto it: a
        // move within one volume, but not on S3, where a folder and a file can share a name.
        let takes_a_name = step.kind == StepKind::Move
            && matches!(program.world.pair, Pair::Same(within) if within.backend() != Backend::S3);
        let interrupted = step.interrupt.kind != InterruptKind::None;
        if interrupted && (takes_a_name || step.interrupt.kind != InterruptKind::NameTaken) {
            let hooks = sides
                .all()
                .into_iter()
                .map(|(side, stack)| SideHooks {
                    side,
                    outage: stack.outage.clone(),
                    store: Arc::clone(&stack.store),
                })
                .collect();
            script.arm(Armed::new(step.interrupt, step.side, at, trace.len(), &engine, hooks));
        }
        let mut record = match step.kind {
            StepKind::Copy | StepKind::Move => ctx.transfer(step, at).await,
            StepKind::Delete => ctx.delete(step).await,
            StepKind::Touch => {
                touches = touches.wrapping_add(1);
                touch(&sides, &program.world, step, touches)
            }
            StepKind::CopyIntoZip | StepKind::MoveIntoZip => ctx.transfer_into_zip(step, at).await,
            StepKind::CopyOutOfZip | StepKind::MoveOutOfZip => ctx.transfer_out_of_zip(step, at).await,
            StepKind::ZipEdit => ctx.zip_edit(step).await,
            StepKind::ChangeAttributes => {
                let log = journal.as_ref().expect("a program with a change journals");
                ctx.change_attributes(step, links.clone(), log, &mut attribute_runs)
                    .await
            }
            StepKind::UndoAttributes => ctx.undo_attributes(step, &attribute_runs).await,
        };
        let mut step_leniency = leniency.clone();
        if interrupted {
            record.interrupt = match script.disarm() {
                Some(fired) => {
                    for path in fired.refused_deletes(step.interrupt.kind) {
                        let volume = sides.id(fired.side).to_owned();
                        step_leniency
                            .deletes_refused_at
                            .push((volume, path.wire().into_owned()));
                    }
                    for path in fired.refused_looks(step.interrupt.kind) {
                        let volume = sides.id(fired.side).to_owned();
                        step_leniency.looks_refused_at.push((volume, path.wire().into_owned()));
                    }
                    if matches!(
                        step.interrupt.kind,
                        InterruptKind::SessionGone | InterruptKind::LostLanding { .. }
                    ) {
                        // The session stayed away until the step settled; the
                        // server comes back, so the next step's wait reconnects.
                        if let Some(outage) = &sides.get(fired.side).outage {
                            outage.become_reachable();
                        }
                        step_leniency.sessions_gone.push(sides.id(fired.side).to_owned());
                    }
                    if step.interrupt.kind == InterruptKind::NameTaken {
                        // Somebody else's file, there before the engine wrote anything at the
                        // name: the step owes it what it owes every file it found.
                        let path = fired.planted.as_ref().expect("a taken name is planted");
                        let bytes = taken_name_bytes(at);
                        let modified = Some(FROZEN_CLOCK);
                        before.insert(sides.id(fired.side), &path.wire(), Node::File { bytes, modified });
                    }
                    InterruptFate::Fired(fired)
                }
                None => InterruptFate::NeverFired,
            };
        }
        record.calls = first_call..trace.len();
        record.held_before = held_before;
        attribute_run::fill_in(&mut record, &trace.calls()[first_call..], &sides, step.side);
        if let Some(tamper) = tamper.filter(|tamper| tamper.after_step == at) {
            tamper.apply(&sides).await;
        }
        let after = judge::snapshot(&sides).await;
        if let Some(act) = &record.act {
            let settled = matches!(record.outcome, StepOutcome::Settled);
            record.judged = assert_step_was_safe(
                &before,
                &after,
                act,
                Terminal::outcome(record.terminal.as_ref(), settled),
                &step_leniency,
            );
            watch.observe(&record.judged);
        }
        before = after;
        if !links.is_empty() {
            attribute_run::remove_links(sides.get(step.side), &links).await;
            before = judge::snapshot(&sides).await;
        }
        steps.push(record);
    }
    watch.assert_nothing_lost(&before);
    // A second settle may come late (a guard dropped after the cleanups), so
    // every step is checked again once the whole program is done.
    for sink in &sinks {
        sink.assert_settled_at_most_once();
    }
    let calls = trace.calls();
    let transcript = transcript(&calls, &log, &sides).await;
    (calls, steps, transcript)
}

/// What a step reaches while it runs.
struct StepContext<'a> {
    engine: &'a TestOperations,
    sides: &'a Sides,
    log: &'a Arc<EventLog>,
    sinks: &'a mut Vec<Arc<StepSink>>,
    /// Both sides as the step finds them.
    before: &'a Snapshot,
    /// Whether copies and moves run as an agent's (`World::agent`).
    agent: bool,
    /// Whether they go on past an item that fails (`World::carries_on`).
    carries_on: bool,
}

impl StepContext<'_> {
    /// A copy or move from the step's side to a folder on the other; `at` is
    /// the step's index, which names its seeded preview.
    async fn transfer(&mut self, step: &Step, at: usize) -> StepRecord {
        let from = step.side;
        let to = self.sides.other(from);
        let sources = pick_sources(self.sides.get(from), step.sources);
        let folders = folders(self.sides.get(to));
        let dest = folders[usize::from(step.to) % folders.len()].clone();
        let dest_folder = dest.clone();
        let resolved = format!(
            "{:?} {} {sources:?} -> {} {dest}, {:?}",
            step.kind,
            self.sides.id(from),
            self.sides.id(to),
            step.policy
        );
        if sources.is_empty() {
            return record(resolved, StepOutcome::NothingToDo);
        }
        let sink = self.sink(step);
        let held = self.sides.get(from).store.held_entries();
        let answers = step.answers_for(self.agent);
        let policy = answers.as_ref().map_or(step.policy, |agent| agent.on_clash.policy());
        let skips_folder_merges = step.kind == StepKind::Move
            && answers.as_ref().is_some_and(|agent| agent.skips_folder_merges)
            && self.sides.id(from) == self.sides.id(to);
        let config = VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution: policy,
            preview_id: seed_preview(self.engine, &held, &sources, step.preview, at),
            answers,
            ..VolumeCopyConfig::default()
        };
        let events = Arc::clone(&sink) as Arc<dyn OperationEventSink>;
        let (source_id, dest_id) = (self.sides.id(from).to_owned(), self.sides.id(to).to_owned());
        let paths = sources.clone();
        let started = if step.kind == StepKind::Move {
            self.engine
                .start_volume_move(
                    events,
                    VolumeId::from_wire(source_id),
                    paths,
                    VolumeId::from_wire(dest_id),
                    dest,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        } else {
            self.engine
                .start_volume_copy(
                    events,
                    VolumeId::from_wire(source_id),
                    paths,
                    VolumeId::from_wire(dest_id),
                    dest,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        };
        let outcome = settle(self.engine, &sink, started).await;
        let act = StepAct::Transfer(Transfer {
            is_move: step.kind == StepKind::Move,
            source_volume: self.sides.id(from).to_owned(),
            sources: sources.iter().map(|path| path.wire().into_owned()).collect(),
            dest_volume: self.sides.id(to).to_owned(),
            dest_folder: dest_folder.clone(),
            policy,
            answer: step.answer,
            rewrites: None,
            skips_folder_merges,
            carries_on: self.carries_on,
        });
        let mut record = ran(record(resolved, outcome), act, &sink);
        record.concurrency = Some(crate::transfer::volume::transfer_concurrency(
            self.sides.get(from).volume.as_ref(),
            self.sides.get(to).volume.as_ref(),
        ));
        record
    }

    /// A delete of the step's picks on its side.
    async fn delete(&mut self, step: &Step) -> StepRecord {
        let side = step.side;
        let sources = pick_sources(self.sides.get(side), step.sources);
        let resolved = format!("Delete {} {sources:?}", self.sides.id(side));
        if sources.is_empty() {
            return record(resolved, StepOutcome::NothingToDo);
        }
        let sink = self.sink(step);
        let config = WriteOperationConfig {
            progress_interval_ms: 0,
            ..WriteOperationConfig::default()
        };
        let started = self
            .engine
            .delete_files_start(
                Arc::clone(&sink) as Arc<dyn OperationEventSink>,
                sources.clone(),
                config,
                Some(VolumeId::from_wire(self.sides.id(side))),
                Initiator::User,
                None,
            )
            .await;
        let outcome = settle(self.engine, &sink, started).await;
        let act = StepAct::Delete {
            volume: self.sides.id(side).to_owned(),
            targets: sources.iter().map(|path| path.wire().into_owned()).collect(),
        };
        ran(record(resolved, outcome), act, &sink)
    }

    /// A fresh sink for the step's operation, kept for the end-of-program check.
    fn sink(&mut self, step: &Step) -> Arc<StepSink> {
        let sink = Arc::new(StepSink::new(self.engine, step, Arc::clone(self.log)));
        self.sinks.push(Arc::clone(&sink));
        sink
    }
}

/// An outside writer replaces one file on the step's side.
fn touch(sides: &Sides, world: &super::program::World, step: &Step, n: u8) -> StepRecord {
    let stack = sides.get(step.side);
    let files: Vec<AppPathBuf> = user_entries(stack)
        .into_iter()
        .filter(|(_, is_dir)| !is_dir)
        .map(|(path, _)| path)
        .collect();
    let Some(path) = files.get(usize::from(step.sources) % files.len().max(1)) else {
        return record(
            format!("Touch {} (no file)", sides.id(step.side)),
            StepOutcome::NothingToDo,
        );
    };
    let (bytes, date) = world::touch(world, n);
    stack.store.replace_file_from_outside(path, bytes, date);
    let mut touched = record(
        format!("Touch {} {}", sides.id(step.side), path.wire()),
        StepOutcome::Touched,
    );
    touched.act = Some(StepAct::Touch {
        volume: sides.id(step.side).to_owned(),
        path: path.wire().into_owned(),
    });
    touched
}

/// `record` for a step whose operation started (or was refused): what it
/// asked for, and the terminal event its sink took.
fn ran(mut record: StepRecord, act: StepAct, sink: &StepSink) -> StepRecord {
    record.act = Some(act);
    record.terminal = sink.terminal();
    record
}

/// A step's record before its interrupt's fate is known (`run` fills it in
/// once the step is disarmed).
fn record(resolved: String, outcome: StepOutcome) -> StepRecord {
    StepRecord {
        resolved,
        outcome,
        interrupt: InterruptFate::NoneDrawn,
        act: None,
        terminal: None,
        judged: Judged::default(),
        calls: 0..0,
        held_before: Vec::new(),
        concurrency: None,
    }
}

/// Every entry a person would see on either side (no scratch names), with
/// whether it's a folder.
fn held_by_a_person(sides: &Sides) -> Vec<(Side, String, bool)> {
    let mut held = Vec::new();
    for (side, stack) in sides.all() {
        for entry in stack.store.held_entries() {
            if !entry.path.wire().split('/').any(is_cmdr_scratch_name) {
                held.push((side, entry.path.wire().into_owned(), entry.is_directory));
            }
        }
    }
    held.sort();
    held
}

/// `path` as a `std::path` body takes it: the start's crossing (`testing::start_native_of`). A
/// harness name is a POSIX volume path, which `to_native` refuses on Windows.
fn native(path: &AppPathBuf) -> std::path::PathBuf {
    crate::testing::start_native_of(path)
}

/// Seeds the engine's previews for a transfer of `sources` the way the step's
/// axis says (`safety_grid_tests.rs::seed_cache`), from `held` (every entry
/// the source holds now, as a scan just before the start would have read
/// it), and answers the `preview_id` the start goes with. `Miss` seeds nothing.
fn seed_preview(
    engine: &TestOperations,
    held: &[FileEntry],
    sources: &[AppPathBuf],
    preview: Preview,
    at: usize,
) -> Option<String> {
    if preview == Preview::Miss {
        return None;
    }
    let id = format!("test_preview_{at}");
    let paths: Vec<AppPathBuf> = sources.to_vec();
    let mut per_path = Vec::new();
    let (mut files, mut bytes) = (0, 0);
    for source in sources {
        let inside = format!("{}/", source.wire());
        let under: Vec<_> = held
            .iter()
            .filter(|entry| entry.path == source.wire() || entry.path.wire().starts_with(&inside))
            .collect();
        let top = under.iter().find(|entry| entry.path == source.wire());
        let result = cmdr_fs::volume::CopyScanResult {
            file_count: under.iter().filter(|entry| !entry.is_directory).count(),
            dir_count: under.iter().filter(|entry| entry.is_directory).count(),
            total_bytes: under.iter().filter_map(|entry| entry.size).sum(),
            dedup_bytes: under.iter().filter_map(|entry| entry.size).sum(),
            top_level_is_directory: top.is_some_and(|entry| entry.is_directory),
            top_level_modified_at: top.and_then(|entry| entry.modified_at),
            top_level_created_at: None,
        };
        files += result.file_count;
        bytes += result.total_bytes;
        per_path.push((source.clone(), result));
    }
    let previews = engine.stores().previews();
    match preview {
        Preview::Miss => return None,
        Preview::HitWithPerPath => previews.insert_scan_result(
            id.clone(),
            CachedScanResult::from_volume_batch(ScanPreviewPurpose::Transfer, paths, files, bytes, bytes, per_path),
        ),
        Preview::HitWithoutPerPath => previews.seed_incoherent_scan_result_for_test(
            id.clone(),
            sources.iter().map(native).collect(),
            files,
            bytes,
        ),
    }
    Some(id)
}

/// Waits for a started operation to settle, then for its background
/// cleanups, and asserts clause 9's two settle arms.
async fn settle(
    engine: &TestOperations,
    sink: &StepSink,
    started: Result<crate::types::WriteOperationStartResult, WriteOperationError>,
) -> StepOutcome {
    if let Err(refusal) = started {
        return StepOutcome::Refused(refusal);
    }
    let mut settles = sink.settles.subscribe();
    let settled = crate::rt::time::timeout(SETTLE_TIMEOUT, settles.wait_for(|count| *count >= 1)).await;
    assert!(matches!(settled, Ok(Ok(_))), "{NEVER_SETTLED}");
    // The settle contract covers a stop's background cleanup and a late
    // landing's recheck: a state read before them reads half a cleanup.
    let cleaned = crate::rt::time::timeout(SETTLE_TIMEOUT, engine.leftover_cleanups_settled()).await;
    assert!(cleaned.is_ok(), "{NEVER_SETTLED}");
    sink.assert_settled_at_most_once();
    StepOutcome::Settled
}

/// The run's transcript: one line per call (side, method, paths), per event,
/// and per entry of both sides' final trees (with a hash of its bytes), every
/// uuid replaced by its first-seen ordinal, so two equal runs read the same.
async fn transcript(calls: &[Call], log: &EventLog, sides: &Sides) -> Vec<String> {
    let mut uuids = Vec::new();
    let mut lines = Vec::new();
    for call in calls {
        let paths: Vec<Cow<str>> = call.paths.iter().map(|path| path.wire()).collect();
        lines.push(canonical(
            &format!("call {:?} {} {paths:?}", call.side, call.method),
            &mut uuids,
        ));
    }
    for event in log.events.lock_ignore_poison().iter() {
        lines.push(canonical(event, &mut uuids));
    }
    for (side, stack) in sides.all() {
        // Sorted after canonicalizing, so the order is one every run reads.
        let mut held = Vec::new();
        for (path, is_dir, size, modified, bytes) in final_state(stack).await {
            // Raw bytes, an archive's too: every name a run mints and every
            // date it stamps is the same on every run (`DETAILS.md` §
            // "Determinism"), so a rewritten or nested archive is byte-equal.
            let mut hasher = DefaultHasher::new();
            bytes.hash(&mut hasher);
            let modified = format!("{modified:?}");
            let line = format!(
                "held {side:?} {path} dir={is_dir} size={size:?} modified={modified} bytes={:x}",
                hasher.finish()
            );
            held.push(canonical(&line, &mut uuids));
        }
        held.sort();
        lines.extend(held);
    }
    lines
}

/// A hash of the transcript: equal for two runs that did the same thing.
fn digest(transcript: &[String]) -> u64 {
    let mut hasher = DefaultHasher::new();
    transcript.hash(&mut hasher);
    hasher.finish()
}

/// Every entry the side's store holds, sorted by path: its kind, size, date,
/// and bytes (read from the store, under every wrapper, so it isn't traced).
async fn final_state(stack: &SideStack) -> Vec<(String, bool, Option<u64>, Option<u64>, Vec<u8>)> {
    let mut entries = stack.store.held_entries();
    entries.sort_by(|a, b| a.path.wire().cmp(&b.path.wire()));
    let mut state = Vec::new();
    for entry in entries {
        let bytes = if entry.is_directory {
            Vec::new()
        } else {
            read_all(stack, &entry.path.wire()).await
        };
        state.push((
            entry.path.wire().into_owned(),
            entry.is_directory,
            entry.size,
            entry.modified_at,
            bytes,
        ));
    }
    state
}

async fn read_all(stack: &SideStack, path: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Ok(mut stream) = stack.store.open_read_stream(app(path)).await {
        while let Some(Ok(chunk)) = stream.next_chunk().await {
            bytes.extend_from_slice(&chunk);
        }
    }
    bytes
}

/// `text` with every uuid (8-4-4-4-12 hex) replaced by `<uuid N>`, N its
/// first-seen ordinal in `seen`: scratch names, operation ids, and preview ids
/// are fresh each run, and only their identity across one run is behavior.
pub(super) fn canonical(text: &str, seen: &mut Vec<String>) -> String {
    const SHAPE: [usize; 5] = [8, 4, 4, 4, 12];
    const LEN: usize = 36;
    let bytes = text.as_bytes();
    let is_uuid_at = |at: usize| {
        let Some(window) = bytes.get(at..at + LEN) else {
            return false;
        };
        let mut offset = 0;
        SHAPE.iter().enumerate().all(|(group, &len)| {
            let hex = window[offset..offset + len].iter().all(u8::is_ascii_hexdigit);
            offset += len;
            let dash = group == SHAPE.len() - 1 || {
                offset += 1;
                window[offset - 1] == b'-'
            };
            hex && dash
        })
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < bytes.len() {
        if is_uuid_at(at) {
            let uuid = &text[at..at + LEN];
            let ordinal = seen.iter().position(|known| known == uuid).unwrap_or_else(|| {
                seen.push(uuid.to_owned());
                seen.len() - 1
            });
            out.push_str(&format!("<uuid {ordinal}>"));
            at += LEN;
        } else {
            let ch = text[at..].chars().next().expect("a char boundary");
            out.push(ch);
            at += ch.len_utf8();
        }
    }
    out
}

/// The Change attributes steps and their undo.
#[path = "attribute_run.rs"]
mod attribute_run;

/// The steps with an end inside the archive.
#[path = "zip_steps.rs"]
mod zip_steps;

#[cfg(test)]
#[path = "zip_steps_tests.rs"]
mod zip_tests;

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
