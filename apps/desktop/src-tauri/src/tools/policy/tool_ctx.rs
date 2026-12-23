//! One tool call's context: who's calling, and what they may see. A module of its own so its fields stay
//! private: nothing outside can set a caller without what goes with it, a granted agent without its
//! scope included.

use std::sync::Arc;

use cmdr_agent_tools::WalkedPlaces;
#[cfg(test)]
use cmdr_grants::Standing;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{Caller, direct_mode};
use crate::agent::types::TurnOrigin;
use crate::grants::scope::AgentScope;
use crate::grants::{AgentCall, Lookup};
use crate::tools::ask::AskFacts;

/// What a tool call knows about who asked and how to stop. A handler that needs it takes the
/// `ctx_params` shape in the table.
///
/// **Who's calling is sealed.** `caller`, `agent`, and `scope` are private, and each constructor builds one kind of
/// caller whole: a socket caller comes only from a [`Lookup`], which can't pair a `Granted` standing with no agent or
/// no scope. So a call `admit` lets run as granted always has the scope the door keeps it to.
#[derive(Debug, Clone)]
pub struct ToolCtx {
    caller: Caller,
    /// The turn's Stop for the agent, the client going away for an outside client.
    pub cancel: CancellationToken,
    /// The chat thread that asked. An outside client has none.
    pub conversation_id: Option<i64>,
    /// What a person just agreed to, when the table's `ask` plan put a question to them. A handler
    /// that acts on a fact it can't re-check in one step (`open_under_cursor`'s path) reads it here.
    pub asked: Option<AskFacts>,
    /// Which outside agent this call came from, for a socket caller the kernel could name. `None` for Ask Cmdr, the
    /// debug HTTP door, and a socket peer with no key.
    agent: Option<Arc<AgentCall>>,
    /// What the agent's grant opens, for a granted socket caller and nobody else.
    scope: Option<AgentScope>,
    /// The places the path door resolved for this call, under a scope.
    walked: WalkedPlaces,
}

impl ToolCtx {
    fn of(caller: Caller, cancel: CancellationToken) -> Self {
        Self {
            caller,
            cancel,
            conversation_id: None,
            asked: None,
            agent: None,
            scope: None,
            walked: WalkedPlaces::default(),
        }
    }

    /// Ask Cmdr's call, on a turn with this origin, in this thread.
    pub(crate) fn for_agent(origin: TurnOrigin, cancel: CancellationToken, conversation_id: Option<i64>) -> Self {
        Self {
            conversation_id,
            ..Self::of(Caller::Agent { origin }, cancel)
        }
    }

    /// An outside client's call, under direct mode as it stands right now.
    pub fn external(cancel: CancellationToken) -> Self {
        Self::of(Caller::External { direct: direct_mode() }, cancel)
    }

    /// An outside agent on the agent socket (`cmdr mcp`), from the ONE lookup this call made. Never direct mode,
    /// whatever the environment says.
    pub(crate) fn for_socket(lookup: Lookup, cancel: CancellationToken) -> Self {
        let (standing, agent, scope) = lookup.into_parts();
        Self {
            agent,
            scope,
            ..Self::of(Caller::Socket { standing }, cancel)
        }
    }

    /// Who's calling.
    pub fn caller(&self) -> Caller {
        self.caller
    }

    /// The outside agent behind the call, when the kernel could name one.
    pub(crate) fn agent(&self) -> Option<&Arc<AgentCall>> {
        self.agent.as_ref()
    }

    /// The scope the caller's grant opens. `None` for every caller without one.
    pub(crate) fn scope(&self) -> Option<&AgentScope> {
        self.scope.as_ref()
    }

    /// The places the path door resolved for this call.
    pub(crate) fn walked(&self) -> &WalkedPlaces {
        &self.walked
    }

    /// The same call, with the places the door resolved for it.
    pub(in crate::tools) fn having_walked(&self, walked: WalkedPlaces) -> Self {
        Self { walked, ..self.clone() }
    }

    /// Whether an answer may say what a link leads to. ❌ Not to a caller with a scope: it can put a link to
    /// anywhere in a folder of its own, and what the row says about it is what's there outside.
    pub(crate) fn reads_through_links(&self) -> bool {
        self.scope.is_none()
    }

    /// The same call, with what a person agreed to.
    pub(in crate::tools) fn having_asked(self, asked: Option<AskFacts>) -> Self {
        Self { asked, ..self }
    }

    /// A call by any caller that needs no grant. A granted one comes from [`Self::for_socket`], in a test too.
    #[cfg(test)]
    pub(crate) fn for_test(caller: Caller, cancel: CancellationToken) -> Self {
        assert!(
            !matches!(
                caller,
                Caller::Socket {
                    standing: Standing::Granted { .. }
                }
            ),
            "a granted caller comes from its lookup"
        );
        Self::of(caller, cancel)
    }

    /// `payload`, an object, plus what the frontend needs to know about who's asking: `initiator`
    /// rides through to the operation log, and `guard` decides whether what opens must arm first.
    pub fn stamp(&self, mut payload: Value) -> Value {
        payload["initiator"] = serde_json::to_value(self.caller.initiator()).unwrap_or(Value::Null);
        payload["guard"] = self.caller.guarded().into();
        payload
    }
}
