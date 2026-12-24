//! A fault or a pause in each phase of a remote zip edit (pull, apply,
//! upload, swap) lands at the call it names and leaves the archive whole; the
//! zip seeds themselves (one per zip step kind, one per phase) run in
//! `run_tests.rs`' seed cells.

use crate::fuzzing::judge::Terminal;
use crate::fuzzing::personality::Backend;
use crate::fuzzing::program::{Fault, InterruptKind, Program};
use crate::fuzzing::run::{InterruptFate, Ran, run_program};
use crate::fuzzing::seeds::zip_edit_phase;

/// Every call's line, for a failure message.
fn trace(ran: &Ran) -> String {
    ran.calls
        .iter()
        .enumerate()
        .map(|(at, call)| format!("{at}: {:?} {} {:?}", call.side, call.method, call.paths))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs the one-step `program`, asserts its interrupt fired on `method`, and
/// answers its terminal event.
fn fires_on(program: &Program, method: &str) -> Terminal {
    let ran = run_program(program);
    let step = &ran.steps[0];
    match &step.interrupt {
        InterruptFate::Fired(fired) => assert_eq!(fired.method, method, "{step:?}\n{}", trace(&ran)),
        fate => panic!("the interrupt didn't fire: {fate:?}\n{}", trace(&ran)),
    }
    step.terminal.clone().expect("the edit ended with an outcome")
}

#[test]
fn a_fault_in_the_pull_fails_the_edit_before_anything_is_written() {
    let program = zip_edit_phase(Backend::Smb, InterruptKind::Fail(Fault::Io), 2);
    assert!(matches!(fires_on(&program, "open_read_stream"), Terminal::Failed(_)));
}

/// Regression anchor: the apply runs on the blocking pool and parks on the
/// pause gate there, which holds the paused clock still, so a resume on a
/// virtual-time timer never came and the program hung. The pause's other
/// half now also wakes on the park.
#[test]
fn a_pause_that_lands_in_the_apply_parks_it_and_its_resume_lets_it_finish() {
    let program = zip_edit_phase(Backend::Smb, InterruptKind::PauseThenResume, 2);
    assert!(matches!(fires_on(&program, "open_read_stream"), Terminal::Complete(_)));
}

#[test]
fn a_cancel_while_the_apply_is_paused_stops_it_before_the_upload() {
    let program = zip_edit_phase(Backend::Smb, InterruptKind::PauseThenCancel, 2);
    assert!(matches!(fires_on(&program, "open_read_stream"), Terminal::Cancelled(_)));
}

#[test]
fn a_fault_in_the_upload_fails_the_edit_before_the_swap() {
    let program = zip_edit_phase(Backend::Smb, InterruptKind::Fail(Fault::StorageFull), 4);
    assert!(matches!(fires_on(&program, "write_from_stream"), Terminal::Failed(_)));
}

#[test]
fn a_refused_swap_fails_the_edit_with_the_original_in_place() {
    // SMB replaces in one step; SFTP sets the original aside first, and a
    // refused landing puts it back.
    for (backend, k) in [(Backend::Smb, 7), (Backend::Sftp, 8)] {
        let program = zip_edit_phase(backend, InterruptKind::Fail(Fault::PermissionDenied), k);
        let terminal = fires_on(&program, "rename");
        assert!(matches!(terminal, Terminal::Failed(_)), "{backend:?}: {terminal:?}");
    }
}

/// Clause 6 on a real run: the delete seed passes, and the same run with the
/// archive's name holding a part once the edit settles trips it.
#[test]
fn an_archive_left_holding_a_part_trips_clause_6() {
    use crate::fuzzing::judge::{Change, Tamper};
    use crate::fuzzing::run::run_program_tampered;
    use crate::fuzzing::scripted_volume::Side;
    use crate::fuzzing::world::ZIP;
    use crate::transfer::volume::messages::ARCHIVE_TORN;
    let program = zip_edit_phase(Backend::Smb, InterruptKind::None, 0);
    run_program(&program);
    let tamper = Tamper {
        after_step: 0,
        side: Side::A,
        change: Change::Replace(ZIP.to_owned()),
    };
    let panic = std::panic::catch_unwind(|| run_program_tampered(&program, Some(&tamper)))
        .expect_err("clause 6 should have fired");
    let text = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(text.starts_with(ARCHIVE_TORN), "{text}");
}
