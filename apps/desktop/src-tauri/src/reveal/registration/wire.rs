//! What the Settings rows' commands (`../commands.rs`) answer with: the reveal handler's state, and
//! the Finder extension's, which is refused for the same reasons.
//!
//! Types and nothing else: test builds on the other OSes compile this file too, for the
//! `bindings.ts` export (`ipc_stand_ins_test.rs`), so it can't name anything only macOS has.

use serde::{Deserialize, Serialize};

// Only a doc comment names it, and the comment is in `bindings.ts` word for word.
#[cfg(doc)]
use crate::prod_instance::platform::macos::own_bundle_id;

/// What the Settings row shows, read through to the OS every time it asks.
///
/// Not a stored setting: the user can hand the key to another app from outside Cmdr,
/// so a cached flag would lie. `DETAILS.md` § "Not a stored setting".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RevealHandlerState {
    /// Cmdr holds the key: reveals from other apps land here.
    Registered,
    /// Nobody holds it. Reveals go to Finder, which is the true default.
    NotRegistered,
    /// Another file manager holds it. Turning Cmdr on takes it over, one click,
    /// but nothing does so silently.
    HeldByOtherApp {
        bundle_id: String,
        /// `None` when the holder isn't installed any more (a stale key), so the UI
        /// can fall back to the raw id.
        display_name: Option<String>,
    },
}

/// Everything the Settings row needs: where the key stands, and whether this copy of Cmdr
/// may change it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RevealHandlerStatus {
    pub state: RevealHandlerState,
    /// Why the switch won't take a yes, or `None` when the user may operate it.
    pub blocked_by: Option<RevealHandlerBlocker>,
    /// Whether Homebrew installed this copy, so the warning can name `brew uninstall`. Asked
    /// only while Cmdr holds the key, when there's a warning to word: `false` otherwise, and
    /// whenever it isn't certain (`super::homebrew`).
    pub installed_by_homebrew: bool,
}

/// Why Cmdr won't take the `NSFileViewer` key right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RevealHandlerBlocker {
    /// A debug build, a dev / worktree / E2E instance: see [`own_bundle_id`]. These builds
    /// come and go, and one that took the key and then got deleted would leave a dangling
    /// `NSFileViewer` that breaks reveal machine-wide. Outranks every other blocker, and
    /// unlike them it holds in both directions: the key can never name such a build.
    NotProductionBuild,
    /// This copy of Cmdr isn't in `/Applications` or `~/Applications`, so it's one of the
    /// copies that gets moved or deleted. Registering it would leave a dangling key.
    NotInApplications,
}

/// What the row shows, and whether this copy may switch it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FinderExtensionStatus {
    pub enabled: bool,
    /// Why the switch won't take a yes, or `None` when the user may operate it. Same reasons
    /// as the reveal handler, and the same rule: it never blocks switching OFF.
    pub blocked_by: Option<RevealHandlerBlocker>,
}
