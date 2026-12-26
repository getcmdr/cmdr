//! What a save of a server takes, and why adding an SMB one didn't go through. The app saves and probes
//! (`saved_servers/saves.rs`, `crates/cmdr-network/src/manual_servers.rs`).

use serde::Serialize;

/// What an edit of one saved place sets, each as its NEW value. Nothing else is
/// here on purpose: the address, the account, and every switch (key file, SSH
/// agent, "Reconnect automatically") stay as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaceEdit {
    /// The name the servers list shows; `None` keeps the stored one. For S3 and
    /// NFS it is the account's or server's name, as their targets carry it.
    pub display_name: Option<String>,
    /// SFTP and WebDAV's root; `None` keeps the stored one.
    pub remote_root: Option<String>,
    /// Where a pane opens; `None` opens at the root.
    pub start_folder: Option<String>,
    /// NFS's identity; `None` keeps the stored one.
    pub uid: Option<u32>,
    /// As `uid`.
    pub gid: Option<u32>,
}

/// Why adding a manual server didn't go through.
///
/// ❗ Two answers, because only one of them can be added anyway: a server that
/// didn't answer may be asleep or off-network right now, while an address that
/// doesn't parse is a typo, and saving it on purpose helps nobody.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type, thiserror::Error)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum AddServerError {
    /// The address isn't one this reads (`ParseError`), with why, for the log.
    #[error("{message}")]
    InvalidAddress {
        /// What the parser said, in English.
        message: String,
    },
    /// Nothing answered on the address's SMB port within the probe's budget.
    #[error("{message}")]
    Unreachable {
        /// What the probe said, in English.
        message: String,
        /// Something besides the server worth checking, when the way the probe
        /// failed points at one.
        hint: Option<UnreachableHint>,
    },
}

/// What else to check when the reachability probe didn't get through. Word-free:
/// the Add sheet words it under the "couldn't reach" sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UnreachableHint {
    /// This Mac refused the route to a LAN address (`EHOSTUNREACH` /
    /// `ENETUNREACH`), which is also how a stuck macOS Local Network permission
    /// shows (ERR-XGS9X). Only a hint: with no mount to compare against, a server
    /// that's off can answer the same.
    LocalNetworkPermission,
}
