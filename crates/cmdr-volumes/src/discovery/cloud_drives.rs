//! How a cloud drive (a sync client's plain folder: `~/Library/CloudStorage/<provider>`, iCloud
//! Drive, `~/Dropbox`) becomes a registered volume. No mount watcher ever hears of one, so every
//! discovery registers what it found. A provider's own MOUNT is a mount like any other:
//! `file_system::volume::mount_registration` registers it.
//!
//! The net under that, for a drive somebody reaches before a discovery does: a listing or an
//! operation whose cloud ID nothing serves looks the drive up and registers it ([`CloudDrives::adopt_serving`],
//! [`CloudDrives::adopt`]).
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
use crate::{RootReplacement, VolumeManager};
#[cfg(any(test, feature = "testing"))]
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::host::VolumeHost;

/// How long an adoption may hold up the start that asked for it. It lists one local folder, so only
/// a wedged one gets near this.
const ADOPT_TIMEOUT: Duration = Duration::from_secs(2);

/// Where one cloud drive's files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CloudDriveFolder {
    /// The ID its volume is registered under.
    pub(crate) id: VolumeId,
    /// What the switcher calls it.
    pub(crate) name: String,
    /// The folder itself.
    pub(crate) root: PathBuf,
}

/// Who registers cloud drives: the registry they go into, the host their volumes are built on, and
/// whether the Full Disk Access question is still open.
pub struct CloudDrives<'a> {
    /// Where the drives go.
    pub registry: &'a VolumeManager,
    /// What their volumes ask.
    pub host: VolumeHost,
    /// While it's open, no adoption looks: reading `~/Library/CloudStorage` would stack macOS's own
    /// prompt on top of the question.
    pub fda_pending: bool,
}

impl CloudDrives<'_> {
    /// Registers every cloud drive in `rows` (a finished discovery) that nothing serves yet. A drive
    /// already registered stays as it is, whatever runs on it, unless its folder is gone and a row has
    /// the ID's new one. Blocking.
    pub fn register_found(&self, rows: &[LocationInfo]) {
        let drives = rows
            .iter()
            .filter(|row| row.category == LocationCategory::CloudDrive && !row.is_cloud_mount);
        for drive in drives {
            self.register(&drive.id, &drive.name, super::os_mount_path(&drive.path));
        }
    }

    /// Registers the cloud drive called exactly `volume_id`, and hands it back, if its folder is there.
    /// For an operation, which knows its volume by ID alone.
    ///
    /// ❗ The exact ID is the whole safety argument, as in `mount_registration::adopt_mount_serving`:
    /// it only ever confirms what the caller already believes, so a write can't land on another drive.
    /// An ID two folders answer to is adopted by neither. Blocking.
    pub fn adopt(&self, volume_id: &str) -> Option<Arc<dyn Volume>> {
        self.adopt_where(volume_id, || self.folders(), |_| true)
    }

    /// [`Self::adopt`] for a listing, which knows its folder too: the drive must hold `path`. Blocking.
    pub fn adopt_serving(&self, volume_id: &str, path: &AppPath) -> Option<Arc<dyn Volume>> {
        self.adopt_where(volume_id, || self.folders(), |root| path.starts_with(root))
    }

    /// Every cloud drive's folder, or none while the Full Disk Access question is open.
    fn folders(&self) -> Vec<CloudDriveFolder> {
        match self.fda_pending {
            true => Vec::new(),
            false => folders(),
        }
    }

    fn adopt_where(
        &self,
        volume_id: &str,
        folders: impl FnOnce() -> Vec<CloudDriveFolder>,
        holds: impl Fn(&AppPath) -> bool,
    ) -> Option<Arc<dyn Volume>> {
        if VolumeScheme::of(volume_id) != VolumeScheme::Cloud {
            return None;
        }
        let mut matching = folders()
            .into_iter()
            .filter(|drive| drive.id.as_str() == volume_id)
            .filter_map(|drive| {
                let volume = self.volume_on(&drive.name, &drive.root)?;
                holds(volume.root()).then_some((drive, volume))
            });
        let (found, volume) = matching.next()?;
        // Two folders answering to one ID, and nothing here says which one the caller means.
        if matching.next().is_some() {
            return None;
        }
        log::info!(
            target: "volumes",
            "Adopting the cloud drive at {} for volume {volume_id}, which nothing had registered.",
            LogPrivate::dir_path(&found.root)
        );
        // Whoever registered it a moment ago keeps it.
        self.registry.register_if_absent(&found.id, volume);
        self.registry.get(volume_id)
    }

    /// Registers the cloud drive `name` at `root`, unless something serves `id` already. An `id` whose
    /// folder is gone moves here: a client can rename its folder and keep the ID (`OneDrive`,
    /// `OneDrive-Personal`), and a write sent to the old root would land under it.
    fn register(&self, id: &VolumeId, name: &str, root: &Path) {
        // Asked first, since every discovery comes here: two folders one ID names are reported once,
        // ❌ not on every refresh.
        let is_known = self.registry.find_by_root(root).is_some_and(|(known, _)| known == *id);
        let serving = self.registry.get(id);
        let stranded = serving.filter(|serving| is_gone(serving.root()));
        // A discovery can land long after it looked, so its folder may have left since.
        if (is_known && stranded.is_none()) || !root.is_dir() {
            return;
        }
        let Some(volume) = self.volume_on(name, root) else {
            return;
        };
        match stranded {
            // Only over the volume looked at, so whoever replaced it a moment ago keeps the ID.
            Some(old) => {
                if let RootReplacement::Replaced { .. } = self.registry.replace_root_in_place(id.as_str(), &old, volume)
                {
                    log::info!(target: "volumes", "Cloud drive {id} moved to {}", LogPrivate::dir_path(root));
                }
            }
            None => {
                if self.registry.register_if_absent(id, volume) {
                    log::debug!(target: "volumes", "Registered cloud drive: {id} -> {}", LogPrivate::dir_path(root));
                }
            }
        }
    }

    /// The volume a cloud drive's folder is: the one construction, whoever registers it.
    fn volume_on(&self, name: &str, root: &Path) -> Option<Arc<dyn Volume>> {
        super::local_volume_on_mount(name, root, mount_class_of(root), self.host.clone())
    }
}

impl CloudDrives<'static> {
    /// [`Self::adopt`] off the async thread, given up on after [`ADOPT_TIMEOUT`]. Free for an ID that
    /// names no cloud drive.
    pub async fn adopt_in_time(self, volume_id: &str) {
        if VolumeScheme::of(volume_id) != VolumeScheme::Cloud {
            return;
        }
        let volume_id = volume_id.to_string();
        let adopted = cmdr_fs::deadline::blocking_with_timeout(ADOPT_TIMEOUT, None, move || self.adopt(&volume_id));
        // The caller asks the registry next, which is the answer.
        drop(adopted.await);
    }
}

fn folders() -> Vec<CloudDriveFolder> {
    #[cfg(any(test, feature = "testing"))]
    if let Some(played) = PLAYED_FOLDERS.lock_ignore_poison().clone() {
        return played;
    }
    super::cloud_drive_folders()
}

/// The folders a test says this machine has, instead of its real ones.
#[cfg(any(test, feature = "testing"))]
static PLAYED_FOLDERS: std::sync::Mutex<Option<Vec<CloudDriveFolder>>> = std::sync::Mutex::new(None);

/// From here to the guard's drop, the machine's one cloud drive is `volume_id` at `root`, and the
/// drop takes it out of `registry`. Holds other tests that play one off until then.
#[cfg(any(test, feature = "testing"))]
pub fn play_folder<'a>(registry: &'a VolumeManager, volume_id: &str, root: &Path) -> impl Drop + use<'a> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    struct Played<'a>(
        &'a VolumeManager,
        String,
        #[expect(dead_code, reason = "held for its drop")] std::sync::MutexGuard<'static, ()>,
    );
    impl Drop for Played<'_> {
        fn drop(&mut self) {
            *PLAYED_FOLDERS.lock_ignore_poison() = None;
            self.0.unregister(&self.1);
        }
    }
    let turn = ONE_AT_A_TIME.lock_ignore_poison();
    *PLAYED_FOLDERS.lock_ignore_poison() = Some(vec![CloudDriveFolder {
        id: cmdr_fs::testing::test_volume_id(volume_id),
        name: "OneDrive".to_string(),
        root: root.to_path_buf(),
    }]);
    Played(registry, volume_id.to_string(), turn)
}

/// Whether the folder a drive is served from provably isn't there. ❗ Any other answer (a refused or
/// failed read) keeps the drive where it is.
fn is_gone(root: &AppPath) -> bool {
    super::mount_text_of(root).is_some_and(|text| {
        std::fs::symlink_metadata(super::os_mount_path(&text))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    })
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
#[cfg(any(test, feature = "testing"))]
pub fn row_for_test(id: &str, root: &Path) -> LocationInfo {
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
    use crate::registry::test_registry as own_registry;
    use cmdr_fs::testing::{TestDir, app_path_of_native, unique_test_id};

    fn drives(registry: &VolumeManager) -> CloudDrives<'_> {
        CloudDrives {
            registry,
            host: VolumeHost::detached(),
            fda_pending: false,
        }
    }

    /// #2072: OneDrive set up while Cmdr ran showed up in the switcher and opened to "not found".
    /// A first run has the same shape: launch found nothing while the Full Disk Access question
    /// was open, and the discovery after the answer is the first to see the drives.
    #[test]
    fn a_drive_that_appears_after_launch_is_registered_by_the_next_discovery() {
        let registry = own_registry();
        let folder = TestDir::new("cloud-drive-appears");
        let id = format!("cloud-{}", unique_test_id("appears"));
        drives(&registry).register_found(&[]);
        assert!(registry.get(&id).is_none(), "launch saw no such drive");

        drives(&registry).register_found(&[row_for_test(&id, &folder)]);

        let volume = registry.get(&id).expect("the discovery registered it");
        assert_eq!(volume.name(), "OneDrive");
        assert_eq!(
            volume.root(),
            &*app_path_of_native(&folder),
            "rooted at the drive's own folder"
        );
    }

    /// ❗ A short or empty discovery is also what a failed read gives, so it proves nothing about
    /// a drive under a running copy; and a repeated one must not swap the volume out either.
    #[test]
    fn no_discovery_retires_or_replaces_a_registered_drive() {
        let registry = own_registry();
        let folder = TestDir::new("cloud-drive-stays");
        let id = format!("cloud-{}", unique_test_id("stays"));
        drives(&registry).register_found(&[row_for_test(&id, &folder)]);
        let serving = registry.get(&id).expect("registered");

        let (other, second_folder) = (TestDir::new("cloud-drive-other"), TestDir::new("cloud-drive-second"));
        let other_id = format!("cloud-{}", unique_test_id("other"));
        for rows in [
            vec![],
            vec![row_for_test(&other_id, &other)],
            vec![row_for_test(&id, &folder)],
            // A second folder answering to one ID: the first keeps it.
            vec![row_for_test(&id, &second_folder)],
        ] {
            drives(&registry).register_found(&rows);
            let now = registry.get(&id).expect("still registered");
            assert!(Arc::ptr_eq(&now, &serving), "still the same volume");
        }
    }

    /// Two folder names can answer to one ID (`OneDrive`, `OneDrive-Personal`), so a client that
    /// renames its folder keeps the ID. ❗ Left at the old root, the drive reads as gone, and a write
    /// that makes its missing folders makes them UNDER that root.
    #[tokio::test]
    async fn a_drive_whose_folder_changed_its_name_follows_it() {
        let registry = own_registry();
        let home = TestDir::new("cloud-drive-renamed");
        let (before, after) = (home.join("OneDrive"), home.join("OneDrive-Personal"));
        std::fs::create_dir(&before).expect("the first folder");
        let id = format!("cloud-{}", unique_test_id("renamed"));
        drives(&registry).register_found(&[row_for_test(&id, &before)]);

        std::fs::rename(&before, &after).expect("the client renames it");
        drives(&registry).register_found(&[row_for_test(&id, &after)]);

        let volume = registry.get(&id).expect("registered");
        assert_eq!(volume.root(), &*app_path_of_native(&after));
        volume
            .create_directory_all(&app_path_of_native(&after.join("Reports")))
            .await
            .expect("a write");
        assert!(after.join("Reports").is_dir(), "it lands in the drive");
        assert!(!before.exists(), "nothing brings the old folder back");
    }

    /// The same, when both folders were there for a while: the second is known as a fallback root.
    #[test]
    fn a_drive_whose_first_folder_leaves_moves_to_its_second() {
        let registry = own_registry();
        let home = TestDir::new("cloud-drive-two-folders");
        let (first, second) = (home.join("OneDrive"), home.join("OneDrive-Personal"));
        std::fs::create_dir(&first).expect("the first folder");
        std::fs::create_dir(&second).expect("the second folder");
        let id = format!("cloud-{}", unique_test_id("two-folders"));
        drives(&registry).register_found(&[row_for_test(&id, &first), row_for_test(&id, &second)]);

        std::fs::remove_dir(&first).expect("the first one leaves");
        drives(&registry).register_found(&[row_for_test(&id, &second)]);

        let volume = registry.get(&id).expect("registered");
        assert_eq!(volume.root(), &*app_path_of_native(&second));
    }

    /// A discovery held up by a hung mount can land long after it looked.
    #[test]
    fn a_drive_that_left_before_its_discovery_landed_is_not_registered() {
        let registry = own_registry();
        let home = TestDir::new("cloud-drive-late");
        let id = format!("cloud-{}", unique_test_id("late"));
        drives(&registry).register_found(&[row_for_test(&id, &home.join("OneDrive"))]);
        assert!(registry.get(&id).is_none());
    }

    /// By ID alone nothing says which of two folders a write means, and the wrong one would take it.
    #[test]
    fn an_id_two_folders_answer_to_is_adopted_only_for_a_path() {
        let registry = own_registry();
        let home = TestDir::new("cloud-drive-ambiguous");
        let id = format!("cloud-{}", unique_test_id("ambiguous"));
        let folder = |name: &str| CloudDriveFolder {
            id: cmdr_fs::testing::test_volume_id(&id),
            name: "OneDrive".to_string(),
            root: home.join(name),
        };
        let both = || vec![folder("OneDrive"), folder("OneDrive-Personal")];
        assert!(drives(&registry).adopt_where(&id, both, |_| true).is_none());
        assert!(registry.get(&id).is_none());

        let inside = app_path_of_native(&home.join("OneDrive-Personal").join("Documents"));
        let volume = drives(&registry)
            .adopt_where(&id, both, |root| inside.starts_with(root))
            .expect("the path tells them apart");
        assert_eq!(volume.root(), &*app_path_of_native(&home.join("OneDrive-Personal")));
    }

    /// A cloud ID nothing serves, whose folder is there: by ID alone, and for a path in it.
    #[test]
    fn a_drive_nobody_registered_is_adopted_by_its_exact_id() {
        let registry = own_registry();
        let folder = TestDir::new("cloud-drive-adopted");
        let id = format!("cloud-{}", unique_test_id("adopted"));
        {
            let _played = play_folder(&registry, &id, &folder);
            assert!(drives(&registry).adopt(&id).is_some());
            assert!(registry.get(&id).is_some(), "registered for whoever asks next");
        }
        let _played = play_folder(&registry, &id, &folder);
        assert!(registry.get(&id).is_none(), "precondition");
        assert!(
            drives(&registry)
                .adopt_serving(&id, &app_path_of_native(&folder.join("Documents")))
                .is_some()
        );
    }

    /// ❗ Adoption confirms an ID, ❌ never finds one: a drive that left, another drive's ID, a path
    /// on no part of the drive, and an ID of another scheme all stay unserved.
    #[test]
    fn nothing_but_the_exact_drive_is_adopted() {
        let registry = own_registry();
        let folder = TestDir::new("cloud-drive-exact");
        let (id, other) = (
            format!("cloud-{}", unique_test_id("exact")),
            format!("cloud-{}", unique_test_id("gone")),
        );
        let _played = play_folder(&registry, &id, &folder);
        assert!(drives(&registry).adopt(&other).is_none(), "no folder is called that");
        assert!(
            drives(&registry).adopt(&id[..id.len() - 1]).is_none(),
            "a prefix is another ID"
        );
        assert!(
            drives(&registry)
                .adopt_serving(&id, &app_path_of_native(folder.parent().expect("a parent")))
                .is_none()
        );
        assert!(registry.get(&id).is_none());

        let disk = unique_test_id("vol-exact");
        let same_folder = || {
            vec![CloudDriveFolder {
                id: cmdr_fs::testing::test_volume_id(&disk),
                name: "Disk".to_string(),
                root: folder.to_path_buf(),
            }]
        };
        assert!(
            drives(&registry).adopt_where(&disk, same_folder, |_| true).is_none(),
            "not a cloud ID"
        );
    }

    /// A first run that ends in "Deny": nothing reads the folders while the question is open, and
    /// the drive opens once it's answered, though launch registered none.
    #[test]
    fn a_first_run_adopts_only_after_the_full_disk_access_answer() {
        let registry = own_registry();
        let folder = TestDir::new("cloud-drive-first-run");
        let id = format!("cloud-{}", unique_test_id("first-run"));
        let _played = play_folder(&registry, &id, &folder);

        let while_asked = CloudDrives {
            fda_pending: true,
            ..drives(&registry)
        };
        assert!(while_asked.adopt(&id).is_none());
        assert!(registry.get(&id).is_none());

        assert!(drives(&registry).adopt(&id).is_some());
    }

    /// A provider's own mount carries the same category, and its ID and its class are the mount
    /// table's to say.
    #[test]
    fn a_providers_mount_and_any_other_row_are_left_to_their_own_registration() {
        let registry = own_registry();
        let folder = TestDir::new("cloud-drive-not-ours");
        let (mount, disk) = (format!("cloud-{}", unique_test_id("mount")), unique_test_id("disk"));
        drives(&registry).register_found(&[
            LocationInfo {
                is_cloud_mount: true,
                ..row_for_test(&mount, &folder)
            },
            LocationInfo {
                category: LocationCategory::AttachedVolume,
                ..row_for_test(&disk, &folder)
            },
        ]);
        assert!(registry.get(&mount).is_none());
        assert!(registry.get(&disk).is_none());
    }
}
