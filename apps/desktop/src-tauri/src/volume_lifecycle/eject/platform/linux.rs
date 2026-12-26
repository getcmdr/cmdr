//! Linux: `umount` for a mount in the mount table, `gio mount -u` for a GVFS share
//! (`gvfs_unmount.rs`), and `/sys/block/*/removable` through the location list.

mod gvfs_clients;
mod gvfs_unmount;
mod open_files;
mod rights;
mod server_shares;

use std::path::Path;

use super::super::holders::{VolumeHolder, root_device};
use super::super::unmount_tool::{ToolOutcome, UnmountVerb};
use crate::volumes::is_gvfs_share;

pub(crate) use rights::only_root_may_unmount;
pub(crate) use server_shares::unmount_host_shares;

/// Only a GVFS share: `gio` unmounts it with this account's rights. A CIFS mount is root's, so a
/// disconnect drops the direct session and leaves the mount alone.
pub(crate) fn disconnect_unmounts(mount_path: Option<&str>) -> bool {
    mount_path.is_some_and(is_gvfs_share)
}

pub(crate) fn tool_command(verb: UnmountVerb) -> &'static str {
    match verb {
        UnmountVerb::Eject | UnmountVerb::Unmount => "umount / gio mount -u",
        UnmountVerb::ForceUnmount => "umount -f / gio mount -u -f",
    }
}

/// `umount` covers a CIFS share and a removable drive; the physical-drive power-down `diskutil
/// eject` does is rare on Linux dev machines. `-f` is the kernel's force for an unreachable network
/// mount (CIFS). ❌ Never `umount` for a GVFS share: it's a folder of the one mount that serves
/// them all.
pub(crate) fn run_tool_blocking(verb: UnmountVerb, mount_path: &str) -> ToolOutcome {
    let force = verb == UnmountVerb::ForceUnmount;
    if is_gvfs_share(mount_path) {
        return gvfs_unmount::unmount(mount_path, force);
    }
    let mut command = std::process::Command::new("umount");
    if force {
        command.arg("-f");
    }
    ToolOutcome::of(command.arg(mount_path).output())
}

/// A GVFS share is mounted while GVFS lists its folder; everything else, while the mount table
/// lists it.
pub(crate) fn is_mounted(mount_path: &str) -> Option<bool> {
    if is_gvfs_share(mount_path) {
        return crate::volumes::gvfs_shares::is_mounted(mount_path);
    }
    cmdr_local::mounts::is_mount_point(crate::volumes::os_mount_path(mount_path))
}

/// An ejectable volume's teardown: the volume alone, as for a mount no disk backs (no per-disk
/// flight on Linux).
pub(in crate::volume_lifecycle::eject) async fn eject_ejectable(
    volume_id: &str,
    mount_path: &str,
) -> Result<super::super::EjectOutcome, super::super::EjectError> {
    super::super::eject_one_volume(volume_id, mount_path, UnmountVerb::Eject).await?;
    Ok(super::super::EjectOutcome::Unmounted)
}

/// Only a GVFS share: this account mounted it and may unmount it, whether Cmdr serves it over its
/// own connection or not. A network mount in the mount table is root's, where `umount` can't run;
/// one Cmdr serves itself is an SMB volume, which goes by its backend kind.
pub(crate) fn is_network_mount(mount_path: &str) -> bool {
    is_gvfs_share(mount_path)
}

pub(crate) fn is_ejectable(mount_path: &str) -> bool {
    crate::volumes::list_locations(crate::network::smb_share_label::mounted)
        .into_iter()
        .find(|v| v.path == mount_path)
        .is_some_and(|v| v.is_ejectable)
}

/// A drive's device, so the scan notices another drive taking its place. A GVFS share has none
/// worth reading: asking would go to its server, which may be the reason the unmount was refused.
pub(crate) fn mount_device(mount_path: &Path) -> Option<u64> {
    if mount_path.to_str().is_some_and(is_gvfs_share) {
        return Some(0);
    }
    root_device(mount_path)
}

/// The processes with something open there. Finding nobody settles it for a GVFS share alone,
/// which no other account can open. A drive can be held by one this walk can't see into, so there
/// it's "couldn't tell".
pub(crate) fn pids_holding(mount_path: &Path) -> Option<Vec<u32>> {
    if mount_path.to_str().is_some_and(is_gvfs_share) {
        return open_files::pids_using_share(mount_path);
    }
    open_files::pids_under(mount_path).filter(|pids| !pids.is_empty())
}

pub(crate) fn holder(pid: u32) -> Option<VolumeHolder> {
    open_files::holder(pid)
}
