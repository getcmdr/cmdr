//! Which sentence a surface says about an agent: one case per row of the plan's § 2 table, chosen here so no
//! surface improvises. The dialog (G6b) and Settings (G7) render these; this module decides nothing else.

use cmdr_grants::{AgentKey, AgentLabel, IdentityLevel, KeyBy, SignerFact};

/// What a surface says about an agent, by what the OS proved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentView {
    /// A signed app started by the system's own launcher: the approved strong sentence.
    SignedApp { name: String, signer: Option<String> },
    /// A signed program started by another process (a signed CLI, or a signed app run from a terminal): Cmdr can't
    /// tell who's driving it. `parent` is the process that started it.
    SignedStartedByAnother {
        name: String,
        signer: Option<String>,
        parent: Option<String>,
    },
    /// A known runtime (`node`, `python3`, …): the approved weak sentence, "It runs through {runtime}".
    ThroughRuntime { runtime: String, parent: Option<String> },
    /// Any other executable: "Cmdr can't confirm who this is", with its folder and its signature fact, since any
    /// program could pose as it. `claims` is the client's own name for itself, shown only as a claim.
    CannotConfirm {
        name: String,
        folder: Option<String>,
        signer: SignerFact,
        claims: Option<String>,
    },
}

impl AgentView {
    /// The case as a word, for the connect log line.
    pub(crate) fn token(&self) -> &'static str {
        match self {
            AgentView::SignedApp { .. } => "signedApp",
            AgentView::SignedStartedByAnother { .. } => "signedStartedByAnother",
            AgentView::ThroughRuntime { .. } => "throughRuntime",
            AgentView::CannotConfirm { .. } => "cannotConfirm",
        }
    }
}

/// The case for `key` and `label`.
pub(crate) fn agent_view(key: &AgentKey, label: &AgentLabel) -> AgentView {
    let signer_name = match &label.signer {
        SignerFact::SignedBy { signer } => Some(signer.clone()),
        SignerFact::NotSigned | SignerFact::SignedOnlyOnThisMac => None,
    };
    match (&key.by, key.level) {
        // A signed runtime (Apple's `python3`, a Developer ID `node`) is shared by every script it runs: say so.
        (_, IdentityLevel::CommandLine | IdentityLevel::Unknown) if label.runtime.is_some() => {
            AgentView::ThroughRuntime {
                runtime: label.runtime.clone().unwrap_or_default(),
                parent: label.parent.clone(),
            }
        }
        (KeyBy::CodeIdentity { .. }, IdentityLevel::App) => AgentView::SignedApp {
            name: label.name.clone(),
            signer: signer_name,
        },
        (KeyBy::CodeIdentity { .. }, IdentityLevel::CommandLine) => AgentView::SignedStartedByAnother {
            name: label.name.clone(),
            signer: signer_name,
            parent: label.parent.clone(),
        },
        _ => AgentView::CannotConfirm {
            name: label.name.clone(),
            folder: label.folder.clone(),
            signer: label.signer.clone(),
            claims: label.client_name.as_ref().map(|name| name.as_str().to_owned()),
        },
    }
}

#[cfg(test)]
mod tests {
    use cmdr_grants::{ClientName, NameSource};

    use super::*;

    fn label(name: &str, source: NameSource, signer: SignerFact) -> AgentLabel {
        AgentLabel {
            name: name.into(),
            name_source: source,
            folder: Some("/Applications".into()),
            signer,
            runtime: None,
            parent: Some("Terminal".into()),
            client_name: ClientName::new("Claude"),
        }
    }

    fn code(level: IdentityLevel) -> AgentKey {
        AgentKey {
            level,
            by: KeyBy::CodeIdentity {
                identifier: "com.example.agent".into(),
                team: Some("ABCDE12345".into()),
            },
        }
    }

    fn exe(level: IdentityLevel) -> AgentKey {
        AgentKey {
            level,
            by: KeyBy::Executable {
                path: "/tmp/x/agent".into(),
                signer: None,
            },
        }
    }

    #[test]
    fn a_signed_app_started_by_the_launcher_reads_as_strong() {
        let signed = SignerFact::SignedBy {
            signer: "Example Inc".into(),
        };
        assert_eq!(
            agent_view(&code(IdentityLevel::App), &label("Example", NameSource::Sealed, signed)),
            AgentView::SignedApp {
                name: "Example".into(),
                signer: Some("Example Inc".into()),
            }
        );
    }

    #[test]
    fn a_signed_program_started_by_another_process_names_the_parent_and_no_runtime() {
        let signed = SignerFact::SignedBy {
            signer: "Example Inc".into(),
        };
        let view = agent_view(
            &code(IdentityLevel::CommandLine),
            &label("Example", NameSource::Sealed, signed),
        );
        assert_eq!(
            view,
            AgentView::SignedStartedByAnother {
                name: "Example".into(),
                signer: Some("Example Inc".into()),
                parent: Some("Terminal".into()),
            }
        );
    }

    #[test]
    fn a_known_runtime_reads_as_running_through_it() {
        let mut node = label("node", NameSource::FileName, SignerFact::NotSigned);
        node.runtime = Some("node".into());
        assert_eq!(
            agent_view(&exe(IdentityLevel::Unknown), &node),
            AgentView::ThroughRuntime {
                runtime: "node".into(),
                parent: Some("Terminal".into()),
            }
        );
    }

    #[test]
    fn a_signed_runtime_reads_as_a_runtime_too() {
        let mut python = label(
            "python3",
            NameSource::Sealed,
            SignerFact::SignedBy { signer: "Apple".into() },
        );
        python.runtime = Some("python3".into());
        assert!(matches!(
            agent_view(&code(IdentityLevel::CommandLine), &python),
            AgentView::ThroughRuntime { .. }
        ));
    }

    #[test]
    fn any_other_executable_is_unconfirmed_with_its_folder_and_signature_fact() {
        let other = label("Claude", NameSource::FileName, SignerFact::SignedOnlyOnThisMac);
        assert_eq!(
            agent_view(&exe(IdentityLevel::Unknown), &other),
            AgentView::CannotConfirm {
                name: "Claude".into(),
                folder: Some("/Applications".into()),
                signer: SignerFact::SignedOnlyOnThisMac,
                claims: Some("Claude".into()),
            }
        );
    }
}
