//! Windows: every drive letter, folder-only mount, and mapped share is its own volume (plan D1),
//! keyed by the disk's identity (plan D8): a local volume by its GUID, a share by its server and
//! share, the system drive by `root`. A local volume has ONE root (its letter, else its shortest
//! folder mount); a folder it's mounted at again is a folder of the drive holding it
//! (`volumes/DETAILS.md` § "Windows: a volume per drive"). `drives.rs` holds the Win32 reads; the
//! id ladder and the drive table's pure rules are `cmdr_fs::volume::windows_volume_ids`.
//!
//! The drive table is read at startup, on every switcher refresh (`list_locations`), when a
//! path names a root it doesn't hold, and whenever Windows says a drive came or went
//! (`volume_lifecycle/platform/windows/watcher/`, task 39). A mapped drive's UNC spelling, and a second letter mapped to the same
//! place, register as alias roots of the same volume, so `Z:/x` and `//server/share/x` land on
//! one id with one switcher row.

pub(crate) mod device_tree;
mod drives;
pub(crate) mod storage;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::volume_registry::VolumeManager;
use crate::volumes::cloud_drives::CloudDriveFolder;
use crate::volumes::{
    DEFAULT_VOLUME_ID, DiscoverySources, LocationCategory, LocationInfo, NetworkMount, RowSources, SmbMountInfo,
    SmbShareLabel, VolumeInfo,
};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::path_grammar::{self, PathFlavor, PathKind, app_spelling};
use cmdr_fs::volume::windows_eject::{LetterCheck, check_letter};
use cmdr_fs::volume::windows_volume_ids::{
    WindowsDrive, WindowsDriveKind, alias_roots_of, covering_drive, is_letter_root,
};
use cmdr_fs::volume::{Favorite, SpaceInfo, Volume, VolumeId, favorite_volume_id, path_volume_id, root_volume_id};
use cmdr_local::LocalVolume;

/// Fills the icons of a whole list, `kinds` holding each drive row's kind by its root. Blocking,
/// under one short wait for all of them: a drive that can hang is never asked.
pub(crate) type RowIcons = fn(&mut [LocationInfo], &HashMap<String, WindowsDriveKind>);

/// What the synthetic `network` volume reports as its `fs_type`, and what a mapped share's row
/// carries: the SMB name the other arms report, so a consumer classifying by fs type sees a share.
pub(crate) const NETWORK_FS_TYPE: &str = "smbfs";

/// Whether a row's `fs_type` names an SMB share: on Windows, exactly the mapped shares, which
/// carry [`NETWORK_FS_TYPE`] (a local drive reports `NTFS`, `FAT32`, `exFAT`, or `ReFS`).
pub(crate) fn is_smb_fs_type(fs_type: Option<&str>) -> bool {
    fs_type == Some(NETWORK_FS_TYPE)
}

/// Whether a row's `fs_type` names a network filesystem whose calls can hang: on Windows, the
/// only network filesystem the drive table names is a mapped SMB share.
pub(crate) fn is_network_fs_type(fs_type: Option<&str>) -> bool {
    is_smb_fs_type(fs_type)
}

/// NTFS, ReFS, FAT, and exFAT fold case (a per-directory case-sensitive NTFS flag exists, off by
/// default).
pub(crate) const LOCAL_DISK_CASE_SENSITIVE: bool = false;

/// How long a read of the drive table answers path questions before the next one re-reads it.
/// Navigation asks per listing; two seconds keeps a burst of asks to one sweep.
const TABLE_TTL: Duration = Duration::from_secs(2);

/// One drive table read, and when it was taken.
type TableRead = (Instant, Arc<Vec<WindowsDrive>>);

/// The last drive table read.
static TABLE: LazyLock<Mutex<Option<TableRead>>> = LazyLock::new(|| Mutex::new(None));

/// The drive table, re-read when older than [`TABLE_TTL`].
fn drive_table() -> Arc<Vec<WindowsDrive>> {
    let mut cached = TABLE.lock_ignore_poison();
    if let Some((read_at, drives)) = cached.as_ref()
        && read_at.elapsed() < TABLE_TTL
    {
        return Arc::clone(drives);
    }
    let drives = Arc::new(drives::enumerate(&system_drive_root()));
    *cached = Some((Instant::now(), Arc::clone(&drives)));
    drives
}

/// The drive table, read now, or `None` when the mount table wouldn't answer: the watcher's
/// read, where ❌ an empty table would read as every drive gone.
pub(crate) fn listed_drive_table() -> Option<Arc<Vec<WindowsDrive>>> {
    let drives = Arc::new(drives::enumerate_listed(&system_drive_root())?);
    *TABLE.lock_ignore_poison() = Some((Instant::now(), Arc::clone(&drives)));
    Some(drives)
}

/// The drive table, read now.
fn fresh_drive_table() -> Arc<Vec<WindowsDrive>> {
    let drives = Arc::new(drives::enumerate(&system_drive_root()));
    *TABLE.lock_ignore_poison() = Some((Instant::now(), Arc::clone(&drives)));
    drives
}

/// The drive holding `path` (an app or native path), re-reading the table once when the cached
/// one holds no root for it (a drive that arrived since). A bare UNC root nobody mapped answers
/// as a share of its own.
fn drive_for(path: &str) -> Option<WindowsDrive> {
    let app = path_grammar::native_to_app(path, PathFlavor::Windows)?;
    if let Some(drive) = covering_drive(&drive_table(), &app) {
        return Some(drive.clone());
    }
    if let Some(drive) = covering_drive(&fresh_drive_table(), &app) {
        return Some(drive.clone());
    }
    if path_grammar::path_kind(&app, PathFlavor::Windows)? == PathKind::Unc {
        return drives::unc_drive(&app, &system_drive_root());
    }
    None
}

/// No sync client's folder has a row of its own here.
pub(crate) fn cloud_drive_folders() -> Vec<CloudDriveFolder> {
    Vec::new()
}

/// No one folder holds them here either.
pub(crate) fn cloud_storage_folder() -> Option<PathBuf> {
    None
}

/// The system drive's root as an app path (`C:/`, plan D1).
fn system_drive_root() -> String {
    cmdr_fs::mount_layout::boot_volume_root()
}

/// The user's favorites, then one row per drive and folder mount (the system drive as the main
/// volume, a mapped drive under the network group).
pub(crate) fn list_locations(sources: DiscoverySources) -> Vec<LocationInfo> {
    let drives = fresh_drive_table();
    let mut locations: Vec<LocationInfo> = sources
        .favorites
        .into_iter()
        .map(|favorite| favorite_location(favorite, &drives, |path| path.exists()))
        .collect();
    let system_root = system_drive_root();
    if !drives.iter().any(|drive| drive.id.as_str() == DEFAULT_VOLUME_ID) {
        // Windows always lists its system drive; a sweep that came back without it (a
        // refused call) still publishes the volume the default pane is on.
        locations.push(row(
            root_volume_id(),
            &system_root,
            crate::volumes::os_mount_path(&system_root),
            LocationCategory::MainVolume,
        ));
    }
    locations.extend(drives.iter().filter(|drive| !drive.is_alias).map(|drive| LocationInfo {
        alias_roots: alias_roots_of(&drives, drive),
        ..drive_row(drive)
    }));
    // Icons only here, the switcher's list: `resolve_path_volume_fast` runs per navigation.
    let kinds = drives
        .iter()
        .filter(|drive| !drive.is_alias)
        .map(|drive| (drive.root.clone(), drive.kind))
        .collect();
    (sources.rows.icons)(&mut locations, &kinds);
    locations
}

/// The host's local volume at the system drive, under `root`.
pub(crate) fn root_volume(host: VolumeHost) -> Arc<dyn Volume> {
    let root = system_drive_root();
    let name = root.trim_end_matches('/').to_string();
    Arc::new(LocalVolume::local_folder(name, root, host))
}

/// A switcher row for one drive, folder mount, or share.
fn drive_row(drive: &WindowsDrive) -> LocationInfo {
    let category = if drive.id.as_str() == DEFAULT_VOLUME_ID {
        LocationCategory::MainVolume
    } else if drive.kind == WindowsDriveKind::Network {
        LocationCategory::Network
    } else {
        LocationCategory::AttachedVolume
    };
    let is_share = drive.kind == WindowsDriveKind::Network;
    LocationInfo {
        fs_type: if is_share {
            Some(NETWORK_FS_TYPE.to_string())
        } else {
            drive.fs_type.clone()
        },
        mount_is_read_only: drive.read_only,
        // The drive's own answer, the one its volume's `has_trash` and the Recycle Bin's refusal
        // read too (`cmdr_local::recycle_bin`): a fixed disk with its bin on. Elsewhere a delete is
        // for good, so it asks. A share says no with no call to it.
        // `cmdr_fs::volume::windows_eject` decides; the eject itself asks the same question again
        // (`eject_target`), so a row can't offer an eject the eject then refuses.
        is_ejectable: storage::route_of(drive).is_some(),
        supports_trash: has_recycle_bin(drive),
        ..row(
            drive.id.clone(),
            &drive.display_name(),
            Path::new(&drive.root),
            category,
        )
    }
}

/// Whether a delete on `drive` goes to the Recycle Bin: a share says no with no call to it.
fn has_recycle_bin(drive: &WindowsDrive) -> bool {
    drive.kind != WindowsDriveKind::Network
        && AppPath::from_normalized(&drive.root)
            .ok()
            .and_then(|root| root.to_native_plain().ok())
            .is_some_and(|root| cmdr_local::recycle_bin::drive_bin(&root).is_some())
}

/// One stored favorite's switcher row, the twin of the macOS and Linux `favorite_location`: the
/// store's id, name, and path as stored, so a Desktop the person moved to `D:` (or OneDrive
/// redirected) lists where it really is and its `special:` icon finds it (#1489).
///
/// ❗ Stat'd (`exists`, injected so a test can prove which ones aren't) only on a local fixed or
/// RAM drive: a share can hang the listing, a disc spins up, and a path no drive holds (an
/// unmapped `\\server\share`, an unplugged letter) is left to the reach pass.
fn favorite_location(favorite: Favorite, drives: &[WindowsDrive], exists: impl FnOnce(&Path) -> bool) -> LocationInfo {
    use crate::volumes::favorite_probe::{Probe, on_disk};
    use cmdr_fs::volume::FavoriteTarget;

    let drive = covering_drive(drives, &favorite.path);
    let probe = match drive.map(|drive| drive.kind) {
        Some(WindowsDriveKind::Fixed | WindowsDriveKind::Subst | WindowsDriveKind::Ram) => Probe::Stat,
        _ => Probe::NetworkMount,
    };
    let on_disk = on_disk(&favorite.path, probe, exists);
    LocationInfo {
        name: favorite.name,
        path: favorite.path,
        fs_type: drive.and_then(|drive| match drive.kind {
            WindowsDriveKind::Network => Some(NETWORK_FS_TYPE.to_string()),
            _ => drive.fs_type.clone(),
        }),
        supports_trash: drive.is_some_and(has_recycle_bin),
        favorite_target: Some(FavoriteTarget::discovered(favorite.volume, on_disk)),
        ..row(
            favorite_volume_id(&favorite.id),
            "",
            Path::new(""),
            LocationCategory::Favorite,
        )
    }
}

fn row(id: VolumeId, name: &str, path: &Path, category: LocationCategory) -> LocationInfo {
    LocationInfo {
        id,
        name: name.to_string(),
        path: app_spelling(&path.to_string_lossy(), PathFlavor::Windows),
        category,
        icon: None,
        // A favorite, home, or the system drive's fallback row: nothing to eject.
        is_ejectable: false,
        fs_type: None,
        supports_trash: true,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: LOCAL_DISK_CASE_SENSITIVE,
        connection_state: None,
        pinned: None,
        landing_path: None,
        device_readiness: None,
        usb_speed: None,
        capabilities: None,
        favorite_target: None,
        root_label: None,
        mount_account: None,
        alias_roots: Vec::new(),
    }
}

/// The row of the drive, folder mount, or share holding `path` (either separator, long-path
/// prefix or not). A mapped share's UNC spelling answers its alias row: the same id, rooted at
/// the spelling the path uses, so a pane on `//server/share/x` stays consistent with its root.
pub(crate) fn resolve_path_volume_fast(path: &str, _sources: RowSources) -> Option<VolumeInfo> {
    drive_for(path).map(|drive| drive_row(&drive))
}

/// A drive Cmdr's eject can take away: its route, what the request is aimed at, and every volume
/// it takes down with it.
pub(crate) struct EjectTarget {
    pub(crate) route: cmdr_fs::volume::windows_eject::EjectRoute,
    /// What the request is aimed at; `None` when nothing above the disk is removable (the request
    /// then answers it isn't possible).
    pub(crate) key: Option<device_tree::UnitKey>,
    /// Every volume the request takes down, as `(volume id, app root)`, the one asked about first.
    pub(crate) unit: Vec<(VolumeId, String)>,
    /// Whether the unit's volume opens for writing to be locked (a VHD), ❌ not read-only (an ISO).
    pub(crate) locks_for_writing: bool,
}

/// What an eject of the volume at `mount_path` does, or `None` when it can't be ejected.
/// Blocking, and it opens devices (the storage probe if none is cached, the device tree): only for
/// the eject's own blocking thread, under its deadline (`volume_lifecycle/DETAILS.md` § "Windows: drive
/// arrival and removal").
pub(crate) fn eject_target(mount_path: &str) -> Option<EjectTarget> {
    let drive = drive_for(mount_path)?;
    let route = storage::route_now(&drive)?;
    let tree = device_tree::DeviceTree::read();
    let key = storage::volume_device(&drive.root).and_then(|device| tree.unit_key(route, &device));
    let others: Vec<WindowsDrive> = fresh_drive_table().iter().cloned().collect();
    let unit = unit_members(
        &drive,
        &others,
        |other| storage::volume_device(&other.root).and_then(|device| tree.unit_key(route, &device)),
        key,
    );
    Some(EjectTarget {
        route,
        key,
        unit: unit.into_iter().map(|member| (member.id, member.root)).collect(),
        locks_for_writing: drive.kind != WindowsDriveKind::Optical,
    })
}

/// The root an eject of the mapped share `volume_id` takes away, over the drive table read now
/// (`cmdr_fs::volume::windows_eject::share_root_to_eject`). Blocking.
pub(crate) fn share_eject_root(volume_id: &str, active: &str, shown: Option<&str>) -> String {
    cmdr_fs::volume::windows_eject::share_root_to_eject(
        &fresh_drive_table(),
        &VolumeId::from_wire(volume_id),
        active,
        shown,
    )
}

/// Whether the letter root `root` may be taken away for an eject of `volume_id`, from what it
/// maps this moment; `None` for a root that's no letter's. No round trip to a server.
pub(crate) fn check_share_letter(volume_id: &str, root: &str) -> Option<LetterCheck> {
    is_letter_root(root).then(|| {
        check_letter(
            &VolumeId::from_wire(volume_id),
            drives::letter_now(root, &system_drive_root()).as_ref(),
        )
    })
}

/// Drops the cached drive table, for a letter Cmdr mapped or took away itself: for up to
/// [`TABLE_TTL`] the cache would name a letter's last share, and a share opened on that letter
/// would register under it.
pub(crate) fn forget_drive_table() {
    *TABLE.lock_ignore_poison() = None;
}

/// `clicked` and every other local drive in `drives` whose unit key (`key_of`) is `key`: what one
/// request takes down. Pure over `key_of`, so the grouping is tested without devices. An unknown
/// key is a unit of one, since nothing can be said to go with it.
fn unit_members(
    clicked: &WindowsDrive,
    drives: &[WindowsDrive],
    key_of: impl Fn(&WindowsDrive) -> Option<device_tree::UnitKey>,
    key: Option<device_tree::UnitKey>,
) -> Vec<WindowsDrive> {
    let mut unit = vec![clicked.clone()];
    let Some(key) = key else {
        return unit;
    };
    unit.extend(
        drives
            .iter()
            .filter(|other| {
                other.id != clicked.id && cmdr_fs::volume::windows_device_change::hears_removal_queries(other)
            })
            .filter(|other| key_of(other) == Some(key))
            .cloned(),
    );
    unit
}

/// None: a mapped share is a drive of its own, which its row already names.
pub(crate) fn network_mount_under(_path: &Path, _share_label: SmbShareLabel) -> Option<NetworkMount> {
    None
}

/// Copies each registered volume's capabilities and connection state onto its row, as on Linux.
/// The drives and the server and device rows (appended before this, `volume_listing::complete`)
/// are all served by a registered backend; a no-op here shipped every one with
/// `capabilities: None`, so the pane guessed from the kind.
pub(crate) fn enrich_from_volume_registry(registry: &VolumeManager, volumes: &mut [LocationInfo]) {
    for vol in volumes.iter_mut() {
        if let Some(registered) = registry.get(&vol.id) {
            vol.capabilities = Some(registered.capabilities());
            vol.connection_state = registered.connection_state();
        }
    }
}

/// ❗ No SMB mount info on Windows yet: a mapped drive's share is known (its id is the `smb-`
/// one), but nothing upgrades it to a direct session, so the SMB-mount readers answer nothing.
pub(crate) fn get_smb_mount_info(_mount_path: &str) -> Option<SmbMountInfo> {
    None
}

/// Nothing, as [`get_smb_mount_info`].
pub(crate) fn smb_mount_info_at(_mount_point: &str) -> Option<SmbMountInfo> {
    None
}

/// No SMB mounts to upgrade, as [`get_smb_mount_info`].
pub(crate) fn smb_mounts() -> Option<Vec<(String, SmbMountInfo)>> {
    Some(Vec::new())
}

/// Every volume root as `(mount point, source, fs type)`: a share's source is its UNC root,
/// a local volume's its own root.
pub(crate) fn mount_rows() -> Option<Vec<(String, String, String)>> {
    Some(
        drive_table()
            .iter()
            .map(|drive| (drive.root.clone(), source_of(drive), fs_type_of(drive)))
            .collect(),
    )
}

/// Every root the registry should hold: each drive and folder mount but the system drive
/// (registered first, as `root`), plus each mapped share's UNC spelling, which lands on the
/// same id and so records as an alias root of that volume.
pub(crate) fn registrable_mount_roots() -> Option<Vec<String>> {
    Some(
        fresh_drive_table()
            .iter()
            .filter(|drive| drive.id.as_str() != DEFAULT_VOLUME_ID)
            .map(|drive| drive.root.clone())
            .collect(),
    )
}

/// The root holding `path`, as `(mount point, fs type, source)`.
pub(crate) fn get_mount_point(path: &str) -> Option<(String, String, String)> {
    drive_for(path).map(|drive| (drive.root.clone(), fs_type_of(&drive), source_of(&drive)))
}

fn fs_type_of(drive: &WindowsDrive) -> String {
    if drive.kind == WindowsDriveKind::Network {
        NETWORK_FS_TYPE.to_string()
    } else {
        drive.fs_type.clone().unwrap_or_default()
    }
}

fn source_of(drive: &WindowsDrive) -> String {
    drive.remote.clone().unwrap_or_else(|| drive.root.clone())
}

/// The id of the volume at `mount_path`: its drive table row's, else for a root the table
/// doesn't list (a share nobody mapped) the ladder's answer from the path alone.
pub(crate) fn volume_id_for_mount(mount_path: &str) -> VolumeId {
    match drive_for(mount_path) {
        Some(drive) => drive.id,
        None => path_grammar::native_to_app(mount_path, PathFlavor::Windows)
            .and_then(|app| path_grammar::root_of(&app, PathFlavor::Windows))
            .map_or_else(root_volume_id, |root| path_volume_id(&root)),
    }
}

/// The id of the volume a path lies on, from the drive table (cached, so no syscall in the
/// common case): `root` on the system drive, a drive's GUID id elsewhere, a share's `smb-` id
/// under either spelling.
pub(crate) fn local_volume_id_for_path(path: &str) -> VolumeId {
    volume_id_for_mount(path)
}

/// None: a drive is known by its volume ID here.
pub(crate) fn mount_identity_at(_path: &str) -> Option<u64> {
    None
}

/// None: a drive is known by its volume ID here.
pub(crate) fn has_mount_identity(_identity: u64) -> Option<bool> {
    None
}

/// The `(fs type, source)` of the drive or share holding `path`, from the drive table.
pub(crate) fn mount_type_and_source_for(path: &Path) -> Option<(String, String)> {
    drive_for(&path.to_string_lossy()).map(|drive| (fs_type_of(&drive), source_of(&drive)))
}

/// The poller's reading of a disk no `Volume` answers for: a folder mount inside a drive
/// (`mount:<root>`, #1392). `GetDiskFreeSpaceExW` on the mount folder reads the mounted volume,
/// and it's already `statfs`-cheap, so this is the exact figure, as on Linux.
pub(crate) fn live_volume_space(path: &str) -> Option<SpaceInfo> {
    cmdr_local::space::get_volume_space(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No favorites, no icons.
    fn sources() -> DiscoverySources {
        DiscoverySources {
            favorites: Vec::new(),
            rows: RowSources {
                fda_pending: false,
                share_label: |share| share.share.clone(),
                icons: |_rows, _kinds| {},
            },
        }
    }

    #[test]
    fn a_row_publishes_the_app_path() {
        let desktop = row(
            favorite_volume_id("desktop"),
            "Desktop",
            Path::new(r"C:\Users\test_user_1\Desktop"),
            LocationCategory::Favorite,
        );
        assert_eq!(desktop.path, "C:/Users/test_user_1/Desktop");
    }

    #[test]
    fn the_system_drive_resolves_to_the_root_volume() {
        let system = system_drive_root();
        for path in [
            system.clone(),
            format!("{system}Windows"),
            format!(r"\\?\{}", system.replace('/', "\\")),
        ] {
            let volume =
                resolve_path_volume_fast(&path, sources().rows).unwrap_or_else(|| panic!("no volume for {path}"));
            assert_eq!(volume.id, root_volume_id(), "{path}");
            assert_eq!(volume.path, system, "{path}");
            assert_eq!(volume.category, LocationCategory::MainVolume, "{path}");
        }
        assert_eq!(local_volume_id_for_path(&format!("{system}Users")), root_volume_id());
    }

    #[test]
    fn a_relative_or_posix_path_resolves_to_nothing() {
        for path in ["Users", "/Users", "smb://x/y"] {
            assert!(resolve_path_volume_fast(path, sources().rows).is_none(), "{path}");
        }
    }

    #[test]
    fn every_listed_drive_resolves_to_its_own_row() {
        for location in list_locations(sources())
            .into_iter()
            .filter(|l| l.category != LocationCategory::Favorite)
        {
            let resolved = resolve_path_volume_fast(&location.path, sources().rows).expect("a listed drive resolves");
            assert_eq!(resolved.id, location.id, "{}", location.path);
            assert_eq!(resolved.path, location.path);
        }
    }

    #[test]
    fn an_unmapped_share_is_an_smb_volume_of_its_own() {
        let volume = resolve_path_volume_fast("//testnas.local/media/x", sources().rows).expect("a share resolves");
        assert_eq!(volume.id, cmdr_fs::volume::smb_volume_id("testnas.local", 445, "media"));
        assert_eq!(volume.path, "//testnas.local/media/");
        assert_eq!(volume.category, LocationCategory::Network);
    }

    fn local(id: &str, root: &str) -> WindowsDrive {
        WindowsDrive {
            root: root.to_string(),
            id: cmdr_fs::testing::test_volume_id(id),
            kind: WindowsDriveKind::Removable,
            label: None,
            share_root: None,
            remote: None,
            is_alias: false,
            fs_type: None,
            read_only: false,
        }
    }

    fn drive(id: &str, root: &str, kind: WindowsDriveKind) -> WindowsDrive {
        WindowsDrive {
            kind,
            ..local(id, root)
        }
    }

    fn favorite(id: &str, name: &str, path: &str) -> Favorite {
        Favorite {
            id: id.to_string(),
            path: path.to_string(),
            name: name.to_string(),
            shortcut: None,
            volume: None,
        }
    }

    /// #1489: a Desktop moved to `D:` lists at its stored `D:` path under the store's id and name
    /// (the arm listed a made-up `C:\Users\…\Desktop` and a "Home" row before), so the special
    /// folder table, which reads the known-folder API, recognizes it.
    #[test]
    fn a_moved_desktop_lists_where_the_store_says_it_is() {
        let drives = [
            drive(DEFAULT_VOLUME_ID, "C:/", WindowsDriveKind::Fixed),
            drive("vol-test-d", "D:/", WindowsDriveKind::Fixed),
        ];
        let row = favorite_location(favorite("9f1c", "Desktop", "D:/test_redir/Desktop"), &drives, |_| true);
        assert_eq!(row.id.as_str(), "fav-9f1c");
        assert_eq!(row.name, "Desktop");
        assert_eq!(row.path, "D:/test_redir/Desktop");
        assert_eq!(row.category, LocationCategory::Favorite);
        let target = row.favorite_target.expect("a favorite row carries its target");
        assert_eq!(target.reach, cmdr_fs::volume::FavoriteReach::Ready);
    }

    #[test]
    fn a_favorite_on_a_share_or_a_disc_or_no_drive_is_never_stat_d() {
        let drives = [
            drive("smb-test", "Z:/", WindowsDriveKind::Network),
            drive("vol-test-e", "E:/", WindowsDriveKind::Optical),
        ];
        let never = |path: &Path| -> bool { panic!("stat'd {}", path.display()) };
        for path in ["Z:/docs", "E:/photos", "//testnas.local/media/x", "Q:/gone"] {
            let row = favorite_location(favorite("f1", "x", path), &drives, never);
            assert_eq!(row.path, path);
        }
        let share = favorite_location(favorite("f2", "docs", "Z:/docs"), &drives, never);
        assert_eq!(share.fs_type.as_deref(), Some(NETWORK_FS_TYPE));
        assert!(!share.supports_trash);
    }

    #[test]
    fn a_gone_local_favorite_reads_not_found() {
        let drives = [drive(DEFAULT_VOLUME_ID, "C:/", WindowsDriveKind::Fixed)];
        let row = favorite_location(favorite("f3", "Old", "C:/test_gone"), &drives, |_| false);
        let target = row.favorite_target.expect("a favorite row carries its target");
        assert_eq!(target.reach, cmdr_fs::volume::FavoriteReach::NotFound);
    }

    #[test]
    fn an_eject_takes_every_volume_of_its_device_and_nothing_else() {
        // Partition 1 (E:) and partition 2 (F:) of one stick share its removable device; G: is
        // another stick. A failed read of H: puts it in nobody's unit.
        let stick = device_tree::UnitKey::Device(7);
        let (e, f, g, h) = (
            local("vol-e", "E:/"),
            local("vol-f", "F:/"),
            local("vol-g", "G:/"),
            local("vol-h", "H:/"),
        );
        let drives = [e.clone(), f.clone(), g.clone(), h.clone()];
        let key_of = |drive: &WindowsDrive| match drive.id.as_str() {
            "vol-e" | "vol-f" => Some(stick),
            "vol-g" => Some(device_tree::UnitKey::Device(9)),
            _ => None,
        };
        let ids = |unit: Vec<WindowsDrive>| unit.into_iter().map(|d| d.id.to_string()).collect::<Vec<_>>();
        assert_eq!(ids(unit_members(&e, &drives, key_of, Some(stick))), ["vol-e", "vol-f"]);
        assert_eq!(ids(unit_members(&f, &drives, key_of, Some(stick))), ["vol-f", "vol-e"]);
        assert_eq!(
            ids(unit_members(&h, &drives, key_of, None)),
            ["vol-h"],
            "an unknown key is a unit of one"
        );
    }

    #[test]
    fn the_root_volume_lists_the_system_drive() {
        let root = root_volume(VolumeHost::detached());
        assert_eq!(root.root().wire(), system_drive_root());
        assert!(crate::volumes::is_local_volume(root.as_ref()));
    }
}
