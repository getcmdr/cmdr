//! How each OS finds its volumes: the locations it lists, the mount a path sits on, its SMB
//! mounts, and the watcher that notices a mount come and go. A platform seam
//! (`docs/guides/platform-seams.md`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::volume::{MountClass, SpaceInfo, Volume, VolumeId};
use tauri::AppHandle;

use crate::volumes::cloud_drives::CloudDriveFolder;
use crate::volumes::{LocationInfo, NetworkMount, SmbMountInfo, VolumeInfo};

#[cfg(unix)]
mod unix;

/// What a mount, an unmount, and a rename mean to Cmdr: the handlers both the macOS and the
/// Windows watcher feed. Linux's watcher keeps its own (`linux/watcher.rs`).
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod lifecycle;

#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux/mod.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    // `(mount point, fs type, mount source)`.
    type MountPointFacts = Option<(String, String, String)>;
    // `(mount point, mount source, fs type)` per row.
    type MountRows = Option<Vec<(String, String, String)>>;
    // `(mount point, what its source says)` per SMB mount.
    type SmbMounts = Option<Vec<(String, SmbMountInfo)>>;

    let _: fn() -> Vec<LocationInfo> = list_locations;
    let _: fn() -> Vec<CloudDriveFolder> = cloud_drive_folders;
    let _: fn() -> Option<PathBuf> = cloud_storage_folder;
    let _: fn(&str) -> Option<VolumeInfo> = resolve_path_volume_fast;
    let _: fn(&Path) -> Option<NetworkMount> = network_mount_under;
    let _: fn(&mut [LocationInfo]) = enrich_from_volume_registry;
    let _: fn(&str) -> Option<SmbMountInfo> = get_smb_mount_info;
    let _: fn(&str) = let_go_if_unmounted;
    let _: fn(fn()) = once_late_shares_are_known;
    let _: fn(&str) -> Option<SmbMountInfo> = smb_mount_info_at;
    let _: fn() -> SmbMounts = smb_mounts;
    let _: fn() -> MountRows = mount_rows;
    let _: fn() -> Option<Vec<String>> = registrable_mount_roots;
    let _: fn(&str) -> MountPointFacts = get_mount_point;
    let _: fn(&str) -> VolumeId = volume_id_for_mount;
    let _: fn(&str) -> VolumeId = local_volume_id_for_path;
    let _: fn(&str) -> Option<u64> = mount_identity_at;
    let _: fn(u64) -> Option<bool> = has_mount_identity;
    let _: fn(&Path) -> Option<(String, String)> = mount_type_and_source_for;
    let _: fn(&str) -> Option<SpaceInfo> = live_volume_space;
    let _: fn(&AppHandle) = start_volume_watcher;
    let _: fn() = stop_volume_watcher;
    let _: fn() -> Arc<dyn Volume> = root_volume;
    let _: &str = NETWORK_FS_TYPE;
    let _: bool = LOCAL_DISK_CASE_SENSITIVE;
}

/// The host's local volume the registry serves as `DEFAULT_VOLUME_ID` ("root"), the default
/// pane's volume: the whole filesystem at `/` on macOS and Linux, the system drive on Windows,
/// where every other drive and share is a volume of its own (plans D1 and D8).
pub(crate) use imp::root_volume;

/// A volume over a folder on this host's own filesystem at `root`, with the mount class its
/// registration found. ❗ An SMB kernel mount goes through `network::smb_mount_gate`, ❌ never
/// here directly with `MountClass::SmbShare`. `None` for a root that's empty or holds a `..`
/// (`LocalVolume::try_on_mount` refuses it, [`kept_mount`] logs why): the registry drops that
/// volume, ❌ never a panic from a mount-table root. One body for every OS: `LocalVolume` is
/// each one's own volume.
pub(crate) fn local_volume_on_mount(name: &str, root: &Path, mount: MountClass) -> Option<Arc<dyn Volume>> {
    kept_mount(
        cmdr_local::LocalVolume::try_on_mount(name, root, mount, crate::volume_host::host()),
        root,
    )
}

/// The volume `built` for the mount root `root`, or `None` with a warning when the root was
/// refused (empty, or holding a `..`, which by text can name another place across a link).
fn kept_mount(
    built: Result<cmdr_local::LocalVolume, cmdr_fs::app_path::NotAnAppPath>,
    root: &Path,
) -> Option<Arc<dyn Volume>> {
    match built {
        Ok(volume) => Some(Arc::new(volume)),
        Err(why) => {
            log::warn!(
                target: "volumes",
                "Skipped the mount at {}: its root is empty or holds a `..` ({why})",
                cmdr_fs::log_private::LogPrivate::dir_path(root)
            );
            None
        }
    }
}

/// Whether `volume` is this host's plain local volume ([`local_volume_on_mount`]'s kind), as
/// opposed to a gate, a remote backend, or a device.
pub(crate) fn is_local_volume(volume: &dyn Volume) -> bool {
    volume.as_any().is::<cmdr_local::LocalVolume>()
}

/// Every location the switcher lists, deduplicated: favorites, the main volume, attached and
/// network mounts, and cloud drives. Blocking: run it off the async thread
/// (`volume_listing::discover_local`).
pub(crate) use imp::list_locations;

/// The folder of every cloud drive [`list_locations`] would publish, found without an icon or any
/// other read on the drive itself. ❗ Ask `volumes::cloud_drives`, which minds the Full Disk Access
/// question first. Blocking.
pub(crate) use imp::cloud_drive_folders;

/// The one folder this OS keeps sync clients' folders in, whether or not it's there yet, for
/// `volumes::cloud_watch` to watch. `None` where they sit in the home folder among everything else.
pub(crate) use imp::cloud_storage_folder;

/// The volume containing `path`, from the mount table and per-path reads only, without listing
/// every location. `None` when no mount answers for it.
pub(crate) use imp::resolve_path_volume_fast;

/// The network mount `path` lexically lies on, from the kernel's cached table, ❌ never a `statfs`
/// on the path. `None` for a local disk, or when the table can't be read.
pub(crate) use imp::network_mount_under;

/// Copies what only the registered `Volume` knows (its capabilities, its connection state) onto
/// each discovered location. The one place a `LocationInfo` learns from the registry.
pub(crate) use imp::enrich_from_volume_registry;

/// What the SMB mount AT `mount_path` says about its server, share, and account; `None` for
/// anything else, a folder inside a share included.
pub(crate) use imp::get_smb_mount_info;

/// [`get_smb_mount_info`] from the mount table alone, ❌ never a syscall on the mount itself, so
/// a dead share can't block it.
pub(crate) use imp::smb_mount_info_at;

/// Every SMB mount in the table, `None` when the table can't be read (❌ never read as "none").
pub(crate) use imp::smb_mounts;

/// Runs what startup does with every mounted share once more, when the shares the mount table
/// doesn't list are known (Linux: GVFS's, whose first read startup can't wait for). Never runs it
/// where the table lists them all.
pub(crate) use imp::once_late_shares_are_known;

/// Lets go of the share at `mount_path` if it unmounted while a direct connection to it was being
/// made, where the unmount's own event can't be relied on to come after the connection (Linux:
/// GVFS). Returns at once.
pub(crate) use imp::let_go_if_unmounted;

/// The whole mount table, another account's mounts included, `None` when it can't be read.
pub(crate) use imp::mount_rows;

/// Every mount root the registry should hold, `None` when the table can't be read.
pub(crate) use imp::registrable_mount_roots;

/// The mount `path` sits on, as `(mount point, fs type, source)`.
pub(crate) use imp::get_mount_point;

/// The volume ID for the mount at `mount_path`. ❌ Never derive one any other way.
pub(crate) use imp::volume_id_for_mount;

/// The local volume a local path lies on, from the path alone (no mount table, no syscall), for
/// a command handed a path without its volume. ❌ Never default a missing volume to
/// `DEFAULT_VOLUME_ID` by hand: on Windows each drive and UNC share is its own volume
/// (`cmdr_fs::volume::path_grammar`).
pub(crate) use imp::local_volume_id_for_path;

/// The non-blocking identity of the mount at `path` (its filesystem ID or device), `None` when
/// the table doesn't list it.
pub(crate) use imp::mount_identity_at;

/// Whether a mount with this identity is still in the table, `None` when the table can't say.
pub(crate) use imp::has_mount_identity;

/// The `(fs type, source)` of the mount `path` lexically lies on, from the table alone.
pub(crate) use imp::mount_type_and_source_for;

/// The free-space figure a polling readout shows for the filesystem at `path`.
pub(crate) use imp::live_volume_space;

/// Starts watching for mounts and unmounts, registering and announcing each. Call once, from
/// the setup hook.
pub(crate) use imp::watcher::start_volume_watcher;

/// Stops what [`start_volume_watcher`] started, where something outlives the window. Idempotent.
pub(crate) use imp::watcher::stop_volume_watcher;

/// The `fs_type` the synthetic `network` volume reports: whatever this OS calls an SMB mount, so
/// a consumer classifying by fs type sees a share and not an unknown filesystem.
pub(crate) use imp::NETWORK_FS_TYPE;

/// Whether this OS's local disks tell `Test_user_1` from `test_user_1`, the answer every local-disk row's
/// `case_sensitive` carries. Read from no mount: a per-mount `pathconf` could block on a dead
/// one, so each arm states what its local filesystems do by default.
pub(crate) use imp::LOCAL_DISK_CASE_SENSITIVE;

// What only macOS has: disk images, whole-disk units, the DiskArbitration unmount approver, and
// the readers the eject and SMB paths use beyond the seam.
#[cfg(target_os = "macos")]
pub(crate) use imp::{
    disk_units, get_attached_volumes, get_cloud_drives, mount_points_with_rows, unmount_approver, watcher,
};

// What only Windows has: what Cmdr's eject does to a drive, the volume-device reads it uses, and
// the drive watcher's let-go and take-back around it (`file_system/volume/eject/platform/drive_flight.rs`).
#[cfg(target_os = "windows")]
pub(crate) use imp::{
    check_share_letter,
    device_tree::UnitKey,
    eject_target, forget_drive_table, share_eject_root, storage,
    watcher::{let_go_for_eject, take_back_after_eject},
};

/// Lets go of a share Cmdr reaches at its UNC root with no drive letter (its own session
/// alone): the root leaves as an unmounted one does, so the volume's last root going drops the
/// session and sends every pane on it home. What ⏏ does to such a share, which has no OS mount
/// to take away (`file_system/volume/eject/platform/windows.rs`).
#[cfg(target_os = "windows")]
pub(crate) fn let_go_of_share_root(root: &str) {
    lifecycle::handle_volume_unmounted(root);
}

// What only Linux has: GVFS's shares, which never reach the mount table.
#[cfg(target_os = "linux")]
pub(crate) use imp::{gvfs_shares, gvfs_tracker, is_gvfs_share};

/// Whether a row's `fs_type` names an SMB share, and whether it names a network filesystem that
/// can hang. macOS reads `statfs` type names, Linux `/proc/mounts` ones; Windows tags every
/// mapped share with [`NETWORK_FS_TYPE`].
pub(crate) use imp::{is_network_fs_type, is_smb_fs_type};

#[cfg(all(test, target_os = "macos"))]
pub(crate) use imp::location_for_test;

// What only Linux has: GVFS names its SMB share folders, and the mount helper reads them back.
#[cfg(target_os = "linux")]
pub(crate) use imp::parse_gvfs_smb_dirname;
