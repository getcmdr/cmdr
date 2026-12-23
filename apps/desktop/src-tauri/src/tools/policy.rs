//! Who may run what: [`admit`], the one decision, over who's calling ([`Caller`], [`ToolCtx`]) and
//! what a tool does ([`Access`]). And direct mode: what lets an outside MCP client use the tools that
//! go past a person.
//!
//! Direct mode is on only in a build that honors the environment (debug or `playwright-e2e`), during
//! an automated run or when `CMDR_MCP_DIRECT_MODE=1` asks. A release build is never in it, and the
//! agent never gets it. `DETAILS.md` § Direct mode.

#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

use std::sync::Arc;

use cmdr_grants::Standing;
use cmdr_operation_log::types::Initiator;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::actions::ToolError;
use super::ask::AskFacts;
use super::refusal_tokens::{self, RefusalToken};
use super::registry::{Access, Reach};
use crate::agent::types::TurnOrigin;
use crate::grants::{AgentCall, Lookup};
use crate::security_log::{ContentTool, SecurityEvent};
use crate::test_mode::{self, AutomatedRun};

/// Who's calling a tool. Decides what [`admit`] answers, what a dialog says about who started it, what
/// the operation log records, and whether a stray keystroke can touch what opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// Ask Cmdr, on a turn with this origin. It never gets direct mode.
    Agent { origin: TurnOrigin },
    /// The debug HTTP door's outside MCP client. `direct` is [`direct_mode`] as this request read it.
    External { direct: bool },
    /// An outside agent on the agent socket (`cmdr mcp`). Never in direct mode, whatever the environment says.
    /// `standing` is the one lookup this call made; the agent itself rides in [`ToolCtx::agent`].
    Socket { standing: Standing },
}

/// What [`admit`] answers: the same three answers as Claude Code's permission modes, plus two only a granted socket
/// caller's write can get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Run the tool's `ask` plan first, and act only on a person's yes.
    Ask,
    /// Judge this write (the door's places, the plan's reversibility), then ask `admit` again with the judgement.
    PlanFirst,
    /// Stage the call as a proposal a person approves, instead of running it.
    Queue(QueueWhy),
    Refuse(Refusal),
}

/// Why a write queues instead of running unattended: the first condition that failed, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueWhy {
    /// A place is outside the grant: staged as given, never checked before a person.
    OutsideGrant,
    /// A transfer would carry data out of a lent place to ground a same-user process reads.
    LeavesLentPlace,
    /// A source tree holds a never-grantable item (a move would split it).
    HoldsProtected,
    /// Undo can't reverse all of it.
    NotRollbackable,
    /// The engine can't say whether undo can reverse it.
    Unknown,
    /// The operation log is off, so nothing could be undone.
    HistoryOff,
    /// A journal fault switched every grant to queue-only.
    QueueOnly,
}

/// What the plan says undo can do for a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reversibility {
    FullyRollbackable,
    NotRollbackable,
    Unknown,
}

/// What the dispatch learned about a write over its path fields before asking `admit` again (the plan's
/// `docs/specs/agent-grants-plan.md` § 6). When `outside` is set no plan ran, so the plan's fields stay at their clean
/// values and `admit` never reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteJudgement {
    /// A write place is a never-grantable one: its kind.
    pub never: Option<&'static str>,
    /// A write place is outside the scope.
    pub outside: bool,
    /// The verb can stage a proposal (copy, move, extract, compress, rename, trash). Creates and tags can't.
    pub can_queue: bool,
    pub reversibility: Reversibility,
    /// A transfer's destination has another lent class than a source that isn't `NotLent`.
    pub leaves_lent_place: bool,
    /// A source tree holds a never-grantable item.
    pub holds_protected: bool,
    /// `operationLog.enabled`.
    pub history_on: bool,
    /// A journal fault switched grants to queue-only.
    pub queue_only: bool,
}

/// What `admit` knows about a call beyond who's calling. The `Agent` and `External` arms read only `access`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallFacts {
    pub access: Access,
    pub reach: Reach,
    /// Whether the pane (and a navigating tool's destination) is inside the scope; `None` when a fact is missing.
    pub pane_inside: Option<bool>,
    /// The write's judgement, once the dispatch made one.
    pub write: Option<WriteJudgement>,
}

impl CallFacts {
    /// For a caller that has only an access: Ask Cmdr, the HTTP door, and every call site that predates grants.
    pub const fn access_only(access: Access) -> Self {
        Self {
            access,
            reach: Reach::Nothing,
            pane_inside: None,
            write: None,
        }
    }
}

/// Why [`admit`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The tool needs a turn the user started, and Cmdr started this one.
    InBackground,
    /// Never the agent, for this one-line reason from the table.
    DevOnly(&'static str),
    /// An outside client needs direct mode for this.
    DirectModeOff,
    /// The agent has no grant: it can only ask for one.
    NeedsGrant,
    /// A person said "Don't allow" to this agent.
    AgentNotAllowed,
    /// Only an outside agent on the agent socket can do this.
    SocketOnly,
    /// The tool can't keep to a grant's scope yet.
    UnscopedTool,
    /// The pane's folder (or where the tool would go) is outside the grant.
    PaneOutsideGrant,
    /// Cmdr can't tell where the pane is, so it can't say it's inside the grant.
    PaneUnknown,
    /// The grant doesn't include file contents.
    ContentsNotGranted,
    /// A place is one Cmdr never hands to AI tools: its kind.
    Protected(&'static str),
    /// The verdict is to ask a person, but the tool names no `ask` plan, so there's nothing to ask with.
    NeedsPerson,
}

/// The refusal for an `Ask` the tool can't act on: no `ask` plan means the handler would run unasked, so it never
/// does. Fails closed, whoever the caller is.
pub(super) fn ask_without_plan(verdict: Verdict, has_plan: bool) -> Option<Refusal> {
    (verdict == Verdict::Ask && !has_plan).then_some(Refusal::NeedsPerson)
}

/// Who may run what. **The agent can start anything. A person finishes anything sensitive.** Pure, and
/// the only thing deciding: dispatch reads the answer and owns the asking. The agent's arms never read
/// direct mode, since it never gets it. Why each cell is what it is: `DETAILS.md` § The rule.
///
/// Total over (caller, access, reach, facts): every arm is named, so a new class or caller is a compile error here.
pub fn admit(caller: Caller, facts: &CallFacts) -> Verdict {
    let access = facts.access;
    match (caller, access) {
        // Rule 0 of the grant table: the handshake, for every socket standing. No tool declares it until G6a.
        (Caller::Socket { standing }, Access::GrantRequest) => admit_socket(standing, facts),
        (Caller::Agent { .. } | Caller::External { .. }, Access::GrantRequest) => Verdict::Refuse(Refusal::SocketOnly),
        // A socket caller gets the off-direct-mode outside-client rule until G4a3 supplies the facts and the route
        // flips (`docs/specs/agent-grants-plan.md` § 4); `admit_socket` is the full table, cell-tested ahead of that.
        (Caller::Socket { .. }, access) => admit(Caller::External { direct: false }, &CallFacts::access_only(access)),
        (Caller::Agent { .. }, Access::DevOnly(reason)) => Verdict::Refuse(Refusal::DevOnly(reason)),
        (Caller::Agent { origin }, Access::Sensitive) if origin.user_started() => Verdict::Ask,
        (Caller::Agent { origin }, Access::Session | Access::AppState | Access::Initiate | Access::LightWrite)
            if origin.user_started() =>
        {
            Verdict::Allow
        }
        (Caller::Agent { .. }, Access::Read | Access::ReadContents | Access::Propose | Access::Memory) => {
            Verdict::Allow
        }
        (
            Caller::Agent { .. },
            Access::Session | Access::AppState | Access::Initiate | Access::LightWrite | Access::Sensitive,
        ) => Verdict::Refuse(Refusal::InBackground),
        (Caller::External { direct: true }, _) => Verdict::Allow,
        (Caller::External { direct: false }, Access::Sensitive) => Verdict::Ask,
        (Caller::External { direct: false }, Access::ReadContents | Access::Memory | Access::DevOnly(_)) => {
            Verdict::Refuse(Refusal::DirectModeOff)
        }
        (
            Caller::External { direct: false },
            Access::Read | Access::Propose | Access::Session | Access::AppState | Access::Initiate | Access::LightWrite,
        ) => Verdict::Allow,
    }
}

/// A socket caller's whole table (`docs/specs/agent-grants-plan.md` § 4), in order. Nothing without a grant gets past
/// rules 1 and 2; every arm below names its access, so there's no default that admits.
fn admit_socket(standing: Standing, facts: &CallFacts) -> Verdict {
    let access = facts.access;
    // Rule 0: the handshake names no place and reveals nothing but the agent's own standing.
    if access == Access::GrantRequest {
        return Verdict::Allow;
    }
    let contents = match standing {
        Standing::NotAllowed => return Verdict::Refuse(Refusal::AgentNotAllowed),
        Standing::Ungranted => return Verdict::Refuse(Refusal::NeedsGrant),
        Standing::Granted { contents } => contents,
    };
    // Rule 3.
    if matches!(access, Access::DevOnly(_) | Access::Memory) {
        return Verdict::Refuse(Refusal::DirectModeOff);
    }
    // Rule 4.
    if matches!(facts.reach, Reach::Unscoped(_)) {
        return Verdict::Refuse(Refusal::UnscopedTool);
    }
    // Rule 5.
    if facts.reach == Reach::Pane {
        match facts.pane_inside {
            Some(true) => {}
            Some(false) => return Verdict::Refuse(Refusal::PaneOutsideGrant),
            None => return Verdict::Refuse(Refusal::PaneUnknown),
        }
    }
    match access {
        // Rule 6.
        Access::ReadContents if contents => Verdict::Allow,
        Access::ReadContents => Verdict::Refuse(Refusal::ContentsNotGranted),
        // Rules 7 to 9: writes.
        Access::LightWrite | Access::Sensitive => match (facts.reach, facts.write) {
            (Reach::Pane, _) if access == Access::LightWrite => Verdict::Allow,
            (Reach::Inputs, None) => Verdict::PlanFirst,
            (Reach::Inputs, Some(judgement)) => judge_write(&judgement),
            // A person finishes anything sensitive; a light write that names no place has no rule that lets it run.
            (Reach::Nothing | Reach::Pane | Reach::Filters | Reach::Unscoped(_), _) => Verdict::Ask,
        },
        // Rule 10: the door and the reach rules keep these inside the scope.
        Access::Read | Access::AppState | Access::Initiate | Access::Propose | Access::Session => Verdict::Allow,
        Access::GrantRequest | Access::DevOnly(_) | Access::Memory => Verdict::Refuse(Refusal::DirectModeOff),
    }
}

/// Rule 8, with the judgement in hand.
fn judge_write(judgement: &WriteJudgement) -> Verdict {
    if let Some(kind) = judgement.never {
        return Verdict::Refuse(Refusal::Protected(kind));
    }
    let queue_or_ask = |why| {
        if judgement.can_queue {
            Verdict::Queue(why)
        } else {
            Verdict::Ask
        }
    };
    if judgement.outside {
        return queue_or_ask(QueueWhy::OutsideGrant);
    }
    let failed = if judgement.leaves_lent_place {
        Some(QueueWhy::LeavesLentPlace)
    } else if judgement.holds_protected {
        Some(QueueWhy::HoldsProtected)
    } else {
        match judgement.reversibility {
            Reversibility::NotRollbackable => Some(QueueWhy::NotRollbackable),
            Reversibility::Unknown => Some(QueueWhy::Unknown),
            Reversibility::FullyRollbackable if !judgement.history_on => Some(QueueWhy::HistoryOff),
            Reversibility::FullyRollbackable if judgement.queue_only => Some(QueueWhy::QueueOnly),
            Reversibility::FullyRollbackable => None,
        }
    };
    failed.map_or(Verdict::Allow, queue_or_ask)
}

impl Refusal {
    /// The token a caller branches on.
    pub(crate) fn token(self) -> RefusalToken {
        match self {
            Refusal::InBackground => refusal_tokens::REFUSED_IN_BACKGROUND,
            Refusal::DevOnly(_) => refusal_tokens::DEV_ONLY,
            Refusal::DirectModeOff => refusal_tokens::DIRECT_MODE_OFF,
            Refusal::NeedsGrant => refusal_tokens::NEEDS_GRANT,
            Refusal::AgentNotAllowed => refusal_tokens::AGENT_NOT_ALLOWED,
            Refusal::SocketOnly => refusal_tokens::SOCKET_ONLY,
            Refusal::UnscopedTool => refusal_tokens::UNSCOPED_TOOL,
            Refusal::PaneOutsideGrant => refusal_tokens::PANE_OUTSIDE_GRANT,
            Refusal::PaneUnknown => refusal_tokens::PANE_UNKNOWN,
            Refusal::ContentsNotGranted => refusal_tokens::CONTENTS_NOT_GRANTED,
            Refusal::Protected(_) => refusal_tokens::PROTECTED,
            Refusal::NeedsPerson => refusal_tokens::NEEDS_PERSON,
        }
    }

    /// The sentence the caller reads, naming what's possible instead.
    pub fn message(self, name: &str) -> String {
        match self {
            Refusal::InBackground => {
                "This tool runs only when the user asks for something, and Cmdr started this turn \
                                      on its own. Say what you'd do; the user can ask for it."
                    .to_string()
            }
            Refusal::DevOnly(reason) => format!(
                "Ask Cmdr can't run {name}: {reason}. Say what you'd like the user to do; they answer it in Cmdr."
            ),
            Refusal::DirectModeOff => format!(
                "Outside clients can't run {name}. Tell the person what you'd like done, and they'll do it in Cmdr."
            ),
            Refusal::NeedsGrant => format!(
                "You don't have access to files in Cmdr yet, so {name} can't run. Ask for access with request_access, and the person answers in Cmdr."
            ),
            Refusal::AgentNotAllowed => format!(
                "The person chose not to allow this agent, so {name} can't run. Tell them what you'd like done; they can change this in Cmdr's settings."
            ),
            Refusal::SocketOnly => format!("{name} is only for outside agents connecting through `cmdr mcp`."),
            Refusal::UnscopedTool => format!(
                "{name} can't keep to the folders you've been given yet, so it doesn't run for outside agents. Tell the person what you'd like done."
            ),
            Refusal::PaneOutsideGrant => {
                format!("The pane {name} would use is outside the folders you've been given, so it didn't run.")
            }
            Refusal::PaneUnknown => {
                format!("Cmdr can't tell which folder the pane {name} would use is in right now, so it didn't run.")
            }
            Refusal::ContentsNotGranted => format!(
                "You can see names, sizes, and dates, but the person didn't allow reading file contents, so {name} can't run."
            ),
            Refusal::NeedsPerson => format!(
                "{name} needs a person to say yes first, and Cmdr has no way to ask them for this one. Tell them what you'd like done." // allowed-pluralize-noun: `{name}` is a tool name, not a count
            ),
            Refusal::Protected(_) => format!(
                "{name} would touch something Cmdr never hands to AI tools, such as credentials or browser data."
            ),
        }
    }

    /// The refusal as a tool answer. `data` is the contract; the message is the human half.
    pub fn into_error(self, name: &str) -> ToolError {
        let error = ToolError::refused(self.token(), self.message(name));
        match self {
            Refusal::Protected(kind) => error.fact("kind", kind),
            _ => error,
        }
    }
}

/// Records that an outside client read file contents through Cmdr, by tool and never by path. The agent
/// has the cloud AI disclosure and the operation of its own rail; an outside client has only this.
pub(super) fn note_content_read(caller: Caller, name: &str, access: Access) {
    if !matches!(
        (caller, access),
        (Caller::External { .. } | Caller::Socket { .. }, Access::ReadContents)
    ) {
        return;
    }
    if let Some(tool) = content_tool(name) {
        crate::security_log::record(SecurityEvent::McpContentRead { tool });
    }
}

/// The log's word for a tool that reads contents.
fn content_tool(name: &str) -> Option<ContentTool> {
    match name {
        "inspect_file" => Some(ContentTool::InspectFile),
        "image_facts" => Some(ContentTool::ImageFacts),
        "search_photos" => Some(ContentTool::SearchPhotos),
        "multi_rename" => Some(ContentTool::MultiRename),
        "about_item" => Some(ContentTool::AboutItem),
        "find_copies" => Some(ContentTool::FindCopies),
        _ => None,
    }
}

impl Caller {
    /// Who the operation log credits with what this caller starts, whoever confirms it.
    pub fn initiator(self) -> Initiator {
        match self {
            Caller::Agent { .. } => Initiator::Agent,
            Caller::External { .. } | Caller::Socket { .. } => Initiator::AiClient,
        }
    }

    /// Whether what this caller opens must arm before a keystroke can touch it, since someone may be
    /// typing elsewhere as it appears. Direct mode is the one way out: it means a test run or a
    /// developer's environment said this client may go past a person.
    pub fn guarded(self) -> bool {
        !matches!(self, Caller::External { direct: true })
    }
}

/// What a tool call knows about who asked and how to stop. A handler that needs it takes the
/// `ctx_params` shape in the table.
#[derive(Debug, Clone)]
pub struct ToolCtx {
    pub caller: Caller,
    /// The turn's Stop for the agent, the client going away for an outside client.
    pub cancel: CancellationToken,
    /// The chat thread that asked. An outside client has none.
    pub conversation_id: Option<i64>,
    /// What a person just agreed to, when the table's `ask` plan put a question to them. A handler
    /// that acts on a fact it can't re-check in one step (`open_under_cursor`'s path) reads it here.
    pub asked: Option<AskFacts>,
    /// Which outside agent this call came from, for a socket caller the kernel could name. `None` for Ask Cmdr, the
    /// debug HTTP door, and a socket peer with no key. Paired with [`Caller::Socket`] by [`ToolCtx::for_socket`],
    /// the one place that builds both.
    ///
    /// ⚠️ Before G4a3 routes a `Granted` socket caller through `admit_socket`, `caller` and `agent` must stop being independently
    /// settable (private fields, or a `Standing` only a `Lookup` can build): today a literal can pair a `Granted`
    /// standing with no agent, which is harmless only while `admit` ignores `Standing` for everything but `GrantRequest`.
    pub agent: Option<Arc<AgentCall>>,
}

impl ToolCtx {
    /// An outside client's call, under direct mode as it stands right now.
    pub fn external(cancel: CancellationToken) -> Self {
        Self {
            caller: Caller::External { direct: direct_mode() },
            cancel,
            conversation_id: None,
            asked: None,
            agent: None,
        }
    }

    /// An outside agent on the agent socket (`cmdr mcp`), from the ONE lookup this call made, so the caller's
    /// standing and the agent can't be paired wrongly. Never direct mode, whatever the environment says.
    pub(crate) fn for_socket(lookup: Lookup, cancel: CancellationToken) -> Self {
        debug_assert!(
            lookup.agent.is_some() || matches!(lookup.standing, Standing::Ungranted),
            "a standing other than Ungranted needs the agent it belongs to"
        );
        Self {
            caller: Caller::Socket {
                standing: lookup.standing,
            },
            cancel,
            conversation_id: None,
            asked: None,
            agent: lookup.agent,
        }
    }

    /// `payload`, an object, plus what the frontend needs to know about who's asking: `initiator`
    /// rides through to the operation log, and `guard` decides whether what opens must arm first.
    pub fn stamp(&self, mut payload: Value) -> Value {
        payload["initiator"] = serde_json::to_value(self.caller.initiator()).unwrap_or(Value::Null);
        payload["guard"] = self.caller.guarded().into();
        payload
    }
}

/// The variable that asks for direct mode outside an automated run, so an agent can drive a
/// `pnpm dev` app fully. `1` is the only value that asks.
const DIRECT_MODE_ENV: &str = "CMDR_MCP_DIRECT_MODE";

/// A test's say on direct mode, so it can show what direct mode changes without touching the
/// process environment other tests read.
#[cfg(test)]
static DIRECT_MODE_FOR_TEST: AtomicBool = AtomicBool::new(false);

/// Whether an outside client is in direct mode right now. Read per request, from the environment
/// only: no setting, no file, and no Keychain item can turn it on.
pub fn direct_mode() -> bool {
    #[cfg(test)]
    if DIRECT_MODE_FOR_TEST.load(Ordering::Relaxed) {
        return true;
    }
    direct_mode_from(
        test_mode::E2E_HONORED,
        test_mode::automated_run(),
        env_asks_for_direct_mode(std::env::var(DIRECT_MODE_ENV).ok().as_deref()),
    )
}

/// Turns direct mode on or off for this process's tests.
#[cfg(test)]
pub(crate) fn set_direct_mode_for_test(on: bool) {
    DIRECT_MODE_FOR_TEST.store(on, Ordering::Relaxed);
}

fn env_asks_for_direct_mode(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Pure core of [`direct_mode`]. `e2e_honored` is [`test_mode::E2E_HONORED`], passed in so tests
/// can cover the release arm, where it's always off. Any run counts, `capture` included: it's an
/// E2E run that also takes screenshots.
fn direct_mode_from(e2e_honored: bool, run: AutomatedRun, env_asks: bool) -> bool {
    e2e_honored && (run != AutomatedRun::None || env_asks)
}

#[cfg(test)]
#[path = "policy_socket_tests.rs"]
mod socket_tests;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const RUNS: [AutomatedRun; 3] = [AutomatedRun::None, AutomatedRun::E2e, AutomatedRun::Capture];
    const AGENT: Caller = Caller::Agent {
        origin: TurnOrigin::Text,
    };
    const OFF_DIRECT: Caller = Caller::External { direct: false };
    const DIRECT: Caller = Caller::External { direct: true };

    #[test]
    fn the_log_credits_whoever_started_it() {
        for origin in [
            TurnOrigin::Text,
            TurnOrigin::Wake,
            TurnOrigin::Outcomes,
            TurnOrigin::Resume,
        ] {
            assert_eq!(Caller::Agent { origin }.initiator(), Initiator::Agent);
        }
        assert_eq!(OFF_DIRECT.initiator(), Initiator::AiClient);
        assert_eq!(DIRECT.initiator(), Initiator::AiClient);
    }

    #[test]
    fn only_direct_mode_opens_without_the_guard() {
        for origin in [
            TurnOrigin::Text,
            TurnOrigin::Wake,
            TurnOrigin::Outcomes,
            TurnOrigin::Resume,
        ] {
            assert!(Caller::Agent { origin }.guarded(), "{origin:?}");
        }
        assert!(OFF_DIRECT.guarded());
        assert!(!DIRECT.guarded());
    }

    #[test]
    fn a_stamped_payload_says_who_asked_in_the_frontends_words() {
        let ctx = |caller| ToolCtx {
            caller,
            cancel: CancellationToken::new(),
            conversation_id: None,
            asked: None,
            agent: None,
        };
        assert_eq!(
            ctx(AGENT).stamp(json!({ "pane": "left" })),
            json!({ "pane": "left", "initiator": "agent", "guard": true })
        );
        assert_eq!(
            ctx(OFF_DIRECT).stamp(json!({})),
            json!({ "initiator": "aiClient", "guard": true })
        );
        assert_eq!(
            ctx(DIRECT).stamp(json!({})),
            json!({ "initiator": "aiClient", "guard": false })
        );
    }

    #[test]
    fn a_release_build_is_never_direct_whatever_the_environment_says() {
        // Both variables are readable in every build, so honoring either there would make an
        // environment variable a way past a person.
        for run in RUNS {
            for env_asks in [false, true] {
                assert!(!direct_mode_from(false, run, env_asks), "{run:?} {env_asks}");
            }
        }
    }

    #[test]
    fn an_e2e_or_capture_run_is_direct_in_a_build_that_honors_it() {
        assert!(direct_mode_from(true, AutomatedRun::E2e, false));
        assert!(direct_mode_from(true, AutomatedRun::Capture, false));
        assert!(!direct_mode_from(true, AutomatedRun::None, false));
    }

    #[test]
    fn the_env_var_turns_it_on_in_a_build_that_honors_it() {
        for run in RUNS {
            assert!(direct_mode_from(true, run, true), "{run:?}");
        }
    }

    #[test]
    fn only_exactly_one_asks_for_it() {
        assert!(env_asks_for_direct_mode(Some("1")));
        for value in [None, Some(""), Some("0"), Some("true"), Some("yes"), Some(" 1")] {
            assert!(!env_asks_for_direct_mode(value), "{value:?}");
        }
    }

    /// Every class, by hand, so a new one can't reach the matrix unseen (`every_class` is exhaustive).
    const EVERY_CLASS: [Access; 11] = [
        Access::Read,
        Access::ReadContents,
        Access::Propose,
        Access::Memory,
        Access::Session,
        Access::AppState,
        Access::Initiate,
        Access::LightWrite,
        Access::Sensitive,
        Access::DevOnly("a reason"),
        Access::GrantRequest,
    ];

    /// Fails to compile when a class joins [`Access`], which sends you to [`EVERY_CLASS`].
    fn _every_class(access: Access) {
        match access {
            Access::Read
            | Access::ReadContents
            | Access::Propose
            | Access::Memory
            | Access::Session
            | Access::AppState
            | Access::Initiate
            | Access::LightWrite
            | Access::Sensitive
            | Access::DevOnly(_)
            | Access::GrantRequest => {}
        }
    }

    const ALL_ORIGINS: [TurnOrigin; 4] = [
        TurnOrigin::Text,
        TurnOrigin::Resume,
        TurnOrigin::Wake,
        TurnOrigin::Outcomes,
    ];

    /// The whole matrix, cell by cell, from the rule rather than from the code: every class × every
    /// caller.
    #[test]
    fn admit_answers_the_whole_matrix() {
        // `GrantRequest` is a socket-only access: `socket_tests` pins every caller's answer to it.
        for access in EVERY_CLASS.into_iter().filter(|a| *a != Access::GrantRequest) {
            for origin in ALL_ORIGINS {
                let want = match access {
                    Access::DevOnly(reason) => Verdict::Refuse(Refusal::DevOnly(reason)),
                    Access::Read | Access::ReadContents | Access::Propose | Access::Memory => Verdict::Allow,
                    Access::Sensitive if origin.user_started() => Verdict::Ask,
                    _ if origin.user_started() => Verdict::Allow,
                    _ => Verdict::Refuse(Refusal::InBackground),
                };
                assert_eq!(
                    admit(Caller::Agent { origin }, &CallFacts::access_only(access)),
                    want,
                    "{access:?} on {origin:?}"
                );
            }

            assert_eq!(
                admit(DIRECT, &CallFacts::access_only(access)),
                Verdict::Allow,
                "direct: {access:?}"
            );

            let want = match access {
                Access::Sensitive => Verdict::Ask,
                Access::ReadContents | Access::Memory | Access::DevOnly(_) => Verdict::Refuse(Refusal::DirectModeOff),
                _ => Verdict::Allow,
            };
            assert_eq!(
                admit(OFF_DIRECT, &CallFacts::access_only(access)),
                want,
                "off direct: {access:?}"
            );
        }
    }

    /// Until `Standing` has a say (G4a), every socket cell is the off-direct-mode outside client's, for every
    /// standing: the grants work changes no behavior by itself.
    #[test]
    fn socket_cells_equal_the_off_direct_cells() {
        for standing in [
            Standing::Ungranted,
            Standing::NotAllowed,
            Standing::Granted { contents: false },
            Standing::Granted { contents: true },
        ] {
            let socket = Caller::Socket { standing };
            for access in EVERY_CLASS.into_iter().filter(|a| *a != Access::GrantRequest) {
                assert_eq!(
                    admit(socket, &CallFacts::access_only(access)),
                    admit(OFF_DIRECT, &CallFacts::access_only(access)),
                    "{standing:?} {access:?}"
                );
            }
            assert_eq!(socket.initiator(), Initiator::AiClient);
            assert!(socket.guarded(), "dialogs a socket caller opens arm");
        }
    }

    #[test]
    fn a_socket_context_pairs_the_standing_with_the_agent_from_one_lookup() {
        let lookup = crate::grants::lookup(None);
        let ctx = ToolCtx::for_socket(lookup, CancellationToken::new());
        assert_eq!(
            ctx.caller,
            Caller::Socket {
                standing: Standing::Ungranted
            }
        );
        assert!(ctx.agent.is_none());
    }

    #[test]
    fn only_a_user_started_turn_counts_for_the_agent_and_resume_is_one() {
        assert!(TurnOrigin::Text.user_started());
        assert!(TurnOrigin::Resume.user_started());
        assert!(!TurnOrigin::Wake.user_started());
        assert!(!TurnOrigin::Outcomes.user_started());
    }

    #[test]
    fn a_direct_mode_refusal_carries_its_typed_reason_and_no_setting_to_flip() {
        for access in [Access::DevOnly("a reason"), Access::ReadContents, Access::Memory] {
            let Verdict::Refuse(refusal) = admit(OFF_DIRECT, &CallFacts::access_only(access)) else {
                panic!("{access:?} refuses off direct mode");
            };
            let error = refusal.into_error("resolve_conflict");
            assert_eq!(error.data, Some(json!({ "refusal": "directModeOff" })));
            assert_eq!(
                error.message,
                "Outside clients can't run resolve_conflict. Tell the person what you'd like done, and they'll do \
                 it in Cmdr."
            );
        }
    }

    #[test]
    fn the_agents_refusals_carry_a_token_and_say_what_it_can_do_instead() {
        let error = Refusal::InBackground.into_error("copy");
        assert_eq!(error.data, Some(json!({ "refusal": "refusedInBackground" })));

        let error = Refusal::DevOnly("the question is already in front of the person").into_error("resolve_conflict");
        assert_eq!(error.data, Some(json!({ "refusal": "devOnly" })));
        assert_eq!(
            error.message,
            "Ask Cmdr can't run resolve_conflict: the question is already in front of the person. Say what you'd like \
             the user to do; they answer it in Cmdr."
        );
    }

    #[test]
    fn every_contents_tool_has_a_word_in_the_log() {
        for tool in crate::tools::ToolId::KNOWN {
            let name = tool.as_wire_name();
            if crate::tools::tool_access(name) == Some(Access::ReadContents) {
                assert!(content_tool(name).is_some(), "{name}");
            }
        }
    }

    #[test]
    fn only_an_outside_clients_content_read_is_logged_and_only_by_tool() {
        let capture = crate::security_log::testing::capture_events();
        note_content_read(AGENT, "inspect_file", Access::ReadContents);
        note_content_read(DIRECT, "list_dir", Access::Read);
        note_content_read(DIRECT, "inspect_file", Access::ReadContents);
        assert_eq!(
            capture.events(),
            vec![SecurityEvent::McpContentRead {
                tool: ContentTool::InspectFile
            }]
        );
    }

    /// The annotations are the rule in MCP's words, so a client that trusts them skips no prompt it
    /// shouldn't.
    #[test]
    fn annotations_follow_the_class() {
        for access in EVERY_CLASS {
            let hints = access.hints();
            match access {
                Access::Read | Access::ReadContents => {
                    assert_eq!(hints.read_only_hint, Some(true), "{access:?}");
                }
                Access::Initiate | Access::Sensitive | Access::DevOnly(_) => {
                    assert_eq!(hints.destructive_hint, Some(true), "{access:?}");
                }
                _ => assert_eq!(hints.destructive_hint, Some(false), "{access:?}"),
            }
        }
    }
}
