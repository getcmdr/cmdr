//! The hand-written programs, listed as code so the corpus stays reviewable:
//! one per backend row, each reaching the route that row's personality picks,
//! a few that run every step kind, one per interrupt kind, one per zip step
//! kind, one per phase of a remote zip edit with a fault or a pause in it,
//! the inputs two of the target's mutant records need, and the fixed
//! findings (#1695, #1696, the oracle's archive held in an archive, the S3
//! move out that left its original at an aside, the move in whose dest-only
//! entries rode that aside, the cross-type Overwrite whose folder aside the
//! share couldn't classify, the move out whose skipped entries rode an
//! archive's aside, the entry headed onto its own archive, now refused, the
//! folder an Overwrite from a zip kept at its aside, whose files clauses 1 and
//! 8 read as unreported, and the original a move into a zip kept because its
//! disk didn't answer for it),
//! as `judge_tests.rs` pins them, and the Change attributes programs, whose
//! bodies live in `seeds_attributes.rs`.

use super::personality::{Backend, OUTAGE_BIT, Pair, Personality};
use super::program::{
    Barriers, Fault, Interrupt, InterruptKind, Layout, Preview, Program, Step, StepKind, World, ZipEditKind, ZipOn,
};
use super::routes::Route;
use super::scripted_volume::Side;
use crate::types::ConflictResolution;

/// One listed program, and the volume call its route shows in the trace.
pub(crate) struct Seed {
    /// A name a failure prints.
    pub(crate) name: &'static str,
    /// Builds the program.
    pub(crate) program: fn() -> Program,
    /// The routes its trace must show it reached (`routes.rs`).
    pub(crate) routes: &'static [Route],
    /// The one step whose start refuses, on purpose: a fixed finding the
    /// engine now turns down whole (the replay holds it to that refusal and
    /// every other step to acting). `None` for every seed that acts throughout.
    pub(crate) refused_at: Option<usize>,
}

/// Where the listed seeds are committed, one file each, relative to this
/// crate: the fuzz lane's starting corpus for `write_sequences`.
pub(crate) const SEED_DIR: &str = "../../fuzz/seeds/write_sequences";

/// The file a seed is committed as: its name, lower-cased, every run of
/// other characters one `-`.
pub(crate) fn file_name(seed: &Seed) -> String {
    let mut out = String::new();
    for ch in seed.name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_owned()
}

/// A personality with no knob drawn.
fn bare(backend: Backend) -> u16 {
    Personality::normalize(backend as u16).encode()
}

pub(crate) fn world(layout: Layout, pair: Pair, files: u8, seed: u16) -> World {
    World {
        layout,
        pair,
        zip: ZipOn::Neither,
        files,
        barriers: Barriers::EveryNote,
        agent: false,
        seed,
    }
}

fn two(a: Backend, b: Backend) -> Pair {
    Pair::normalize(bare(a), bare(b), false)
}

fn same(a: Backend) -> Pair {
    Pair::normalize(bare(a), 0, true)
}

/// A step with every selector at its first value.
pub(crate) fn step(kind: StepKind, side: Side, sources: u8, to: u8, policy: ConflictResolution) -> Step {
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

/// A mirrored world: every name clashes, so an Overwrite lands on a file.
fn overwrite_onto(dest: Backend) -> Program {
    Program {
        world: world(Layout::Mirrored, two(Backend::Mtp, dest), 3, 7),
        steps: vec![step(StepKind::Copy, Side::A, 0b111, 0, ConflictResolution::Overwrite)],
    }
}

/// A copy within one volume, onto its inbox.
fn copy_within(backend: Backend) -> Program {
    Program {
        world: world(Layout::Nested, same(backend), 4, 11),
        steps: vec![step(StepKind::Copy, Side::A, 0b1, 2, ConflictResolution::Rename)],
    }
}

/// An agent's move of three picks from an SMB share to an SFTP server, in a mirrored world where
/// every name meets one at the destination (`StartAnswers`: every clash is skipped, nothing parks
/// on a person), with `interrupt` at call `k`. The harness drives the volume engine, and a move
/// between two volumes copies and sweeps each file; a folder meeting a folder on a move that
/// renames, and the local staged move's retraction, are the local engines' (`DETAILS.md` § "Scope").
pub(crate) fn agent_move_onto_clashes(interrupt: Interrupt) -> Program {
    let mut moved = step(StepKind::Move, Side::A, 0b0111, 0, ConflictResolution::Skip);
    moved.interrupt = interrupt;
    let mut world = world(Layout::Nested, two(Backend::Smb, Backend::Sftp), 5, 31);
    world.agent = true;
    Program {
        world,
        steps: vec![moved],
    }
}

/// On one volume of `backend`, an agent copies `/album` into `/docs`, then moves it onto that copy:
/// the folder clash an agent's move inside one volume skips whole. The move keeps both, so a merge would rename
/// every file out of the folder; under a Skip each one meets its own copy, and a wrong merge would
/// change nothing.
pub(crate) fn agent_move_onto_its_copy(backend: Backend) -> Program {
    let mut world = world(Layout::Mirrored, same(backend), 8, 767);
    world.agent = true;
    Program {
        world,
        steps: vec![
            step(StepKind::Copy, Side::A, 0b10, 15, ConflictResolution::Skip),
            step(StepKind::Move, Side::A, 0b10, 3, ConflictResolution::Rename),
        ],
    }
}

/// On one share, `/album` is copied into `/docs` and then moved onto that copy keeping both, so
/// every file in it takes a new name. A colleague puts a file at the first of those names, right
/// after Cmdr found it free.
pub(crate) fn a_merge_whose_new_name_is_taken(backend: Backend) -> Program {
    let mut program = agent_move_onto_its_copy(backend);
    program.world.agent = false;
    program.steps[1].interrupt = Interrupt {
        kind: InterruptKind::NameTaken,
        k: 0,
    };
    program
}

/// A phone's three top-level files copied into a share's inbox, with
/// `interrupt` at call `k`: the step the interrupt seeds share. Uninterrupted,
/// its first file's write is call 11 and its rename call 12
/// (`interrupt_tests.rs` pins each firing).
pub(crate) fn interrupted_copy(dest: u16, kind: InterruptKind, k: u8) -> Program {
    let mut copy = step(StepKind::Copy, Side::A, 0b0111, 1, ConflictResolution::Rename);
    copy.interrupt = Interrupt { kind, k };
    Program {
        world: world(Layout::Flat, Pair::normalize(bare(Backend::Mtp), dest, false), 5, 17),
        steps: vec![copy],
    }
}

/// One zip step over an SMB share holding `/box.zip` (side A) and an SFTP
/// server beside it (side B): `side` is the end outside the archive, and
/// `edit` is read only by a `ZipEdit`.
pub(crate) fn zip_program(
    kind: StepKind,
    side: Side,
    sources: u8,
    policy: ConflictResolution,
    edit: ZipEditKind,
) -> Program {
    let mut zip_step = step(kind, side, sources, 0, policy);
    zip_step.zip_edit = edit;
    let mut world = world(Layout::Nested, two(Backend::Smb, Backend::Sftp), 5, 29);
    world.zip = ZipOn::A;
    Program {
        world,
        steps: vec![zip_step],
    }
}

/// A delete inside the zip on `backend` (side A) with `interrupt` at call
/// `k`: the edit seeds that land a fault or a pause in each phase. On SMB
/// (one-step replace) the edit's calls are the stale-temp reap's listing (0),
/// the pull (2) between two looks at the archive (1, 3), the upload (4), its
/// flush (5), one more look (6), and the swap (7); on SFTP the swap is the
/// aside (7), the landing (8), and the aside's delete (9)
/// (`zip_steps_tests.rs` pins each).
pub(crate) fn zip_edit_phase(backend: Backend, kind: InterruptKind, k: u8) -> Program {
    let mut program = zip_program(
        StepKind::ZipEdit,
        Side::A,
        0b11,
        ConflictResolution::Skip,
        ZipEditKind::Delete,
    );
    program.world.pair = two(backend, Backend::Smb);
    program.steps[0].interrupt = Interrupt { kind, k };
    program
}

/// A personality's window bits drawing its widest window (`DETAILS.md` §
/// "Personalities": bits 3–4 index `WINDOWS`).
const WIDEST_WINDOW: u16 = 0b11 << 3;

/// SMB, behind the outage double: a share whose session can drop.
pub(crate) fn smb_with_outage() -> u16 {
    Personality::normalize(bare(Backend::Smb) | OUTAGE_BIT).encode()
}

/// Every listed seed.
pub(crate) const SEEDS: &[Seed] = &[
    Seed {
        name: "a local disk copies onto a share",
        program: || Program {
            world: world(Layout::Nested, two(Backend::Local, Backend::Smb), 5, 3),
            steps: vec![step(StepKind::Copy, Side::A, 0b0111, 0, ConflictResolution::Stop)],
        },
        routes: &[Route::StagedWrite, Route::SerialDriver],
        refused_at: None,
    },
    Seed {
        name: "an Overwrite onto SMB replaces in one step",
        program: || overwrite_onto(Backend::Smb),
        routes: &[Route::OneStepReplace],
        refused_at: None,
    },
    Seed {
        name: "a copy within one SMB share runs on the server",
        program: || copy_within(Backend::Smb),
        routes: &[Route::ServerCopy],
        refused_at: None,
    },
    Seed {
        name: "a copy within one SFTP server runs on the server",
        program: || copy_within(Backend::Sftp),
        routes: &[Route::ServerCopy],
        refused_at: None,
    },
    Seed {
        name: "an Overwrite onto SFTP swaps the original through an aside",
        program: || overwrite_onto(Backend::Sftp),
        routes: &[Route::SwapThroughAside, Route::MergeIntoFolder],
        refused_at: None,
    },
    Seed {
        name: "a WebDAV destination takes known-length writes",
        program: || Program {
            world: world(Layout::Flat, two(Backend::Smb, Backend::Webdav), 4, 5),
            steps: vec![step(StepKind::Copy, Side::A, 0b1111, 1, ConflictResolution::Skip)],
        },
        routes: &[Route::StagedWrite],
        refused_at: None,
    },
    Seed {
        name: "an Overwrite onto S3 publishes in place",
        program: || overwrite_onto(Backend::S3),
        routes: &[Route::InPlaceWrite],
        refused_at: None,
    },
    Seed {
        name: "a move of a folder within one S3 bucket copies, then deletes",
        program: || Program {
            world: world(Layout::Deep, same(Backend::S3), 8, 23),
            steps: vec![step(StepKind::Move, Side::A, 0b111, 3, ConflictResolution::Skip)],
        },
        routes: &[Route::SameVolumeCopyThenDelete],
        refused_at: None,
    },
    Seed {
        name: "a move of a file within one S3 bucket is one rename",
        program: || Program {
            world: world(Layout::Nested, same(Backend::S3), 4, 13),
            steps: vec![step(StepKind::Move, Side::A, 0b1, 1, ConflictResolution::Skip)],
        },
        routes: &[Route::SameVolumeRename],
        refused_at: None,
    },
    Seed {
        name: "three files across to a wide window run side by side",
        program: || {
            let wide = |backend: Backend| Personality::normalize(backend as u16 | WIDEST_WINDOW).encode();
            Program {
                world: world(
                    Layout::Flat,
                    Pair::normalize(wide(Backend::Smb), wide(Backend::Sftp), false),
                    6,
                    31,
                ),
                steps: vec![step(StepKind::Copy, Side::A, 0b0111, 1, ConflictResolution::Rename)],
            }
        },
        routes: &[Route::ConcurrentDriver],
        refused_at: None,
    },
    Seed {
        name: "an Overwrite onto NFS replaces in one step",
        program: || overwrite_onto(Backend::Nfs),
        routes: &[Route::OneStepReplace],
        refused_at: None,
    },
    Seed {
        name: "an MTP source feeds a serial window across to SMB",
        program: || Program {
            world: world(Layout::Flat, two(Backend::Mtp, Backend::Smb), 5, 17),
            steps: vec![step(StepKind::Move, Side::A, 0b0111, 0, ConflictResolution::Rename)],
        },
        routes: &[Route::SerialDriver, Route::CrossVolumeSweep],
        refused_at: None,
    },
    Seed {
        name: "a copy within one ADB phone runs on the device",
        program: || copy_within(Backend::Adb),
        routes: &[Route::ServerCopy],
        refused_at: None,
    },
    Seed {
        name: "a touch, a delete, and a cross move in one program",
        program: || Program {
            world: world(Layout::Deep, two(Backend::Smb, Backend::Nfs), 8, 23),
            steps: vec![
                step(StepKind::Touch, Side::B, 1, 0, ConflictResolution::Stop),
                step(StepKind::Copy, Side::B, 0b11, 1, ConflictResolution::OverwriteOlder),
                step(StepKind::Delete, Side::A, 0b100, 0, ConflictResolution::Stop),
                step(StepKind::Move, Side::A, 0b1011, 0, ConflictResolution::OverwriteSmaller),
            ],
        },
        routes: &[Route::VolumeDelete, Route::CrossVolumeSweep],
        refused_at: None,
    },
    Seed {
        name: "a write that fails is retried for its file",
        program: || interrupted_copy(bare(Backend::Smb), InterruptKind::Fail(Fault::Io), 11),
        routes: &[Route::StagedWrite],
        refused_at: None,
    },
    Seed {
        name: "a cancel after the first landing keeps it",
        program: || interrupted_copy(bare(Backend::Smb), InterruptKind::Cancel, 13),
        routes: &[Route::StagedWrite],
        refused_at: None,
    },
    Seed {
        name: "a rollback after the first landing takes it back",
        program: || interrupted_copy(bare(Backend::Smb), InterruptKind::CancelWithRollback, 13),
        routes: &[Route::RollbackReversal],
        refused_at: None,
    },
    Seed {
        name: "a pause holds the copy until its resume",
        program: || interrupted_copy(bare(Backend::Smb), InterruptKind::PauseThenResume, 13),
        routes: &[Route::StagedWrite],
        refused_at: None,
    },
    Seed {
        name: "a paused copy cancelled keeps what landed",
        program: || interrupted_copy(bare(Backend::Smb), InterruptKind::PauseThenCancel, 13),
        routes: &[Route::StagedWrite],
        refused_at: None,
    },
    Seed {
        name: "a session blip mid-write reconnects and carries on",
        program: || interrupted_copy(smb_with_outage(), InterruptKind::SessionBlip, 11),
        routes: &[Route::Reconnect],
        refused_at: None,
    },
    Seed {
        name: "a session gone mid-write fails the copy, and the next copy reconnects",
        program: || {
            let mut program = interrupted_copy(smb_with_outage(), InterruptKind::SessionGone, 11);
            program
                .steps
                .push(step(StepKind::Copy, Side::A, 0b0111, 1, ConflictResolution::Rename));
            program
        },
        routes: &[Route::Reconnect],
        refused_at: None,
    },
    Seed {
        name: "a cut-off upload to WebDAV lands late and the recheck takes it",
        program: || interrupted_copy(bare(Backend::Webdav), InterruptKind::LateLanding, 0),
        routes: &[Route::LateLandingRecheck],
        refused_at: None,
    },
    Seed {
        name: "a copy into a zip on a share pulls it, rewrites it, and swaps it in",
        program: || {
            zip_program(
                StepKind::CopyIntoZip,
                Side::B,
                0b11,
                ConflictResolution::Rename,
                ZipEditKind::Delete,
            )
        },
        routes: &[Route::ArchiveCopyInto],
        refused_at: None,
    },
    Seed {
        name: "a move into a zip removes its sources once the swap lands",
        program: || {
            zip_program(
                StepKind::MoveIntoZip,
                Side::B,
                0b11,
                ConflictResolution::Rename,
                ZipEditKind::Delete,
            )
        },
        routes: &[Route::ArchiveMoveInto],
        refused_at: None,
    },
    Seed {
        name: "a copy out of a zip reads its entries in place",
        program: || {
            zip_program(
                StepKind::CopyOutOfZip,
                Side::B,
                0b11,
                ConflictResolution::Rename,
                ZipEditKind::Delete,
            )
        },
        routes: &[Route::ArchiveExtract],
        refused_at: None,
    },
    Seed {
        name: "a move out of a zip extracts, then rewrites the zip without it",
        program: || {
            zip_program(
                StepKind::MoveOutOfZip,
                Side::B,
                0b11,
                ConflictResolution::Rename,
                ZipEditKind::Delete,
            )
        },
        routes: &[Route::ArchiveMoveOut],
        refused_at: None,
    },
    Seed {
        name: "a delete inside a zip rewrites it",
        program: || {
            zip_program(
                StepKind::ZipEdit,
                Side::A,
                0b11,
                ConflictResolution::Skip,
                ZipEditKind::Delete,
            )
        },
        routes: &[Route::ArchiveEdit],
        refused_at: None,
    },
    Seed {
        name: "a rename inside a zip rewrites it",
        program: || {
            zip_program(
                StepKind::ZipEdit,
                Side::A,
                0b11,
                ConflictResolution::Skip,
                ZipEditKind::Rename,
            )
        },
        routes: &[Route::ArchiveEdit],
        refused_at: None,
    },
    Seed {
        name: "a new folder inside a zip rewrites it",
        program: || {
            zip_program(
                StepKind::ZipEdit,
                Side::A,
                0b11,
                ConflictResolution::Skip,
                ZipEditKind::Mkdir,
            )
        },
        routes: &[Route::ArchiveEdit],
        refused_at: None,
    },
    Seed {
        name: "a delete inside a zip in an S3 bucket swaps by a rename that copies",
        program: || {
            let mut program = zip_program(
                StepKind::ZipEdit,
                Side::A,
                0b11,
                ConflictResolution::Skip,
                ZipEditKind::Delete,
            );
            program.world.pair = two(Backend::S3, Backend::Sftp);
            program
        },
        routes: &[Route::ArchiveEdit, Route::SwapThroughAside],
        refused_at: None,
    },
    Seed {
        name: "a move into a zip in an S3 bucket removes its sources once the swap lands",
        program: || {
            let mut program = zip_program(
                StepKind::MoveIntoZip,
                Side::B,
                0b11,
                ConflictResolution::Rename,
                ZipEditKind::Delete,
            );
            program.world.pair = two(Backend::S3, Backend::Sftp);
            program
        },
        routes: &[Route::ArchiveMoveInto],
        refused_at: None,
    },
    Seed {
        name: "a zip edit whose pull fails leaves the zip as it was",
        program: || zip_edit_phase(Backend::Smb, InterruptKind::Fail(Fault::Io), 2),
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a zip edit paused while it applies holds on the gate, then cancelled keeps the zip",
        program: || zip_edit_phase(Backend::Smb, InterruptKind::PauseThenCancel, 2),
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a zip edit whose upload fails leaves the zip as it was",
        program: || zip_edit_phase(Backend::Smb, InterruptKind::Fail(Fault::StorageFull), 4),
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a zip edit whose one-step swap is refused keeps the original",
        program: || zip_edit_phase(Backend::Smb, InterruptKind::Fail(Fault::PermissionDenied), 7),
        routes: &[Route::ArchiveEdit],
        refused_at: None,
    },
    Seed {
        name: "a zip edit whose landing after the aside is refused puts the original back",
        program: || zip_edit_phase(Backend::Sftp, InterruptKind::Fail(Fault::Io), 8),
        routes: &[Route::ArchiveEdit, Route::SwapThroughAside],
        refused_at: None,
    },
    // Inputs a mutant record needs that no seed above reaches
    // (`fuzz/fuzz_targets/write_sequences.mutants.json`).
    Seed {
        name: "an OverwriteOlder copy replaces the older files and skips the rest",
        program: || Program {
            world: world(Layout::Mirrored, two(Backend::Mtp, Backend::Sftp), 3, 7),
            steps: vec![step(
                StepKind::Copy,
                Side::A,
                0b111,
                0,
                ConflictResolution::OverwriteOlder,
            )],
        },
        routes: &[Route::SwapThroughAside],
        refused_at: None,
    },
    Seed {
        name: "a move into a zip that skips a clash keeps every source",
        program: || {
            zip_program(
                StepKind::MoveIntoZip,
                Side::B,
                0b1111,
                ConflictResolution::Skip,
                ZipEditKind::Delete,
            )
        },
        routes: &[Route::OneStepReplace],
        refused_at: None,
    },
    // Past findings, as `judge_tests.rs` pins them.
    Seed {
        name: "a move into a zip whose source the gone session keeps says so",
        program: || {
            Program::decode(&[
                0x02, 0x4a, 0x02, 0x03, 0x00, 0x1c, 0xc1, 0xe6, 0x23, 0x4a, 0x2a, 0x0c, 0x07, 0x05,
            ])
        },
        routes: &[Route::SwapThroughAside, Route::Reconnect],
        refused_at: None,
    },
    Seed {
        name: "a move out of a zip whose refused swap meets a blip takes its temp away",
        program: || {
            Program::decode(&[
                0x02, 0x42, 0x02, 0x01, 0x00, 0x4a, 0x9f, 0x24, 0x35, 0x5a, 0x0e, 0x11, 0x06, 0x24,
            ])
        },
        routes: &[Route::ArchiveExtract, Route::Reconnect],
        refused_at: None,
    },
    Seed {
        name: "a copy of a zip moved into that zip rides inside it whole",
        program: || {
            Program::decode(&[
                0x01, 0x01, 0x00, 0x00, 0x00, 0x53, 0xdd, 0xeb, 0x20, 0x12, 0x16, 0x01, 0x00, 0x00, 0xc3, 0x82, 0x26,
                0x08, 0x00, 0x00,
            ])
        },
        routes: &[Route::ServerCopy, Route::ArchiveMoveInto],
        refused_at: None,
    },
    Seed {
        name: "a move out of an S3 zip whose session goes mid-swap names the original at its aside",
        program: || {
            Program::decode(&[
                0x02, 0x44, 0x00, 0x00, 0x00, 0x5a, 0x38, 0xf6, 0x45, 0x0b, 0x46, 0x08, 0x07, 0x2d,
            ])
        },
        routes: &[Route::ArchiveExtract, Route::SwapThroughAside],
        refused_at: None,
    },
    Seed {
        name: "a move into a zip whose session goes mid-swap keeps its dest-only entries at the named aside",
        program: || {
            Program::decode(&[
                0x01, 0x42, 0x00, 0x00, 0x00, 0x53, 0x20, 0xbf, 0x44, 0x00, 0x0b, 0x03, 0x11, 0x0a, 0x04, 0x05, 0x0a,
                0x12, 0x00, 0x00, 0x25, 0x34, 0x46, 0x14, 0x00, 0x00, 0x40, 0x30, 0x5b, 0x02, 0x00, 0x00, 0xc2, 0x80,
                0x1c, 0x00, 0x00, 0x00, 0x43, 0x81, 0x31, 0x10, 0x07, 0x21,
            ])
        },
        routes: &[Route::SwapThroughAside, Route::Reconnect],
        refused_at: None,
    },
    Seed {
        name: "a cross-type overwrite whose aside the share cant classify keeps it for the next sweep",
        program: || {
            Program::decode(&[
                0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0xaa, 0x00, 0x00, 0x00, 0x01, 0x21, 0x11,
            ])
        },
        routes: &[Route::StagedWrite, Route::SwapThroughAside],
        refused_at: None,
    },
    Seed {
        name: "a move out of a zip whose session goes mid-swap keeps its skipped entries at the named aside",
        program: || {
            Program::decode(&[
                0x01, 0x42, 0x00, 0x00, 0x00, 0x32, 0x35, 0x30, 0x35, 0x31, 0x04, 0x03, 0x07, 0x25,
            ])
        },
        routes: &[Route::ArchiveMoveOut, Route::Reconnect],
        refused_at: None,
    },
    Seed {
        name: "an archive entry headed onto its own archive is refused before anything moves",
        program: || {
            Program::decode(&[
                0x00, 0x00, 0x00, 0x01, 0x00, 0x22, 0x2c, 0x2c, 0x00, 0x00, 0x0c, 0x0c, 0x00, 0x00, 0x93, 0x04, 0x1e,
                0x14, 0x00, 0x00, 0x45, 0x42, 0x14, 0x10, 0x00, 0x00,
            ])
        },
        routes: &[Route::StagedWrite, Route::ArchiveMoveInto],
        refused_at: Some(2),
    },
    Seed {
        name: "a rescued file the next step moves keeps its name and its bytes",
        program: || {
            Program::decode(&[
                0x01, 0x00, 0x00, 0x01, 0x00, 0x20, 0x2c, 0x2f, 0x01, 0x00, 0x00, 0x01, 0x05, 0x05, 0x31, 0x02, 0x1f,
                0x02, 0x00, 0x00,
            ])
        },
        routes: &[Route::StagedWrite, Route::CrossVolumeSweep],
        refused_at: None,
    },
    Seed {
        name: "an overwrite of a folder from a zip whose session blips names the folder at its aside",
        program: || {
            Program::decode(&[
                0x01, 0x41, 0x00, 0x00, 0x00, 0x03, 0x00, 0x1d, 0x84, 0x50, 0x00, 0x01, 0x06, 0x1f,
            ])
        },
        routes: &[Route::ArchiveExtract, Route::SwapThroughAside],
        refused_at: None,
    },
    Seed {
        name: "an agents move onto names that all clash skips them and leaves every source in place",
        program: || {
            agent_move_onto_clashes(Interrupt {
                kind: InterruptKind::None,
                k: 0,
            })
        },
        routes: &[Route::CrossVolumeSweep],
        refused_at: None,
    },
    Seed {
        name: "a fault partway through an agents move leaves every source where it was or landed whole",
        program: || {
            agent_move_onto_clashes(Interrupt {
                kind: InterruptKind::Fail(Fault::Io),
                k: 9,
            })
        },
        routes: &[Route::MergeIntoFolder],
        refused_at: None,
    },
    Seed {
        name: "an agents move of a folder onto its copy leaves the folder whole",
        program: || agent_move_onto_its_copy(Backend::Smb),
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a merge that keeps both leaves a file alone that took the new name",
        program: || a_merge_whose_new_name_is_taken(Backend::Smb),
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a move into a zip keeps the original its disk wont answer for and says so",
        program: || Program::decode(b"\x03\0\0\x01\0bo.#b\x09\x10!\x1e"),
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "an SFTP folder its owner loses access to changes after its contents, and the undo opens it first",
        program: attributes::access_revoked,
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "an NFS folder its owner can't enter is opened first, then what it holds changes, and the undo closes it last",
        program: attributes::access_granted,
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a local disk locks a file beside a selected link, which stays as it is, then undoes it",
        program: attributes::a_link_beside_a_locked_file,
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "an SMB share sets read-only inside a folder, never on the folder itself, then undoes it",
        program: attributes::smb_read_only_inside,
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a folders-only change changes the folder and leaves the files inside as they are",
        program: attributes::folders_only,
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a change cancelled midway keeps what changed, and the undo puts exactly that back",
        program: attributes::cancelled_midway,
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a write the volume refuses is counted skipped and journals nothing",
        program: attributes::a_refused_write,
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "an undo leaves what a later change moved on, and counts it",
        program: attributes::undo_after_a_later_change,
        routes: &[],
        refused_at: None,
    },
    Seed {
        name: "a change on a WebDAV server, which keeps no attributes, is refused before anything changes",
        program: attributes::refused_on_webdav,
        routes: &[],
        refused_at: Some(0),
    },
];

/// The Change attributes programs.
#[path = "seeds_attributes.rs"]
mod attributes;

#[cfg(test)]
#[path = "seeds_tests.rs"]
pub(crate) mod tests;
