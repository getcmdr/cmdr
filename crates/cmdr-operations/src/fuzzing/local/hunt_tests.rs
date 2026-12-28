//! The long hunt over random programs, and the replay of one, both by hand
//! only: each does nothing until its environment variable is set. Commands:
//! `DETAILS.md` § "Hunting".

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use super::super::shrink::{failure_key, shrink_through};
use super::super::world::SplitMix;
use super::program::{MAX_INPUT_LEN, Program, candidates};
use super::run::{StepOutcome, run_patiently, run_program};
use super::world::CLEANED_BY;

/// What the hunt gives a background cleanup, far past any slow moment of a busy
/// machine: what's still there then is a leftover, not a late one.
const PATIENCE: Duration = Duration::from_secs(60);

/// `program`'s finding, or `None` when every step was safe.
pub(super) fn finding(program: &Program) -> Option<String> {
    finding_after(program, CLEANED_BY)
}

/// [`finding`], giving a stopped transfer's background cleanup `patience`.
fn finding_after(program: &Program, patience: Duration) -> Option<String> {
    let panic = catch_unwind(AssertUnwindSafe(|| run_patiently(program, patience))).err()?;
    Some(match (panic.downcast_ref::<String>(), panic.downcast_ref::<&str>()) {
        (Some(message), _) => message.clone(),
        (None, Some(message)) => (*message).to_owned(),
        (None, None) => "a panic with no message".to_owned(),
    })
}

/// The program `CMDR_LOCAL_SEQ_REPLAY` spells in hex: its listing, each step
/// as it ran, and its finding, shrunk.
#[test]
#[allow(clippy::print_stdout, reason = "a hand-run cell prints the program it replays")]
fn replay_the_program_named_by_cmdr_local_seq_replay() {
    let Some(hex) = std::env::var_os("CMDR_LOCAL_SEQ_REPLAY") else {
        return;
    };
    let program = Program::from_hex(hex.to_str().expect("hex is text"));
    println!("{program:?}");
    match shrink_through(&program, &candidates, &finding) {
        None => {
            for step in run_program(&program).steps {
                println!("  {step:?}");
            }
        }
        Some(shrunk) => println!("shrunk to {:?}{}", shrunk.program, shrunk.message),
    }
}

/// Runs random programs for `CMDR_LOCAL_SEQ_HUNT=<generator seed>:<seconds>`,
/// and prints how many ran, what their steps came to, and the shortest program
/// of each kind of finding. Two hunts at once take two generator seeds.
#[test]
#[allow(clippy::print_stdout, reason = "a hand-run cell prints what it found")]
fn hunt_as_long_as_cmdr_local_seq_hunt_says() {
    let Some(asked) = std::env::var_os("CMDR_LOCAL_SEQ_HUNT") else {
        return;
    };
    let asked = asked.to_str().expect("<seed>:<seconds>").split_once(':');
    let (seed, seconds) = asked.expect("<seed>:<seconds>");
    let mut rng = SplitMix::new(seed.parse().expect("a whole number"));
    let until = Instant::now() + Duration::from_secs(seconds.parse().expect("a whole number of seconds"));
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut programs = 0;
    let mut outcomes: BTreeMap<&str, usize> = BTreeMap::new();
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    while Instant::now() < until {
        let bytes: Vec<u8> = (0..MAX_INPUT_LEN).map(|_| rng.byte()).collect();
        let program = Program::decode(&bytes);
        programs += 1;
        let Some(message) = finding_after(&program, PATIENCE) else {
            continue;
        };
        let times = found.entry(kind_of_finding(&message, &program)).or_default();
        *times += 1;
        // Shrinking one takes a hundred runs, and two of a kind show whether they're one bug.
        if *times > 2 {
            continue;
        }
        match shrink_through(&program, &candidates, &finding) {
            Some(shrunk) => println!("FOUND {:?}{}\n", shrunk.program, shrunk.message),
            None => println!("FOUND ONCE, and its replay ran clean: {program:?}{message}\n"),
        }
    }
    std::panic::set_hook(quiet);
    // What the steps come to, off a sample: a hunt whose steps all refuse finds nothing.
    let mut rng = SplitMix::new(seed.parse().expect("a whole number"));
    for _ in 0..programs.min(300) {
        let bytes: Vec<u8> = (0..MAX_INPUT_LEN).map(|_| rng.byte()).collect();
        let Ok(ran) = catch_unwind(AssertUnwindSafe(|| run_program(&Program::decode(&bytes)))) else {
            continue;
        };
        for step in ran.steps {
            *outcomes.entry(kind_of(&step.outcome)).or_default() += 1;
            *outcomes.entry("cancel fired").or_default() += usize::from(step.cancelled);
            *outcomes.entry("fault fired").or_default() += usize::from(step.faulted);
            *outcomes.entry("files listed as failed").or_default() += step.listed;
        }
    }
    println!("programs: {programs}, steps in a sample of 300: {outcomes:?}");
    for (kind, times) in found {
        println!("  {times} x {kind}");
    }
}

/// What tells findings apart while hunting: the clause, what the transfer was
/// (its policy, how it ended), every reason an undo gave, and whether the tree holds links.
fn kind_of_finding(message: &str, program: &Program) -> String {
    let after = |mark: &str| {
        let words = message.split(mark).skip(1);
        let mut found: Vec<&str> = words.filter_map(|rest| rest.split([',', ' ', '(']).next()).collect();
        found.sort_unstable();
        found.dedup();
        found.join("+")
    };
    format!(
        "{}, move {}, {}, ended {}, undo said [{}], links {}",
        failure_key(message),
        after("is_move: "),
        after("policy: "),
        after("\n  outcome: "),
        after("reason: "),
        program.world.links
    )
}

pub(super) fn kind_of(outcome: &StepOutcome) -> &'static str {
    match outcome {
        StepOutcome::Completed => "completed",
        StepOutcome::Cancelled => "cancelled",
        StepOutcome::Failed => "failed",
        StepOutcome::NothingToDo => "nothing to do",
        StepOutcome::Touched => "touched",
        StepOutcome::Undone { skipped: 0, .. } => "undone",
        StepOutcome::Undone { .. } => "undone in part",
        StepOutcome::UndoRefused => "undo refused",
    }
}
