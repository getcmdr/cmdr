//! What `get_sync_status` answers with, per path (`mod.rs`).
//!
//! On every OS, though only macOS and Windows have badges to ask about: the command and its
//! entry in `bindings.ts` are the same everywhere, and Linux answers an empty map.

use serde::{Deserialize, Serialize};

/// Sync status for a file in a cloud-synced folder (Dropbox, iCloud, etc.).
// DEFAULT-OK: the zero value is `Unknown`, which is the ABSENCE of a claim rather than
// one — the variant exists to carry exactly that.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
pub enum SyncStatus {
    Synced,
    /// Stub file, content in cloud only.
    OnlineOnly,
    /// Content here, and the user asked the provider to always keep it on this
    /// device (Windows' "Always keep on this device", a pinned placeholder).
    AlwaysKept,
    Uploading,
    Downloading,
    /// Not a cloud file or status cannot be determined.
    #[default]
    Unknown,
}
