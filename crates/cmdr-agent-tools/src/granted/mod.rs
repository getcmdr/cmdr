//! An agent that calls under a grant: who it is, what it stands on ([`Lookup`]), what its grant opens
//! on this computer ([`scope`]), and which live operations are its own ([`ops`]). The pure rules are
//! `cmdr-grants`'; keeping grants and looking an agent up is the app's (`grants/`).

mod lookup;
mod ops;
mod platform;
mod scope;

pub use lookup::Lookup;
pub use ops::{AgentOps, is_live, journaled};
pub use platform::{Os, this_os};
pub use scope::{AgentScope, Ground, HostFacts, KnownFolders, OnGround, carve_outs, lent_folders, plain, read_ground};

use cmdr_grants::{AgentId, AgentKey, AgentLabel, AgentRef, ClientName};

/// The agent behind one socket call: its key (what the OS proved), the id derived from it, and the label a
/// surface shows. Built from the connection's identity (pinned at accept), plus the client name this call's
/// connection declared; ❌ never re-read from a pid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCall {
    /// What the OS proved.
    pub key: AgentKey,
    /// Derived from the key.
    pub id: AgentId,
    /// What a surface shows.
    pub label: AgentLabel,
}

impl AgentCall {
    /// An agent from what the OS proved. The id comes from the key and nothing else.
    pub fn new(key: AgentKey, label: AgentLabel) -> Self {
        let id = AgentId::of(&key);
        Self { key, id, label }
    }

    /// The same agent with the client name this connection declared (cleaned; display only). The key and the
    /// id never change with it.
    pub fn with_client_name(&self, declared: Option<&str>) -> Self {
        let mut call = self.clone();
        call.label.client_name = declared.and_then(ClientName::new);
        call
    }

    /// What attribution carries for this call.
    pub fn agent_ref(&self) -> AgentRef {
        self.label.agent_ref(&self.key)
    }
}
