//! The harness itself: the format round-trips, a program replays the same way
//! each time, and a failure shrinks to a short program.

use super::super::shrink::shrink_through;
use super::super::world::SplitMix;
use super::program::{Cancel, MAX_INPUT_LEN, Program, StepKind, candidates};
use super::run::run_program;

#[test]
fn every_program_reads_back_from_its_bytes_and_its_hex() {
    let mut rng = SplitMix::new(1);
    for len in 0..=MAX_INPUT_LEN + 4 {
        for _ in 0..20 {
            let bytes: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
            let program = Program::decode(&bytes);
            assert_eq!(Program::decode(&program.encode()), program);
            assert_eq!(Program::from_hex(&program.hex()), program);
            for smaller in candidates(&program) {
                assert_eq!(Program::decode(&smaller.encode()), smaller);
            }
        }
    }
}

/// Every seed twice, in two scratch folders: the same moments, events, and
/// files, so a cancel at moment `k` is the same cancel every time.
#[test]
fn a_program_replays_the_same_way_each_time() {
    for program in [super::seeds_tests::rolled_back(), super::seeds_tests::undone()] {
        let (one, other) = (run_program(&program), run_program(&program));
        assert!(!one.transcript.is_empty());
        assert_eq!(one.transcript, other.transcript, "{program:?}");
    }
}

/// A made-up failure (a cancelled move after some copy) comes down to the two
/// steps it needs, its cancel at the lowest moment, on the smallest tree.
#[test]
fn a_failure_shrinks_to_a_short_program() {
    let fails = |program: &Program| {
        let copies = program.steps.iter().position(|step| step.kind == StepKind::Copy)?;
        let late_move = |step: &super::program::Step| {
            step.kind == StepKind::Move && matches!(step.cancel, Cancel::RollBack(k) if k >= 3)
        };
        let failed = program.steps[copies..].iter().any(late_move);
        failed.then(|| format!("approved delivery missing: of {} steps", program.steps.len()))
    };
    let long = super::seeds_tests::long();
    assert!(fails(&long).is_some(), "{long:?}");
    let shrunk = shrink_through(&long, &candidates, &fails).expect("it fails");
    let kinds: Vec<StepKind> = shrunk.program.steps.iter().map(|step| step.kind).collect();
    assert_eq!(kinds, [StepKind::Copy, StepKind::Move], "{:?}", shrunk.program);
    assert_eq!(shrunk.program.steps[1].cancel, Cancel::RollBack(3));
    assert_eq!(shrunk.program.encode()[..3], [0, 0, 0], "{:?}", shrunk.program);
}
