//! One lookup per socket call: the agent's standing, the agent itself, and the scope its grant opens,
//! so the handler builds the caller and the context from the same answer (`ToolCtx::for_socket`).
//!
//! **A [`Lookup`] can't pair them wrongly.** Its fields are private and its constructors are the only
//! way to one, so a `Granted` standing always comes with its agent and its scope, and `contents` is
//! the scope's own.
//!
//! The app looks agents up (its `grants::lookup`). Nothing keeps a grant yet, so the one granted lookup,
//! `Lookup::granted_for_test`, exists in test builds alone.

use std::sync::Arc;

use cmdr_grants::Standing;

use super::AgentCall;
use super::scope::AgentScope;

/// What one call stands on.
#[derive(Debug, Clone)]
pub struct Lookup {
    standing: Standing,
    /// `None` when the kernel couldn't name the agent at all: no key, no request, no grant.
    agent: Option<Arc<AgentCall>>,
    /// `Some` exactly when `standing` is `Granted`.
    scope: Option<AgentScope>,
}

impl Lookup {
    /// An agent with no live grant, or a caller the kernel couldn't name.
    pub fn ungranted(agent: Option<Arc<AgentCall>>) -> Self {
        Self {
            standing: Standing::Ungranted,
            agent,
            scope: None,
        }
    }

    /// An agent standing on a grant, as the book will answer one. ❌ Never compiled outside tests: it
    /// builds a lookup, not a grant, and writes no book.
    #[cfg(all(any(test, feature = "testing"), unix))] // `grant_rig.rs`, the one caller, places real folders and links
    pub fn granted_for_test(agent: Arc<AgentCall>, scope: AgentScope) -> Self {
        Self {
            standing: Standing::Granted {
                contents: scope.resolved().contents(),
            },
            agent: Some(agent),
            scope: Some(scope),
        }
    }

    /// The parts, for the one context built from them.
    pub fn into_parts(self) -> (Standing, Option<Arc<AgentCall>>, Option<AgentScope>) {
        (self.standing, self.agent, self.scope)
    }

    /// What the call stands on.
    pub fn standing(&self) -> Standing {
        self.standing
    }
}
