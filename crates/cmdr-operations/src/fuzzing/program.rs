//! The input format: bytes become a short [`Program`], a starting world plus up
//! to [`MAX_STEPS`] steps. Every byte string decodes (each field reads modulo
//! its range), and [`Program::encode`] is the inverse, so a seed can be written
//! from a program listed in Rust. The byte layout: `DETAILS.md` § "The input".

use std::fmt;
use std::time::Duration;

use super::personality::Pair;
use super::scripted_volume::Side;
use crate::types::{ClashAnswer, ConflictResolution, StartAnswers};

/// The world's header bytes: layout (and the carry-on switch), two personalities, world flags, tree seed.
pub(crate) const HEADER_LEN: usize = 8;
/// One step's bytes.
pub(crate) const STEP_LEN: usize = 6;
/// The most steps a program runs.
pub(crate) const MAX_STEPS: usize = 8;
/// The longest input the decoder reads; later bytes are ignored, and the fuzz
/// lane caps libFuzzer's `-max_len` here (a Go test reads this line).
pub const MAX_INPUT_LEN: usize = HEADER_LEN + MAX_STEPS * STEP_LEN;

/// The layout byte's bit for `World::carries_on`.
const CARRIES_ON_BIT: u8 = 0b100;

/// Picks the variant at `value` modulo the list's length.
fn pick<T: Copy>(all: &[T], value: u8) -> T {
    all[usize::from(value) % all.len()]
}

/// The position of `value` in `all`, as the byte [`pick`] reads it back from.
fn index_of<T: PartialEq>(all: &[T], value: &T) -> u8 {
    let at = all
        .iter()
        .position(|candidate| candidate == value)
        .expect("a listed variant");
    u8::try_from(at).expect("fewer than 256 variants")
}

/// Which names a side's tree draws from the pool (`world.rs`). Byte 0's low
/// two bits; the order is the encoding, so new layouts only append.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Layout {
    /// Top-level files only.
    Flat,
    /// Files at depth one and two.
    Nested,
    /// Files down to depth three (two levels of folders).
    Deep,
    /// Like `Deep`, and side B draws the same names as side A, so every name
    /// clashes (each file still holds bytes of its own).
    Mirrored,
}

impl Layout {
    const ALL: [Self; 4] = [Self::Flat, Self::Nested, Self::Deep, Self::Mirrored];
}

/// Which side holds `/box.zip`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ZipOn {
    /// No archive in the world.
    Neither,
    /// On side A.
    A,
    /// On side B (never for a same-volume pair: there is no side B).
    B,
}

impl ZipOn {
    const ALL: [Self; 3] = [Self::Neither, Self::A, Self::B];
}

/// The device-barrier interval every operation runs on (`OperationsBuilder::barrier_interval`),
/// so a cross-volume move's held-source sweep runs at a cadence the input fixes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Barriers {
    /// Sweep after every landed source.
    EveryNote,
    /// One sweep, at the end.
    AtTheEnd,
}

impl Barriers {
    /// The interval it stands for.
    pub(crate) fn interval(self) -> Duration {
        match self {
            Self::EveryNote => Duration::ZERO,
            Self::AtTheEnd => Duration::MAX,
        }
    }
}

/// The starting world: both sides' personalities and trees.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct World {
    pub(crate) layout: Layout,
    pub(crate) pair: Pair,
    pub(crate) zip: ZipOn,
    /// How many files each side's tree draws: one to eight.
    pub(crate) files: u8,
    pub(crate) barriers: Barriers,
    /// Every copy and move runs as an agent's (`StartAnswers`): nothing parks on a person, a clash
    /// gets Skip (or KeepBoth for a Rename policy), a folder meeting a folder is skipped, and the
    /// operation must stay rollbackable. A step's own policy reads as that answer.
    pub(crate) agent: bool,
    /// The engine is built to carry on past an item that fails (`crate::carry_on`).
    pub(crate) carries_on: bool,
    /// Seeds the trees' picks, sizes, and dates.
    pub(crate) seed: u16,
}

/// What a step does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum StepKind {
    Copy,
    Move,
    CopyIntoZip,
    MoveIntoZip,
    CopyOutOfZip,
    MoveOutOfZip,
    ZipEdit,
    Delete,
    /// An outside writer replaces one file's bytes and date.
    Touch,
    /// Change attributes on the step's picks (`attribute_steps.rs` reads the change).
    ChangeAttributes,
    /// Undo one of the program's earlier Change attributes operations.
    UndoAttributes,
}

impl StepKind {
    const ALL: [Self; 11] = [
        Self::Copy,
        Self::Move,
        Self::CopyIntoZip,
        Self::MoveIntoZip,
        Self::CopyOutOfZip,
        Self::MoveOutOfZip,
        Self::ZipEdit,
        Self::Delete,
        Self::Touch,
        Self::ChangeAttributes,
        Self::UndoAttributes,
    ];
}

/// The preview-cache axis a transfer starts with (`safety_grid_tests.rs::seed_cache`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Preview {
    Miss,
    HitWithPerPath,
    HitWithoutPerPath,
}

impl Preview {
    const ALL: [Self; 3] = [Self::Miss, Self::HitWithPerPath, Self::HitWithoutPerPath];
}

/// A `ZipEdit` step's changeset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ZipEditKind {
    Delete,
    Rename,
    Mkdir,
}

impl ZipEditKind {
    const ALL: [Self; 3] = [Self::Delete, Self::Rename, Self::Mkdir];
}

/// Every policy a transfer can start with.
const POLICIES: [ConflictResolution; 6] = [
    ConflictResolution::Stop,
    ConflictResolution::Skip,
    ConflictResolution::Overwrite,
    ConflictResolution::Rename,
    ConflictResolution::OverwriteSmaller,
    ConflictResolution::OverwriteOlder,
];

/// What a Stop prompt can be answered with.
const ANSWERS: [ConflictResolution; 5] = [
    ConflictResolution::Skip,
    ConflictResolution::Overwrite,
    ConflictResolution::Rename,
    ConflictResolution::OverwriteSmaller,
    ConflictResolution::OverwriteOlder,
];

/// The index [`Step::policy`] holds in the policy list: what an attributes step reads it as.
pub(crate) fn policy_index(policy: ConflictResolution) -> usize {
    usize::from(index_of(&POLICIES, &policy))
}

/// The policy at `at` (modulo the list).
pub(crate) fn policy_at(at: usize) -> ConflictResolution {
    POLICIES[at % POLICIES.len()]
}

/// The index [`Step::answer`] holds in the answer list.
pub(crate) fn answer_index(answer: ConflictResolution) -> usize {
    usize::from(index_of(&ANSWERS, &answer))
}

/// The answer at `at` (modulo the list).
pub(crate) fn answer_at(at: usize) -> ConflictResolution {
    ANSWERS[at % ANSWERS.len()]
}

/// The fault a failed call answers with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Fault {
    Io,
    PermissionDenied,
    StorageFull,
    /// The transport went away (an unplugged phone, a dropped USB disk).
    DeviceDisconnected,
}

impl Fault {
    const ALL: [Self; 4] = [
        Self::Io,
        Self::PermissionDenied,
        Self::StorageFull,
        Self::DeviceDisconnected,
    ];
}

/// What a step's interrupt does when the global call count reaches `k`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum InterruptKind {
    None,
    Fail(Fault),
    Cancel,
    CancelWithRollback,
    PauseThenResume,
    PauseThenCancel,
    /// The session drops and the first reconnect succeeds.
    SessionBlip,
    /// The session drops and stays down until the step settles.
    SessionGone,
    /// A failed write's partial lands at its target after the engine's next
    /// call on that path.
    LateLanding,
    /// Somebody else puts a file at a name the engine just found free.
    NameTaken,
    /// From here on, the volumes refuse one in three of the calls that carry an item over
    /// (`interrupt.rs::CARRIES`): several items fail in one step.
    RefuseSome,
    /// The next file that is opened for reading can't be read, now or later in the step: its drive has a
    /// bad spot there.
    BadSector,
    /// From here on, no file can be read, while every look still answers: a drive that's dying.
    DyingDrive,
    /// The account has no rights to list a folder on the side the step names, for the whole step.
    ClosedFolder,
    /// The session goes for good on a rename, whose answer never comes. `performed`: the server did it.
    LostLanding {
        performed: bool,
    },
}

impl InterruptKind {
    /// The kind byte's low four bits past the list fold onto this many, the first ones: so a
    /// byte no later kind takes reads as it did before the list grew.
    const FOLDED: u8 = 9;
    /// The last kind's.
    const LAST: u8 = 14;

    /// Whether the side it fires on stays away until the step has settled.
    pub(crate) fn ends_the_session(self) -> bool {
        matches!(self, Self::SessionGone | Self::LostLanding { .. })
    }

    fn decode(byte: u8) -> Self {
        let low = byte & 0x0f;
        match if low > Self::LAST { low % Self::FOLDED } else { low } {
            0 => Self::None,
            1 => Self::Fail(pick(&Fault::ALL, (byte >> 4) & 0b11)),
            2 => Self::Cancel,
            3 => Self::CancelWithRollback,
            4 => Self::PauseThenResume,
            5 => Self::PauseThenCancel,
            6 => Self::SessionBlip,
            7 => Self::SessionGone,
            8 => Self::LateLanding,
            9 => Self::NameTaken,
            10 => Self::RefuseSome,
            11 => Self::BadSector,
            12 => Self::DyingDrive,
            13 => Self::ClosedFolder,
            _ => Self::LostLanding {
                performed: byte & 0x10 != 0,
            },
        }
    }

    fn encode(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Fail(fault) => 1 | index_of(&Fault::ALL, &fault) << 4,
            Self::Cancel => 2,
            Self::CancelWithRollback => 3,
            Self::PauseThenResume => 4,
            Self::PauseThenCancel => 5,
            Self::SessionBlip => 6,
            Self::SessionGone => 7,
            Self::LateLanding => 8,
            Self::NameTaken => 9,
            Self::RefuseSome => 10,
            Self::BadSector => 11,
            Self::DyingDrive => 12,
            Self::ClosedFolder => 13,
            Self::LostLanding { performed } => 14 | u8::from(performed) << 4,
        }
    }
}

/// The call indexes three bytes in four read as: `0..K_NEAR`, where most of a
/// step's calls are (a step makes 20–60), so most drawn interrupts fire.
pub(crate) const K_NEAR: u8 = 48;
/// The bytes from here up read as the far calls, `K_NEAR` on in steps of
/// [`K_FAR_STEP`].
const K_FAR_FROM: u8 = 192;
const K_FAR_STEP: u8 = 3;

/// The call index byte `b5` reads as: bytes below [`K_FAR_FROM`] fold onto
/// `0..K_NEAR` (so a byte below `K_NEAR` reads as itself), the rest spread
/// over `K_NEAR..=237`. libFuzzer mutates bytes uniformly; uniform `k` fired
/// under 2% of drawn interrupts.
pub(crate) fn decode_k(byte: u8) -> u8 {
    if byte < K_FAR_FROM {
        byte % K_NEAR
    } else {
        K_NEAR + (byte - K_FAR_FROM) * K_FAR_STEP
    }
}

/// The byte [`decode_k`] reads back as `k`.
///
/// # Panics
///
/// On a far `k` the byte can't carry (past `K_NEAR`, off its step).
pub(crate) fn encode_k(k: u8) -> u8 {
    if k < K_NEAR {
        return k;
    }
    let far = k - K_NEAR;
    assert!(
        far.is_multiple_of(K_FAR_STEP) && far / K_FAR_STEP < u8::MAX - K_FAR_FROM + 1,
        "call index {k} isn't one the byte format carries"
    );
    K_FAR_FROM + far / K_FAR_STEP
}

/// Every call index the byte format carries, ascending: what the shrinker
/// may lower a `k` to.
pub(crate) fn every_k() -> Vec<u8> {
    let mut all: Vec<u8> = (0..=u8::MAX).map(decode_k).collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// One step's interrupt: a kind, fired at the step's `k`th volume call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Interrupt {
    pub(crate) kind: InterruptKind,
    /// Zero for [`InterruptKind::None`], which fires nothing.
    pub(crate) k: u8,
}

/// One step. Its operands are selectors, resolved against the world as the
/// previous step left it (`run.rs`), so a program adapts as it runs and
/// dropping a step doesn't strand the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) kind: StepKind,
    /// The side it reads from (a transfer's source, a delete's or touch's
    /// side). Always A in a same-volume pair.
    pub(crate) side: Side,
    /// A bitmask over the side's sorted entries at depth one and two; a
    /// touch reads it as an index into the side's files.
    pub(crate) sources: u8,
    /// An index into the destination's folders (root first), modulo their count.
    pub(crate) to: u8,
    pub(crate) policy: ConflictResolution,
    /// How every Stop prompt is answered, and whether for all of them.
    pub(crate) answer: ConflictResolution,
    pub(crate) apply_to_all: bool,
    pub(crate) preview: Preview,
    pub(crate) zip_edit: ZipEditKind,
    pub(crate) interrupt: Interrupt,
}

impl Step {
    /// What an agent's start answers for this step (`World::agent`), or `None` for a person's.
    /// It answers every clash by itself and holds the policy to that answer, so the step's
    /// policy reads as it: Skip, or KeepBoth for a Rename.
    pub(crate) fn answers_for(&self, agent: bool) -> Option<StartAnswers> {
        agent.then(|| StartAnswers {
            on_clash: if self.policy == ConflictResolution::Rename {
                ClashAnswer::KeepBoth
            } else {
                ClashAnswer::Skip
            },
            requires_rollbackable: true,
            ..StartAnswers::skipping_clashes()
        })
    }

    fn decode(bytes: &[u8; STEP_LEN], same_volume: bool) -> Self {
        let [b0, b1, b2, b3, b4, b5] = *bytes;
        let kind = InterruptKind::decode(b4);
        Self {
            kind: pick(&StepKind::ALL, b0 & 0x0f),
            side: if same_volume || b0 & 0x10 == 0 {
                Side::A
            } else {
                Side::B
            },
            sources: b1,
            to: b2 & 0x0f,
            policy: pick(&POLICIES, (b2 >> 4) & 0b111),
            answer: pick(&ANSWERS, b3 & 0b111),
            apply_to_all: b0 & 0x80 != 0,
            preview: pick(&Preview::ALL, (b0 >> 5) & 0b11),
            zip_edit: pick(&ZipEditKind::ALL, (b3 >> 3) & 0b11),
            interrupt: Interrupt {
                kind,
                k: if kind == InterruptKind::None { 0 } else { decode_k(b5) },
            },
        }
    }

    fn encode(self) -> [u8; STEP_LEN] {
        let side = match self.side {
            Side::A => 0,
            Side::B => 0x10,
        };
        let b0 = index_of(&StepKind::ALL, &self.kind)
            | side
            | index_of(&Preview::ALL, &self.preview) << 5
            | u8::from(self.apply_to_all) << 7;
        let b2 = (self.to & 0x0f) | index_of(&POLICIES, &self.policy) << 4;
        let b3 = index_of(&ANSWERS, &self.answer) | index_of(&ZipEditKind::ALL, &self.zip_edit) << 3;
        [
            b0,
            self.sources,
            b2,
            b3,
            self.interrupt.kind.encode(),
            encode_k(self.interrupt.k),
        ]
    }
}

/// A decoded input: the world, then the steps in order.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Program {
    pub(crate) world: World,
    pub(crate) steps: Vec<Step>,
}

impl Program {
    /// Decodes any byte string. Total: a short header reads as zeros, a partial
    /// trailing step and everything past [`MAX_INPUT_LEN`] are ignored.
    pub(crate) fn decode(data: &[u8]) -> Self {
        let mut header = [0u8; HEADER_LEN];
        for (slot, byte) in header.iter_mut().zip(data) {
            *slot = *byte;
        }
        let [layout, a0, a1, b0, b1, flags, s0, s1] = header;
        let same_volume = flags & 1 != 0;
        let pair = Pair::normalize(u16::from_le_bytes([a0, a1]), u16::from_le_bytes([b0, b1]), same_volume);
        let zip = match pick(&ZipOn::ALL, (flags >> 1) & 0b11) {
            ZipOn::B if same_volume => ZipOn::A,
            zip => zip,
        };
        let world = World {
            layout: pick(&Layout::ALL, layout & 0b11),
            pair,
            zip,
            files: ((flags >> 3) & 0b111) + 1,
            barriers: if flags & 0x40 == 0 {
                Barriers::EveryNote
            } else {
                Barriers::AtTheEnd
            },
            agent: flags & 0x80 != 0,
            carries_on: layout & CARRIES_ON_BIT != 0,
            seed: u16::from_le_bytes([s0, s1]),
        };
        let steps = data
            .get(HEADER_LEN..data.len().min(MAX_INPUT_LEN))
            .unwrap_or_default()
            .as_chunks::<STEP_LEN>()
            .0
            .iter()
            .map(|chunk| Step::decode(chunk, same_volume))
            .collect();
        Self { world, steps }
    }

    /// The bytes [`decode`](Self::decode) reads back as this program.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let world = &self.world;
        let (a, b, same_volume) = world.pair.encode();
        let [a0, a1] = a.to_le_bytes();
        let [b0, b1] = b.to_le_bytes();
        let barriers = match world.barriers {
            Barriers::EveryNote => 0,
            Barriers::AtTheEnd => 0x40,
        };
        let flags = u8::from(same_volume)
            | index_of(&ZipOn::ALL, &world.zip) << 1
            | (world.files - 1) << 3
            | barriers
            | u8::from(world.agent) << 7;
        let [s0, s1] = world.seed.to_le_bytes();
        let carries_on = if world.carries_on { CARRIES_ON_BIT } else { 0 };
        let mut bytes = vec![
            index_of(&Layout::ALL, &world.layout) | carries_on,
            a0,
            a1,
            b0,
            b1,
            flags,
            s0,
            s1,
        ];
        for step in self.steps.iter().take(MAX_STEPS) {
            bytes.extend_from_slice(&step.encode());
        }
        bytes
    }
}

/// The readable listing a failure prints: the world, then one line per step
/// with the selectors it resolves (each step's resolved paths are in its
/// `run::StepRecord`, since they depend on the state before it).
impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let w = &self.world;
        writeln!(
            f,
            "world: {:?}, {:?} layout, {} files a side, seed {}, zip on {:?}, barriers {:?}, agent {}, carries on {}",
            w.pair, w.layout, w.files, w.seed, w.zip, w.barriers, w.agent, w.carries_on
        )?;
        for (at, step) in self.steps.iter().enumerate() {
            write!(f, "  {at}: {:?} from {:?}", step.kind, step.side)?;
            match step.kind {
                StepKind::Touch => write!(f, ", file #{}", step.sources)?,
                StepKind::ChangeAttributes => write!(
                    f,
                    ", sources {:#010b}, {}",
                    step.sources,
                    super::attribute_steps::describe(step)
                )?,
                StepKind::UndoAttributes => write!(f, ", change #{}", step.sources)?,
                StepKind::Delete => write!(f, ", sources {:#010b}", step.sources)?,
                StepKind::ZipEdit => write!(f, ", {:?}, entries {:#010b}", step.zip_edit, step.sources)?,
                _ => {
                    write!(
                        f,
                        ", sources {:#010b} to folder #{}, {:?}, preview {:?}",
                        step.sources, step.to, step.policy, step.preview
                    )?;
                    if step.policy == ConflictResolution::Stop {
                        write!(f, " answered {:?} (all: {})", step.answer, step.apply_to_all)?;
                    }
                }
            }
            if step.interrupt.kind != InterruptKind::None {
                write!(f, ", interrupt {:?} at call {}", step.interrupt.kind, step.interrupt.k)?;
            }
            writeln!(f)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "program_tests.rs"]
mod tests;
