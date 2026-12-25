//! Agent grants, the app's side (getcmdr/cmdr#1994, `docs/specs/agent-grants-plan.md`). The pure vocabulary
//! and rules live in `cmdr-grants`; this module is what binds them to the running app.
//!
//! Today that's who is calling and what their standing is ([`lookup()`]), what a grant's places are on this
//! computer ([`scope`]), and where grants are kept ([`store`]). The grant book and the request flow arrive with
//! later milestones.

pub(crate) mod agent_ops;
mod lookup;
pub(crate) mod platform;
pub(crate) mod scope;
pub(crate) mod store;
mod view;

pub(crate) use lookup::{Lookup, lookup};
pub(crate) use view::agent_view;

use cmdr_grants::{AgentId, AgentKey, AgentLabel, AgentRef, ClientName};

/// The agent behind one socket call: its key (what the OS proved), the id derived from it, and the label a
/// surface shows. Built from the connection's identity (pinned at accept), plus the client name this call's
/// connection declared; ❌ never re-read from a pid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCall {
    pub key: AgentKey,
    pub id: AgentId,
    pub label: AgentLabel,
}

impl AgentCall {
    /// An agent from what the OS proved. The id comes from the key and nothing else.
    pub(crate) fn new(key: AgentKey, label: AgentLabel) -> Self {
        let id = AgentId::of(&key);
        Self { key, id, label }
    }

    /// The same agent with the client name this connection declared (cleaned; display only). The key and the
    /// id never change with it.
    pub(crate) fn with_client_name(&self, declared: Option<&str>) -> Self {
        let mut call = self.clone();
        call.label.client_name = declared.and_then(ClientName::new);
        call
    }

    /// What attribution carries for this call.
    pub(crate) fn agent_ref(&self) -> AgentRef {
        self.label.agent_ref(&self.key)
    }
}
