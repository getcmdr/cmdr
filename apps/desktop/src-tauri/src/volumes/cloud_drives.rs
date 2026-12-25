//! How a cloud drive (a sync client's plain folder: `~/Library/CloudStorage/<provider>`, iCloud
//! Drive, `~/Dropbox`) becomes a registered volume. No mount watcher ever hears of one, so every
//! discovery registers what it found. A provider's own MOUNT is a mount like any other:
//! `file_system::volume::mount_registration` registers it.
//!
//! The net under that, for a drive somebody reaches before a discovery does: a listing or an
//! operation whose cloud ID nothing serves looks the drive up and registers it ([`adopt_serving`],
//! [`adopt`]).
//!
//! ❗ **Registering only: nothing here ever retires a drive.** A discovery also comes back short, or
//! empty, when a read fails or the Full Disk Access question is still open, so a drive missing
//! from one may be under a running copy.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, PathArithmetic as _};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{MountClass, Volume, VolumeId, VolumeScheme};

use super::{LocationCategory, LocationInfo};
#[cfg(test)]
use crate::ignore_poison::IgnorePoison;
use crate::volume_registry::get_volume_manager;

/// How long an adoption may hold up the start that asked for it. It lists one local folder, so only
/// a wedged one gets near this.
const ADOPT_TIMEOUT: Duration = Duration::from_secs(2);

/// Where one cloud drive's files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CloudDriveFolder {
    pub(crate) id: VolumeId,
    pub(crate) name: String,
    pub(crate) root: PathBuf,
}

/// Registers every cloud drive in `rows` (a finished discovery) that nothing serves yet. A drive
/// already registered stays as it is, whatever runs on it. Blocking.
pub(crate) fn register_found(rows: &[LocationInfo]) {
    let drives = rows
        .iter()
        .filter(|row| row.category == LocationCategory::CloudDrive && !row.is_cloud_mount);
    for drive in drives {
        register(&drive.id, &drive.name, super::os_mount_path(&drive.path));
    }
}

/// Registers the cloud drive called exactly `volume_id`, and hands it back, if its folder is there.
/// For an operation, which knows its volume by ID alone.
///
/// ❗ The exact ID is the whole safety argument, as in `mount_registration::adopt_mount_serving`:
/// it only ever confirms what the caller already believes, so a write can't land on another drive.
/// Blocking.
pub(crate) fn adopt(volume_id: &str) -> Option<Arc<dyn Volume>> {
    adopt_where(
        volume_id,
        folders_unless(crate::fda_gate::is_fda_pending_runtime()),
        |_| true,
    )
}

/// [`adopt`] for a listing, which knows its folder too: the drive must hold `path`. Blocking.
pub(crate) fn adopt_serving(volume_id: &str, path: &AppPath) -> Option<Arc<dyn Volume>> {
    let fda_pending = crate::fda_gate::is_fda_pending_runtime();
    adopt_where(volume_id, folders_unless(fda_pending), |root| path.starts_with(root))
}

/// [`adopt`] off the async thread, given up on after [`ADOPT_TIMEOUT`]. Free for an ID that names no
/// cloud drive.
pub(crate) async fn adopt_in_time(volume_id: &str) {
    if VolumeScheme::of(volume_id) != VolumeScheme::Cloud {
        return;
    }
    let volume_id = volume_id.to_string();
    let adopted = cmdr_fs::deadline::blocking_with_timeout(ADOPT_TIMEOUT, None, move || adopt(&volume_id));
    // The caller asks the registry next, which is the answer.
    drop(adopted.await);
}

/// Every cloud drive's folder, or none while the Full Disk Access question is open: reading
/// `~/Library/CloudStorage` would stack macOS's own prompt on top of it (`crate::fda_gate`).
fn folders_unless(fda_pending: bool) -> impl FnOnce() -> Vec<CloudDriveFolder> {
    move || match fda_pending {
        true => Vec::new(),
        false => folders(),
    }
}

fn folders() -> Vec<CloudDriveFolder> {
    #[cfg(test)]
    if let Some(played) = PLAYED_FOLDERS.lock_ignore_poison().clone() {
        return played;
    }
    super::cloud_drive_folders()
}

/// The folders a test says this machine has, instead of its real ones.
#[cfg(test)]
static PLAYED_FOLDERS: std::sync::Mutex<Option<Vec<CloudDriveFolder>>> = std::sync::Mutex::new(None);

/// From here to the guard's drop, the machine's one cloud drive is `volume_id` at `root`. Holds
/// other tests that play one off until then.
#[cfg(test)]
pub(crate) fn play_folder(volume_id: &str, root: &Path) -> impl Drop + use<> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    struct Played(
        String,
        #[expect(dead_code, reason = "held for its drop")] std::sync::MutexGuard<'static, ()>,
    );
    impl Drop for Played {
        fn drop(&mut self) {
            *PLAYED_FOLDERS.lock_ignore_poison() = None;
            get_volume_manager().unregister(&self.0);
        }
    }
    let turn = ONE_AT_A_TIME.lock_ignore_poison();
    *PLAYED_FOLDERS.lock_ignore_poison() = Some(vec![CloudDriveFolder {
        id: cmdr_fs::testing::test_volume_id(volume_id),
        name: "OneDrive".to_string(),
        root: root.to_path_buf(),
    }]);
    Played(volume_id.to_string(), turn)
}

fn adopt_where(
    volume_id: &str,
    folders: impl FnOnce() -> Vec<CloudDriveFolder>,
    holds: impl Fn(&AppPath) -> bool,
) -> Option<Arc<dyn Volume>> {
    if VolumeScheme::of(volume_id) != VolumeScheme::Cloud {
        return None;
    }
    let (found, volume) = folders()
        .into_iter()
        .filter(|drive| drive.id.as_str() == volume_id)
        .find_map(|drive| {
            let volume = volume_on(&drive.name, &drive.root)?;
            holds(volume.root()).then_some((drive, volume))
        })?;
    log::info!(
        target: "volumes",
        "Adopting the cloud drive at {} for volume {volume_id}, which nothing had registered.",
        LogPrivate::dir_path(&found.root)
    );
    let manager = get_volume_manager();
    // Whoever registered it a moment ago keeps it.
    manager.register_if_absent(&found.id, volume);
    manager.get(volume_id)
}

/// Registers the cloud drive `name` at `root`, unless the registry knows `id` at that root.
fn register(id: &VolumeId, name: &str, root: &Path) {
    let manager = get_volume_manager();
    // Asked first, since every discovery comes here: two folders one ID names (`OneDrive` and
    // `OneDrive-Personal`) are reported once, ❌ not on every refresh.
    if manager.find_by_root(root).is_some_and(|(known, _)| known == *id) {
        return;
    }
    let Some(volume) = volume_on(name, root) else {
        return;
    };
    if manager.register_if_absent(id, volume) {
        log::debug!(target: "volumes", "Registered cloud drive: {id} -> {}", LogPrivate::dir_path(root));
    }
}

/// The volume a cloud drive's folder is: the one construction, whoever registers it.
fn volume_on(name: &str, root: &Path) -> Option<Arc<dyn Volume>> {
    super::local_volume_on_mount(name, root, mount_class_of(root))
}

/// A cloud folder sits in the home folder, so it's on a local disk unless the home itself isn't.
/// From the mount table alone.
fn mount_class_of(root: &Path) -> MountClass {
    let fs_type = super::mount_type_and_source_for(root).map(|(fs_type, _source)| fs_type);
    match super::is_network_fs_type(fs_type.as_deref()) {
        true => MountClass::OtherNetwork,
        false => MountClass::LocalDisk,
    }
}

/// A discovery's row for the cloud drive `id` at `root`.
#[cfg(test)]
pub(crate) fn row_for_test(id: &str, root: &Path) -> LocationInfo {
    LocationInfo {
        id: cmdr_fs::testing::test_volume_id(id),
        name: "OneDrive".to_string(),
        path: root.to_string_lossy().into_owned(),
        category: LocationCategory::CloudDrive,
        icon: None,
        is_ejectable: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: super::LOCAL_DISK_CASE_SENSITIVE,
        fs_type: None,
        supports_trash: true,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestDir, native_app_path};
    use cmdr_fs::testing::unique_test_id;

    /// #2072: OneDrive set up while Cmdr ran showed up in the switcher and opened to "not found".
    /// A first run has the same shape: launch found nothing while the Full Disk Access question
    /// was open, and the discovery after the answer is the first to see the drives.
    #[test]
    fn a_drive_that_appears_after_launch_is_registered_by_the_next_discovery() {
        let folder = TestDir::new("cloud-drive-appears");
        let id = format!("cloud-{}", unique_test_id("appears"));
        register_found(&[]);
        assert!(get_volume_manager().get(&id).is_none(), "launch saw no such drive");

        register_found(&[row_for_test(&id, &folder)]);

        let volume = get_volume_manager().get(&id).expect("the discovery registered it");
        assert_eq!(volume.name(), "OneDrive");
        assert_eq!(
            volume.root(),
            &*native_app_path(&*folder),
            "rooted at the drive's own folder"
        );
        get_volume_manager().unregister(&id);
    }

    /// ❗ A short or empty discovery is also what a failed read gives, so it proves nothing about
    /// a drive under a running copy; and a repeated one must not swap the volume out either.
    #[test]
    fn no_discovery_retires_or_replaces_a_registered_drive() {
        let folder = TestDir::new("cloud-drive-stays");
        let id = format!("cloud-{}", unique_test_id("stays"));
        register_found(&[row_for_test(&id, &folder)]);
        let serving = get_volume_manager().get(&id).expect("registered");

        let (other, second_folder) = (TestDir::new("cloud-drive-other"), TestDir::new("cloud-drive-second"));
        let other_id = format!("cloud-{}", unique_test_id("other"));
        for rows in [
            vec![],
            vec![row_for_test(&other_id, &other)],
            vec![row_for_test(&id, &folder)],
            // A second folder answering to one ID: the first keeps it.
            vec![row_for_test(&id, &second_folder)],
        ] {
            register_found(&rows);
            let now = get_volume_manager().get(&id).expect("still registered");
            assert!(Arc::ptr_eq(&now, &serving), "still the same volume");
        }
        get_volume_manager().unregister(&id);
        get_volume_manager().unregister(&other_id);
    }

    /// A cloud ID nothing serves, whose folder is there: by ID alone, and for a path in it.
    #[test]
    fn a_drive_nobody_registered_is_adopted_by_its_exact_id() {
        let folder = TestDir::new("cloud-drive-adopted");
        let id = format!("cloud-{}", unique_test_id("adopted"));
        {
            let _played = play_folder(&id, &folder);
            assert!(adopt(&id).is_some());
            assert!(
                get_volume_manager().get(&id).is_some(),
                "registered for whoever asks next"
            );
        }
        let _played = play_folder(&id, &folder);
        assert!(get_volume_manager().get(&id).is_none(), "precondition");
        assert!(adopt_serving(&id, &native_app_path(folder.join("Documents"))).is_some());
    }

    /// ❗ Adoption confirms an ID, ❌ never finds one: a drive that left, another drive's ID, a path
    /// on no part of the drive, and an ID of another scheme all stay unserved.
    #[test]
    fn nothing_but_the_exact_drive_is_adopted() {
        let folder = TestDir::new("cloud-drive-exact");
        let (id, other) = (
            format!("cloud-{}", unique_test_id("exact")),
            format!("cloud-{}", unique_test_id("gone")),
        );
        let _played = play_folder(&id, &folder);
        assert!(adopt(&other).is_none(), "no folder is called that");
        assert!(adopt(&id[..id.len() - 1]).is_none(), "a prefix is another ID");
        assert!(adopt_serving(&id, &native_app_path(folder.parent().expect("a parent"))).is_none());
        assert!(get_volume_manager().get(&id).is_none());

        let disk = unique_test_id("vol-exact");
        let same_folder = || {
            vec![CloudDriveFolder {
                id: cmdr_fs::testing::test_volume_id(&disk),
                name: "Disk".to_string(),
                root: folder.to_path_buf(),
            }]
        };
        assert!(adopt_where(&disk, same_folder, |_| true).is_none(), "not a cloud ID");
    }

    /// A first run that ends in "Deny": nothing reads the folders while the question is open, and
    /// the drive opens once it's answered, though launch registered none.
    #[test]
    fn a_first_run_adopts_only_after_the_full_disk_access_answer() {
        let folder = TestDir::new("cloud-drive-first-run");
        let id = format!("cloud-{}", unique_test_id("first-run"));
        let _played = play_folder(&id, &folder);

        assert!(adopt_where(&id, folders_unless(true), |_| true).is_none());
        assert!(get_volume_manager().get(&id).is_none());

        assert!(adopt_where(&id, folders_unless(false), |_| true).is_some());
    }

    /// A provider's own mount carries the same category, and its ID and its class are the mount
    /// table's to say.
    #[test]
    fn a_providers_mount_and_any_other_row_are_left_to_their_own_registration() {
        let folder = TestDir::new("cloud-drive-not-ours");
        let (mount, disk) = (format!("cloud-{}", unique_test_id("mount")), unique_test_id("disk"));
        register_found(&[
            LocationInfo {
                is_cloud_mount: true,
                ..row_for_test(&mount, &folder)
            },
            LocationInfo {
                category: LocationCategory::AttachedVolume,
                ..row_for_test(&disk, &folder)
            },
        ]);
        assert!(get_volume_manager().get(&mount).is_none());
        assert!(get_volume_manager().get(&disk).is_none());
    }
}
