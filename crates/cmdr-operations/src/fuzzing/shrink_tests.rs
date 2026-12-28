//! The shrinker finds the smallest program that fails the same way, and the
//! `CMDR_SEQ_SHRINK` cell runs it over a fuzz artifact.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{failure_key, shrink};
use crate::fuzzing::personality::{Backend, Pair, Personality};
use crate::fuzzing::program::{
    Barriers, Fault, Interrupt, InterruptKind, Layout, Program, Step, StepKind, World, ZipOn,
};
use crate::fuzzing::run::run_program;
use crate::fuzzing::scripted_volume::Side;
use crate::fuzzing::seeds::step;
use crate::types::ConflictResolution;

/// A step of `kind` with `interrupt` at call `k`.
fn interrupted(kind: StepKind, interrupt: InterruptKind, k: u8) -> Step {
    let mut s = step(kind, Side::A, 0b1011, 2, ConflictResolution::Overwrite);
    s.interrupt = Interrupt { kind: interrupt, k };
    s
}

/// The synthetic failure: any `Delete` whose interrupt fires at call 3 or later.
fn fails_on_a_late_delete_interrupt(program: &Program) -> Option<String> {
    program
        .steps
        .iter()
        .any(|s| s.kind == StepKind::Delete && s.interrupt.kind != InterruptKind::None && s.interrupt.k >= 3)
        .then(|| "a late delete interrupt".to_owned())
}

#[test]
fn a_synthetic_failure_shrinks_to_its_one_step_at_its_lowest_call() {
    let smb_with_knobs = Personality::normalize(Backend::Smb as u16 | 0b11 << 3 | 1 << 8).encode();
    let program = Program {
        world: World {
            layout: Layout::Mirrored,
            pair: Pair::normalize(smb_with_knobs, Backend::S3 as u16, false),
            zip: ZipOn::A,
            files: 8,
            barriers: Barriers::AtTheEnd,
            agent: false,
            carries_on: false,
            seed: 4242,
        },
        steps: vec![
            interrupted(StepKind::Copy, InterruptKind::Cancel, 9),
            interrupted(StepKind::Delete, InterruptKind::Fail(Fault::Io), 30),
            interrupted(StepKind::Move, InterruptKind::None, 0),
            interrupted(StepKind::Delete, InterruptKind::PauseThenResume, 2),
            interrupted(StepKind::Touch, InterruptKind::None, 0),
            interrupted(StepKind::ZipEdit, InterruptKind::SessionBlip, 40),
        ],
    };
    let shrunk = shrink(&program, &fails_on_a_late_delete_interrupt).expect("the program fails");
    assert_eq!(shrunk.program.steps.len(), 1, "{:?}", shrunk.program);
    assert_eq!(shrunk.program.steps[0].kind, StepKind::Delete, "{:?}", shrunk.program);
    assert_eq!(shrunk.program.steps[0].interrupt.k, 3, "{:?}", shrunk.program);
    assert_eq!(shrunk.message, "a late delete interrupt");
    // The world shrank too: every knob it could drop is off.
    assert_eq!(shrunk.program.world.zip, ZipOn::Neither, "{:?}", shrunk.program);
    assert_eq!(shrunk.program.world.files, 1, "{:?}", shrunk.program);
}

#[test]
fn a_program_that_passes_has_nothing_to_shrink() {
    let program = Program {
        world: crate::fuzzing::seeds::world(Layout::Flat, Pair::normalize(0, 1, false), 2, 1),
        steps: vec![interrupted(StepKind::Delete, InterruptKind::Cancel, 2)],
    };
    assert!(shrink(&program, &fails_on_a_late_delete_interrupt).is_none());
}

#[test]
fn a_failure_is_matched_by_its_clause_not_its_paths() {
    let key = failure_key("approved delivery missing: /a (1) should be Deliver at test_side_a:/a (1)");
    assert_eq!(key, "approved delivery missing");
    assert_eq!(failure_key("a panic of its own"), "a panic of its own");
}

/// `run_program`'s failure message for `program`, or `None` when it passes.
/// A panic anywhere in the run unwinds here (the engine's own spawned tasks
/// settle with no outcome instead, which clause 9 reports).
fn run_and_judge(program: &Program) -> Option<String> {
    catch_unwind(AssertUnwindSafe(|| run_program(program)))
        .err()
        .map(
            |payload| match (payload.downcast_ref::<String>(), payload.downcast_ref::<&str>()) {
                (Some(message), _) => message.clone(),
                (None, Some(message)) => (*message).to_owned(),
                (None, None) => "a panic with no message".to_owned(),
            },
        )
}

/// Shrinks the fuzz artifact `CMDR_SEQ_SHRINK` names and prints the result,
/// ready to commit as a seed and a regression test (`DETAILS.md` §
/// "Shrinking"). With the variable unset it does nothing.
#[test]
#[allow(clippy::print_stdout, reason = "a hand-run cell prints the shrunk program to commit")]
fn shrink_the_artifact_named_by_cmdr_seq_shrink() {
    let Some(path) = std::env::var_os("CMDR_SEQ_SHRINK") else {
        return;
    };
    let bytes = std::fs::read(&path).expect("a readable artifact");
    let program = Program::decode(&bytes);
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let shrunk = shrink(&program, &run_and_judge);
    std::panic::set_hook(quiet);
    match shrunk {
        None => println!(
            "the original passed here: it needs the fuzz build's seeded tokio RNG (reproduce it there, \
             `fuzz/DETAILS.md`), or the code changed since it failed\n{program:?}"
        ),
        Some(shrunk) => println!(
            "shrunk from {} steps to {}: {}\n{:?}bytes (hex): {}",
            program.steps.len(),
            shrunk.program.steps.len(),
            shrunk.message,
            shrunk.program,
            shrunk
                .program
                .encode()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        ),
    }
}
