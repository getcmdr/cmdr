//! Which store holds the grants, from facts about the running code. Pure: [`select`] reads nothing, so every
//! cell below runs on every OS.
//!
//! ❌ The backend is chosen by what the running code IS (its entitlements, the build), never by an error: a
//! fallback on a fault would let one downgrade a release build to the forgeable store (§ 7 of the plan).

/// Which OS the code runs on. A parameter so the macOS arm is testable on Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "each OS's platform arm builds only its own variant; the select cells build all three"
)]
pub(crate) enum Os {
    Mac,
    Windows,
    Linux,
}

/// Whether the running code holds Cmdr's keychain access group in its own `keychain-access-groups`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "only macOS's arm reads entitlements; the select cells build every variant"
)]
pub(crate) enum GroupFact {
    Held,
    NotHeld,
    /// The entitlements couldn't be read. Never reads as `Held`.
    Unreadable,
}

/// What [`select`] weighs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Facts {
    pub os: Os,
    pub group: GroupFact,
    /// `test_mode::E2E_HONORED`: a debug or `playwright-e2e` build.
    pub e2e_honored: bool,
    /// Linux only: a Secret Service answered a write-read-delete probe.
    pub secret_service: bool,
}

/// Why there's no store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoStoreReason {
    /// macOS, not entitled for the group, and not an E2E-honored build (a source build, or a local build signed
    /// without the profile).
    NotEntitled,
    /// Linux with no Secret Service (headless): the key would sit beside the file it guards.
    NoSecretService,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    /// The data protection keychain item (macOS release builds).
    Keychain,
    /// The MAC'd file under a key in the OS secret store.
    File,
    /// Grants off.
    None(NoStoreReason),
}

pub(crate) fn select(facts: &Facts) -> Backend {
    match facts.os {
        Os::Mac => match facts.group {
            GroupFact::Held => Backend::Keychain,
            GroupFact::NotHeld | GroupFact::Unreadable if facts.e2e_honored => Backend::File,
            GroupFact::NotHeld | GroupFact::Unreadable => Backend::None(NoStoreReason::NotEntitled),
        },
        Os::Windows => Backend::File,
        Os::Linux if facts.secret_service => Backend::File,
        Os::Linux => Backend::None(NoStoreReason::NoSecretService),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(os: Os, group: GroupFact, e2e_honored: bool, secret_service: bool) -> Facts {
        Facts {
            os,
            group,
            e2e_honored,
            secret_service,
        }
    }

    #[test]
    fn macos_with_the_group_uses_the_keychain_even_in_an_e2e_honored_build() {
        for e2e in [false, true] {
            assert_eq!(select(&facts(Os::Mac, GroupFact::Held, e2e, false)), Backend::Keychain);
        }
    }

    #[test]
    fn macos_without_the_group_uses_the_file_only_where_e2e_is_honored() {
        assert_eq!(select(&facts(Os::Mac, GroupFact::NotHeld, true, false)), Backend::File);
        assert_eq!(
            select(&facts(Os::Mac, GroupFact::NotHeld, false, false)),
            Backend::None(NoStoreReason::NotEntitled)
        );
    }

    #[test]
    fn unreadable_entitlements_never_select_the_keychain_by_fallback() {
        assert_eq!(
            select(&facts(Os::Mac, GroupFact::Unreadable, false, true)),
            Backend::None(NoStoreReason::NotEntitled)
        );
        assert_eq!(
            select(&facts(Os::Mac, GroupFact::Unreadable, true, true)),
            Backend::File
        );
    }

    #[test]
    fn windows_always_uses_the_file() {
        for group in [GroupFact::Held, GroupFact::NotHeld, GroupFact::Unreadable] {
            assert_eq!(select(&facts(Os::Windows, group, false, false)), Backend::File);
        }
    }

    #[test]
    fn linux_needs_a_secret_service_for_the_file() {
        assert_eq!(
            select(&facts(Os::Linux, GroupFact::NotHeld, false, true)),
            Backend::File
        );
        assert_eq!(
            select(&facts(Os::Linux, GroupFact::NotHeld, true, false)),
            Backend::None(NoStoreReason::NoSecretService)
        );
    }
}
