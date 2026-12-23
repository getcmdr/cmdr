//! The wire words a place's volume is described by: its transport kind and its session
//! state. One mapping each, so `cmdr://state`, `list_volumes`, a miss's `nearby`, and the
//! chat envelope can't drift apart.

/// A volume's transport kind, the coarse routing hint an agent reads first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeKind {
    /// A local disk or cloud-drive mount (a real filesystem path).
    Local,
    /// An SMB share (direct smb2 or an OS mount).
    Smb,
    /// An SFTP server.
    Sftp,
    /// A WebDAV server.
    Webdav,
    /// One place on an S3 account (a bucket, or the account root).
    S3,
    /// An MTP device storage (Android / camera over USB).
    Mtp,
    /// An Android device over ADB.
    Adb,
    /// A network filesystem the OS mounted and Cmdr has no dedicated backend for
    /// (NFS, AFP, FTP): browsable like a disk, but it can hang like any share.
    Network,
    /// A synthetic entry with no backing device (the `Servers` row).
    Virtual,
}

impl VolumeKind {
    /// The agent-facing word for this kind.
    pub fn token(self) -> &'static str {
        match self {
            VolumeKind::Local => "local",
            VolumeKind::Smb => "smb",
            VolumeKind::Sftp => "sftp",
            VolumeKind::Webdav => "webdav",
            VolumeKind::S3 => "s3",
            VolumeKind::Mtp => "mtp",
            VolumeKind::Adb => "adb",
            VolumeKind::Network => "network",
            VolumeKind::Virtual => "virtual",
        }
    }
}

/// The agent-facing token for a session state. One mapping, so `cmdr://state`,
/// the agent's `list_volumes`, and the chat envelope can't drift apart.
pub fn connection_state_token(state: cmdr_fs::volume::ConnectionState) -> &'static str {
    use cmdr_fs::volume::ConnectionState as S;
    match state {
        S::Direct => "direct",
        S::OsMount => "os_mount",
        S::Disconnected => "disconnected",
        S::NeedsSignIn => "needs_sign_in",
        S::NeedsHostKeyApproval => "needs_host_key_approval",
        S::Saved => "saved",
        S::SwitchedOff => "switched_off",
    }
}
