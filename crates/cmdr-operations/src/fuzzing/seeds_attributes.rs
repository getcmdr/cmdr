//! The Change attributes seeds (`DETAILS.md` § "Attribute steps"): an owner's access revoked
//! and granted, a link beside a locked file, an SMB share's read-only never on a folder, a
//! folders-only change, a change cancelled midway, a refused write, an undo after a later
//! change, and a change refused where nothing can change. Listed in `SEEDS` beside the rest.

use super::super::attribute_steps::Pick;
use super::super::personality::Backend;
use super::super::program::{Fault, Interrupt, InterruptKind, Layout, Program, Step, StepKind, World};
use super::super::scripted_volume::Side;
use super::{step, two, world};
use crate::types::ConflictResolution;

/// One Change attributes step on side A's picks: `pick` names the change by its tables'
/// indexes (`attribute_steps.rs`).
pub(super) fn change(sources: u8, pick: Pick) -> Step {
    pick.into_step(step(
        StepKind::ChangeAttributes,
        Side::A,
        sources,
        0,
        ConflictResolution::Stop,
    ))
}

/// An undo of the program's change number `which`.
pub(super) fn undo(which: u8) -> Step {
    step(StepKind::UndoAttributes, Side::A, which, 0, ConflictResolution::Stop)
}

/// A step with an interrupt at call `k`.
pub(super) fn interrupted(mut step: Step, kind: InterruptKind, k: u8) -> Step {
    step.interrupt = Interrupt { kind, k };
    step
}

/// A Nested world on side A (`backend`) beside an SMB share, for the attribute seeds.
pub(super) fn attributes_world(backend: Backend, seed: u16) -> World {
    world(Layout::Nested, two(backend, Backend::Smb), 6, seed)
}

/// An SFTP folder its owner loses access to changes after its contents, and the undo opens it first.
pub(super) fn access_revoked() -> Program {
    Program {
        world: attributes_world(Backend::Sftp, 3),
        steps: vec![
            change(
                0b1,
                Pick {
                    mode: 1,
                    flags: 0,
                    dos: 0,
                    inside: 1,
                },
            ),
            undo(0),
        ],
    }
}

/// An NFS folder its owner can't enter is opened first, then what it holds changes, and the undo closes it last.
pub(super) fn access_granted() -> Program {
    Program {
        world: attributes_world(Backend::Nfs, 3),
        steps: vec![
            change(
                0b1000,
                Pick {
                    mode: 1,
                    flags: 0,
                    dos: 0,
                    inside: 0,
                },
            ),
            change(
                0b1000,
                Pick {
                    mode: 2,
                    flags: 0,
                    dos: 0,
                    inside: 1,
                },
            ),
            undo(1),
        ],
    }
}

/// A local disk locks a file beside a selected link, which stays as it is, then undoes it.
pub(super) fn a_link_beside_a_locked_file() -> Program {
    Program {
        world: attributes_world(Backend::Local, 3),
        steps: vec![
            change(
                0b110,
                Pick {
                    mode: 3,
                    flags: 1,
                    dos: 0,
                    inside: 2,
                },
            ),
            undo(0),
        ],
    }
}

/// An SMB share sets read-only inside a folder, never on the folder itself, then undoes it.
pub(super) fn smb_read_only_inside() -> Program {
    Program {
        world: world(Layout::Nested, two(Backend::Smb, Backend::Sftp), 6, 3),
        steps: vec![
            change(
                0b100,
                Pick {
                    mode: 0,
                    flags: 0,
                    dos: 1,
                    inside: 1,
                },
            ),
            undo(0),
        ],
    }
}

/// A folders-only change changes the folder and leaves the files inside as they are.
pub(super) fn folders_only() -> Program {
    Program {
        world: attributes_world(Backend::Sftp, 3),
        steps: vec![change(
            0b1000,
            Pick {
                mode: 4,
                flags: 0,
                dos: 0,
                inside: 3,
            },
        )],
    }
}

/// A change cancelled midway keeps what changed, and the undo puts exactly that back.
pub(super) fn cancelled_midway() -> Program {
    Program {
        world: attributes_world(Backend::Nfs, 3),
        steps: vec![
            interrupted(
                change(
                    0b1000,
                    Pick {
                        mode: 14,
                        flags: 0,
                        dos: 0,
                        inside: 1,
                    },
                ),
                InterruptKind::Cancel,
                7,
            ),
            undo(0),
        ],
    }
}

/// A write the volume refuses is counted skipped and journals nothing.
pub(super) fn a_refused_write() -> Program {
    Program {
        world: attributes_world(Backend::Sftp, 3),
        steps: vec![
            interrupted(
                change(
                    0b1000,
                    Pick {
                        mode: 4,
                        flags: 0,
                        dos: 0,
                        inside: 1,
                    },
                ),
                InterruptKind::Fail(Fault::PermissionDenied),
                8,
            ),
            undo(0),
        ],
    }
}

/// An undo leaves what a later change moved on, and counts it.
pub(super) fn undo_after_a_later_change() -> Program {
    Program {
        world: attributes_world(Backend::Local, 3),
        steps: vec![
            change(
                0b1000,
                Pick {
                    mode: 4,
                    flags: 0,
                    dos: 0,
                    inside: 1,
                },
            ),
            change(
                0b1000,
                Pick {
                    mode: 7,
                    flags: 0,
                    dos: 0,
                    inside: 1,
                },
            ),
            undo(0),
        ],
    }
}

/// A change on a WebDAV server, which keeps no attributes, is refused before anything changes.
pub(super) fn refused_on_webdav() -> Program {
    Program {
        world: attributes_world(Backend::Webdav, 3),
        steps: vec![change(
            0b1,
            Pick {
                mode: 1,
                flags: 0,
                dos: 0,
                inside: 1,
            },
        )],
    }
}
