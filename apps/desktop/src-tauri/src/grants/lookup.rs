//! One lookup per socket call: the agent's standing, the agent itself, and the scope its grant opens
//! ([`Lookup`]), so the handler builds the caller and the context from the same answer
//! (`ToolCtx::for_socket`).
//!
//! Nothing keeps a grant yet, so every agent is [`Standing::Ungranted`](cmdr_grants::Standing::Ungranted) and
//! the socket keeps today's rule; the grant book (G6a) replaces the body of [`lookup`] and nothing else.

use std::sync::Arc;

use cmdr_agent_tools::granted::{AgentCall, Lookup};

/// The standing of `agent` right now.
pub(crate) fn lookup(agent: Option<Arc<AgentCall>>) -> Lookup {
    Lookup::ungranted(agent)
}

#[cfg(test)]
mod tests {
    use cmdr_grants::{AgentKey, IdentityLevel, KeyBy, NameSource, SignerFact, Standing};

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
        assert!(found.into_parts().1.is_some());
        assert_eq!(lookup(None).standing(), Standing::Ungranted);
    }
}
