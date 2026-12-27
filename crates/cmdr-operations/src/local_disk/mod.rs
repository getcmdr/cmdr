//! The host's own disk, as the engine's shared code needs it: a file's device
//! and mode, the no-replace rename, mount and file-size questions, a
//! working-copy file, and a volume over a local folder.
//!
//! The one place (with the local-engine trees, `transfer/copy/` and friends)
//! that names `cmdr_local`, `libc`, or `std::os::unix`. What differs per OS sits
//! behind `platform/`, one arm per OS plus the browser build's; what only tells
//! the desktop from the browser stays here. The browser build has no local
//! disk, so there each answers what a host without one would; nothing reaches
//! them there, because that host's `OperationVolumes::local_disk` is `None` and
//! every local-disk branch asks it first (`host/DETAILS.md`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::metadata::MetadataComparison;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{MutationEvent, Volume, VolumeError, VolumeId};

/// The per-OS arms. Reached by path only for `symlink`, which macOS's local copy
/// never asks (it copies a link with `copyfile`); everything else is re-exported
/// below.
pub(crate) mod platform;

pub(crate) use platform::{
    ASKS_ABOUT_LOCKS, ASKS_BEFORE_REMOVING, HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES, NTFS_KEEPS_NAMES_WIN32_REWRITES,
    locked_against_removal,
};
#[cfg(target_os = "macos")]
pub(crate) use platform::{BsdFlags, bsd_flags, folder_removal_probe, read_xattr};
pub(crate) use platform::{
    RemovalProbe, WriteProbe, change_time, create_dir_with_mode, free_bytes, has_owner_lock, important_free_bytes,
    is_locked_item, is_ours, mode_of, removal_probe, remove_leaf, set_mode, with_mode, write_probe,
};

/// `rename(2)` that fails with `AlreadyExists` instead of clobbering `destination`
/// (`cmdr_local::rename_local_exclusive`).
pub(crate) fn rename_exclusive(source: &Path, destination: &Path) -> std::io::Result<()> {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_local::rename_local_exclusive(source, destination)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (source, destination);
        Err(no_local_disk())
    }
}

/// A failed local rename as the volume vocabulary words it.
pub(crate) fn rename_error(err: &std::io::Error, from: &Path, to: &Path) -> VolumeError {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_local::rename_volume_error(err, from, to)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (err, from, to);
        VolumeError::NotSupported
    }
}

/// Every mount point in the OS mount table, or `None` when it can't be read
/// (and with no local disk, which has no mount table).
pub(crate) fn mount_points() -> Option<Vec<PathBuf>> {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_local::mounts::list()
    }
    #[cfg(target_family = "wasm")]
    {
        None
    }
}

/// Whether `root` is where a filesystem is mounted, by the OS mount table; `None`
/// when the table can't say (or there's no local disk).
pub(crate) fn is_mount_point(root: &Path) -> Option<bool> {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_local::mounts::is_mount_point(root)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = root;
        None
    }
}

/// What two local files wear beyond their bytes (`cmdr_fs::metadata::compare_local_metadata`,
/// blocking); `Unknown` with no local disk.
pub(crate) fn compare_metadata(left: &Path, right: &Path, stopped: &dyn Fn() -> bool) -> MetadataComparison {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_fs::metadata::compare_local_metadata(left, right, stopped)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (left, right, stopped);
        MetadataComparison::Unknown
    }
}

/// Whether `path` sits on a network mount.
pub(crate) fn is_on_network_mount(path: &Path) -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_local::filesystem_kind::path_is_on_network_mount(path)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = path;
        false
    }
}

/// Whether the file at `path` sits on one of this machine's own disks: its
/// filesystem is a known local one, ❌ not a share, a FUSE or cloud mount, or a mount
/// the probe can't tell. The strict twin of [`is_on_network_mount`], for work nobody
/// asked for, where a wrong "yes" reads a file over the network. Links on the way are
/// resolved first, since the Linux probe matches the mount table by path. `false`
/// with no local disk.
pub(crate) fn is_on_own_disk(path: &Path) -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_fs::disk::canonicalize(path).is_ok_and(|resolved| {
            let probe = cmdr_local::filesystem_kind::probe_mount_for_path(&resolved);
            mount_is_own_disk(probe.source.as_deref(), probe.info.raw_type.as_deref())
        })
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = path;
        false
    }
}

/// `mount_is_local_disk` minus every FUSE type: that rule takes any `/dev/…` source
/// for a disk, and FUSE drivers name their own device there (`/dev/macfuse0`,
/// `/dev/fuse`) whatever is behind it.
#[cfg(not(target_family = "wasm"))]
fn mount_is_own_disk(source: Option<&str>, fs_type: Option<&str>) -> bool {
    fs_type.is_some_and(|fs_type| !fs_type.to_ascii_lowercase().contains("fuse"))
        && cmdr_fs::filesystem_kind::mount_is_local_disk(source, fs_type)
}

/// What filesystem holds `path` (its kind and limits); `None` with no local disk.
pub(crate) fn filesystem_at(path: &Path) -> Option<cmdr_fs::filesystem_kind::FilesystemInfo> {
    #[cfg(not(target_family = "wasm"))]
    {
        Some(cmdr_local::filesystem_kind::detect_filesystem_for_path(path))
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = path;
        None
    }
}

/// Whether the filesystem holding `path` keeps a node's inode and birth time for
/// as long as the node lives, so the pair still names it when the operation log
/// is read back months later (`cmdr_fs::volume::NodeIdentity`).
///
/// An allowlist of the disk formats that store both. Not FAT32 or exFAT, which
/// derive the inode from the file's first cluster
/// (`FilesystemKind::has_stable_inodes`); not a network or FUSE mount, whose
/// numbers are the server's or the driver's to change; and NTFS only on Windows,
/// whose own driver keeps the file reference (record number plus a sequence number
/// that moves on reuse) and the creation time, while a Mac or a Linux box reaches
/// NTFS through drivers that differ on both. (A mapped or loopback share reads as
/// `Other` on Windows, so it never lands here.) A wrong "no" costs a row its node
/// check and nothing else; a wrong "yes" would make an undo refuse every item it
/// landed there.
pub(crate) fn keeps_node_identity(path: &Path) -> bool {
    is_on_a_known_disk_format(path)
}

/// Whether renaming a file onto another in `folder` leaves the old one or the new one at the
/// name whenever the power goes, and replaces what's AT that name.
///
/// The same allowlist: each of these formats does it in one journaled or copy-on-write step.
/// ❌ Not FAT32 or exFAT, which have no journal, so a driver that drops the old entry before it
/// writes the new one can lose both. ❌ Not a share the OS mounted: a server may put the file
/// where a link at the name LEADS (`hidden_links::replaces_in_one_step`, #2298). A wrong "no"
/// costs an Overwrite two more calls.
pub(crate) fn replaces_in_one_step(folder: &Path) -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        is_on_a_known_disk_format(folder) && !cmdr_fs::dir_read::hidden_loops::may_hide_links(folder)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = folder;
        false
    }
}

/// Whether `path` sits on a disk format this OS's own driver keeps in order: one with stable
/// nodes and a journal (or copy on write).
fn is_on_a_known_disk_format(path: &Path) -> bool {
    use cmdr_fs::filesystem_kind::FilesystemKind;
    filesystem_at(path).is_some_and(|filesystem| match filesystem.kind {
        FilesystemKind::Apfs
        | FilesystemKind::HfsPlus
        | FilesystemKind::Ext4
        | FilesystemKind::Btrfs
        | FilesystemKind::Xfs
        | FilesystemKind::Zfs => true,
        FilesystemKind::Ntfs => platform::NTFS_KEEPS_NODE_IDENTITY,
        _ => false,
    })
}

/// Refuses the first of `sources` whose folder lists two files under its one name
/// ([`shared_names`]).
pub(crate) fn first_shared_name(sources: &[PathBuf]) -> Result<(), crate::types::WriteOperationError> {
    match shared_names(sources)?.first() {
        None => Ok(()),
        Some(path) => Err(crate::types::WriteOperationError::SharesItsName {
            path: crate::wire_paths::engine_text(path),
        }),
    }
}

/// Those of `paths` whose folder lists two files under their one name
/// (`cmdr_local::TwinNames::ambiguous`, blocking). None with no local disk.
pub(crate) fn shared_names(paths: &[PathBuf]) -> Result<Vec<&Path>, crate::types::WriteOperationError> {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_local::TwinNames::ambiguous(paths).map_err(|(folder, error)| {
            crate::error_classification::classify_io_error(&error, crate::wire_paths::engine_text(&folder))
        })
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = paths;
        Ok(Vec::new())
    }
}

/// Refuses the first of `names` that `dir` holds only as a look-alike no lookup reaches
/// (`cmdr_local::TwinNames::first_out_of_reach`, blocking).
pub(crate) fn first_out_of_reach(
    dir: &Path,
    names: &[&str],
    leaving: &[PathBuf],
) -> Result<(), crate::types::WriteOperationError> {
    #[cfg(not(target_family = "wasm"))]
    {
        use crate::types::WriteOperationError;
        match cmdr_local::TwinNames::first_out_of_reach(dir, names, leaving) {
            Ok(None) => Ok(()),
            Ok(Some(name)) => Err(WriteOperationError::NameOutOfReach {
                path: crate::wire_paths::engine_text(&dir.join(name)), // allowed-std-join: the local disk's own folder
            }),
            Err(error) => Err(crate::error_classification::classify_io_error(
                &error,
                crate::wire_paths::engine_text(dir),
            )),
        }
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (dir, names, leaving);
        Ok(())
    }
}

/// The non-ASCII names a folder lists.
#[cfg(not(target_family = "wasm"))]
pub(crate) use cmdr_local::TwinNames as ListedNames;

/// No local disk, so no listing of one.
#[cfg(target_family = "wasm")]
#[derive(Debug)]
pub(crate) struct ListedNames;

#[cfg(target_family = "wasm")]
impl ListedNames {
    pub(crate) fn holds_look_alike(&self, _name: &str) -> bool {
        false
    }
}

/// The names `dir` lists, `None` where a listing can't mislead
/// (`cmdr_local::TwinNames::listed_in`, blocking).
pub(crate) fn listed_names(dir: &Path) -> std::io::Result<Option<ListedNames>> {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_local::TwinNames::listed_in(dir)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = dir;
        Ok(None)
    }
}

/// Whether `dir` lists a look-alike of `name` that no lookup reaches, read afresh
/// (`cmdr_local::TwinNames::first_out_of_reach`, blocking).
pub(crate) fn holds_out_of_reach(dir: &Path, name: &str) -> std::io::Result<bool> {
    #[cfg(not(target_family = "wasm"))]
    {
        cmdr_local::TwinNames::first_out_of_reach(dir, &[name], &[]).map(|found| found.is_some())
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (dir, name);
        Ok(false)
    }
}

/// Tells the panes about a create on the local disk.
pub(crate) fn patch_listings_after(
    listings: &dyn ListingHost,
    volume_id: &VolumeId,
    parent: &Path,
    event: MutationEvent,
) {
    #[cfg(not(target_family = "wasm"))]
    {
        let volume_id = volume_id.clone();
        cmdr_local::mutation::patch_listing_after_local_mutation(listings, &volume_id, parent, event);
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = (listings, volume_id, parent, event);
    }
}

/// A volume over the local folder `root`, for a working copy or a spool.
pub(crate) fn folder_volume(name: &str, root: impl Into<PathBuf>, host: VolumeHost) -> Arc<dyn Volume> {
    platform::folder_volume(name, root.into(), host)
}

/// The person's home folder (`None` in the browser build, which has none).
pub(crate) fn home_dir() -> Option<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    {
        dirs::home_dir()
    }
    #[cfg(target_family = "wasm")]
    {
        None
    }
}

/// Every refusal a browser-build stand-in gives.
#[cfg(target_family = "wasm")]
fn no_local_disk() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "no local disk")
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_disk_of_this_machine_is_its_own() {
        for (source, fs_type) in [
            ("/dev/disk3s1", "apfs"),
            ("/dev/disk4s1", "exfat"),
            ("/dev/sda1", "ext4"),
            ("tank/home", "zfs"),
        ] {
            assert!(mount_is_own_disk(Some(source), Some(fs_type)), "{source} {fs_type}");
        }
        for (source, fs_type) in [
            ("//me@nas/share", "smbfs"),
            ("nas:/export", "nfs"),
            ("//nas/share", "cifs"),
            ("pCloud", "pcloudfs"),
            ("/dev/macfuse0", "macfuse"),
            ("/dev/fuse", "fuse.rclone"),
            ("remote:", "fuse.rclone"),
            ("somewhere", "zalgofs"),
        ] {
            assert!(!mount_is_own_disk(Some(source), Some(fs_type)), "{source} {fs_type}");
        }
        assert!(!mount_is_own_disk(None, None), "a mount the probe can't tell");
        assert!(!mount_is_own_disk(Some("/dev/disk9"), None));
    }
}
