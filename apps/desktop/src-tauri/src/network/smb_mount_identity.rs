//! A mount's identity: which SMB volume it is and where it sits inside its share, read off the
//! mount itself (`statfs`, `/proc/mounts`, or Windows' drive table), bounded by [`MOUNT_READ_LIMIT`].

use cmdr_fs::volume::VolumeId;

/// What a mount is, as the OS records it: which volume it belongs to, and where
/// it sits inside that volume's share.
///
/// The two travel together because they come from the same `statfs` row and are
/// answers to the same question. Deriving them apart is how a mount ends up
/// keyed as one share and addressed as another.
#[derive(Debug)]
pub(crate) struct MountIdentity {
    /// From `smb_volume_id(server, port, share)`: the SHARE's identity, so a mount
    /// anchored inside a share is the same volume as the share itself.
    pub(crate) volume_id: VolumeId,
    /// Where the mount sits inside the share (`SmbVolume`'s `share_root`), empty
    /// for the ordinary mount at the share root.
    pub(crate) share_root: String,
}

mod platform;
pub(crate) use platform::identity_from_statfs;

/// How long reading the mount behind a volume may take before an upgrade stops
/// waiting on it: "Connect directly" answers `MountNotResponding`, and the auto
/// paths leave the share on the kernel mount.
///
/// Above the 2 s read tier (`commands/CLAUDE.md`), because a 2 s bound on a
/// sub-millisecond mount-table read has tripped on a CPU-saturated machine before
/// the blocking task was even scheduled (`commands/volumes.rs::resolve_location_inner`).
/// Still short enough that a hung mount answers while someone watches the toast.
pub(crate) const MOUNT_READ_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What reading a mount's identity came back with.
#[derive(Debug)]
pub(crate) enum IdentityRead {
    /// The mount answered, with its identity or with `None` (see [`identity_from_statfs`]).
    Answered(Option<MountIdentity>),
    /// The mount didn't answer within the limit.
    NotResponding,
}

/// Reads a mount's identity with `read`, giving up after `limit`.
///
/// `read` is [`identity_from_statfs`] outside tests: a `statfs` that waits 30-120 s on
/// a mount whose server went quiet, on an async path that would otherwise hold a
/// tokio worker for all of it.
pub(crate) async fn read_identity_within(
    mount_path: &str,
    limit: std::time::Duration,
    read: impl FnOnce(&str) -> Option<MountIdentity> + Send + 'static,
) -> IdentityRead {
    let path = mount_path.to_string();
    cmdr_fs::deadline::blocking_with_timeout(limit, IdentityRead::NotResponding, move || {
        IdentityRead::Answered(read(&path))
    })
    .await
}

/// The volume id of the SMB mount at `mount_path`, read off the mount under
/// [`MOUNT_READ_LIMIT`], or `None` when it isn't an SMB mount or didn't answer.
///
/// The same id `register_smb_volume` keys the volume by, so a saved share place
/// (`smb_saved_shares`) and the live mount can't disagree about which volume is
/// which.
pub(crate) async fn mounted_volume_id(mount_path: &str) -> Option<VolumeId> {
    match read_identity_within(mount_path, MOUNT_READ_LIMIT, identity_from_statfs).await {
        IdentityRead::Answered(identity) => identity.map(|identity| identity.volume_id),
        IdentityRead::NotResponding => None,
    }
}
