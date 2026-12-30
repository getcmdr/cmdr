//! The committed corpus: each seed file is its listed program's bytes, every
//! seed replays clean on every land (in shards, verdicts only), each
//! reaches the routes it names, and together they name every route.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use super::{SEED_DIR, SEEDS, Seed, file_name};
use crate::fuzzing::judge::Terminal;
use crate::fuzzing::personality::{Pair, Personality};
use crate::fuzzing::program::{Interrupt, InterruptKind, MAX_INPUT_LEN, Program, ZipOn};
use crate::fuzzing::routes::{self, Route};
use crate::fuzzing::run::{InterruptFate, Ran, StepOutcome, run_program};

/// The cap on committed seeds, which keeps every shard inside nextest's 8 s.
const MAX_SEEDS: usize = 64;
/// The replay's shards: one `#[test]` each, so they run side by side.
const SHARDS: usize = 8;

fn seed_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(SEED_DIR)
}

/// What every run must show, whatever the program: every call on the
/// runtime, and the shared fallback runtime never built (`run.rs` asserts
/// the settles and the oracle itself).
pub(crate) fn assert_ran_clean(name: &str, ran: &Ran) {
    assert!(
        ran.off_runtime.is_empty(),
        "{name}: calls off the runtime: {:?}",
        ran.off_runtime
    );
    assert!(
        !cmdr_fs::volume::host::runtime::fallback_runtime_built(),
        "{name}: something built the shared fallback runtime"
    );
}

/// Every committed seed file is `encode` of the program listed under its
/// name, and nothing else is in the folder. With `CMDR_SEQ_WRITE_SEEDS=1`, it
/// writes them first (a format change regenerates every seed in one run).
#[test]
fn every_seed_file_is_its_listed_program() {
    let dir = seed_dir();
    if std::env::var_os("CMDR_SEQ_WRITE_SEEDS").is_some_and(|value| value == "1") {
        std::fs::create_dir_all(&dir).expect("the seed folder");
        for entry in std::fs::read_dir(&dir).expect("the seed folder lists") {
            std::fs::remove_file(entry.expect("an entry").path()).expect("a stale seed goes");
        }
        for seed in SEEDS {
            std::fs::write(dir.join(file_name(seed)), (seed.program)().encode()).expect("a seed writes");
        }
    }
    assert!(
        SEEDS.len() <= MAX_SEEDS,
        "{} seeds, past the cap of {MAX_SEEDS}",
        SEEDS.len()
    );
    let listed: BTreeSet<String> = SEEDS.iter().map(file_name).collect();
    assert_eq!(listed.len(), SEEDS.len(), "two seeds share a file name");
    let committed: BTreeSet<String> = std::fs::read_dir(&dir)
        .expect("fuzz/seeds/write_sequences lists (CMDR_SEQ_WRITE_SEEDS=1 writes it)")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        committed, listed,
        "the committed seeds aren't the listed ones: rerun with CMDR_SEQ_WRITE_SEEDS=1"
    );
    for seed in SEEDS {
        let bytes = std::fs::read(dir.join(file_name(seed))).expect("a committed seed reads");
        let program = (seed.program)();
        assert_eq!(
            bytes,
            program.encode(),
            "{}: rerun with CMDR_SEQ_WRITE_SEEDS=1",
            seed.name
        );
        assert!(bytes.len() <= MAX_INPUT_LEN, "{}", seed.name);
        assert_eq!(Program::decode(&bytes), program, "{}: doesn't round-trip", seed.name);
    }
}

/// Whether every step of `program` runs undisturbed on volumes that refuse nothing.
fn goes_undisturbed(program: &Program) -> bool {
    let refuses = |personality: Personality| personality.deletes_fail() || personality.renames_fail();
    let steady = match program.world.pair {
        Pair::Two(a, b) => !refuses(a) && !refuses(b),
        Pair::Same(a) => !refuses(a),
    };
    steady && (program.steps.iter()).all(|step| step.interrupt.kind == InterruptKind::None)
}

/// The seed on an engine that carries on past a failure: as clean, and the very same run where nothing fails.
fn replay_carrying_on(seed: &Seed) {
    let mut program = (seed.program)();
    let off = run_program(&program);
    program.world.carries_on = true;
    let on = run_program(&program);
    assert_ran_clean(seed.name, &on);
    // Side by side, and on the blocking pool that reads an archive, two runs can take turns another way.
    let in_one_order =
        program.world.zip == ZipOn::Neither && off.steps.iter().all(|step| step.concurrency.is_none_or(|n| n == 1));
    if goes_undisturbed(&program) && in_one_order {
        assert_eq!(off.transcript, on.transcript, "{}", seed.name);
    }
}

/// The seed with every undisturbed step losing one in three of the calls that carry an item over, from its
/// call `k` on. Answers how many files its operations list as failed: every step is judged, and the list
/// with it.
fn replay_refusing_some(seed: &Seed, k: u8) -> usize {
    let mut program = (seed.program)();
    program.world.carries_on = true;
    for step in &mut program.steps {
        if step.interrupt.kind == InterruptKind::None {
            step.interrupt = Interrupt {
                kind: InterruptKind::RefuseSome,
                k,
            };
        }
    }
    let ran = run_program(&program);
    assert_ran_clean(seed.name, &ran);
    (ran.steps.iter().filter_map(|step| step.terminal.as_ref()))
        .map(Terminal::files_listed)
        .sum()
}

/// Runs one seed from its committed bytes and holds it to everything a
/// seed promises: clean, every step acted (but the one it names as refused,
/// which refuses), every drawn interrupt fired, and
/// every route it names reached (read from its trace).
fn replay(seed: &Seed) {
    let bytes = std::fs::read(seed_dir().join(file_name(seed))).expect("a committed seed reads");
    let program = Program::decode(&bytes);
    let ran = run_program(&program);
    assert_ran_clean(seed.name, &ran);
    for (at, step) in ran.steps.iter().enumerate() {
        let refuses = seed.refused_at == Some(at);
        match &step.outcome {
            StepOutcome::Refused(_) if refuses => {}
            _ if refuses => panic!("{}: step {at} should refuse: {step:?}\n{program:?}", seed.name),
            StepOutcome::Refused(refusal) => panic!("{}: step {at} refused: {refusal:?}\n{program:?}", seed.name),
            StepOutcome::NothingToDo => panic!("{}: step {at} did nothing: {step:?}\n{program:?}", seed.name),
            StepOutcome::Settled | StepOutcome::Touched | StepOutcome::Undone => {}
        }
        assert_ne!(
            step.interrupt,
            InterruptFate::NeverFired,
            "{}: step {at}'s interrupt went dead",
            seed.name
        );
    }
    let reached = routes::reached(&program, &ran);
    let missed: Vec<&Route> = seed.routes.iter().filter(|route| !reached.contains(route)).collect();
    assert!(
        missed.is_empty(),
        "{}: reached {reached:?}, not {missed:?}\n{program:?}",
        seed.name
    );
}

/// The shard's seeds twice each, on an engine that carries on past a failure too, then all of them again in reverse, as the
/// fuzz lane runs inputs one after another in one process: state a seed
/// leaves can't change the next one's verdict.
fn replay_shard(shard: usize) {
    let seeds: Vec<&Seed> = SEEDS.iter().skip(shard).step_by(SHARDS).collect();
    for seed in &seeds {
        replay(seed);
        replay(seed);
    }
    for seed in seeds.iter().rev() {
        replay(seed);
    }
    for seed in &seeds {
        replay_carrying_on(seed);
    }
}

/// The shard's seeds with refusals of its own from a few calls on, on an engine that carries on past them.
fn refuse_shard(shard: usize) {
    let seeds = SEEDS.iter().skip(shard).step_by(SHARDS);
    let listed: usize = seeds
        .flat_map(|seed| [4, 11, 18, 25].map(|k| replay_refusing_some(seed, k)))
        .sum();
    assert!(
        listed > 0,
        "nothing failed in shard {shard}, so its lists were never judged"
    );
}

/// What a drive, a folder's rights, and a lost server do, each from two calls on.
const TROUBLES: [InterruptKind; 5] = [
    InterruptKind::BadSector,
    InterruptKind::DyingDrive,
    InterruptKind::ClosedFolder,
    InterruptKind::LostLanding { performed: false },
    InterruptKind::LostLanding { performed: true },
];

/// More shards than the others: each seed runs six times here, and CI's Windows machine is far slower. 16 also
/// parts the two slowest seeds, which 8 and 24 put together.
const TROUBLE_SHARDS: usize = 16;

/// The shard's seeds with each of [`TROUBLES`] in every undisturbed step, on an engine that carries on past
/// a failure, and with one of them on an engine that stops there: every step is judged. Which one, and from
/// which call on, goes round with the seeds. The engine that stops lists nothing.
fn trouble_shard(shard: usize) {
    let mut fired = 0;
    for (at, seed) in SEEDS.iter().enumerate().skip(shard).step_by(TROUBLE_SHARDS) {
        // By the seed's place alone, so another number of shards runs the same programs.
        let round = at / SHARDS + at % SHARDS;
        let carried = (TROUBLES.into_iter().enumerate()).map(|(n, kind)| (kind, [3, 12][(round + n) % 2], true));
        let stopped = (TROUBLES[round % TROUBLES.len()], 3, false);
        for (kind, k, carries_on) in carried.chain([stopped]) {
            let mut program = (seed.program)();
            program.world.carries_on = carries_on;
            for step in &mut program.steps {
                if step.interrupt.kind == InterruptKind::None {
                    step.interrupt = Interrupt { kind, k };
                }
            }
            let ran = run_program(&program);
            assert_ran_clean(seed.name, &ran);
            for step in &ran.steps {
                fired += usize::from(matches!(step.interrupt, InterruptFate::Fired(_)));
                let listed = step.terminal.as_ref().map_or(0, |it| it.files_listed() + it.not_sure());
                assert!(carries_on || listed == 0, "{}: {step:?}", seed.name);
            }
        }
    }
    assert!(fired > 0, "no trouble met anything in shard {shard}");
}

macro_rules! shards {
    ($run:ident: $($name:ident = $shard:expr),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                $run($shard);
            }
        )*
    };
}

shards!(
    replay_shard:
    replay_shard_0 = 0,
    replay_shard_1 = 1,
    replay_shard_2 = 2,
    replay_shard_3 = 3,
    replay_shard_4 = 4,
    replay_shard_5 = 5,
    replay_shard_6 = 6,
    replay_shard_7 = 7,
);

shards!(
    refuse_shard:
    refuse_shard_0 = 0,
    refuse_shard_1 = 1,
    refuse_shard_2 = 2,
    refuse_shard_3 = 3,
    refuse_shard_4 = 4,
    refuse_shard_5 = 5,
    refuse_shard_6 = 6,
    refuse_shard_7 = 7,
);

shards!(
    trouble_shard:
    trouble_shard_0 = 0,
    trouble_shard_1 = 1,
    trouble_shard_2 = 2,
    trouble_shard_3 = 3,
    trouble_shard_4 = 4,
    trouble_shard_5 = 5,
    trouble_shard_6 = 6,
    trouble_shard_7 = 7,
    trouble_shard_8 = 8,
    trouble_shard_9 = 9,
    trouble_shard_10 = 10,
    trouble_shard_11 = 11,
    trouble_shard_12 = 12,
    trouble_shard_13 = 13,
    trouble_shard_14 = 14,
    trouble_shard_15 = 15,
);

/// The call each interrupted seed stops at, by its method and its first path (a scratch name without its
/// uuid): the last call, for a seed with two interrupts. An engine that asks one more question moves every count behind it, and
/// a seed whose interrupt then lands elsewhere no longer tests what its name says.
const STOPS_AT: &[(&str, &str, &str)] = &[
    (
        "a write that fails is retried for its file",
        "write_from_stream",
        "/inbox/a.cmdr-tmp-",
    ),
    ("a cancel after the first landing keeps it", "get_metadata", "/inbox/a"),
    (
        "a rollback after the first landing takes it back",
        "get_metadata",
        "/inbox/a",
    ),
    ("a pause holds the copy until its resume", "get_metadata", "/inbox/a"),
    ("a paused copy cancelled keeps what landed", "get_metadata", "/inbox/a"),
    (
        "a session blip mid-write reconnects and carries on",
        "write_from_stream",
        "/inbox/a.cmdr-tmp-",
    ),
    (
        "a session gone mid-write fails the copy, and the next copy reconnects",
        "write_from_stream",
        "/inbox/a.cmdr-tmp-",
    ),
    (
        "a cut-off upload to WebDAV lands late and the recheck takes it",
        "write_from_stream",
        "/inbox/a.cmdr-tmp-",
    ),
    (
        "a zip edit whose pull fails leaves the zip as it was",
        "open_read_stream",
        "/box.zip",
    ),
    (
        "a zip edit paused while it applies holds on the gate, then cancelled keeps the zip",
        "open_read_stream",
        "/box.zip",
    ),
    (
        "a zip edit whose upload fails leaves the zip as it was",
        "write_from_stream",
        "/box.zip.cmdr-tmp-",
    ),
    (
        "a zip edit whose one-step swap is refused keeps the original",
        "rename",
        "/box.zip.cmdr-tmp-",
    ),
    (
        "a zip edit whose landing after the aside is refused puts the original back",
        "rename",
        "/box.zip.cmdr-tmp-",
    ),
    (
        "a move off a wide share keeps the original it got no answer for while the one beside it goes",
        "get_metadata",
        "/album/two.bin",
    ),
    (
        "a move between wide servers dropped among its deletes, then its way back cancelled among them",
        "delete_files",
        "/album/two (1).bin",
    ),
    (
        "a move into a zip whose source the gone session keeps says so",
        "get_metadata",
        "/a/notes.txt",
    ),
    (
        "a move out of a zip whose refused swap meets a blip takes its temp away",
        "get_metadata",
        "/box.zip",
    ),
    (
        "a move out of an S3 zip whose session goes as the new zip goes up leaves the old one whole",
        "publish_whole",
        "/box.zip",
    ),
    (
        "a move into a zip whose session goes mid-swap keeps its dest-only entries at the named aside",
        "rename",
        "/box.zip",
    ),
    (
        "a cross-type overwrite whose aside the share cant classify keeps it for the next sweep",
        "get_metadata",
        "/a",
    ),
    (
        "a move out of a zip whose session goes mid-swap keeps its skipped entries at the named aside",
        "rename",
        "/box.zip.cmdr-tmp-",
    ),
    (
        "a rescued file the next step moves keeps its name and its bytes",
        "get_metadata",
        "/a",
    ),
    (
        "an overwrite of a folder from a zip whose session blips names the folder at its aside",
        "open_random_reader",
        "/box.zip",
    ),
    (
        "a fault partway through an agents move leaves every source where it was or landed whole",
        "create_directory",
        "/album",
    ),
    (
        "a merge that keeps both leaves a file alone that took the new name",
        "exists",
        "/docs/album/inner/deep (1).bin",
    ),
    (
        "a move into a zip keeps the original its disk wont answer for and says so",
        "get_metadata",
        "/album/one.bin",
    ),
    (
        "a change cancelled midway keeps what changed, and the undo puts exactly that back",
        "read_attributes",
        "/album/one.bin",
    ),
    (
        "a write the volume refuses is counted skipped and journals nothing",
        "write_attributes",
        "/album/one.bin",
    ),
];

#[test]
fn every_interrupt_stops_where_its_seeds_name_says() {
    let mut stops = Vec::new();
    for seed in SEEDS {
        let ran = run_program(&(seed.program)());
        let fired = ran.steps.iter().rev().find_map(|step| match &step.interrupt {
            InterruptFate::Fired(fired) => Some(fired),
            _ => None,
        });
        let Some(fired) = fired else { continue };
        let path = fired.paths.first().map(|path| path.wire()).unwrap_or_default();
        let is_listed = STOPS_AT.iter().any(|(name, method, start)| {
            let is_there = match start.ends_with('-') {
                true => path.starts_with(start),
                false => path == *start,
            };
            *name == seed.name && *method == fired.method && is_there
        });
        if !is_listed {
            stops.push(format!("{}: {} at call {}, {path}", seed.name, fired.method, fired.at));
        }
    }
    assert!(
        stops.is_empty(),
        "move the interrupt back to where the name says, or list a new seed:\n{}",
        stops.join("\n")
    );
}

/// Together the seeds name every route the engine picks, so the per-land
/// replay witnesses each one.
#[test]
fn the_seeds_name_every_route() {
    let named: BTreeSet<Route> = SEEDS.iter().flat_map(|seed| seed.routes.iter().copied()).collect();
    let missing: Vec<Route> = Route::ALL.into_iter().filter(|route| !named.contains(route)).collect();
    assert!(missing.is_empty(), "no seed names {missing:?}");
}

/// Replays every input in the folder `CMDR_SEQ_WITNESS_DIR` names (a grown
/// corpus) and prints each route none of them reached, plus every input that
/// fails with its message's first line (the clause, so a mutant's catching
/// seeds read off it). With the variable unset it does nothing.
#[test]
#[allow(clippy::print_stdout, reason = "a hand-run cell prints the routes a corpus missed")]
fn print_the_routes_a_corpus_never_reached() {
    let Some(dir) = std::env::var_os("CMDR_SEQ_WITNESS_DIR") else {
        return;
    };
    let mut reached = BTreeSet::new();
    let (mut inputs, mut failed) = (0, 0);
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("CMDR_SEQ_WITNESS_DIR lists")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    paths.sort();
    for path in paths {
        let program = Program::decode(&std::fs::read(&path).expect("an input reads"));
        inputs += 1;
        match catch_unwind(AssertUnwindSafe(|| run_program(&program))) {
            Ok(ran) => reached.extend(routes::reached(&program, &ran)),
            Err(panic) => {
                failed += 1;
                let message = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("a panic with no message");
                let first_line = message.lines().next().unwrap_or_default();
                println!(
                    "fails (shrink it with CMDR_SEQ_SHRINK): {}\n  {first_line}",
                    path.display()
                );
            }
        }
    }
    std::panic::set_hook(quiet);
    let unreached: Vec<Route> = Route::ALL
        .into_iter()
        .filter(|route| !reached.contains(route))
        .collect();
    println!("inputs: {inputs}, failing: {failed}; routes never reached: {unreached:?}");
}
