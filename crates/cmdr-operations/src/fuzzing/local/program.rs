//! The input format: bytes become a short [`Program`], a starting tree plus up
//! to [`MAX_STEPS`] steps. Every byte string decodes, and [`Program::encode`]
//! is the inverse, so a hex string replays a program. The byte layout:
//! `DETAILS.md` § "The input".

use std::fmt;

use super::super::program::{Layout, answer_at, answer_index, decode_k, encode_k, every_k, policy_at, policy_index};
use super::super::scripted_volume::Side;
use super::super::shrink::Cuts;
use crate::types::ConflictResolution;

/// The world's header bytes: the flags, then the tree seed.
pub(super) const HEADER_LEN: usize = 3;
/// One step's bytes.
pub(super) const STEP_LEN: usize = 5;
/// The most steps a program runs.
pub(super) const MAX_STEPS: usize = 6;
/// The longest input the decoder reads.
pub(super) const MAX_INPUT_LEN: usize = HEADER_LEN + MAX_STEPS * STEP_LEN;

/// The layouts, in the order their two bits encode.
const LAYOUTS: [Layout; 4] = [Layout::Flat, Layout::Nested, Layout::Deep, Layout::Mirrored];

/// The starting tree: two folders side by side in one scratch folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct World {
    pub(super) layout: Layout,
    /// How many files each side draws: one to eight.
    pub(super) files: u8,
    /// Whether each side also holds links (off where a link doesn't keep its text, `world.rs::links_keep_their_text`).
    pub(super) links: bool,
    /// The engine is built to carry on past an item that fails (`crate::carry_on`).
    pub(super) carries_on: bool,
    /// Seeds the picks, the sizes, and the dates.
    pub(super) seed: u16,
}

/// What a step does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepKind {
    Copy,
    Move,
    /// Undo one of the program's earlier transfers through History.
    Undo,
    /// Another program saves over one file.
    Touch,
}

/// What a step's three bits read as, weighted: a touch matters only between the others.
const KINDS: [StepKind; 8] = [
    StepKind::Copy,
    StepKind::Move,
    StepKind::Undo,
    StepKind::Touch,
    StepKind::Copy,
    StepKind::Move,
    StepKind::Undo,
    StepKind::Copy,
];

/// A cancel at the transfer's `k`th moment (`run.rs::Moments`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cancel {
    Never,
    /// Cancel, keeping what landed.
    Keep(u8),
    /// Cancel and roll back.
    RollBack(u8),
}

/// What goes wrong for one of the transfer's items, or for several, from its `k`th moment on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Never,
    /// Another program puts a file at the next name the transfer is about to take and finds free.
    NameTaken(u8),
    /// The disk refuses the next write or rename, and every third one after it.
    Refused(u8),
    /// The next file the disk is asked to read has a spot it can't, for the rest of the step.
    BadSpot(u8),
    /// The disk can read no file from here on.
    DyingDrive(u8),
    /// The account may not list a folder of the side it reads from, the `k`th one, for the whole step.
    ClosedFolder(u8),
    /// The next rename onto a name that isn't scratch gets no answer, as on a share whose server is
    /// lost: it wasn't done.
    LostUndone(u8),
    /// The same, and it was.
    LostDone(u8),
}

/// The kinds [`Fault::pick`] tells apart, in the order their byte encodes.
const TROUBLES: [fn(u8) -> Fault; 5] = [
    Fault::BadSpot,
    Fault::DyingDrive,
    Fault::ClosedFolder,
    Fault::LostUndone,
    Fault::LostDone,
];
const TROUBLE_KINDS: u8 = 5;

impl Fault {
    /// Its moment (a folder's number, for [`Fault::ClosedFolder`]).
    fn k(self) -> Option<u8> {
        match self {
            Self::Never => None,
            Self::NameTaken(k)
            | Self::Refused(k)
            | Self::BadSpot(k)
            | Self::DyingDrive(k)
            | Self::ClosedFolder(k)
            | Self::LostUndone(k)
            | Self::LostDone(k) => Some(k),
        }
    }

    /// The same kind at another moment.
    fn at(self, k: u8) -> Self {
        match self {
            Self::Never => Self::Never,
            Self::NameTaken(_) => Self::NameTaken(k),
            Self::Refused(_) => Self::Refused(k),
            Self::BadSpot(_) => Self::BadSpot(k),
            Self::DyingDrive(_) => Self::DyingDrive(k),
            Self::ClosedFolder(_) => Self::ClosedFolder(k),
            Self::LostUndone(_) => Self::LostUndone(k),
            Self::LostDone(_) => Self::LostDone(k),
        }
    }

    /// One of [`TROUBLES`], by a byte that holds both its kind and its moment.
    fn pick(byte: u8) -> Self {
        TROUBLES[usize::from(byte % TROUBLE_KINDS)](byte / TROUBLE_KINDS)
    }

    /// The byte [`Self::pick`] reads it back from, for one of those.
    fn picked_by(self) -> Option<u8> {
        let k = self.k()?;
        let kind = TROUBLES.iter().position(|kind| kind(k) == self)?;
        Some(k * TROUBLE_KINDS + u8::try_from(kind).expect("a small index"))
    }
}

/// One step. Its operands are selectors, resolved against the tree as the
/// previous step left it, so dropping a step doesn't strand the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub(super) kind: StepKind,
    /// The side it reads from (or touches).
    pub(super) from: Side,
    /// The side it writes to: the same one duplicates, or moves within it.
    pub(super) into: Side,
    /// The entry, among the side's sorted ones at depth one and two, that
    /// `sources` counts from: below 32, modulo how many there are.
    pub(super) first: u8,
    /// A bitmask over the entries from `first` on, around the end; a touch
    /// reads it as a file index, an undo as which transfer, both modulo.
    pub(super) sources: u8,
    /// An index into the destination side's folders (its root first), modulo.
    pub(super) to: u8,
    pub(super) policy: ConflictResolution,
    /// How every Stop prompt is answered, and whether for all of them.
    pub(super) answer: ConflictResolution,
    pub(super) apply_to_all: bool,
    pub(super) cancel: Cancel,
    /// Never one in a step that's canceled.
    pub(super) fault: Fault,
}

impl Step {
    fn decode([b0, sources, b2, b3, b4]: [u8; STEP_LEN]) -> Self {
        let side = |bit: u8| if b0 & bit == 0 { Side::A } else { Side::B };
        Self {
            kind: KINDS[usize::from(b0 & 0b111)],
            from: side(0b1000),
            into: side(0b1_0000),
            first: b3 >> 3,
            sources,
            to: b2 & 0x0f,
            policy: policy_at(usize::from(b2 >> 4 & 0b111)),
            answer: answer_at(usize::from(b3 & 0b111)),
            apply_to_all: b0 & 0b10_0000 != 0,
            cancel: match b0 >> 6 {
                0b10 => Cancel::Keep(decode_k(b4)),
                0b11 => Cancel::RollBack(decode_k(b4)),
                _ => Cancel::Never,
            },
            fault: match (b0 >> 6, b2 >> 7) {
                (0b01, 0) => Fault::NameTaken(decode_k(b4)),
                (0b01, _) => Fault::Refused(decode_k(b4)),
                (0b00, 1) => Fault::pick(b4),
                _ => Fault::Never,
            },
        }
    }

    fn encode(self) -> [u8; STEP_LEN] {
        let kind = KINDS.iter().position(|kind| *kind == self.kind).expect("a listed kind");
        let small = |value: usize| u8::try_from(value).expect("a small index");
        let (stop, refused, k) = match (self.cancel, self.fault) {
            (Cancel::Keep(k), _) => (0b10, 0, encode_k(k)),
            (Cancel::RollBack(k), _) => (0b11, 0, encode_k(k)),
            (Cancel::Never, Fault::Never) => (0, 0, 0),
            (Cancel::Never, Fault::NameTaken(k)) => (0b01, 0, encode_k(k)),
            (Cancel::Never, Fault::Refused(k)) => (0b01, 1, encode_k(k)),
            (Cancel::Never, trouble) => (0b00, 1, trouble.picked_by().expect("a listed kind")),
        };
        let b0 = small(kind)
            | u8::from(self.from == Side::B) << 3
            | u8::from(self.into == Side::B) << 4
            | u8::from(self.apply_to_all) << 5
            | stop << 6;
        let b2 = self.to & 0x0f | small(policy_index(self.policy)) << 4 | refused << 7;
        let b3 = small(answer_index(self.answer)) | self.first << 3;
        [b0, self.sources, b2, b3, k]
    }
}

/// A decoded input: the tree, then the steps in order.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Program {
    pub(super) world: World,
    pub(super) steps: Vec<Step>,
}

impl Program {
    /// Decodes any byte string: a short header reads as zeros, a partial
    /// trailing step and everything past [`MAX_INPUT_LEN`] are ignored.
    pub(super) fn decode(data: &[u8]) -> Self {
        let mut header = [0u8; HEADER_LEN];
        for (slot, byte) in header.iter_mut().zip(data) {
            *slot = *byte;
        }
        let [flags, s0, s1] = header;
        Self {
            world: World {
                layout: LAYOUTS[usize::from(flags & 0b11)],
                files: (flags >> 2 & 0b111) + 1,
                links: flags & 0b10_0000 != 0,
                carries_on: flags & 0b100_0000 != 0,
                seed: u16::from_le_bytes([s0, s1]),
            },
            steps: data
                .get(HEADER_LEN..data.len().min(MAX_INPUT_LEN))
                .unwrap_or_default()
                .as_chunks::<STEP_LEN>()
                .0
                .iter()
                .map(|chunk| Step::decode(*chunk))
                .collect(),
        }
    }

    /// The bytes [`decode`](Self::decode) reads back as this program.
    pub(super) fn encode(&self) -> Vec<u8> {
        let world = &self.world;
        let layout = LAYOUTS.iter().position(|layout| *layout == world.layout);
        let flags = u8::try_from(layout.expect("a listed layout")).expect("a small index")
            | (world.files - 1) << 2
            | u8::from(world.links) << 5
            | u8::from(world.carries_on) << 6;
        let [s0, s1] = world.seed.to_le_bytes();
        let mut bytes = vec![flags, s0, s1];
        for step in self.steps.iter().take(MAX_STEPS) {
            bytes.extend_from_slice(&step.encode());
        }
        bytes
    }

    /// [`encode`](Self::encode) in hex, which `CMDR_LOCAL_SEQ_REPLAY` takes.
    pub(super) fn hex(&self) -> String {
        self.encode().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The program [`hex`](Self::hex) spelled.
    pub(super) fn from_hex(hex: &str) -> Self {
        let digit = |byte: u8| char::from(byte).to_digit(16).expect("a hex digit") as u8;
        let bytes: Vec<u8> = hex
            .trim()
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[high, low]| digit(*high) << 4 | digit(*low))
            .collect();
        Self::decode(&bytes)
    }
}

/// Every one-change-smaller program, the biggest cuts first: what the shared
/// shrinker (`../shrink.rs`) tries.
pub(super) fn candidates(program: &Program) -> Vec<Program> {
    let mut cuts = Cuts::of(program);
    for at in (0..program.steps.len()).rev() {
        cuts.cut(|p| {
            p.steps.remove(at);
        });
    }
    for (at, step) in program.steps.iter().enumerate() {
        cuts.cut(|p| p.steps[at].cancel = Cancel::Never);
        if let Cancel::Keep(now) | Cancel::RollBack(now) = step.cancel {
            for k in every_k().into_iter().filter(|&k| k < now) {
                cuts.cut(|p| {
                    p.steps[at].cancel = match step.cancel {
                        Cancel::RollBack(_) => Cancel::RollBack(k),
                        _ => Cancel::Keep(k),
                    }
                });
            }
        }
        cuts.cut(|p| p.steps[at].fault = Fault::Never);
        if let Some(now) = step.fault.k() {
            for k in every_k().into_iter().filter(|&k| k < now) {
                cuts.cut(|p| p.steps[at].fault = step.fault.at(k));
            }
        }
        cuts.cut(|p| p.steps[at].first = 0);
        for bit in 0..8 {
            cuts.cut(|p| p.steps[at].sources &= !(1 << bit));
        }
        cuts.cut(|p| p.steps[at].to = 0);
        cuts.cut(|p| p.steps[at].apply_to_all = false);
        cuts.cut(|p| p.steps[at].policy = ConflictResolution::Skip);
    }
    cuts.cut(|p| p.world.links = false);
    cuts.cut(|p| p.world.carries_on = false);
    cuts.cut(|p| p.world.layout = Layout::Flat);
    if program.world.files > 1 {
        cuts.cut(|p| p.world.files -= 1);
    }
    cuts.cut(|p| p.world.seed = 0);
    cuts.out
}

/// The readable listing a failure prints, with the hex that replays it.
impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let w = &self.world;
        writeln!(
            f,
            "program {}: {:?} layout, {} files a side, links {}, carries on {}, seed {}",
            self.hex(),
            w.layout,
            w.files,
            w.links,
            w.carries_on,
            w.seed
        )?;
        for (at, step) in self.steps.iter().enumerate() {
            match step.kind {
                StepKind::Touch => writeln!(f, "  {at}: Touch file #{} of {:?}", step.sources, step.from)?,
                StepKind::Undo => writeln!(f, "  {at}: Undo transfer #{}", step.sources)?,
                StepKind::Copy | StepKind::Move => {
                    write!(
                        f,
                        "  {at}: {:?} {:#010b} from entry #{} of {:?} into folder #{} of {:?}, {:?}",
                        step.kind, step.sources, step.first, step.from, step.to, step.into, step.policy
                    )?;
                    if step.policy == ConflictResolution::Stop {
                        write!(f, " answered {:?} (all: {})", step.answer, step.apply_to_all)?;
                    }
                    writeln!(f, ", cancel {:?}, fault {:?}", step.cancel, step.fault)?;
                }
            }
        }
        Ok(())
    }
}
