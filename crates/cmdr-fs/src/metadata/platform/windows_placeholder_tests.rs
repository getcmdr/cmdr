//! An online-only file, as OneDrive leaves one, wears attributes and stays in the cloud. The sync
//! folder is real, and no provider runs behind it: whatever asks for the file's bytes fails.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::MetadataExt as _;
use std::path::Path;

use windows_sys::Win32::Storage::CloudFilters::{
    CF_CREATE_FLAG_NONE, CF_FS_METADATA, CF_HYDRATION_POLICY, CF_HYDRATION_POLICY_FULL,
    CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC, CF_PLACEHOLDER_CREATE_INFO, CF_POPULATION_POLICY,
    CF_POPULATION_POLICY_ALWAYS_FULL, CF_REGISTER_FLAG_NONE, CF_SYNC_POLICIES, CF_SYNC_REGISTRATION,
    CfCreatePlaceholders, CfRegisterSyncRoot, CfUnregisterSyncRoot,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_BASIC_INFO};

use crate::metadata::{remove_xattr_at, set_xattr_at, xattr_at, xattr_names_at};
use crate::testing::TestDir;

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

/// A sync folder, unregistered on drop.
struct SyncFolder(Vec<u16>);

impl SyncFolder {
    fn at(folder: &Path) -> Self {
        let path = wide(folder.as_os_str());
        let (name, version) = (wide("Cmdr test".as_ref()), wide("1".as_ref()));
        let registration = CF_SYNC_REGISTRATION {
            StructSize: u32::try_from(size_of::<CF_SYNC_REGISTRATION>()).unwrap(),
            ProviderName: name.as_ptr(),
            ProviderVersion: version.as_ptr(),
            ..Default::default()
        };
        let policies = CF_SYNC_POLICIES {
            StructSize: u32::try_from(size_of::<CF_SYNC_POLICIES>()).unwrap(),
            Hydration: CF_HYDRATION_POLICY {
                Primary: CF_HYDRATION_POLICY_FULL,
                Modifier: 0,
            },
            Population: CF_POPULATION_POLICY {
                Primary: CF_POPULATION_POLICY_ALWAYS_FULL,
                Modifier: 0,
            },
            ..Default::default()
        };
        // SAFETY: every pointer is to a live, NUL-terminated string or a live struct of the size it
        // states, and the call only reads them.
        let registered = unsafe {
            CfRegisterSyncRoot(
                path.as_ptr(),
                &raw const registration,
                &raw const policies,
                CF_REGISTER_FLAG_NONE,
            )
        };
        assert_eq!(registered, 0, "a sync folder, got {registered:#x}");
        Self(path)
    }

    /// An online-only file of 1,000 bytes.
    fn online_only(&self, name: &str) {
        let name = wide(name.as_ref());
        let identity = 1u8;
        let mut file = CF_PLACEHOLDER_CREATE_INFO {
            RelativeFileName: name.as_ptr(),
            FsMetadata: CF_FS_METADATA {
                BasicInfo: FILE_BASIC_INFO {
                    FileAttributes: 0x80,
                    ..Default::default()
                },
                FileSize: 1_000,
            },
            FileIdentity: (&raw const identity).cast::<c_void>(),
            FileIdentityLength: 1,
            Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
            Result: 0,
            CreateUsn: 0,
        };
        let mut made = 0;
        // SAFETY: the folder's path is NUL-terminated, `file` is one live entry whose pointers
        // outlive the call, and `made` is a live out-param.
        let created =
            unsafe { CfCreatePlaceholders(self.0.as_ptr(), &raw mut file, 1, CF_CREATE_FLAG_NONE, &raw mut made) };
        assert_eq!((created, file.Result, made), (0, 0, 1), "an online-only file");
    }
}

impl Drop for SyncFolder {
    fn drop(&mut self) {
        // SAFETY: the NUL-terminated path this registered.
        unsafe { CfUnregisterSyncRoot(self.0.as_ptr()) };
    }
}

#[test]
fn an_online_only_files_attributes_never_download_it() {
    let dir = TestDir::new("windows_xattrs_online_only");
    let folder = dir.join("synced");
    std::fs::create_dir(&folder).unwrap();
    let synced = SyncFolder::at(&folder);
    synced.online_only("photo.jpg");
    let file = folder.join("photo.jpg");
    let is_online_only =
        || std::fs::symlink_metadata(&file).unwrap().file_attributes() & FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS != 0;
    assert!(is_online_only());
    assert!(std::fs::read(&file).is_err(), "nobody is there to download it");

    let tags = "com.apple.metadata:_kMDItemUserTags".as_ref();
    assert!(xattr_names_at(&file).unwrap().is_empty());
    assert_eq!(xattr_at(&file, tags).unwrap(), None);
    set_xattr_at(&file, tags, b"red").expect("a tag needs none of its bytes");
    assert_eq!(xattr_names_at(&file).unwrap(), [tags]);
    assert_eq!(xattr_at(&file, tags).unwrap().as_deref(), Some(&b"red"[..]));
    remove_xattr_at(&file, tags).unwrap();
    assert!(is_online_only(), "still only in the cloud");
}
