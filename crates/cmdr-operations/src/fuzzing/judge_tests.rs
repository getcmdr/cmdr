//! Characterization: grid cells the vocabulary reaches, written as programs.
//! Each runs clean through the step oracle (and gives its clause work to do),
//! then fails with exactly its clause's message once the world is broken by
//! hand between the step's settle and the oracle's look.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{Change, Tamper};
use crate::fuzzing::personality::{Backend, Pair, Personality};
use crate::fuzzing::program::{
    Barriers, Interrupt, InterruptKind, Layout, Preview, Program, Step, StepKind, World, ZipEditKind, ZipOn,
};
use crate::fuzzing::run::{InterruptFate, Ran, StepOutcome, run_program, run_program_tampered};
use crate::fuzzing::scripted_volume::Side;
use crate::transfer::volume::StepAct;
use crate::transfer::volume::messages::{
    COPY_CHANGED_SOURCE, DELIVERY_MISSING, DEST_ONLY_CHANGED, MOVE_REMOVED_UNLANDED, TEMP_UNREPORTED, USER_BYTES_LOST,
};
use crate::types::ConflictResolution;

fn two(a: Backend, b: Backend) -> Pair {
    let bare = |backend: Backend| Personality::normalize(backend as u16).encode();
    Pair::normalize(bare(a), bare(b), false)
}

fn program(layout: Layout, pair: Pair, files: u8, seed: u16, steps: Vec<Step>) -> Program {
    Program {
        world: World {
            layout,
            pair,
            zip: ZipOn::Neither,
            files,
            barriers: Barriers::EveryNote,
            agent: false,
            carries_on: false,
            seed,
        },
        steps,
    }
}

fn step(kind: StepKind, side: Side, sources: u8, to: u8, policy: ConflictResolution) -> Step {
    Step {
        kind,
        side,
        sources,
        to,
        policy,
        answer: ConflictResolution::Skip,
        apply_to_all: false,
        preview: Preview::Miss,
        zip_edit: ZipEditKind::Delete,
        interrupt: Interrupt {
            kind: InterruptKind::None,
            k: 0,
        },
    }
}

/// A copy of A's `/album` onto B's root, where B's `/album` holds a
/// dest-only `one.bin` (the safety grid's Tier A merge).
fn merge_into_a_folder() -> Program {
    program(
        Layout::Nested,
        two(Backend::Smb, Backend::Sftp),
        5,
        6,
        vec![step(StepKind::Copy, Side::A, 0b10, 0, ConflictResolution::Overwrite)],
    )
}

/// Every name clashes, onto SFTP, which has no one-step replace: the
/// safe-replace grid's Overwrite through the aside (or, with `Rename`, its
/// Rename clash).
fn clash_onto_sftp(policy: ConflictResolution) -> Program {
    program(
        Layout::Mirrored,
        two(Backend::Mtp, Backend::Sftp),
        3,
        7,
        vec![step(StepKind::Copy, Side::A, 0b111, 0, policy)],
    )
}

/// A phone's files moved across into a share's empty inbox: the cross-volume
/// move's source sweep.
fn move_across() -> Program {
    program(
        Layout::Flat,
        two(Backend::Mtp, Backend::Smb),
        5,
        17,
        vec![step(StepKind::Move, Side::A, 0b0111, 1, ConflictResolution::Rename)],
    )
}

/// A delete on A, with B standing by.
fn delete_on_a() -> Program {
    program(
        Layout::Nested,
        two(Backend::Smb, Backend::Sftp),
        5,
        6,
        vec![step(StepKind::Delete, Side::A, 0b1, 0, ConflictResolution::Stop)],
    )
}

fn transfer_of(ran: &Ran) -> &crate::transfer::volume::Transfer {
    match ran.steps[0].act.as_ref() {
        Some(StepAct::Transfer(transfer)) => transfer,
        other => panic!("not a transfer: {other:?}"),
    }
}

/// Runs `program` broken by `tamper` and asserts the first clause to fire is `message`'s.
fn trips(message: &str, program: &Program, tamper: Tamper) {
    let panic = catch_unwind(AssertUnwindSafe(|| run_program_tampered(program, Some(&tamper))))
        .expect_err("the clause should have fired");
    let text = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
        .unwrap_or_default();
    assert!(text.starts_with(message), "expected {message:?}, got: {text}");
}

#[test]
fn a_merge_keeps_its_dest_only_file_and_trips_clause_2_when_it_goes() {
    let program = merge_into_a_folder();
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert_eq!(transfer.sources, ["/album"]);
    assert!(ran.steps[0].judged.dest_only_checked > 0, "{:?}", ran.steps[0]);
    assert!(ran.steps[0].judged.deliveries_checked > 0, "{:?}", ran.steps[0]);
    let tamper = Tamper {
        after_step: 0,
        side: Side::B,
        change: Change::Remove("/album/one.bin".to_owned()),
    };
    trips(DEST_ONLY_CHANGED, &program, tamper);
}

#[test]
fn an_overwrite_through_the_aside_delivers_and_trips_clause_4_when_it_doesnt() {
    let program = clash_onto_sftp(ConflictResolution::Overwrite);
    let ran = run_program(&program);
    assert!(ran.steps[0].judged.deliveries_checked > 0, "{:?}", ran.steps[0]);
    let tamper = Tamper {
        after_step: 0,
        side: Side::B,
        change: Change::Replace("/album/one.bin".to_owned()),
    };
    trips(DELIVERY_MISSING, &program, tamper);
}

#[test]
fn a_rename_clash_keeps_the_dest_and_trips_clause_4_when_the_original_changes() {
    let program = clash_onto_sftp(ConflictResolution::Rename);
    let ran = run_program(&program);
    assert!(ran.steps[0].judged.deliveries_checked > 0, "{:?}", ran.steps[0]);
    // B's own `/album/one.bin` is the clash's original, which Rename keeps.
    let tamper = Tamper {
        after_step: 0,
        side: Side::B,
        change: Change::Replace("/album/one.bin".to_owned()),
    };
    trips(DELIVERY_MISSING, &program, tamper);
}

#[test]
fn a_copy_leaves_its_source_and_trips_clause_3_when_the_source_changes() {
    let program = clash_onto_sftp(ConflictResolution::Overwrite);
    run_program(&program);
    let tamper = Tamper {
        after_step: 0,
        side: Side::A,
        change: Change::Replace("/album/one.bin".to_owned()),
    };
    trips(COPY_CHANGED_SOURCE, &program, tamper);
}

#[test]
fn a_move_sweep_takes_only_what_landed_and_trips_clause_5_when_a_landing_goes() {
    let program = move_across();
    let ran = run_program(&program);
    assert!(ran.steps[0].judged.deliveries_checked > 0, "{:?}", ran.steps[0]);
    assert_eq!(transfer_of(&ran).dest_folder, "/inbox");
    let tamper = Tamper {
        after_step: 0,
        side: Side::B,
        change: Change::Remove("/inbox/a".to_owned()),
    };
    trips(MOVE_REMOVED_UNLANDED, &program, tamper);
}

#[test]
fn a_finished_copy_leaves_no_temp_and_trips_clause_8_when_one_appears() {
    let program = merge_into_a_folder();
    run_program(&program);
    let tamper = Tamper {
        after_step: 0,
        side: Side::B,
        change: Change::PlantTemp("/album".to_owned()),
    };
    trips(TEMP_UNREPORTED, &program, tamper);
}

#[test]
fn a_delete_takes_only_its_targets_and_trips_clause_1_when_a_bystander_goes() {
    let program = delete_on_a();
    let ran = run_program(&program);
    assert!(
        matches!(ran.steps[0].act, Some(StepAct::Delete { .. })),
        "{:?}",
        ran.steps[0]
    );
    let tamper = Tamper {
        after_step: 0,
        side: Side::B,
        change: Change::Remove("/album/one.bin".to_owned()),
    };
    trips(USER_BYTES_LOST, &program, tamper);
}

/// The harness's first finding (#1691), its minimal program: a move of
/// `/cafe\u{301}.txt` and `/caf\u{e9}.txt` (one name in NFD and NFC) from SFTP into SMB's empty `/inbox` under Overwrite. The
/// second used to overwrite the first's landing after its source was swept, so
/// the first's bytes were on neither side; now the later twin is skipped and
/// keeps its source. The oracle judges every clause clean.
#[test]
fn a_move_of_two_form_twins_under_overwrite_loses_neither() {
    let program = program(
        Layout::Nested,
        two(Backend::Smb, Backend::Sftp),
        5,
        1,
        vec![step(StepKind::Move, Side::B, 0b110, 2, ConflictResolution::Overwrite)],
    );
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert_eq!(transfer.sources, ["/cafe\u{301}.txt", "/caf\u{e9}.txt"], "{transfer:?}");
    assert_eq!(transfer.dest_folder, "/inbox");
    assert!(
        matches!(&ran.steps[0].terminal, Some(super::Terminal::Complete(done)) if done.files_skipped == 1),
        "the later twin is the one skip: {:?}",
        ran.steps[0]
    );
}

/// The sweep's second finding, shrunk (interrupts off): a copy from S3 onto
/// SMB's root of `/Notes (1).txt`, `/a`, and `/a (1)` under Stop answered
/// Rename for all, where A holds `/a`. The `/a` clash renames to `/a (1)`,
/// so the later `/a (1)` meets the batch's own landing and renames on to
/// `/a (2)` (`transfer/DETAILS.md` § "An item the batch itself placed"):
/// every file delivered, at a name the oracle can't predict.
#[test]
fn a_rename_pick_taking_a_later_sources_name_delivers_both() {
    let program = Program::decode(&[
        0x00, 0x61, 0x00, 0x14, 0x00, 0x1a, 0x14, 0xfb, 0x81, 0xcb, 0x38, 0x00, 0x00, 0x00, 0x30, 0x0f, 0x2a, 0x09,
        0x00, 0x00, 0xd0, 0xed, 0x00, 0x02, 0x00, 0x00,
    ]);
    let ran = run_program(&program);
    let Some(StepAct::Transfer(transfer)) = ran.steps[2].act.as_ref() else {
        panic!("not a transfer: {:?}", ran.steps[2]);
    };
    assert_eq!(transfer.sources, ["/Notes (1).txt", "/a", "/a (1)"], "{transfer:?}");
    assert!(
        matches!(&ran.steps[2].terminal, Some(super::Terminal::Complete(done)) if done.files_skipped == 0),
        "every file lands: {:?}",
        ran.steps[2]
    );
}

/// The sweep's third finding, shrunk (interrupts off): a move from WebDAV
/// onto NFS, which refuses deletes and renames, leaves a temp inside NFS's
/// `/a` folder (excused: nothing can delete it); the next move takes that
/// folder back to WebDAV's root under Rename, where `/a` is a file, so it
/// lands as `/a (1)` with the leftover inside. That carried copy is a file
/// the person can see, not a temp the move left.
#[test]
fn a_leftover_temp_carried_under_a_cross_type_rename_is_a_delivery() {
    let program = Program::decode(&[
        0x02, 0x53, 0x00, 0xd5, 0x03, 0x10, 0x15, 0x35, 0x01, 0x57, 0x44, 0x02, 0x00, 0x00, 0x11, 0xb9, 0x38, 0x10,
        0x00, 0x00,
    ]);
    let ran = run_program(&program);
    let Some(StepAct::Transfer(transfer)) = ran.steps[1].act.as_ref() else {
        panic!("not a transfer: {:?}", ran.steps[1]);
    };
    assert!(
        transfer.is_move && transfer.sources.first().is_some_and(|first| first == "/a"),
        "{transfer:?}"
    );
    assert!(
        matches!(
            &ran.steps[1].terminal,
            Some(super::Terminal::Failed(failed)) if matches!(failed.error, crate::types::WriteOperationError::SourceNotRemoved { .. })
        ),
        "the folder landed and NFS kept its source: {:?}",
        ran.steps[1]
    );
}

/// The interrupt hand hunt's first finding (#1693), its input as found: a
/// same-volume SMB copy of `/album`, `/inbox`, and `/x.txt` into
/// `/album/inner`, with the guard's folder probe of `/album` refused (call 0).
/// That error read as "not a folder", so the copy nested about 65 levels of
/// `/album/inner/album/…` until a `SymlinkLoop` ended it; the guard now fails
/// closed and the copy stops with the probe's own failure, before any write.
#[test]
fn a_copy_into_its_own_subfolder_stops_when_the_guards_probe_fails() {
    // Byte 12 was `0x9a` as found, re-spelled as the kind it read as then.
    let program = Program::decode(&[
        0x03, 0x01, 0x00, 0x00, 0x00, 0x21, 0xc5, 0xde, 0xe0, 0x62, 0x7e, 0x17, 0x91, 0x00,
    ]);
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert_eq!(transfer.sources, ["/album", "/inbox", "/x.txt"], "{transfer:?}");
    assert_eq!(transfer.dest_folder, "/album/inner");
    assert!(
        matches!(
            &ran.steps[0].terminal,
            Some(super::Terminal::Failed(failed)) if matches!(failed.error, crate::types::WriteOperationError::PermissionDenied { .. })
        ),
        "the copy stops on the probe's refusal: {:?}",
        ran.steps[0]
    );
}

/// The interrupt hand hunt's second finding (#1694), its input as found: a move
/// from WebDAV (B, behind an outage) of `/a`, `/café.txt`, and `/notes.txt`
/// onto WebDAV A's root under `OverwriteOlder`, with a session blip on B's stat
/// of `/notes.txt` while the conditional is decided. That failure read as "date
/// unknown" and skipped the approved overwrite with no word; the stat now rides
/// out the blip, so the overwrite is attempted, and A (which refuses renames)
/// turns its landing down: a failure the person is told about.
#[test]
fn a_conditional_overwrite_rides_out_a_blip_on_its_stat() {
    // Byte 8 was `0x1a` as found: a kind nibble past the list, which read as its index
    // modulo the list. Re-spelled at its index (`0x11`, Move) once the list grew. Byte 0 was `0x4c`,
    // with a bit that meant nothing then.
    let program = Program::decode(&[
        0x48, 0x93, 0x12, 0xc3, 0x30, 0x72, 0xce, 0x98, 0x11, 0xaa, 0x58, 0x3d, 0xff, 0x11,
    ]);
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert!(transfer.is_move, "{transfer:?}");
    assert_eq!(transfer.sources, ["/a", "/café.txt", "/notes.txt"], "{transfer:?}");
    assert!(
        matches!(
            &ran.steps[0].interrupt,
            InterruptFate::Fired(fired) if fired.method == "get_metadata" && fired.side == Side::B
        ),
        "the blip hit B's stat: {:?}",
        ran.steps[0].interrupt
    );
    assert!(
        matches!(
            &ran.steps[0].terminal,
            Some(super::Terminal::Failed(failed)) if matches!(
                &failed.error,
                crate::types::WriteOperationError::PermissionDenied { path, .. } if path == "/notes.txt"
            )
        ),
        "the overwrite was attempted and A refused its landing: {:?}",
        ran.steps[0].terminal
    );
}

/// The zip hand hunt's first finding (#1695), its input as found: a move of
/// SFTP A's `/a/notes.txt` (behind an outage) into WebDAV B's `/box.zip`
/// under `Overwrite`, with the session gone at call 5. The edit commits, and
/// the source's delete meets the dropped session the wait can't bring back:
/// that refusal was only logged, so the move said it finished with the
/// original still in place. It now ends as a plain cross-volume move whose
/// source stayed does, naming that file.
#[test]
fn a_move_into_a_zip_whose_source_stays_says_so() {
    let program = Program::decode(&[
        0x02, 0x4a, 0x02, 0x03, 0x00, 0x1c, 0xc1, 0xe6, 0x23, 0x4a, 0x2a, 0x0c, 0x07, 0x05,
    ]);
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert!(transfer.is_move, "{transfer:?}");
    assert_eq!(transfer.sources, ["/a/notes.txt"], "{transfer:?}");
    assert_eq!(transfer.rewrites.as_deref(), Some("/box.zip"), "{transfer:?}");
    assert!(
        matches!(
            &ran.steps[0].terminal,
            Some(super::Terminal::Failed(failed)) if matches!(
                &failed.error,
                crate::types::WriteOperationError::SourceNotRemoved { path, .. } if path == "/a/notes.txt"
            )
        ),
        "the zip took the file and the source stayed, reported: {:?}",
        ran.steps[0].terminal
    );
}

/// The zip hand hunt's second finding (#1696). As found, it ran on one S3 bucket,
/// whose double then renamed nothing; since S3 renames as S3 does, that swap
/// lands, so this is the same shape on a share that refuses renames: SFTP A
/// (renames refused, behind an outage) holds `/box.zip`, and its `/album` and
/// `/a` move out to SMB B's `/inbox` under Stop answered Overwrite, with a
/// session blip at call 40 (28 as found, before a remote archive's source asked its
/// parent for a held handle, a copy asked which picks are links, and an edit looked
/// whether the archive is still the one it read and kept its mode, dates, and tags), the stat that reads what the swap's refused move
/// aside left. That failed stat read as "can't tell", leaving the uploaded
/// temp to whatever swept it (on S3, nothing did: clause 8). The swap now
/// waits the blip out and asks the aside again, meets the same refusal with
/// the archive at its name, and takes the temp away; the move reports its
/// entries not removed, the refusal its cause. Without the landing fix the
/// aside is never asked again, which the trace check below catches.
#[test]
fn a_zip_edit_whose_swap_is_refused_after_a_blip_takes_its_temp_away() {
    let program = Program::decode(&[
        0x02, 0x42, 0x02, 0x01, 0x00, 0x4a, 0x9f, 0x24, 0x35, 0x5a, 0x0e, 0x11, 0x06, 0x28,
    ]);
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert!(transfer.is_move, "{transfer:?}");
    assert_eq!(transfer.rewrites.as_deref(), Some("/box.zip"), "{transfer:?}");
    let InterruptFate::Fired(fired) = &ran.steps[0].interrupt else {
        panic!("the blip never fired: {:?}", ran.steps[0].interrupt);
    };
    let is_aside = |call: &crate::fuzzing::scripted_volume::Call| {
        call.method == "rename" && call.paths.first().is_some_and(|from| from.as_str() == "/box.zip")
    };
    assert!(
        fired.method == "get_metadata" && fired.at > 0 && is_aside(&ran.calls[fired.at - 1]),
        "the blip hit the stat after the refused move aside: {fired:?}"
    );
    assert!(
        ran.calls[fired.at..].iter().any(is_aside),
        "the swap waited the blip out and asked the aside again"
    );
    assert!(
        matches!(
            &ran.steps[0].terminal,
            Some(super::Terminal::Failed(failed)) if matches!(
                &failed.error,
                crate::types::WriteOperationError::SourceNotRemoved { .. }
            )
        ),
        "the extract landed and the rewrite was refused: {:?}",
        ran.steps[0].terminal
    );
}

/// The sweep's archive-in-an-archive family, shrunk: on one SMB share, a copy
/// of `/box.zip` lands as `/box (1).zip`, then a move of `/album` and
/// `/box (1).zip` into `/box.zip` under `Overwrite` carries the copy inside,
/// as the entry `box (1).zip`. Its bytes ride whole, and the oracle read its
/// entries as lost until the snapshot expanded an archive held inside another.
fn an_archive_copy_moved_into_its_archive() -> Program {
    Program::decode(&[
        0x01, 0x01, 0x00, 0x00, 0x00, 0x53, 0xdd, 0xeb, 0x20, 0x12, 0x16, 0x01, 0x00, 0x00, 0xc3, 0x82, 0x26, 0x08,
        0x00, 0x00,
    ])
}

#[test]
fn an_archive_moved_into_an_archive_keeps_its_entries_and_trips_clause_5_when_they_go() {
    let program = an_archive_copy_moved_into_its_archive();
    let ran = run_program(&program);
    let Some(StepAct::Transfer(transfer)) = ran.steps[1].act.as_ref() else {
        panic!("not a transfer: {:?}", ran.steps[1].act);
    };
    assert!(transfer.is_move, "{transfer:?}");
    assert!(
        transfer.sources.iter().any(|source| source == "/box (1).zip"),
        "{transfer:?}"
    );
    assert_eq!(transfer.dest_folder, "/box.zip!", "{transfer:?}");
    assert!(
        matches!(ran.steps[1].terminal, Some(super::Terminal::Complete(_))),
        "{:?}",
        ran.steps[1].terminal
    );
    let tamper = Tamper {
        after_step: 1,
        side: Side::A,
        change: Change::ReplaceEntry {
            archive: "/box.zip".to_owned(),
            inner: "box (1).zip".to_owned(),
        },
    };
    trips(MOVE_REMOVED_UNLANDED, &program, tamper);
}

/// The S3 move-out finding (found on S3, whose zip edits then swapped too): SFTP A (behind an
/// outage) holds `/box.zip`, and two of its entries move out to `/album/inner` under
/// `OverwriteSmaller`, with the session gone at call 41, the landing after the swap
/// set the original archive aside. The name stays empty, the original whole
/// only at its aside for the share's return, and the failure said only "lost
/// the connection": the person couldn't find their archive. It now names the
/// aside around its cause, which the oracle holds it to (clause 1).
#[test]
fn a_move_out_of_a_zip_whose_session_goes_mid_swap_names_the_original_at_its_aside() {
    let program = Program::decode(&[
        0x02, 0x42, 0x00, 0x00, 0x00, 0x5a, 0x38, 0xf6, 0x45, 0x03, 0x46, 0x08, 0x07, 0x29,
    ]);
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert!(transfer.is_move, "{transfer:?}");
    assert_eq!(transfer.rewrites.as_deref(), Some("/box.zip"), "{transfer:?}");
    let Some(super::Terminal::Failed(failed)) = &ran.steps[0].terminal else {
        panic!("the step fails: {:?}", ran.steps[0].terminal);
    };
    let crate::types::WriteOperationError::SourceNotRemoved { cause, .. } = &failed.error else {
        panic!("the extract landed and the rewrite didn't: {:?}", failed.error);
    };
    assert!(
        matches!(
            &**cause,
            crate::types::WriteOperationError::OriginalsKeptAside { recovered, .. }
                if matches!(recovered.as_slice(), [original]
                    if original.path == "/box.zip" && original.kept_at.starts_with("/box.zip.cmdr-temp-"))
        ),
        "the failure names the original archive's aside: {cause:?}"
    );
}

/// The same on S3, where the new zip goes straight over the old one: with the session gone at call
/// 43, that write, nothing was ever aside, and the old zip is whole at its name.
#[test]
fn a_move_out_of_an_s3_zip_whose_session_goes_as_the_new_zip_goes_up_leaves_the_old_one_whole() {
    let program = Program::decode(&[
        0x02, 0x44, 0x00, 0x00, 0x00, 0x5a, 0x38, 0xf6, 0x45, 0x0b, 0x46, 0x08, 0x07, 0x2d,
    ]);
    let ran = run_program(&program);
    let InterruptFate::Fired(fired) = &ran.steps[0].interrupt else {
        panic!("the session goes: {:?}", ran.steps[0].interrupt);
    };
    assert_eq!(
        (fired.method, &*fired.paths[0].wire()),
        ("publish_whole", "/box.zip"),
        "{fired:?}"
    );
    let Some(super::Terminal::Failed(failed)) = &ran.steps[0].terminal else {
        panic!("the step fails: {:?}", ran.steps[0].terminal);
    };
    let crate::types::WriteOperationError::SourceNotRemoved { cause, .. } = &failed.error else {
        panic!("the extract landed and the rewrite didn't: {:?}", failed.error);
    };
    assert!(
        matches!(&**cause, crate::types::WriteOperationError::ServerConnectionLost { .. }),
        "{cause:?}"
    );
    let is_scratch = |call: &crate::fuzzing::scripted_volume::Call| {
        call.paths.iter().any(|path| path.wire().starts_with("/box.zip.cmdr-"))
    };
    assert!(!ran.calls.iter().any(is_scratch), "nothing staged, nothing aside");
}

/// The sweep's clause-2 finding (Yield item 10), shrunk: one SFTP server
/// behind an outage holds `/box.zip`, and the last of six steps moves `/a` and
/// `/inbox` into `/box.zip!/inbox` under Rename, with the session gone at call
/// 36 (30 as found), after the swap set the archive aside. Its dest-only entries ride whole
/// inside that aside, which the failure names (#1697), so the merge invariant
/// holds there, as clause 1 holds the archive's bytes.
#[test]
fn a_move_into_a_zip_whose_session_goes_mid_swap_keeps_its_dest_only_entries_at_the_named_aside() {
    let program = Program::decode(&[
        0x01, 0x42, 0x00, 0x00, 0x00, 0x53, 0x20, 0xbf, 0x44, 0x00, 0x0b, 0x03, 0x11, 0x0c, 0x04, 0x05, 0x0a, 0x12,
        0x00, 0x00, 0x25, 0x34, 0x46, 0x14, 0x00, 0x00, 0x40, 0x30, 0x5b, 0x02, 0x00, 0x00, 0xc2, 0x80, 0x1c, 0x00,
        0x00, 0x00, 0x43, 0x81, 0x31, 0x10, 0x07, 0x24,
    ]);
    let ran = run_program(&program);
    let last = ran.steps.last().expect("the program has steps");
    let Some(StepAct::Transfer(transfer)) = last.act.as_ref() else {
        panic!("not a transfer: {:?}", last.act);
    };
    assert!(transfer.is_move, "{transfer:?}");
    assert_eq!(transfer.dest_folder, "/box.zip!/inbox", "{transfer:?}");
    let Some(super::Terminal::Failed(failed)) = &last.terminal else {
        panic!("the step fails: {:?}", last.terminal);
    };
    assert!(
        matches!(
            &failed.error,
            crate::types::WriteOperationError::OriginalsKeptAside { recovered, .. }
                if matches!(recovered.as_slice(), [original]
                    if original.path == "/box.zip" && original.kept_at.starts_with("/box.zip.cmdr-temp-"))
        ),
        "the failure names the archive's aside: {:?}",
        failed.error
    );
}

/// The sweep's clause-8 finding (#881), shrunk: a Local file `/a` copied onto
/// SMB's folder `/a` under Overwrite, with a full disk answering the tree
/// sweep's `entry_kind` of the folder's aside (call 18). The sweep read that as
/// "already gone", so the discard retired the aside's record and the user's old
/// folder stayed under its scratch name with nothing that knew it. The sweep
/// now fails on it, the aside keeps its record for the share's next sweep, and
/// clause 8 counts the probe as the removal the volume turned down.
#[test]
fn a_cross_type_overwrite_whose_aside_cant_be_classified_keeps_it_for_the_next_sweep() {
    let program = Program::decode(&[
        0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0xaa, 0x00, 0x00, 0x00, 0x01, 0x21, 0x12,
    ]);
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert!(!transfer.is_move, "{transfer:?}");
    assert_eq!(transfer.sources, ["/a"], "{transfer:?}");
    assert!(
        matches!(
            &ran.steps[0].interrupt,
            InterruptFate::Fired(fired)
                if fired.method == "entry_kind"
                    && fired.side == Side::B
                    && fired.paths.iter().all(|path| path.as_str().starts_with("/a.cmdr-temp-"))
        ),
        "the fault hit the tree sweep's probe of the aside: {:?}",
        ran.steps[0].interrupt
    );
    assert!(
        matches!(&ran.steps[0].terminal, Some(super::Terminal::Complete(_))),
        "the file landed: {:?}",
        ran.steps[0].terminal
    );
}

/// The nightly lane's clause-5 finding (#881), shrunk: SFTP A (behind an
/// outage) holds `/box.zip`, and its `Notes.txt`, `café.txt` (NFD), and
/// `notes.txt` move out to Local B's root under `OverwriteSmaller`, with the
/// session gone at call 40 (30 as found), after the swap set the original aside. Only
/// `Notes.txt` lands: B's same-named `café.txt` and `notes.txt` are bigger, so
/// those two stay in the archive, which now sits whole only at the aside the
/// failure names (#1697). Clause 5 finds a source that didn't land there, as
/// clause 2 finds a dest-only entry.
#[test]
fn a_move_out_of_a_zip_whose_session_goes_mid_swap_keeps_its_skipped_entries_at_the_named_aside() {
    let program = Program::decode(&[
        0x01, 0x42, 0x00, 0x00, 0x00, 0x32, 0x35, 0x30, 0x35, 0x31, 0x04, 0x03, 0x07, 0x28,
    ]);
    let ran = run_program(&program);
    let transfer = transfer_of(&ran);
    assert!(transfer.is_move, "{transfer:?}");
    assert_eq!(transfer.rewrites.as_deref(), Some("/box.zip"), "{transfer:?}");
    assert!(
        transfer
            .sources
            .iter()
            .any(|source| source == "/box.zip!/cafe\u{301}.txt"),
        "{transfer:?}"
    );
    let Some(super::Terminal::Failed(failed)) = &ran.steps[0].terminal else {
        panic!("the step fails: {:?}", ran.steps[0].terminal);
    };
    let crate::types::WriteOperationError::SourceNotRemoved { cause, .. } = &failed.error else {
        panic!("the extract landed and the rewrite didn't: {:?}", failed.error);
    };
    assert!(
        matches!(
            &**cause,
            crate::types::WriteOperationError::OriginalsKeptAside { recovered, .. }
                if matches!(recovered.as_slice(), [original]
                    if original.path == "/box.zip" && original.kept_at.starts_with("/box.zip.cmdr-temp-"))
        ),
        "the failure names the original archive's aside: {cause:?}"
    );
}

/// The nightly lane's clause-4 finding (#881), shrunk: a copy of `/box.zip`
/// moves into itself (Local A beside SMB B), so the archive holds an entry
/// named `box.zip`, and step three moves that entry and `Notes.txt` out to
/// A's root, where the archive itself stands. Landing the entry there replaces
/// the archive it's read from: under Overwrite the outer archive and every
/// entry left in it were gone (a copy too), and under Skip the archive the
/// clash kept was rewritten under it anyway. The start refuses it whole,
/// before anything is read or written, as it refuses a folder copied into
/// itself.
#[test]
fn an_archive_entry_headed_onto_its_own_archive_is_refused_before_anything_moves() {
    // The shrunk input's step three is a Skip move (`0x45`, `0x14`); Overwrite
    // (`0x24`) is the data-loss case, as a move and as a copy (`0x44`).
    for (kind, policy) in [(0x45, 0x14), (0x45, 0x24), (0x44, 0x24), (0x45, 0x34)] {
        let mut bytes = vec![
            0x00, 0x00, 0x00, 0x01, 0x00, 0x22, 0x2c, 0x2c, 0x00, 0x00, 0x0c, 0x0c, 0x00, 0x00, 0x93, 0x04, 0x1e, 0x14,
            0x00, 0x00, 0x45, 0x42, 0x14, 0x10, 0x00, 0x00,
        ];
        bytes[20] = kind;
        bytes[22] = policy;
        let ran = run_program(&Program::decode(&bytes));
        let StepOutcome::Refused(refusal) = &ran.steps[2].outcome else {
            panic!("step three starts: {:?}", ran.steps[2]);
        };
        assert!(
            matches!(
                refusal,
                crate::types::WriteOperationError::LandsOnItsOwnArchive { source, archive }
                    if source == "/box.zip/box.zip" && archive == "/box.zip"
            ),
            "{refusal:?}"
        );
    }
}

/// The nightly lane's clause-1 finding (run 48343301302), shrunk: step one's
/// cancel leaves a file on SMB B at `/a (recovered)`, and step two moves it
/// into A's `/inbox`, where it lands under that same name. Clause 1 counted a
/// rescue name only at the very path the before snapshot held, so the user's
/// own move read as a fresh rescue nothing accounted for.
#[test]
fn a_rescued_file_the_next_step_moves_keeps_its_name_and_its_bytes() {
    let program = Program::decode(&[
        0x01, 0x00, 0x00, 0x01, 0x00, 0x20, 0x2c, 0x2f, 0x01, 0x00, 0x00, 0x01, 0x05, 0x05, 0x31, 0x02, 0x1f, 0x02,
        0x00, 0x00,
    ]);
    let ran = run_program(&program);
    let Some(StepAct::Transfer(transfer)) = ran.steps[1].act.as_ref() else {
        panic!("step two is a transfer: {:?}", ran.steps[1]);
    };
    assert!(transfer.is_move, "{transfer:?}");
    assert_eq!(transfer.sources, ["/a (recovered)"], "{transfer:?}");
    assert!(
        matches!(ran.steps[1].terminal, Some(super::Terminal::Complete(_))),
        "the move completes: {:?}",
        ran.steps[1].terminal
    );
}

/// The nightly lane's clause-8 finding (run 50467807171), shrunk: a copy out
/// of an SMB zip answers Overwrite onto the folder `/a`, sets the folder aside,
/// and the session blips before the file lands. The failure names `/a` at its
/// aside, and clauses 1 and 8 matched that aside by its exact path, so the
/// files inside the folder read as an unreported temp.
#[test]
fn an_overwrite_of_a_folder_from_a_zip_whose_session_blips_names_the_folder_at_its_aside() {
    let program = Program::decode(&[
        0x01, 0x41, 0x00, 0x00, 0x00, 0x03, 0x00, 0x1d, 0x84, 0x50, 0x00, 0x01, 0x06, 0x22,
    ]);
    let ran = run_program(&program);
    let Some(super::Terminal::Failed(event)) = ran.steps[0].terminal.as_ref() else {
        panic!("the copy fails: {:?}", ran.steps[0].terminal);
    };
    assert!(
        matches!(
            &event.error,
            crate::types::WriteOperationError::OriginalsKeptAside { recovered, .. }
                if recovered.len() == 1 && recovered[0].path == "/a"
        ),
        "{:?}",
        event.error
    );
}

/// The nightly lane's clause-4 finding (run 50777289084), shrunk: on one SMB
/// share, an agent copies `/album` into a folder, then moves it onto that copy.
/// An agent's move skips a folder that meets a folder, and the plan predicted a
/// person's merge, so the files that rightly stayed read as missing deliveries.
#[test]
fn an_agents_move_of_a_folder_onto_its_copy_leaves_the_folder_whole() {
    let program = Program::decode(&[
        0x03, 0x01, 0x02, 0x00, 0x00, 0xf9, 0xff, 0x02, 0x00, 0x02, 0x1f, 0x02, 0x00, 0x00, 0x01, 0x02, 0x13, 0x00,
        0x00, 0x00,
    ]);
    let ran = run_program(&program);
    let Some(StepAct::Transfer(transfer)) = ran.steps[1].act.as_ref() else {
        panic!("step two is a transfer: {:?}", ran.steps[1]);
    };
    assert!(transfer.is_move && transfer.skips_folder_merges, "{transfer:?}");
    let Some(super::Terminal::Complete(event)) = ran.steps[1].terminal.as_ref() else {
        panic!("the move completes: {:?}", ran.steps[1].terminal);
    };
    assert!(event.files_skipped > 0, "it says it skipped the folder: {event:?}");
}

/// The same on S3, whose folder renames copy: its per-file engine merged the folder the question
/// said would stay (#2164).
#[test]
fn an_agents_move_of_a_folder_onto_its_copy_leaves_the_folder_whole_on_s3_too() {
    let ran = run_program(&crate::fuzzing::seeds::agent_move_onto_its_copy(Backend::S3));
    let Some(StepAct::Transfer(transfer)) = ran.steps[1].act.as_ref() else {
        panic!("step two is a transfer: {:?}", ran.steps[1]);
    };
    assert!(transfer.is_move && transfer.skips_folder_merges, "{transfer:?}");
    let Some(super::Terminal::Complete(event)) = ran.steps[1].terminal.as_ref() else {
        panic!("the move completes: {:?}", ran.steps[1].terminal);
    };
    assert_eq!(event.files_skipped, 1, "the folder, whole: {event:?}");
}

/// The nightly lane's clause-4 finding (run 51928286918), its input as found but for the call it
/// stops at (and byte 0, `0x07` before bit 2 became the switch that carries on): a move of `/album`
/// and two more into `/box.zip` on one disk, whose stat of `/album/one.bin` fails right before the
/// file would go. Nothing shows then whether someone saved it meanwhile, so it stays and the event
/// counts it as unproven, which the judge didn't read.
#[test]
fn a_move_into_a_zip_keeps_the_original_its_disk_wont_answer_for_and_says_so() {
    let program = Program::decode(&[
        0x03, 0x01, 0x00, 0x00, 0x2f, 0x62, 0x6f, 0x2e, 0x2e, 0x7a, 0x69, 0x70, 0x21, 0x52, 0x2f, 0x00, 0x06, 0x13,
        0x10, 0x00, 0xff, 0x00, 0x00, 0x2f, 0x62, 0x6f, 0x2e, 0x2e, 0x7a, 0x69, 0x70, 0x80, 0x00, 0x2b, 0x00, 0x21,
        0x2f, 0x4e, 0x00, 0x06, 0x13, 0x10, 0x00, 0xff,
    ]);
    let ran = run_program(&program);
    let step = ran
        .steps
        .iter()
        .find(|step| matches!(&step.interrupt, InterruptFate::Fired(fired) if fired.method == "get_metadata"))
        .unwrap_or_else(|| panic!("a stat fails: {:?}", ran.steps));
    let InterruptFate::Fired(fired) = &step.interrupt else {
        unreachable!("found by it");
    };
    assert_eq!(fired.paths, [cmdr_fs::app_path!("/album/one.bin").to_owned()]);
    let Some(super::Terminal::Complete(event)) = step.terminal.as_ref() else {
        panic!("the move completes: {:?}", step.terminal);
    };
    let stayed = event.appeared_during_move.as_ref().expect("the kept one is news");
    assert_eq!((stayed.unproven_count, stayed.changed_count), (1, 0), "{stayed:?}");
}

/// The nightly lane's A3 finding (run 52090875858, getcmdr/cmdr#2609), shrunk: a Change
/// attributes on SMB whose share leaves in the middle of the first write. Nobody knows whether
/// that write landed, so its row stays pending, which the judge read as a landed row.
#[test]
fn a_change_of_attributes_cut_off_mid_write_leaves_its_row_in_doubt() {
    let program = Program::decode(&[
        0x00, 0x01, 0x00, 0x00, 0x00, 0x11, 0x00, 0x00, 0x29, 0x30, 0x37, 0x01, 0x31, 0x07,
    ]);
    let ran = run_program(&program);
    let step = &ran.steps[0];
    assert!(
        matches!(
            &step.terminal,
            Some(super::Terminal::Failed(failed))
                if matches!(failed.error, crate::types::WriteOperationError::DeviceDisconnected { .. })
        ),
        "the share left: {step:?}"
    );
    let Some(StepAct::ChangeAttributes(change)) = step.act.as_ref() else {
        panic!("not a change of attributes: {step:?}");
    };
    assert!(
        change.journal.iter().any(|row| row.in_doubt),
        "the write cut off keeps its row pending: {change:?}"
    );
}

/// A hand hunt's finding (#881), shrunk: a move into a zip on a server that answers the last look at
/// the zip the swap set aside with a fault. That one stays, on record for the next sweep, as one
/// whose delete is refused does.
#[test]
fn a_look_turned_down_at_a_swaps_aside_counts_as_its_delete_turned_down() {
    run_program(&Program::decode(&[
        0x03, 0x02, 0x00, 0x00, 0x00, 0xbb, 0x39, 0x22, 0xa3, 0x83, 0x01, 0x11, 0x31, 0x1d,
    ]));
}

/// A hand hunt's finding (#881), shrunk: a move out of a zip, cancelled where an original it had set
/// aside couldn't go back to its name. The move's own summary says where that one is.
#[test]
fn a_cancelled_move_out_of_a_zip_names_the_original_it_kept_aside() {
    let ran = run_program(&Program::decode(&[
        0x03, 0x02, 0x01, 0x00, 0x00, 0x83, 0xcd, 0x6c, 0x06, 0x00, 0x06, 0x11, 0x00, 0x00, 0x05, 0x04, 0x1e, 0x08,
        0x00, 0x00, 0xa5, 0x00, 0x06, 0x01, 0x03, 0x15,
    ]));
    let Some(super::Terminal::Cancelled(cancelled)) = &ran.steps[2].terminal else {
        panic!("not cancelled: {:?}", ran.steps[2]);
    };
    assert_eq!(cancelled.rollback.recovered.len(), 1, "{:?}", cancelled.rollback);
}

/// A hand hunt's finding (#881), shrunk: a copy out of a zip on a share whose session blips at the
/// zip's own read. The copy ends there, and asks whether the first file is at the name of the folder
/// it replaced before anything reconnects. Nobody can say, so the folder stays where it was set
/// aside, on record for the share's return.
#[test]
fn a_folder_whose_name_nobody_could_ask_about_stays_aside() {
    let ran = run_program(&Program::decode(&[
        0x02, 0x45, 0x00, 0x00, 0x00, 0xa3, 0xd1, 0xbc, 0x04, 0x30, 0x09, 0x09, 0x06, 0x1d,
    ]));
    let step = &ran.steps[0];
    assert!(matches!(step.terminal, Some(super::Terminal::Failed(_))), "{step:?}");
    let InterruptFate::Fired(fired) = &step.interrupt else {
        panic!("the session drops: {step:?}");
    };
    assert_eq!(fired.method, "open_random_reader");
    let after: Vec<&str> = ran.calls[fired.at..].iter().map(|call| call.method).collect();
    let asked = after.iter().position(|method| *method == "presence");
    let reconnected = after.iter().position(|method| *method == "attempt_reconnect");
    assert!(asked.is_some() && asked < reconnected, "{after:?}");
}
