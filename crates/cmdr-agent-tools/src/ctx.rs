//! What one call knows besides its params: who asked and how to stop ([`CallCtx`]),
//! and what it answers ([`ToolAnswer`]).
//!
//! These are the host-neutral twins of the app's `ToolCtx` and `ToolError`, which
//! this crate can't name: the app maps one onto the other in `crates/cmdr-tools/src/hosted/`, and a
//! core-only binary builds them its own way.

use cmdr_fs::volume::VolumeId;
use std::sync::Arc;

use cmdr_grants::AgentRef;
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::{CarriedProtected, ConflictResolution, ExpectedSources, LeftBehind, PlannedWrite, Reversibility};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::host::{GrantedGround, PlaceIdentity, WriteTargetRefusal};
use crate::place::Location;

/// JSON-RPC 2.0's "invalid params": the caller asked for something this call can't do.
pub(crate) const INVALID_PARAMS: i32 = -32602;
/// JSON-RPC 2.0's "internal error": the call was fine, and something on this side wasn't.
pub(crate) const INTERNAL_ERROR: i32 = -32603;

/// Who asked for this call, and how to stop it.
#[derive(Debug, Clone)]
pub struct CallCtx {
    /// Who the operation log credits with what this call starts. Every write passes it;
    /// ❌ never a default of `User`.
    pub initiator: Initiator,
    /// The turn's Stop, or the outside client going away.
    pub cancel: CancellationToken,
    /// The turn was one a person started. An outside client counts as person-started.
    pub started: bool,
    /// Whether a person was asked, and what they agreed to. A write a person agreed to runs
    /// from [`Consent::Agreed`], ❌ never from a re-derived intent.
    pub consent: Consent,
    /// Which outside agent made this call, when one did (the agent socket). `None` for Ask Cmdr and the debug HTTP
    /// door. A tool that records what it does credits this agent.
    pub agent: Option<AgentRef>,
    /// What a person allowed the agent behind this call to see and touch, for a caller working
    /// under a grant. `None` for every other caller, which no scope limits. The host's path door
    /// has already kept the call's own places inside it; a tool that names places it wasn't given
    /// filters them through this.
    pub scope: Option<Arc<dyn GrantedGround>>,
    /// The places the host's door walked for this call, so nothing resolves them a second time.
    pub walked: WalkedPlaces,
}

/// Places the host's path door resolved for one call: physical, on the volume's own spelling, each
/// judged against the caller's scope and the Full Disk Access question on the way. A handler reads
/// one as it stands: a second walk would cost again, and could come out somewhere nobody judged.
/// Empty for a caller with no grant, whose handlers walk for themselves.
#[derive(Debug, Clone, Default)]
pub struct WalkedPlaces(Arc<[String]>);

impl WalkedPlaces {
    /// These places, as the app text the door handed on.
    pub fn new(places: Vec<String>) -> Self {
        Self(places.into())
    }

    /// Whether `path` is one of them, or a folder above one (an archive holding the asked place):
    /// the walk went through it.
    pub(crate) fn hold(&self, path: &str) -> bool {
        self.0
            .iter()
            .any(|walked| cmdr_fs::volume::app_paths::path_is_under(walked, path))
    }
}

impl CallCtx {
    /// What a person agreed to, if they were asked and said yes.
    pub fn agreed(&self) -> Option<&WriteIntent> {
        match &self.consent {
            Consent::Agreed(intent) => Some(intent.as_ref()),
            Consent::AgreedRollback { .. } | Consent::NobodyToAsk | Consent::NotAsked => None,
        }
    }
}

/// Where a call stands on a person's yes. Three states, so "nobody was asked" never blurs with
/// "somebody should have been": a write that needs a yes runs only on the first two.
#[derive(Debug, Clone)]
pub enum Consent {
    /// A person was asked and said yes to this intent.
    Agreed(Box<WriteIntent>),
    /// A person was asked about taking operation `operation_id` back and said yes. It's not a
    /// write's intent (a rollback plans nothing of its own: the journal's gate and the engine's
    /// rechecks decide), so the yes is just the id they saw.
    AgreedRollback {
        /// The operation the question named.
        operation_id: OperationId,
        /// The protected ground the question named, where a restore would land: the yes covers
        /// exactly these, and a restore into any other is refused `needsPerson`.
        cautions: Vec<Caution>,
    },
    /// Direct mode: the host runs with nobody at the keyboard, by design (a write that needs a
    /// person's yes refuses `needsPerson` instead).
    NobodyToAsk,
    /// A person would have been asked, but the ask plan found nothing to ask about (an end it
    /// couldn't place). A start that finds something to do now must not run: it refuses.
    NotAsked,
}

/// What a write is planned from: its placed sources, destination, policy, and reversibility.
/// The ask gate compares two of these (before and after a person's yes) and the start runs
/// from the one the person agreed to.
///
/// A host reads one and can't build one (`#[non_exhaustive]`): the tools plan it from a call's
/// params. Every verdict in it comes from the engine's `plan_reversibility`, ❌ never a table here.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteIntent {
    /// What the write does.
    pub kind: PlannedWrite,
    /// The volume every source is on. For a write with no source (a create), the destination's.
    pub volume_id: VolumeId,
    /// The items it acts on, placed (none for a create).
    pub sources: Vec<Location>,
    /// The folder it lands in (a create's parent), or the archive file a compress writes. `None`
    /// for a write that lands nowhere (a tag, a trash, a rename).
    pub destination: Option<Location>,
    /// What a name already taken at the destination gets. Never `Stop`: nothing an agent starts
    /// parks on a person. A create or a tag has no clash to answer, so it carries `Skip`.
    pub policy: ConflictResolution,
    /// Whether the engine says up front that undo can reverse all of it.
    pub reversibility: Reversibility,
    /// Where the destination physically was when the plan was made (its real path, device, and
    /// inode). The ask's second read and the start read it again and refuse a mismatch, so a link
    /// swapped in during the five-minute ask can't redirect the write. `None` for a write with no
    /// destination folder.
    pub destination_identity: Option<PlaceIdentity>,
    /// Nothing is at the destination yet, so a copy or a move makes that folder first. `false` where nobody
    /// could tell, and for any other write: the question then says nothing of it.
    pub destination_is_new: bool,
    /// What each source was when the plan was made. The start holds the engine to it, so a source
    /// changed after the person said yes is left out at admission, ❌ never copied as if it were
    /// the one they saw. `None` for a write that binds no sources (a create, a tag).
    pub expected_sources: Option<ExpectedSources>,
    /// What a person has to say yes to knowingly: protected ground under a source that moves, or
    /// under a place a folder lands. Empty for a plain write. With any, a start nobody was asked
    /// about (direct mode) refuses `needsPerson`.
    pub cautions: Vec<Caution>,
    /// The protected entries a move that RENAMES would carry along whole, as the engine's walk
    /// found them at plan time (`Operations::protected_a_move_carries`: the first protected where
    /// it sits, the first that would land in protected ground); each one's caution is among
    /// [`Self::cautions`], so the question says so. A person's yes to that question is the only
    /// thing that lets the engine carry them (`StartAnswers::agreed`, exactly these entries);
    /// without one the engine walks again after admission and refuses. Empty
    /// for anything else.
    pub carried: Vec<CarriedProtected>,
    /// What a move that COPIES (between two volumes or disks, or inside a bucket) would leave where
    /// it is, as a bounded look found it (`Operations::a_move_leaves_behind`). `None` for a move
    /// that renames and for every other write. ❗ For the question and the answer to say, ❌ never
    /// something a yes lets through: such an entry stays whoever agrees.
    pub leaves_behind: Option<LeftBehind>,
    /// Whether a source folder meeting a same-named folder at the destination merges into it: a
    /// copy, and an agent's move only between two volumes that aren't both local disks
    /// (`Operations::move_merges_folders`). Elsewhere an agent's move leaves such a folder where
    /// it is, and the question says so.
    pub folders_merge: bool,
    /// What each source is renamed to, in `sources` order: one plain name in the source's own
    /// folder (a rename only; empty for every other write). The question shows them beside the
    /// old names, and the start renames to exactly these.
    pub new_names: Vec<String>,
}

/// Something about a write a person must agree to knowingly, because it can't be undone by name
/// alone: the protection of what it touches rides on where that sits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "why", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Caution {
    /// A source that moves, goes to the trash, or is renamed holds protected ground (a browser
    /// profile, saved logins, mail) under it, whose protection comes from where it sits.
    HoldsProtected {
        /// Every kind of ground there (private data, a place a program starts from), never
        /// `CmdrData`, which refuses instead.
        kinds: Vec<WriteTargetRefusal>,
        /// The item it's about, as app text: the source the person named. The question names it,
        /// so a person sees WHICH item.
        path: String,
        /// The first protected entry a rename found under it, when the engine's walk found it
        /// (`None` for ground the rules' anchors name under the source itself).
        inside: Option<String>,
        /// How many more entries the walk found under it.
        more: u32,
    },
    /// A folder lands where it would merge into protected ground, or one a program starts from.
    LandsInProtected {
        /// Every kind of ground there, never `CmdrData`: nothing lands in Cmdr's data, whoever
        /// agrees, so it's no question.
        kinds: Vec<WriteTargetRefusal>,
        /// Where, as app text: the existing place a folder merges into.
        path: String,
        /// The first entry a rename would land there, when the engine's walk found it.
        inside: Option<String>,
        /// How many more entries the walk found landing there.
        more: u32,
    },
}

/// A refusal, in the JSON-RPC error's shape: `code`, the human-readable `message`, and
/// the typed `data` an agent acts on. ❌ An agent never parses the message.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolFailure {
    /// The JSON-RPC error code.
    pub code: i32,
    /// The sentence a person or a model reads.
    pub message: String,
    /// Structured detail, the contract for anything an agent has to act on.
    pub data: Option<Value>,
}

impl ToolFailure {
    /// The caller asked for something this call can't do.
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: INVALID_PARAMS,
            message: message.into(),
            data: None,
        }
    }

    /// Something on the host's side went wrong (a read that couldn't open, a task that died).
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: message.into(),
            data: None,
        }
    }

    /// This host didn't supply what the tool reads, named by `seam` in `data` beside
    /// `refusal: "unavailable"` (a host without a journal, say). Typed, so a caller branches on
    /// it, ❌ never on the words.
    pub fn unavailable(seam: &str) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: format!("This Cmdr can't answer that here: it has no {seam} to read."),
            data: Some(serde_json::json!({ "refusal": "unavailable", "seam": seam })),
        }
    }
}

/// A call's answer: a JSON value (a text answer is a `Value::String`), or a refusal.
pub type ToolAnswer = Result<Value, ToolFailure>;
