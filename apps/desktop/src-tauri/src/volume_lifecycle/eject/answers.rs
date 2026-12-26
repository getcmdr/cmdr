//! What the eject pipeline can do to a volume, and what a server's Disconnect did. What an eject
//! answers is `cmdr_fs::volume::eject`, which the agents' tools read too.
//!
//! The pure [`decide_eject_action`] is unit-tested without touching `VolumeManager` or the filesystem.

use cmdr_fs::volume::eject::EjectError;
use serde::{Deserialize, Serialize};

/// Action the eject pipeline takes for a given volume.
#[derive(Debug, PartialEq, Eq)]
pub enum EjectAction {
    /// A disk's volume: `diskutil eject <mount_path>`, which powers down USB devices and detaches
    /// DMGs, or `diskutil unmount` for one volume of a disk that keeps others (`disk_reach`).
    DiskutilEject,
    /// Run `diskutil unmount <mount_path>`. SMB: FSEvents handles smb2 teardown.
    DiskutilUnmount,
    /// Hand the eject to the device provider that owns the volume.
    DeviceDisconnect { provider: &'static str, volume_id: String },
    /// Drop a remote server's session (SFTP, WebDAV) and unregister the volume.
    /// There is no mount to unmount: the session IS the volume.
    RemoteDisconnect { volume_id: String },
}

/// Reasons `decide_eject_action` can't pick an action. Kept as a typed enum so
/// callers and tests classify the failure by variant instead of substring-
/// matching a free-form message.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum EjectDecisionError {
    /// Volume can't be ejected (not SMB, not a device, and NSURL/`/sys/block`
    /// reports `is_ejectable = false`). Typical for the boot volume or other
    /// internal disks.
    #[error("Volume {volume_id} isn't ejectable")]
    NotEjectable { volume_id: String },
}

/// Inputs the decision needs. Kept as primitives so the decision is a pure
/// function that can be tested without touching `VolumeManager` or the FS.
#[derive(Debug)]
pub struct EjectContext<'a> {
    pub volume_id: &'a str,
    /// NSURL-derived ejectability for physical/DMG volumes. Always `false` for
    /// SMB and device volumes (those route via their own branches).
    pub is_ejectable: bool,
    /// True for a share: an SMB volume (any state: Direct, OsMount, Disconnected), or a volume
    /// on a network filesystem mount, which Finder ejects by unmounting
    /// (`eject::unmounts_like_a_share`). Wins over `is_ejectable`.
    pub is_network_mount: bool,
    /// True if the volume is a remote server session Cmdr dials itself (SFTP,
    /// WebDAV), which detaches by dropping that session
    /// (`BackendKind::detaches_by_session_drop`).
    pub is_remote_session: bool,
    /// The device provider (`"mtp"`, `"adb"`) that owns this volume, if one does.
    pub device_provider: Option<&'static str>,
}

/// Decides what to do for a given volume. Pure function; the impure parts
/// (looking up the volume, running `diskutil`, calling the provider's eject)
/// live in [`super::eject`].
pub fn decide_eject_action(ctx: &EjectContext) -> Result<EjectAction, EjectDecisionError> {
    if let Some(provider) = ctx.device_provider {
        return Ok(EjectAction::DeviceDisconnect {
            provider,
            volume_id: ctx.volume_id.to_string(),
        });
    }
    // Before the ejectability test, which is a question about a MOUNT: a server
    // Cmdr dialed itself has no mount table row to answer it, so asking would
    // word an honest "no" as the wrong refusal (`ERR-P7F5Q`).
    if ctx.is_remote_session {
        return Ok(EjectAction::RemoteDisconnect {
            volume_id: ctx.volume_id.to_string(),
        });
    }
    if ctx.is_network_mount {
        return Ok(EjectAction::DiskutilUnmount);
    }
    if ctx.is_ejectable {
        return Ok(EjectAction::DiskutilEject);
    }
    Err(EjectDecisionError::NotEjectable {
        volume_id: ctx.volume_id.to_string(),
    })
}

/// What a server's Disconnect did to the shares mounted from it.
// DEFAULT-OK: a server with nothing mounted lost nothing and kept nothing.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerDisconnect {
    /// The mount paths that went.
    pub unmounted: Vec<String>,
    /// The shares that are still mounted, and why. ❗ Linux only: macOS and Windows log a share
    /// that stayed and leave this empty.
    pub kept: Vec<KeptShare>,
}

/// A share a server's Disconnect couldn't unmount.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KeptShare {
    /// The share's name, as its row calls it.
    pub name: String,
    pub error: EjectError,
}

impl From<EjectDecisionError> for EjectError {
    fn from(error: EjectDecisionError) -> Self {
        match error {
            EjectDecisionError::NotEjectable { volume_id } => Self::NotEjectable { volume_id },
        }
    }
}
