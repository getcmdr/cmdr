//! Every interrupt kind fires at the exact call its `k` names (or the first
//! call past it where it can), the same way on every run, and the step oracle
//! holds over what it did: cancel keeps what landed, rollback takes it back,
//! a pause resumes, a dropped session reconnects or fails the step, and a
//! late partial is taken by the recheck.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::Fired;
use crate::fuzzing::judge::{Change, Tamper, Terminal};
use crate::fuzzing::personality::{Backend, Pair, Personality};
use crate::fuzzing::program::{Fault, InterruptKind, Layout, Program, StepKind};
use crate::fuzzing::run::{InterruptFate, Ran, run_program, run_program_tampered};
use crate::fuzzing::scripted_volume::Side;
use crate::fuzzing::seeds::{a_merge_whose_new_name_is_taken, interrupted_copy, smb_with_outage};
use crate::transfer::volume::messages::ROLLBACK_LEFT_NEW;
use crate::types::CancelRollbackOutcome;

fn bare(backend: Backend) -> u16 {
    Personality::normalize(backend as u16).encode()
}

fn smb() -> u16 {
    bare(Backend::Smb)
}

/// Where step `at`'s interrupt fired.
fn fired(ran: &Ran, at: usize) -> &Fired {
    match &ran.steps[at].interrupt {
        InterruptFate::Fired(fired) => fired,
        other => panic!("step {at}'s interrupt didn't fire: {other:?}\n{:#?}", ran.steps[at]),
    }
}

/// Asserts step 0's interrupt fired at call `k` on `side`'s `method`, and
/// that call is in the trace where the firing says.
fn fired_at(ran: &Ran, k: usize, side: Side, method: &str) {
    let fired = fired(ran, 0);
    assert_eq!((fired.at, fired.side, fired.method), (k, side, method), "{fired:?}");
    let call = &ran.calls[k];
    assert_eq!((call.side, call.method), (side, method), "the trace's call {k}");
}

fn terminal(ran: &Ran, at: usize) -> &Terminal {
    ran.steps[at].terminal.as_ref().expect("the step's operation ended")
}

fn rollback_outcome(ran: &Ran, at: usize) -> CancelRollbackOutcome {
    match terminal(ran, at) {
        Terminal::Cancelled(event) => event.rollback.outcome,
        other => panic!("not a cancel: {other:?}"),
    }
}

/// Whether side B's store held `path` when the run ended (the transcript's
/// final-state lines).
fn b_holds(ran: &Ran, path: &str) -> bool {
    let line = format!("held B {path} ");
    ran.transcript.iter().any(|held| held.starts_with(&line))
}

#[test]
fn a_failed_write_fires_at_its_call_and_ends_the_copy_with_its_temp_taken() {
    let ran = run_program(&interrupted_copy(smb(), InterruptKind::Fail(Fault::Io), 11));
    fired_at(&ran, 11, Side::B, "write_from_stream");
    assert!(matches!(terminal(&ran, 0), Terminal::Failed(_)), "{:?}", ran.steps[0]);
    assert_eq!(ran.calls[12].method, "delete", "the abandon takes the temp");
    assert!(!ran.transcript.iter().any(|line| line.starts_with("held B /inbox/a")));
}

#[test]
fn a_fault_waits_for_the_first_call_that_can_carry_it() {
    // Calls 4 to 6 ask `unknown_length_files`, which answers a count and can't
    // carry an error, so the fault lands on call 7, the space query.
    let ran = run_program(&interrupted_copy(smb(), InterruptKind::Fail(Fault::StorageFull), 4));
    fired_at(&ran, 7, Side::B, "get_space_info_at");
}

#[test]
fn a_cancel_after_the_first_landing_keeps_it() {
    let program = interrupted_copy(smb(), InterruptKind::Cancel, 13);
    let ran = run_program(&program);
    fired_at(&ran, 13, Side::B, "get_metadata");
    assert_eq!(rollback_outcome(&ran, 0), CancelRollbackOutcome::NotRolledBack);
    assert!(b_holds(&ran, "/inbox/a"), "cancel keeps what it copied");
}

#[test]
fn a_cancel_at_the_first_call_stops_the_copy_before_anything_lands() {
    let ran = run_program(&interrupted_copy(smb(), InterruptKind::Cancel, 0));
    fired_at(&ran, 0, Side::B, "write_access_at");
    assert_eq!(rollback_outcome(&ran, 0), CancelRollbackOutcome::NotRolledBack);
    assert!(!b_holds(&ran, "/inbox/a"));
}

#[test]
fn a_rollback_takes_back_the_landed_file_and_trips_clause_7_when_one_stays() {
    let program = interrupted_copy(smb(), InterruptKind::CancelWithRollback, 13);
    let ran = run_program(&program);
    fired_at(&ran, 13, Side::B, "get_metadata");
    assert_eq!(rollback_outcome(&ran, 0), CancelRollbackOutcome::RolledBack);
    assert!(!b_holds(&ran, "/inbox/a"), "the landed file went back");
    // The safety grid's Tier B cancel: a new file the rollback says it took.
    let tamper = Tamper {
        after_step: 0,
        side: Side::B,
        change: Change::PlantFile("/inbox/planted.txt".to_owned()),
    };
    let panic = catch_unwind(AssertUnwindSafe(|| run_program_tampered(&program, Some(&tamper))))
        .expect_err("clause 7 should have fired");
    let text = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(text.starts_with(ROLLBACK_LEFT_NEW), "got: {text}");
}

#[test]
fn a_pause_holds_the_copy_until_its_resume() {
    let ran = run_program(&interrupted_copy(smb(), InterruptKind::PauseThenResume, 13));
    fired_at(&ran, 13, Side::B, "get_metadata");
    assert!(matches!(terminal(&ran, 0), Terminal::Complete(_)), "{:?}", ran.steps[0]);
}

#[test]
fn a_paused_copy_cancelled_keeps_what_landed() {
    let program = interrupted_copy(smb(), InterruptKind::PauseThenCancel, 13);
    let ran = run_program(&program);
    fired_at(&ran, 13, Side::B, "get_metadata");
    assert_eq!(rollback_outcome(&ran, 0), CancelRollbackOutcome::NotRolledBack);
    assert!(b_holds(&ran, "/inbox/a"));
}

#[test]
fn a_session_blip_mid_write_reconnects_and_carries_on() {
    let ran = run_program(&interrupted_copy(smb_with_outage(), InterruptKind::SessionBlip, 11));
    fired_at(&ran, 11, Side::B, "write_from_stream");
    assert_eq!(
        ran.calls[12].method, "attempt_reconnect",
        "the first reconnect is the one"
    );
    assert!(matches!(terminal(&ran, 0), Terminal::Complete(_)), "{:?}", ran.steps[0]);
}

#[test]
fn a_session_on_a_side_without_one_waits_for_the_side_that_has_it() {
    // Side A is a phone (no session): the drop lands on B's first call past k.
    let ran = run_program(&interrupted_copy(smb_with_outage(), InterruptKind::SessionBlip, 9));
    fired_at(&ran, 10, Side::B, "write_is_single_shot");
}

#[test]
fn a_session_gone_fails_the_step_and_the_next_one_reconnects() {
    let mut program = interrupted_copy(smb_with_outage(), InterruptKind::SessionGone, 11);
    let again = program.steps[0];
    program.steps.push(crate::fuzzing::program::Step {
        interrupt: crate::fuzzing::program::Interrupt {
            kind: InterruptKind::None,
            k: 0,
        },
        ..again
    });
    let ran = run_program(&program);
    fired_at(&ran, 11, Side::B, "write_from_stream");
    assert!(matches!(terminal(&ran, 0), Terminal::Failed(_)), "{:?}", ran.steps[0]);
    assert!(matches!(terminal(&ran, 1), Terminal::Complete(_)), "{:?}", ran.steps[1]);
}

#[test]
fn a_cut_off_upload_lands_late_and_the_recheck_takes_it() {
    let program = interrupted_copy(bare(Backend::Webdav), InterruptKind::LateLanding, 0);
    let ran = run_program(&program);
    let fired = fired(&ran, 0);
    assert_eq!((fired.at, fired.method), (11, "write_from_stream"), "{fired:?}");
    let planted = fired.planted.as_ref().expect("the partial landed");
    assert!(!b_holds(&ran, planted.as_str()), "the recheck took the late partial");
}

#[test]
fn a_late_landing_never_fires_where_cut_off_writes_dont_land_late() {
    let ran = run_program(&interrupted_copy(smb(), InterruptKind::LateLanding, 0));
    assert_eq!(ran.steps[0].interrupt, InterruptFate::NeverFired);
}

/// The name goes to somebody else right after Cmdr found it free: their file is still there when
/// the move ends, and the move says it couldn't finish.
#[test]
fn a_name_taken_after_the_look_keeps_what_took_it() {
    let program = a_merge_whose_new_name_is_taken(Backend::Smb);
    let ran = run_program(&program);
    let fired = fired(&ran, 1);
    assert_eq!(
        fired,
        self::fired(&run_program(&program), 1),
        "the same call on every run"
    );
    assert_eq!(fired.method, "exists", "{fired:?}");
    let taken = fired.planted.as_ref().expect("a file took the name");
    assert!(taken.as_str().contains(" (1)"), "{taken:?}");
    let line = format!("held A {} ", taken.as_str());
    assert!(
        ran.transcript.iter().any(|held| held.starts_with(&line)),
        "{:#?}",
        ran.steps[1]
    );
    assert!(matches!(terminal(&ran, 1), Terminal::Failed(_)), "{:?}", ran.steps[1]);
}

#[test]
fn an_interrupt_past_the_last_call_never_fires() {
    let ran = run_program(&interrupted_copy(smb(), InterruptKind::Cancel, 200));
    assert_eq!(ran.steps[0].interrupt, InterruptFate::NeverFired);
    assert!(matches!(terminal(&ran, 0), Terminal::Complete(_)), "{:?}", ran.steps[0]);
}

/// An Overwrite onto WebDAV swaps each original through an aside; the
/// aside's delete refused once leaves it on record for the volume's next
/// sweep (`staged_write_landing_aside.rs::discard_aside`), which the oracle
/// lets stay because the volume refused that delete.
#[test]
fn an_aside_whose_delete_the_volume_refuses_stays_on_record() {
    // Byte 8 was `0xf9` as found: a kind nibble past the list, which read as its index
    // modulo the list. Re-spelled at its index (`0xf0`, Copy) once the list grew. The flags byte
    // was `0xf6`: its free top bit became the agent flag, so it's cleared (a person's program).
    // The first byte was `0xa4`: bit 2 became the switch that carries on, so it's cleared too.
    // The last byte is the call it breaks, the aside's delete.
    let program = Program::decode(&[
        0xa0, 0x43, 0x00, 0x9b, 0x6c, 0x76, 0xa4, 0x6a, 0xf0, 0xec, 0x26, 0x9b, 0x01, 25,
    ]);
    let ran = run_program(&program);
    let fired = fired(&ran, 0);
    assert_eq!(
        (fired.at, fired.side, fired.method),
        (25, Side::A, "delete"),
        "{fired:?}"
    );
    let aside = fired.paths[0].as_str();
    assert!(aside.starts_with("/café.txt.cmdr-temp-"), "{aside}");
    assert!(matches!(terminal(&ran, 0), Terminal::Complete(_)), "{:?}", ran.steps[0]);
    assert!(
        ran.transcript
            .iter()
            .any(|line| line.starts_with("held A /café.txt.cmdr-temp-")),
        "the aside stays"
    );
}

/// Every interrupt kind, run twice: the same call, the same fate.
#[test]
fn every_interrupt_kind_fires_at_the_same_call_on_every_run() {
    let kinds = [
        (smb(), InterruptKind::Fail(Fault::PermissionDenied), 9),
        (smb(), InterruptKind::Fail(Fault::DeviceDisconnected), 16),
        (smb(), InterruptKind::Cancel, 20),
        (smb(), InterruptKind::CancelWithRollback, 24),
        (smb(), InterruptKind::PauseThenResume, 18),
        (smb(), InterruptKind::PauseThenCancel, 22),
        (smb_with_outage(), InterruptKind::SessionBlip, 23),
        (smb_with_outage(), InterruptKind::SessionGone, 17),
        (bare(Backend::Webdav), InterruptKind::LateLanding, 14),
    ];
    for (dest, kind, k) in kinds {
        let program = interrupted_copy(dest, kind, k);
        let first = run_program(&program);
        let again = run_program(&program);
        // A planted path's scratch uuid counts on across runs in one process.
        let fate = |ran: &Ran| {
            let fired = fired(ran, 0);
            (fired.at, fired.side, fired.method, fired.planted.is_some())
        };
        assert_eq!(fate(&first), fate(&again), "{kind:?}");
        let methods = |ran: &Ran| {
            ran.calls
                .iter()
                .map(|call| (call.side, call.method))
                .collect::<Vec<_>>()
        };
        assert_eq!(methods(&first), methods(&again), "{kind:?}");
    }
}

/// What a drive, a folder's rights, and a lost server do to a move of a local disk's three folders and its
/// files onto a share, stopping at the first failure or carrying on past it.
fn troubled_move(kind: InterruptKind, k: u8, carries_on: bool) -> Ran {
    let mut program = interrupted_copy(smb_with_outage(), kind, k);
    let local = Personality::normalize(Backend::Local as u16).encode();
    program.world.pair = Pair::normalize(local, smb_with_outage(), false);
    program.world.layout = Layout::Deep;
    program.world.files = 8;
    program.world.carries_on = carries_on;
    program.steps[0].kind = StepKind::Move;
    program.steps[0].sources = u8::MAX;
    run_program(&program)
}

/// How a troubled move ended: whether it finished, how many files it lists, and how many it isn't sure of.
fn trouble(kind: InterruptKind, k: u8, carries_on: bool) -> (bool, usize, usize) {
    let ran = troubled_move(kind, k, carries_on);
    let _ = fired(&ran, 0);
    let end = terminal(&ran, 0);
    (matches!(end, Terminal::Complete(_)), end.files_listed(), end.not_sure())
}

#[test]
fn a_bad_sector_is_one_item_of_the_list() {
    assert_eq!(trouble(InterruptKind::BadSector, 0, true), (true, 1, 0));
    assert_eq!(trouble(InterruptKind::BadSector, 0, false), (false, 0, 0));
}

/// The third file it can't read ends it. The first two are on the list.
#[test]
fn a_dying_drive_ends_the_move() {
    assert_eq!(trouble(InterruptKind::DyingDrive, 0, true), (false, 2, 0));
    assert_eq!(trouble(InterruptKind::DyingDrive, 0, false), (false, 0, 0));
}

#[test]
fn a_folder_that_wont_open_is_one_item_of_the_list() {
    assert_eq!(trouble(InterruptKind::ClosedFolder, 0, true), (true, 1, 0));
    assert_eq!(trouble(InterruptKind::ClosedFolder, 0, false), (false, 0, 0));
}

#[test]
fn a_server_lost_at_a_rename_leaves_one_file_in_doubt() {
    for performed in [false, true] {
        let kind = InterruptKind::LostLanding { performed };
        assert_eq!(trouble(kind, 0, true), (false, 0, 1), "performed: {performed}");
        assert_eq!(trouble(kind, 0, false), (false, 0, 0), "performed: {performed}");
    }
}
