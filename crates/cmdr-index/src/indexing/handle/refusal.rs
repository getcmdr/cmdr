//! Why a per-drive "Turn on indexing" didn't start the drive's index.

/// Why a drive couldn't be indexed, whatever its transport. Typed (and
/// serialized as a snake_case tag) so callers and the per-drive UX classify by
/// variant on BOTH sides of the IPC boundary, never by message substring.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum DriveIndexRefusal {
    /// Nothing is registered under this id right now: the drive is unplugged or
    /// unmounted, a share is offline, or a phone hasn't been dialed (its USB
    /// debugging prompt may still be waiting for a tap). Connecting it is the fix.
    #[error("the drive isn't connected")]
    NotConnected,
    /// No drive index can serve this volume: its backend has no index
    /// transport (SFTP, WebDAV, S3), or it's a mount the SMB gate can't upgrade
    /// because it isn't an SMB share.
    #[error("no drive index can serve this volume")]
    NotIndexable,
    /// A cloud drive (iCloud Drive, Dropbox, a `~/Library/CloudStorage` provider)
    /// gets no index of its own: its folder sits on the boot disk, so `root`'s
    /// index already holds it. Refused whether or not the drive is registered.
    #[error("a cloud drive is indexed with the startup disk")]
    CloudDrive,
    /// The share is OS-mounted but the upgrade to a direct smb2 session failed
    /// (network unreachable, server refused). Indexing stays disabled.
    #[error("upgrade to a direct smb2 connection failed")]
    UpgradeFailed,
    /// The upgrade needs credentials Cmdr doesn't have cached. The user must
    /// sign in (the FE reconnect/credentials flow) before indexing can start.
    #[error("a direct smb2 connection needs credentials")]
    CredentialsNeeded,
    /// Indexing a share takes Cmdr's own direct connection, and a person switched
    /// that off, for this share or for all of them. Nothing was dialed.
    #[error("direct connections are switched off for the share")]
    DirectConnectionOff,
    /// The share is registered but its smb2 session is `Disconnected`.
    /// Reconnect first.
    #[error("the smb2 session is disconnected")]
    Disconnected,
    /// The master drive-indexing switch is off, so no drive may index. Nothing is
    /// wrong with the drive; the user turned indexing off in settings.
    #[error("drive indexing is off in settings")]
    IndexingDisabled,
}
