//! The one rule that turns what a code signature proves into an [`IdentityLevel`], shared by the
//! two arms that can read a signature (macOS and Windows). Linux has no code signatures, so its
//! arm never reaches here: every Linux peer is at most `CommandLine`.

use crate::mcp::socket::peer::IdentityLevel;

/// The facts the level is decided from, so the rule is one pure function both arms share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SigningFacts {
    /// The signature is valid and chains to an authority the OS trusts (Apple's, or a trusted
    /// Authenticode root).
    pub(crate) trusted_signature: bool,
    /// A named publisher: a Team ID on macOS, a signer name on Windows.
    pub(crate) named_publisher: bool,
    /// macOS: hardened runtime, and none of `get-task-allow`, `allow-dyld-environment-variables`,
    /// `disable-library-validation`. Windows: not a shell or an interpreter.
    pub(crate) resists_injection: bool,
    /// macOS: started by launchd (LaunchServices), not from a shell. Windows: always `true`.
    pub(crate) launched_as_an_app: bool,
}

pub(crate) fn level_from(facts: SigningFacts) -> IdentityLevel {
    if !facts.trusted_signature {
        return IdentityLevel::Unknown;
    }
    if facts.named_publisher && facts.resists_injection && facts.launched_as_an_app {
        IdentityLevel::App
    } else {
        IdentityLevel::CommandLine
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: SigningFacts = SigningFacts {
        trusted_signature: true,
        named_publisher: true,
        resists_injection: true,
        launched_as_an_app: true,
    };

    #[test]
    fn only_a_hardened_named_app_launched_as_one_is_an_app() {
        assert_eq!(level_from(APP), IdentityLevel::App);
        let from_a_shell = SigningFacts {
            launched_as_an_app: false,
            ..APP
        };
        assert_eq!(level_from(from_a_shell), IdentityLevel::CommandLine);
        let node_like = SigningFacts {
            resists_injection: false,
            ..APP
        };
        assert_eq!(level_from(node_like), IdentityLevel::CommandLine);
        let platform_binary = SigningFacts {
            named_publisher: false,
            ..APP
        };
        assert_eq!(level_from(platform_binary), IdentityLevel::CommandLine);
    }

    #[test]
    fn no_trusted_signature_is_unknown_whatever_else_holds() {
        let ad_hoc = SigningFacts {
            trusted_signature: false,
            ..APP
        };
        assert_eq!(level_from(ad_hoc), IdentityLevel::Unknown);
    }
}
