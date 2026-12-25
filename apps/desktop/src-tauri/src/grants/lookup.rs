//! One lookup per socket call: the agent's standing, the agent itself, and the scope its grant opens,
//! so the handler builds the caller and the context from the same answer (`ToolCtx::for_socket`).
//!
//! **A [`Lookup`] can't pair them wrongly.** Its fields are private and its constructors are the only
//! way to one, so a `Granted` standing always comes with its agent and its scope, and `contents` is
//! the scope's own.
//!
//! Nothing keeps a grant yet, so every agent is [`Standing::Ungranted`] and the socket keeps today's
//! rule; the grant book (G6a) replaces the body of [`lookup`] and nothing else. Until then the one
//! granted lookup, `Lookup::granted_for_test`, exists in test builds alone.

use std::sync::Arc;

use cmdr_grants::Standing;

use super::AgentCall;
use super::scope::AgentScope;

/// What one call stands on.
#[derive(Debug, Clone)]
pub(crate) struct Lookup {
    standing: Standing,
    /// `None` when the kernel couldn't name the agent at all: no key, no request, no grant.
    agent: Option<Arc<AgentCall>>,
    /// `Some` exactly when `standing` is `Granted`.
    scope: Option<AgentScope>,
}

impl Lookup {
    /// An agent with no live grant, or a caller the kernel couldn't name.
    fn ungranted(agent: Option<Arc<AgentCall>>) -> Self {
        Self {
            standing: Standing::Ungranted,
            agent,
            scope: None,
        }
    }

    /// An agent standing on a grant, as the book will answer one. ❌ Never compiled outside tests: it
    /// builds a lookup, not a grant, and writes no book.
    #[cfg(all(test, unix))] // `grant_rig.rs`, the one caller, places real folders and links
    pub(crate) fn granted_for_test(agent: Arc<AgentCall>, scope: AgentScope) -> Self {
        Self {
            standing: Standing::Granted {
                contents: scope.resolved().contents(),
            },
            agent: Some(agent),
            scope: Some(scope),
        }
    }

    /// The parts, for the one context built from them.
    pub(crate) fn into_parts(self) -> (Standing, Option<Arc<AgentCall>>, Option<AgentScope>) {
        (self.standing, self.agent, self.scope)
    }

    #[cfg(test)]
    pub(crate) fn standing(&self) -> Standing {
        self.standing
    }
}

/// The standing of `agent` right now.
pub(crate) fn lookup(agent: Option<Arc<AgentCall>>) -> Lookup {
    Lookup::ungranted(agent)
}

#[cfg(test)]
mod tests {
    use cmdr_grants::{AgentKey, IdentityLevel, KeyBy, NameSource, SignerFact};

    use super::*;

    #[test]
    fn every_agent_is_ungranted_until_the_book_exists() {
        let key = AgentKey {
            level: IdentityLevel::CommandLine,
            by: KeyBy::Executable {
                path: "/bin/x".into(),
                signer: None,
            },
        };
        let label = cmdr_grants::AgentLabel {
            name: "x".into(),
            name_source: NameSource::FileName,
            folder: Some("/bin".into()),
            signer: SignerFact::NotSigned,
            runtime: None,
            parent: None,
            client_name: None,
        };
        let found = lookup(Some(Arc::new(AgentCall::new(key, label))));
        assert_eq!(found.standing(), Standing::Ungranted);
        assert!(found.agent.is_some());
        assert_eq!(lookup(None).standing(), Standing::Ungranted);
    }
}
