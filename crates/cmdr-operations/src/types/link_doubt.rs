//! Why Cmdr can't tell a link from a folder on a network share.

use serde::{Deserialize, Serialize};

/// Why nobody can say which folders on a mounted share are links to other folders.
///
/// A Samba share lists a link as the folder it points to, and the OS's mount passes that on, so
/// only the server knows (`crates/cmdr-operations/DETAILS.md` § "Links a share hides").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub enum LinkDoubt {
    /// The person switched the direct connection off for this share.
    SwitchedOffForShare,
    /// The person switched direct connections off for every share.
    SwitchedOffForAll,
    /// The server answered, and it's too old to say which folders are links.
    ServerTooOld,
    /// The server lists two folders as the same one, so one is a link to the other, and it doesn't
    /// say which.
    SameFolder,
    /// The server turned the sign-in down, or nothing is saved to sign in with.
    SignInNeeded,
    /// The direct connection couldn't be made, or it dropped before the server answered.
    NotReachable,
}

impl LinkDoubt {
    /// Whether the person's own switch is why: then Cmdr refuses, ❌ never asks to go on.
    #[must_use]
    pub fn is_switched_off(self) -> bool {
        matches!(self, Self::SwitchedOffForShare | Self::SwitchedOffForAll)
    }

    /// Whether the server itself answered, so no connection gets more out of it.
    #[must_use]
    pub fn is_the_servers_word(self) -> bool {
        matches!(self, Self::ServerTooOld | Self::SameFolder)
    }
}
