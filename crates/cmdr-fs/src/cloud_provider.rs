//! Which cloud provider owns a path, as a type rather than a string sniff.
//!
//! One source of truth for "is this path in a cloud folder, and whose?", shared
//! by the volume switcher (which needs a display name and a stable volume ID)
//! and the file context menu (which needs to know what each provider can
//! actually do).
//!
//! ## Not the same question as `friendly_error::provider`
//!
//! There are two provider tables, and they answer different questions about
//! different things. This one identifies a FOLDER, by name, under
//! `~/Library/CloudStorage` or `~/Library/Mobile Documents`: the File Provider
//! world, where the files are ordinary directory entries on the data volume.
//! `cmdr_fs::volume::friendly_error::provider` identifies a MOUNT, by
//! filesystem type as well as by path (`pcloudfs`, `macfuse`), which is the
//! other way a provider can present itself, and what the switcher asks through
//! `volumes::is_cloud_provider_mount`.
//!
//! The distinction is load-bearing rather than cosmetic: a folder is indexed at
//! local speed and a provider mount is not indexed at all, because every entry
//! there costs a round trip to the provider's daemon. Merging the two tables
//! means picking one of those answers for both.
//!
//! ## Why a provider is a type, not a string
//!
//! The eviction pair ("Make available offline" / "Remove download") works for
//! iCloud Drive and nothing else, and that limit is easy to lose track of at a
//! call site. [`CloudProvider::supports_eviction`] states it once, so a new
//! provider arriving here can't silently inherit actions it can't perform.
//!
//! ## Gotcha: this finds Drive's stream mode only
//!
//! Google Drive for desktop has two modes. In **stream** mode it lives under
//! `~/Library/CloudStorage/GoogleDrive-<account>/`, which is what this module
//! matches. In **mirror** mode the files are ordinary local files in a folder
//! the user picks (`~/My Drive` by default), indistinguishable from any other
//! directory by path alone. So a `None` from [`locate`] does NOT prove a path
//! is outside Google Drive. The Drive menu items deliberately don't rely on
//! this: they key off a resolved item ID instead (`google_drive/`).

use std::io;
use std::path::{Path, PathBuf};

use crate::volume::{VolumeId, cloud_account_volume_id, cloud_provider_volume_id};

/// Subdirectory under `$HOME` holding iCloud Drive's documents.
pub const ICLOUD_DRIVE_SUBPATH: &str = "Library/Mobile Documents/com~apple~CloudDocs";

/// Subdirectory under `$HOME` where macOS mounts third-party File Provider
/// cloud folders (Dropbox, Google Drive, OneDrive, Box, …).
pub const CLOUD_STORAGE_SUBPATH: &str = "Library/CloudStorage";

/// A cloud storage provider Cmdr recognizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudProvider {
    /// Apple's iCloud Drive, under `~/Library/Mobile Documents`.
    ICloudDrive,
    /// Google Drive for desktop in stream mode.
    GoogleDrive,
    /// Dropbox.
    Dropbox,
    /// Microsoft OneDrive, personal (`OneDrive`, `OneDrive-Personal`).
    OneDrive,
    /// Microsoft OneDrive for a work or school account, whose folder carries the
    /// organization's name (`OneDrive-<organization>`, `OneDrive-SharedLibraries-<organization>`
    /// for its SharePoint libraries), ❌ not the word "Business".
    OneDriveForBusiness,
    /// Box.
    Box,
    /// pCloud.
    PCloud,
    /// A provider we don't know by name, carrying the label parsed from its
    /// `CloudStorage` directory. Keeps an unrecognized provider a first-class
    /// cloud drive in the switcher instead of dropping it.
    Other(String),
}

impl CloudProvider {
    /// The name shown in the volume switcher.
    pub fn display_name(&self) -> &str {
        match self {
            Self::ICloudDrive => "iCloud Drive",
            Self::GoogleDrive => "Google Drive",
            Self::Dropbox => "Dropbox",
            Self::OneDrive => "OneDrive",
            Self::OneDriveForBusiness => "OneDrive for Business",
            Self::Box => "Box",
            Self::PCloud => "pCloud",
            Self::Other(name) => name,
        }
    }

    /// The provider's literal volume ID. Persisted in user state, so ❌ don't
    /// renumber these. A drive's ID is [`CloudDrive::volume_id`], which answers
    /// this one only for a drive that names no account (or personal OneDrive).
    pub fn volume_id(&self) -> VolumeId {
        cloud_provider_volume_id(match self {
            Self::ICloudDrive => "icloud",
            Self::GoogleDrive => "google-drive",
            Self::Dropbox => "dropbox",
            Self::OneDrive => "onedrive",
            Self::OneDriveForBusiness => "onedrive-business",
            Self::Box => "box",
            Self::PCloud => "pcloud",
            Self::Other(name) => name,
        })
    }

    /// Whether "Make available offline" / "Remove download" can work here.
    ///
    /// True for iCloud Drive alone. Those two route through
    /// `FileManager.evictUbiquitousItem` / `startDownloadingUbiquitousItem`,
    /// which accept URLs inside an iCloud container and reject everything else.
    /// A third-party provider's pin/unpin is a File Provider custom action
    /// reserved for the app that BUNDLES the extension, so Cmdr gets
    /// `NSFileProviderErrorProviderNotFound` if it tries. ❌ Don't widen this;
    /// `cloud_actions.rs` has the full story.
    pub fn supports_eviction(&self) -> bool {
        matches!(self, Self::ICloudDrive)
    }

    /// Whether the drive keeps a synced trash folder of its own that macOS names
    /// for its items, so an item can be trashed without leaving the drive.
    ///
    /// True for iCloud Drive alone: Finder trashes an iCloud item into
    /// `~/Library/Mobile Documents/.Trash`, where it stays in iCloud (an online-only
    /// one stays online-only) and shows in the Trash, and a plain rename there does
    /// the same (verified on macOS 27.2.1, Finder over AppleScript and an
    /// ad-hoc-signed probe app, 2026-12-18, cmdr-reports#166). ❌ False for the
    /// third-party providers: OneDrive's `<root>/.Trash` is an UNSYNCED trash, and
    /// an item moved there vanishes locally (2026-12-17, cmdr-reports#164).
    pub fn keeps_a_synced_trash(&self) -> bool {
        matches!(self, Self::ICloudDrive)
    }

    /// Whether deleting a file here leaves a copy the person can get back.
    ///
    /// Every provider listed by name keeps its own server-side trash for a
    /// while (Dropbox and Google Drive say 30 days), so a local delete inside
    /// their drive syncs as a delete and the file waits on the service. That is
    /// what lets `delete/cloud_trash.rs` route a trash into a permanent delete,
    /// and what the delete dialog's copy promises.
    ///
    /// ❌ False for [`Self::Other`] on purpose, and it is not a formality: a
    /// `CloudStorage` directory can belong to something that is not a cloud
    /// service at all. MacDroid publishes an Android phone as a File Provider
    /// (`CloudStorage/MacDroid-<device>/`), and a delete there is final. An
    /// unrecognized provider keeps the OS trash and its refusal, which loses
    /// nothing; promising recovery we can't deliver would.
    pub fn keeps_deleted_items_recoverable(&self) -> bool {
        match self {
            // iCloud Drive has Recently Deleted, though `cloud_trash.rs` leaves
            // it alone for its own reason: its synced trash takes an online-only
            // item without a download.
            Self::ICloudDrive
            | Self::GoogleDrive
            | Self::Dropbox
            | Self::OneDrive
            | Self::OneDriveForBusiness
            | Self::Box
            | Self::PCloud => true,
            Self::Other(_) => false,
        }
    }

    /// Identifies a provider from its `~/Library/CloudStorage` directory name,
    /// which macOS shapes as `<Provider>` or `<Provider>-<account>`.
    pub fn from_cloud_storage_dir(dir_name: &str) -> Option<Self> {
        if dir_name.is_empty() {
            return None;
        }
        if dir_name.starts_with("Dropbox") {
            return Some(Self::Dropbox);
        }
        if dir_name.starts_with("GoogleDrive") {
            return Some(Self::GoogleDrive);
        }
        if dir_name.starts_with("OneDrive") {
            // `OneDrive-Personal` is the personal account; a work or school one is named
            // for its organization (`OneDrive-<organization>`), its SharePoint libraries
            // `OneDrive-SharedLibraries-<organization>`.
            return Some(if matches!(dir_name, "OneDrive" | "OneDrive-Personal") {
                Self::OneDrive
            } else {
                Self::OneDriveForBusiness
            });
        }
        if dir_name.starts_with("Box") {
            return Some(Self::Box);
        }
        if dir_name.starts_with("pCloud") {
            return Some(Self::PCloud);
        }
        // Unknown provider: the segment before the account suffix is its name.
        let label = dir_name.split('-').next().unwrap_or(dir_name);
        Some(Self::Other(label.to_string()))
    }
}

/// One cloud drive: a provider, and for a `~/Library/CloudStorage` folder, which
/// account's. Two accounts of one provider (a personal and a work OneDrive, two
/// Google accounts) are two drives, each with its own switcher row and volume ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudDrive {
    /// Whose drive it is.
    pub provider: CloudProvider,
    /// The `CloudStorage` folder's name (`OneDrive-Personal`), `None` for iCloud Drive.
    folder: Option<String>,
}

impl CloudDrive {
    /// iCloud Drive, which has one drive per Mac account.
    pub fn icloud() -> Self {
        Self {
            provider: CloudProvider::ICloudDrive,
            folder: None,
        }
    }

    /// The drive a `~/Library/CloudStorage` folder holds, named `<Provider>` or
    /// `<Provider>-<account>`.
    pub fn from_cloud_storage_dir(dir_name: &str) -> Option<Self> {
        Some(Self {
            provider: CloudProvider::from_cloud_storage_dir(dir_name)?,
            folder: Some(dir_name.to_string()),
        })
    }

    /// The account the folder names after its provider (`Personal`, an organization,
    /// an email address), `None` for a folder that names only its provider.
    pub fn account(&self) -> Option<&str> {
        let folder = self.folder.as_deref()?;
        let (_provider, account) = folder.split_once('-')?;
        Some(account).filter(|account| !account.is_empty())
    }

    /// Whether this drive answers to its provider's literal ID: one that names no
    /// account, and OneDrive's personal one. Saved state (shortcuts, last paths)
    /// keys on those IDs from before drives were told apart by account.
    fn keeps_provider_id(&self) -> bool {
        match self.account() {
            None => true,
            Some(account) => matches!(
                (&self.provider, account),
                (CloudProvider::OneDrive, "Personal") | (CloudProvider::OneDriveForBusiness, "Business")
            ),
        }
    }

    /// The stable volume ID the switcher matches its checkmark on: the provider's
    /// literal ID ([`CloudProvider::volume_id`]), or one per account
    /// ([`cloud_account_volume_id`]), so two
    /// accounts never share a row. Persisted in user state.
    pub fn volume_id(&self) -> VolumeId {
        let provider_id = self.provider.volume_id();
        match (&self.folder, self.keeps_provider_id()) {
            (Some(folder), false) => cloud_account_volume_id(&provider_id, folder),
            _ => provider_id,
        }
    }

    /// The name the switcher shows: the provider's, with the account in parentheses
    /// when it has one (`OneDrive (Test Org AB)`, `Google Drive (test_user_1@example.com)`).
    /// A work OneDrive's SharePoint libraries read as `SharePoint (<organization>)`.
    pub fn name(&self) -> String {
        let Some(account) = self.account().filter(|_| !self.keeps_provider_id()) else {
            return self.provider.display_name().to_string();
        };
        match self.provider {
            CloudProvider::OneDriveForBusiness => match account.strip_prefix("SharedLibraries-") {
                Some(organization) => format!("SharePoint ({organization})"),
                None => format!("OneDrive ({account})"),
            },
            _ => format!("{} ({account})", self.provider.display_name()),
        }
    }
}

/// A path's cloud drive plus that drive's root folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudLocation {
    /// Whose drive it is, and which account's.
    pub drive: CloudDrive,
    /// The drive's root, NOT the path that was looked up.
    pub root: PathBuf,
}

/// Resolves `path` to the cloud drive containing it, if any.
///
/// Pure (compares paths, touches no disk) so it's cheap enough to call on every
/// navigation and unit-testable without a real cloud folder. `home` is passed in
/// rather than read from the environment for the same reason.
///
/// Matching is component-wise, so `com~apple~CloudDocsBackup` is not iCloud.
pub fn locate(home: &Path, path: &Path) -> Option<CloudLocation> {
    let icloud_root = home.join(ICLOUD_DRIVE_SUBPATH);
    if path.starts_with(&icloud_root) {
        return Some(CloudLocation {
            drive: CloudDrive::icloud(),
            root: icloud_root,
        });
    }

    // Third-party providers: ~/Library/CloudStorage/<provider-dir>/… The first
    // component under CloudStorage names the drive; everything deeper belongs to
    // that same drive. The container itself is not a cloud drive.
    let cloud_storage_root = home.join(CLOUD_STORAGE_SUBPATH);
    let relative = path.strip_prefix(&cloud_storage_root).ok()?;
    let provider_dir = relative.components().next()?.as_os_str().to_str()?;
    Some(CloudLocation {
        drive: CloudDrive::from_cloud_storage_dir(provider_dir)?,
        root: cloud_storage_root.join(provider_dir),
    })
}

/// Every cloud drive in the home folder `home`: iCloud Drive, then each account's folder
/// under [`CLOUD_STORAGE_SUBPATH`].
///
/// ❗ It comes back short, or empty, when a read fails, so a drive missing here is no proof
/// that it left. [`cloud_storage_drives`] tells the two apart. Blocking.
pub fn drives_in(home: &Path) -> Vec<CloudLocation> {
    let icloud_root = home.join(ICLOUD_DRIVE_SUBPATH);
    let icloud = icloud_root.exists().then(|| CloudLocation {
        drive: CloudDrive::icloud(),
        root: icloud_root,
    });
    let (storage, _failed) = read_storage(&home.join(CLOUD_STORAGE_SUBPATH));
    icloud.into_iter().chain(storage).collect()
}

/// The drives in the `CloudStorage` folder at `storage`, one per account's folder. One that
/// can't be read yet (its provider's extension is still switched off) isn't among them.
/// Blocking.
///
/// # Errors
///
/// `storage` couldn't be listed to its end: `NotFound` before the first provider ever ran.
pub fn cloud_storage_drives(storage: &Path) -> io::Result<Vec<CloudLocation>> {
    match read_storage(storage) {
        (drives, None) => Ok(drives),
        (_short, Some(error)) => Err(error),
    }
}

/// The drives read from `storage`, and what ended the reading early, if anything did.
fn read_storage(storage: &Path) -> (Vec<CloudLocation>, Option<io::Error>) {
    let mut drives = Vec::new();
    let entries = match crate::dir_read::read_dir(storage) {
        Ok(entries) => entries,
        Err(error) => return (drives, Some(error)),
    };
    for entry in entries {
        let root = match entry {
            Ok(entry) => entry.path(),
            Err(error) => return (drives, Some(error)),
        };
        if !root.is_dir() {
            continue;
        }
        let name = root.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        // One drive per account: two OneDrive or Google accounts are two.
        if let Some(drive) = CloudDrive::from_cloud_storage_dir(name) {
            drives.push(CloudLocation { drive, root });
        }
    }
    (drives, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestDir;

    #[test]
    fn a_home_lists_icloud_and_each_accounts_folder() {
        let home = TestDir::new("cloud-drives-in-home");
        let ids = |drives: Vec<CloudLocation>| {
            let mut ids: Vec<String> = drives.iter().map(|found| found.drive.volume_id().to_string()).collect();
            ids.sort();
            ids
        };
        assert!(drives_in(&home).is_empty(), "no provider ever ran here");

        std::fs::create_dir_all(home.join(ICLOUD_DRIVE_SUBPATH)).expect("iCloud Drive");
        let storage = home.join(CLOUD_STORAGE_SUBPATH);
        std::fs::create_dir_all(storage.join("OneDrive-Personal")).expect("a provider's folder");
        std::fs::write(storage.join("Dropbox"), "").expect("a plain file");
        let found = drives_in(&home);
        assert!(
            found
                .iter()
                .any(|drive| drive.root == storage.join("OneDrive-Personal"))
        );
        assert_eq!(ids(found), ["cloud-icloud", "cloud-onedrive"], "a file is no drive");
    }

    /// "No provider ever ran" and "couldn't read" aren't "no drives".
    #[test]
    fn a_storage_folder_that_cannot_be_listed_says_so() {
        let home = TestDir::new("cloud-storage-missing");
        let missing = cloud_storage_drives(&home.join(CLOUD_STORAGE_SUBPATH));
        assert_eq!(missing.expect_err("nothing to list").kind(), io::ErrorKind::NotFound);
    }

    fn home() -> PathBuf {
        PathBuf::from("/Users/test")
    }

    fn provider_of(path: &str) -> Option<CloudProvider> {
        locate(&home(), crate::native_text::os_path(path)).map(|found| found.drive.provider)
    }

    #[test]
    fn icloud_matches_its_container_and_everything_under_it() {
        let icloud = "/Users/test/Library/Mobile Documents/com~apple~CloudDocs";
        assert_eq!(provider_of(icloud), Some(CloudProvider::ICloudDrive));
        assert_eq!(
            provider_of(&format!("{icloud}/Projects/notes.md")),
            Some(CloudProvider::ICloudDrive)
        );
    }

    #[test]
    fn third_party_providers_resolve_from_their_cloudstorage_directory() {
        assert_eq!(
            provider_of("/Users/test/Library/CloudStorage/GoogleDrive-test_user_1@example.com/My Drive/x"),
            Some(CloudProvider::GoogleDrive)
        );
        assert_eq!(
            provider_of("/Users/test/Library/CloudStorage/Dropbox/Work/report.pdf"),
            Some(CloudProvider::Dropbox)
        );
        assert_eq!(
            provider_of("/Users/test/Library/CloudStorage/OneDrive-Personal/x"),
            Some(CloudProvider::OneDrive)
        );
        assert_eq!(
            provider_of("/Users/test/Library/CloudStorage/OneDrive-Business/x"),
            Some(CloudProvider::OneDriveForBusiness)
        );
        // A work account's folder carries its organization, not the word "Business".
        assert_eq!(
            provider_of("/Users/test/Library/CloudStorage/OneDrive-Test Org AB/x"),
            Some(CloudProvider::OneDriveForBusiness)
        );
    }

    #[test]
    fn an_unknown_provider_keeps_its_directory_label() {
        assert_eq!(
            provider_of("/Users/test/Library/CloudStorage/Fastmail-me@fastmail.com/x"),
            Some(CloudProvider::Other("Fastmail".to_string()))
        );
    }

    #[test]
    fn non_cloud_paths_and_the_bare_container_resolve_to_nothing() {
        assert_eq!(provider_of("/"), None);
        assert_eq!(provider_of("/Users/test/Documents"), None);
        assert_eq!(provider_of("/Volumes/External/photos"), None);
        assert_eq!(provider_of("/Users/test/Library/CloudStorage"), None);
        // A sibling sharing a name prefix must not match: comparison is component-wise.
        assert_eq!(
            provider_of("/Users/test/Library/Mobile Documents/com~apple~CloudDocsBackup"),
            None
        );
    }

    /// Drive's mirror mode puts real files outside `CloudStorage`, so a path
    /// lookup can't see them. Pinned so nobody "fixes" the Drive menu items to
    /// gate on this.
    #[test]
    fn mirror_mode_google_drive_is_invisible_to_a_path_lookup() {
        assert_eq!(provider_of("/Users/test/My Drive/report.pdf"), None);
    }

    #[test]
    fn the_root_is_the_drive_root_not_the_looked_up_path() {
        let found = locate(
            &home(),
            Path::new("/Users/test/Library/CloudStorage/Dropbox/Work/2026/report.pdf"),
        )
        .expect("Dropbox match");
        assert_eq!(found.root, PathBuf::from("/Users/test/Library/CloudStorage/Dropbox"));
        assert_eq!(found.drive.name(), "Dropbox");
        assert_eq!(found.drive.volume_id().as_str(), "cloud-dropbox");
    }

    fn drive(folder: &str) -> CloudDrive {
        CloudDrive::from_cloud_storage_dir(folder).expect("a cloud folder")
    }

    /// The reported bug: a personal and a work OneDrive, and two Google accounts,
    /// each collapsed into one switcher row because they shared a provider's ID.
    #[test]
    fn each_account_is_its_own_drive() {
        let personal = drive("OneDrive-Personal");
        let work = drive("OneDrive-Test Org AB");
        let libraries = drive("OneDrive-SharedLibraries-Test Org AB");
        let ids = [personal.volume_id(), work.volume_id(), libraries.volume_id()];
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 3, "{ids:?}");

        let google_a = drive("GoogleDrive-test_user_1@example.com");
        let google_b = drive("GoogleDrive-test_user_2@example.com");
        assert_ne!(google_a.volume_id(), google_b.volume_id());
        assert_eq!(google_a.name(), "Google Drive (test_user_1@example.com)");
    }

    /// Saved shortcuts and last paths key on the provider IDs from before accounts
    /// were told apart, so the drives that had them keep them.
    #[test]
    fn an_account_less_folder_and_personal_onedrive_keep_the_provider_id() {
        assert_eq!(drive("Dropbox").volume_id().as_str(), "cloud-dropbox");
        assert_eq!(drive("OneDrive-Personal").volume_id().as_str(), "cloud-onedrive");
        assert_eq!(drive("OneDrive-Personal").name(), "OneDrive");
        assert_eq!(CloudDrive::icloud().volume_id().as_str(), "cloud-icloud");
    }

    #[test]
    fn an_account_drive_is_a_cloud_id_named_for_its_account() {
        let work = drive("OneDrive-Test Org AB");
        assert_eq!(work.provider, CloudProvider::OneDriveForBusiness);
        assert_eq!(work.name(), "OneDrive (Test Org AB)");
        assert_eq!(
            crate::volume::VolumeScheme::of(work.volume_id().as_str()),
            crate::volume::VolumeScheme::Cloud
        );
        assert!(
            work.volume_id().as_str().starts_with("cloud-onedrive-test-org-ab-"),
            "{}",
            work.volume_id()
        );
        assert_eq!(
            drive("OneDrive-SharedLibraries-Test Org AB").name(),
            "SharePoint (Test Org AB)"
        );
    }

    /// The invariant the whole enum exists to hold: eviction is iCloud's alone.
    #[test]
    fn only_icloud_supports_eviction() {
        assert!(CloudProvider::ICloudDrive.supports_eviction());
        for provider in [
            CloudProvider::GoogleDrive,
            CloudProvider::Dropbox,
            CloudProvider::OneDrive,
            CloudProvider::OneDriveForBusiness,
            CloudProvider::Box,
            CloudProvider::PCloud,
            CloudProvider::Other("Whatever".to_string()),
        ] {
            assert!(
                !provider.supports_eviction(),
                "{provider:?} must not offer the eviction pair"
            );
        }
    }

    /// A third-party provider's own trash folder is unsynced, so a trash route
    /// there would be a delete; only iCloud's syncs.
    #[test]
    fn only_icloud_keeps_a_synced_trash() {
        assert!(CloudProvider::ICloudDrive.keeps_a_synced_trash());
        for provider in [
            CloudProvider::GoogleDrive,
            CloudProvider::Dropbox,
            CloudProvider::OneDrive,
            CloudProvider::OneDriveForBusiness,
            CloudProvider::Box,
            CloudProvider::PCloud,
            CloudProvider::Other("Whatever".to_string()),
        ] {
            assert!(!provider.keeps_a_synced_trash(), "{provider:?}");
        }
    }
}
