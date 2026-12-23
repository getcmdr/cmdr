//! An original a replacement moved off its name and couldn't put back, and why:
//! a leaf both the error family and the cancel summary carry.

use serde::{Deserialize, Serialize};

/// One original the operation left under another name: its own was taken by
/// the replacement, or the share dropped before it could go back. Shared by failure and cancellation payloads so
/// every terminal path can tell the user where their bytes are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredOriginal {
    /// The name the entry had before the replacement took it.
    pub path: String,
    /// Where the original's bytes are now. Typed, so nothing has to parse a path
    /// back out of prose.
    pub kept_at: String,
    /// Why it isn't at its name, which decides what the person reads and does
    /// next. Set where the original was kept, the one place that knows.
    pub reason: KeptAsideReason,
}

impl RecoveredOriginal {
    pub(crate) fn new(path: &std::path::Path, kept_at: &std::path::Path, reason: KeptAsideReason) -> Self {
        Self {
            path: crate::wire_paths::engine_text(path),
            kept_at: crate::wire_paths::engine_text(kept_at),
            reason,
        }
    }

    /// [`Self::new`] for a volume engine's app paths, each spelled as every text exit
    /// spells one (its wire text).
    pub(crate) fn at(
        path: &cmdr_fs::app_path::AppPath,
        kept_at: &cmdr_fs::app_path::AppPath,
        reason: KeptAsideReason,
    ) -> Self {
        Self {
            path: path.wire().into_owned(),
            kept_at: kept_at.wire().into_owned(),
            reason,
        }
    }
}

/// Why a [`RecoveredOriginal`] isn't at its own name.
///
/// ❗ The FE picks its copy from this, ❌ never from the cause's words or the
/// shape of `kept_at`: the cases need opposite advice (rename it back
/// yourself vs. Cmdr puts it back by itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum KeptAsideReason {
    /// Something holds its name and it couldn't go back: a folder replacing it
    /// kept the name (or the put-back was refused), so it's beside it under a
    /// ` (recovered)` name. It stays there until the person renames it back.
    FolderTookName,
    /// The destination stopped answering mid-replace (an Overwrite's swap or a
    /// zip edit's publish), so the original waits at its `.cmdr-temp-*` aside,
    /// recorded in the in-flight ledger. The ledger's sweep puts it back at its
    /// still-empty name on the share's next arrival, a listing of its folder,
    /// or the next launch (`in_flight_listeners.rs`).
    ReplaceInterrupted,
    /// Something else still held the original (another app has it open) after the tries to
    /// put it back (`put_back.rs`). It waits at its `.cmdr-temp-*` aside with its record, and
    /// the same sweep puts it back.
    InUse,
}
