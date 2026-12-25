//! The local disk on Windows: a drive (`C:/`) or a UNC share (`//server/share/`), one volume
//! each (plan D1), over `std::fs` through each path's `\\?\` form (`paths.rs`).
//!
//! The sibling of `LocalPosixVolume`, not a Windows arm inside it. Byte movement (the read
//! stream, ranged reads, the durable streamed write) is `crate::streams`, shared with it.
//! What's real and what's waiting is listed by name in the windows-port plan, § "Windows build
//! state", and each capability this volume doesn't answer yet keeps the trait's conservative
//! default: a symlink, xattrs, metadata, and a write-access probe are "not supported" rather
//! than a guess.

pub(crate) mod links;
pub(crate) mod paths;
pub mod recycle_bin;
pub(crate) mod rename;
mod scan;
mod write_access;

use std::borrow::Cow;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, NotAnAppPath};
use cmdr_fs::dir_read::hidden_loops::refuse_acting_through;
use cmdr_fs::durable::DeviceBarriers;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::file_identity::{FileId, Follow, NodeStat};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{
    AttributeModelAnswer, AttributeState, AttributeWriteError, CarriedMetadata, MetadataCaps, MetadataClasses,
    MetadataReport, Unblock,
};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{
    BatchScanResult, CopyScanResult, EntryKind, ListingProgress, MountClass, MutationEvent, NodeIdentity, Presence,
    ScanBoundary, ScanConflict, SourceItemInfo, SourceVersion, SpaceInfo, StreamLength, StreamWriteProgress,
    StreamWritten, SupportedDates, UnicodeForms, Volume, VolumeError, VolumeId, VolumeReadStream, WatchCoverage,
    WriteAccess, WriteMode,
};
use tokio::task::spawn_blocking;

pub use write_access::write_access_of;

use super::anchor::anchor_under;
use crate::reading::{
    LinkFollow, ListingDir, ListingTally, Named, Pick, Row, list_reporting_progress, single_entry, supported_dates_of,
    unicode_forms_of,
};
use crate::space::{get_space_info_for_path, live_space_info_for_path, space_info_at_nearest_folder};
pub use links::{LocalLink, remove_leaf};
use paths::{app_of, native_of, not_an_app_path};
use rename::rename_native_exclusive;
pub use rename::{rename_local_exclusive, rename_local_exclusive_at};

/// A volume backed by a local Windows filesystem (NTFS, ReFS, FAT, exFAT), rooted at a drive
/// or a UNC share. It takes and hands back app paths (`C:/Users/test_user_1`), never `\`.
pub struct LocalWindowsVolume {
    name: String,
    /// The app path of the root: `C:/`, `//server/share/`, or a folder under one.
    root: AppPathBuf,
    /// The mount this volume sits on, which decides whether a drive index can serve it.
    mount: MountClass,
    /// The app around this volume: the pane listings a mutation patches and the name order
    /// its listings come back in. ❗ A required argument, never a default (as for
    /// `LocalPosixVolume`).
    host: VolumeHost,
    /// The syncs this volume's finished writes still owe, run on an interval and by
    /// [`Volume::flush_writes`] (`crate::streams`). Shared with the blocking threads each
    /// write syncs on. `FlushFileBuffers` empties the drive's cache itself, so no device
    /// barrier follows it here.
    barriers: Arc<DeviceBarriers>,
    /// Handed to every `list_directory` tally: see [`Self::with_listing_hook`].
    #[cfg(any(test, feature = "testing"))]
    listing_hook: Option<crate::reading::ListingHook>,
}

/// A path this volume answers for: its app path, and the verbatim path the OS opens.
struct Located {
    app: AppPathBuf,
    os: PathBuf,
}

impl Located {
    fn error(&self, err: &io::Error) -> VolumeError {
        Named::new(self.app.wire().into_owned()).error(err)
    }
}

impl LocalWindowsVolume {
    /// A volume for a folder on a local disk. `root` is a native path, spelled either way
    /// (`C:\x` or the app path's `C:/x`), with its 8.3 short names expanded (a listing never
    /// shows one, so a row would never sit under a short root).
    pub fn local_folder(name: impl Into<String>, root: impl Into<PathBuf>, host: VolumeHost) -> Self {
        Self::on_mount(name, root, MountClass::LocalDisk, host)
    }

    /// A volume rooted at a mount, with the [`MountClass`] its registration found. A root
    /// holding an 8.3 short name is spelled long, since a listing never shows one; only such
    /// a root reads the disk here (`super::short_names`).
    ///
    /// # Panics
    ///
    /// On a root the native row door refuses: empty, or holding a `..`. For a test's root; a
    /// root the mount table reported goes through [`Self::try_on_mount`], which refuses instead.
    pub fn on_mount(name: impl Into<String>, root: impl Into<PathBuf>, mount: MountClass, host: VolumeHost) -> Self {
        let root_os: PathBuf = root.into();
        Self::try_on_mount(name, &root_os, mount, host)
            .unwrap_or_else(|why| panic!("a volume root is empty or holds a `..` ({why:?}): {root_os:?}"))
    }

    /// [`Self::on_mount`] for a root the mount table reported: the registry's door.
    ///
    /// # Errors
    ///
    /// The native row door's refusal of an empty root or one holding a `..`: the registry
    /// drops such a volume and logs why, ❌ never a panic from a mount-table root.
    pub fn try_on_mount(
        name: impl Into<String>,
        root: &Path,
        mount: MountClass,
        host: VolumeHost,
    ) -> Result<Self, NotAnAppPath> {
        let root = super::short_names::long_root(root.to_path_buf(), cmdr_fs::app_path::expand_short_names);
        Ok(Self::on_mount_at(name, root_app(&root)?, mount, host))
    }

    /// [`Self::local_folder`] at an app path.
    pub fn local_folder_at(name: impl Into<String>, root: AppPathBuf, host: VolumeHost) -> Self {
        Self::on_mount_at(name, root, MountClass::LocalDisk, host)
    }

    /// [`Self::on_mount`] at an app path. A root no OS call can open (a POSIX `/`) makes every
    /// call refuse typed, ❌ never a guess at a drive.
    pub fn on_mount_at(name: impl Into<String>, root: AppPathBuf, mount: MountClass, host: VolumeHost) -> Self {
        Self {
            name: name.into(),
            root,
            mount,
            host,
            barriers: Arc::new(DeviceBarriers::new()),
            #[cfg(any(test, feature = "testing"))]
            listing_hook: None,
        }
    }

    /// This volume with `hook` run on the lister's thread after each entry a
    /// `list_directory` counts, as `LocalPosixVolume::with_listing_hook`.
    #[cfg(any(test, feature = "testing"))]
    pub fn with_listing_hook(mut self, hook: crate::reading::ListingHook) -> Self {
        self.listing_hook = Some(hook);
        self
    }

    /// A caller's path as this volume's absolute app path and the OS's path for it
    /// (`super::anchor::anchor_under`).
    ///
    /// # Errors
    ///
    /// The typed refusal as an `io::Error` (`paths.rs`): a `..`, a path no OS call opens (a byte
    /// escape, which no Windows name holds), and a name holding `:`. A unit escape (an unpaired
    /// surrogate) decodes to the name it stands for.
    fn locate(&self, path: &AppPath) -> io::Result<Located> {
        let app = anchor_under(&self.root, path).map_err(not_an_app_path)?;
        let os = native_of(&app)?;
        Ok(Located { app, os })
    }

    /// [`Self::locate`], with a refusal named after the path as the caller spelled it.
    fn located(&self, path: &AppPath) -> Result<Located, VolumeError> {
        self.locate(path)
            .map_err(|e| Named::new(path.wire().into_owned()).error(&e))
    }

    /// One source's walk for the shared copy scan (`crate::copy_scan`): its `\\?\` path, the
    /// caller's app path for the recorder, and the real sidecar rule (Windows keeps none, so
    /// it never matches).
    fn subtree(&self, path: &AppPath) -> Result<crate::copy_scan::Subtree, VolumeError> {
        let at = self.located(path)?;
        Ok(crate::copy_scan::Subtree {
            os: at.os,
            as_called: path.to_owned(),
            sidecars: cmdr_fs::apple_double::SidecarRule::new(),
        })
    }
}

/// The [`NodeIdentity`] a file id and a creation time make (`NodeIdentity::from_parts`):
/// `None` without either.
fn node_identity_of(id: Option<FileId>, born: Option<std::time::SystemTime>) -> Option<NodeIdentity> {
    NodeIdentity::from_parts(id?, born?)
}

/// The app path of an old-form constructor's native root; a root that isn't one (a POSIX `/`)
/// keeps its text at the native row door, so every call refuses it typed.
///
/// # Errors
///
/// An empty root or one holding a `..`, which the row door refuses.
fn root_app(root: &Path) -> Result<AppPathBuf, NotAnAppPath> {
    AppPathBuf::from_native(root).or_else(|_| AppPathBuf::from_native_row(root))
}

/// What "Change attributes" offers on a Windows path: the four DOS attributes on NTFS, ReFS,
/// FAT, and exFAT (`crate::attributes::model_for`). The probe gives no read-only flag, so a
/// read-only drive offers them and each write meets the refusal, a counted skip. Blocking.
fn attribute_model_at(path: &Path) -> AttributeModelAnswer {
    let raw_type = crate::filesystem_kind::detect_filesystem_for_path(path).raw_type;
    crate::attributes::model_for(raw_type.as_deref(), false, crate::attributes::HostOs::Windows)
}

/// Runs `body` on the blocking pool; a `Volume` method runs on its caller's runtime.
async fn blocking<T: Send + 'static>(what: &'static str, body: impl FnOnce() -> T + Send + 'static) -> T {
    spawn_blocking(body)
        .await
        .unwrap_or_else(|_| panic!("spawn_blocking {what} closure doesn't panic and the task is uncancelable"))
}

impl LocalWindowsVolume {
    /// Both listings' body: `list_directory`'s with `Pick::ByFilesystem`, the refresh's with
    /// `Pick::Refresh`.
    fn list_through<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        pick: Pick,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        let at = match self.located(path) {
            Ok(at) => at,
            Err(e) => return Box::pin(async move { Err(e) }),
        };
        let is_volume_root = at.app == self.root;
        #[cfg(any(test, feature = "testing"))]
        let tally = Arc::new(ListingTally::with_hook(self.listing_hook.clone()));
        #[cfg(not(any(test, feature = "testing")))]
        let tally = Arc::new(ListingTally::default());
        let named = Named::new(at.app.wire().into_owned());
        let dir = ListingDir::new(
            Cow::Owned(at.os),
            Some(Cow::Owned(at.app)),
            LinkFollow::of(self.host.listings()),
        );
        Box::pin(list_reporting_progress(
            dir,
            named,
            is_volume_root,
            self.host.clone(),
            tally,
            on_progress,
            pick,
        ))
    }
}

impl Volume for LocalWindowsVolume {
    fn name(&self) -> &str {
        &self.name
    }

    fn root(&self) -> &AppPath {
        &self.root
    }

    fn rerooted(&self, new_root: &AppPath) -> Option<Arc<dyn Volume>> {
        let new_root = new_root
            .to_canonical()
            .map_or_else(|_| new_root.to_owned(), Cow::into_owned);
        Some(Arc::new(LocalWindowsVolume::on_mount_at(
            self.name.clone(),
            new_root,
            self.mount,
            self.host.clone(),
        )))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_through(path, on_progress, Pick::ByFilesystem)
    }

    /// The listing, with the files whose find data may lag re-read by handle (#1387): every
    /// entry's in a small folder, the most recently written files' in a big one
    /// (`reading/platform/windows.rs`, `refresh_entries`).
    fn list_directory_for_refresh<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_through(path, None, Pick::Refresh)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        let follow = LinkFollow::of(self.host.listings());
        Box::pin(blocking("metadata", move || {
            let at = at?;
            let row = Row::of(&at.os, Some(&at.app)).map_err(cmdr_fs::entry::NotARow::into_volume_error)?;
            single_entry(&at.os, row, &follow).map_err(|e| at.error(&e))
        }))
    }

    fn presence<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Presence> + Send + 'a>> {
        // Only "not found" is a definite miss: a sharing violation, an access refusal, a dead
        // share, or a path the OS can't be handed say nothing about the path.
        let at = self.locate(path);
        Box::pin(blocking("presence", move || {
            match at.and_then(|at| std::fs::symlink_metadata(at.os)) {
                Ok(_) => Presence::Present,
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                    Presence::Absent
                }
                Err(_) => Presence::Unknown,
            }
        }))
    }

    fn is_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        Box::pin(blocking("is_directory", move || {
            let at = at?;
            let stat = NodeStat::lstat(&at.os).map_err(|e| at.error(&e))?;
            Ok(stat.metadata().is_dir())
        }))
    }

    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        Box::pin(blocking("entry_kind", move || {
            let at = at?;
            let stat = NodeStat::lstat(&at.os).map_err(|e| at.error(&e))?;
            let file_type = stat.metadata().file_type();
            Ok(if file_type.is_symlink() {
                EntryKind::Symlink
            } else if file_type.is_dir() {
                // As `LocalPosixVolume::entry_kind`: a mapped drive or UNC path calls a link a
                // folder, and one that leads back up its own path can be proven to be one.
                if cmdr_fs::dir_read::hidden_loops::leads_back_to(&at.os).is_some() {
                    EntryKind::Symlink
                } else {
                    EntryKind::Directory
                }
            } else {
                EntryKind::File
            })
        }))
    }

    /// The node at `path`, the link itself when it's one: its file id through a handle
    /// (`FileId::read_at`, the NTFS file reference, whose sequence number moves when a record
    /// is reused) and its creation time. `Ok(None)` where the id doesn't fit the 64 bits a
    /// `NodeIdentity` keeps (a ReFS id) or the filesystem keeps no creation time.
    fn node_identity<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<NodeIdentity>, VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        Box::pin(blocking("node_identity", move || {
            let at = at?;
            let born = std::fs::symlink_metadata(&at.os)
                .map_err(|e| at.error(&e))?
                .created()
                .ok();
            let id = FileId::read_at(&at.os, Follow::NotLinks).map_err(|e| at.error(&e))?;
            Ok(node_identity_of(id, born))
        }))
    }

    /// The node a walk reaches at `path`, through every link and junction on the way: its
    /// file id through a handle that follows them (`FileId::at`).
    fn reached_node<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<FileId>> + Send + 'a>> {
        let at = self.locate(path).ok();
        Box::pin(blocking("reached_node", move || {
            cmdr_fs::dir_read::hidden_loops::reached_node(&at?.os)
        }))
    }

    /// The path the OS gives back for a handle that follows every link and junction.
    fn resolved_path<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<AppPathBuf>> + Send + 'a>> {
        let at = self.locate(path).ok();
        Box::pin(blocking("resolved_path", move || {
            app_of(&cmdr_fs::disk::canonicalize(&at?.os).ok()?).ok()
        }))
    }

    fn notify_mutation<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        parent_path: &'a AppPath,
        mutation: MutationEvent,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            match self.locate(parent_path) {
                Ok(at) => {
                    // The listing host hears of the folder by its app path.
                    crate::mutation::patch_after_local_mutation(
                        self.host.listings(),
                        volume_id,
                        &at.app,
                        &ListingDir::new(
                            Cow::Owned(at.os),
                            Some(Cow::Borrowed(&at.app)),
                            LinkFollow::of(self.host.listings()),
                        ),
                        mutation,
                    );
                }
                Err(e) => log::warn!(
                    "notify_mutation: no local path for {}: {e}",
                    LogPrivate::path(parent_path)
                ),
            }
        })
    }

    /// A drive or share folder is on disk, so the app's `ReadDirectoryChangesW` watch arms on
    /// it (`file_system/watcher/notify_stream.rs`). What it covers is decided there, per drive
    /// kind, when it arms (`watcher.rs::coverage_for_watched_path`).
    fn can_watch_listings(&self) -> bool {
        true
    }

    /// The host's answer for the folder, asked in the app spelling the listing cache keys on
    /// (`C:/x`), as `notify_mutation` patches it. A path this volume can't place has no watch.
    fn listing_watch_coverage(&self, path: &AppPath) -> WatchCoverage {
        match self.locate(path) {
            Ok(at) => self.host.listings().local_watch_coverage(&at.app),
            Err(_) => WatchCoverage::None,
        }
    }

    fn local_path(&self) -> Option<AppPathBuf> {
        Some(self.root.clone())
    }

    /// A symlink's or a junction's target as stored (`links.rs`); a cloud placeholder or an
    /// app execution alias is the item itself, so `Ok(None)`.
    fn read_link_target<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<PathBuf>, VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        Box::pin(blocking("read_link_target", move || {
            let at = at?;
            links::read_link_at(&at.os).unwrap_or_else(|e| Err(at.error(&e)))
        }))
    }

    /// The trait's gate; the drive has the last word (`create_symlink` answers `NotSupported`
    /// without Developer Mode, or on FAT and exFAT).
    fn can_hold_links(&self) -> bool {
        true
    }

    /// A file or folder symlink by what `target` names now (`links.rs`), stored verbatim.
    /// ❗ Never elevates: no privilege to make links is `PermissionDenied` carrying
    /// `ERROR_PRIVILEGE_NOT_HELD`, which the engine reports as `LinksNeedDeveloperMode`; a
    /// filesystem without links is `NotSupported` (`LinksNotSupported`).
    fn create_symlink<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        let target = target.to_path_buf();
        let barriers = Arc::clone(&self.barriers);
        Box::pin(blocking("create_symlink", move || {
            let at = at?;
            links::create_symlink_at(&at.os, &target).map_err(|e| {
                if links::needs_link_privilege(e.raw_os_error()) {
                    VolumeError::PermissionDenied {
                        path: at.app.wire().into_owned(),
                        raw_os_error: e.raw_os_error(),
                    }
                } else if links::holds_no_links(e.raw_os_error()) {
                    VolumeError::NotSupported
                } else {
                    at.error(&e)
                }
            })?;
            // It has no bytes to sync, but the next flush answers for its entry too.
            if let Some(parent) = at.os.parent() {
                barriers.owe_dir(parent);
            }
            Ok(())
        }))
    }

    fn create_file<'a>(
        &'a self,
        path: &'a AppPath,
        content: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        let content = content.to_vec();
        Box::pin(blocking("create_file", move || -> Result<(), VolumeError> {
            use std::io::Write;
            let at = at?;
            // `create_new` is the no-clobber contract (`CREATE_NEW`): an existing name is
            // `AlreadyExists`, never a truncated file.
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&at.os)
                .map_err(|e| at.error(&e))?;
            file.write_all(&content).map_err(|e| at.error(&e))
        }))
    }

    fn create_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        Box::pin(blocking("create_dir", move || {
            let at = at?;
            std::fs::create_dir(&at.os).map_err(|e| at.error(&e))
        }))
    }

    /// A FILE's read-only attribute (Windows' Locked) as `clear_blockers` clears it, never
    /// through a link. Only a reversal or a consented move asks (`Volume::clear_blockers`).
    fn clear_blockers<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Unblock> + Send + 'a>> {
        let at = self.locate(path);
        Box::pin(blocking("clear_blockers", move || match at {
            Ok(at) => cmdr_fs::metadata::clear_blockers(&at.os),
            Err(_) => Unblock::NothingToClear,
        }))
    }

    /// The four DOS attributes, on NTFS, ReFS, FAT, and exFAT (`crate::attributes`).
    fn supports_attribute_changes(&self) -> bool {
        true
    }

    fn attribute_model_at<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = AttributeModelAnswer> + Send + 'a>> {
        Box::pin(crate::attributes::model_on_pool(
            self.located(path).map(|at| at.os),
            attribute_model_at,
        ))
    }

    fn read_attributes<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, VolumeError>> + Send + 'a>> {
        Box::pin(crate::attributes::read_on_pool(self.located(path).map(|at| at.os)))
    }

    fn write_attributes<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a AttributeState,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, AttributeWriteError>> + Send + 'a>> {
        Box::pin(crate::attributes::write_on_pool(
            self.located(path).map(|at| at.os),
            *target,
        ))
    }

    /// A folder's Hidden attribute (its read-only bit is Explorer's customization marker, so
    /// never Locked), the one class a folder reports beyond its listing entry here
    /// (`crate::item_metadata`, shared with the POSIX sibling).
    fn folder_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        wanted: MetadataClasses,
    ) -> Pin<Box<dyn Future<Output = CarriedMetadata> + Send + 'a>> {
        let at = self.locate(path);
        Box::pin(async move {
            let Ok(at) = at else {
                return CarriedMetadata::default();
            };
            if wanted
                .intersection(MetadataClasses::XATTRS | MetadataClasses::FLAGS)
                .is_empty()
            {
                return CarriedMetadata::default();
            }
            blocking("folder_metadata", move || {
                crate::item_metadata::folder_metadata_at(&at.os, wanted)
            })
            .await
        })
    }

    /// The dates in one `SetFileInformationByHandle`, then Hidden and a file's Locked (its
    /// read-only attribute) in one `SetFileAttributesW`, last. A mode or an xattr answers
    /// `NotApplicable` (`cmdr_fs::metadata`'s Windows arm).
    fn apply_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        carried: &'a CarriedMetadata,
        modified: Option<std::time::SystemTime>,
    ) -> Pin<Box<dyn Future<Output = MetadataReport> + Send + 'a>> {
        let at = self.locate(path);
        let carried = carried.clone();
        Box::pin(blocking("apply_metadata", move || match at {
            Ok(at) => crate::item_metadata::apply_metadata_at(&at.os, &carried, modified),
            // A path this volume can't place holds nothing it was handed.
            Err(_) => MetadataReport::none_applicable(&carried, modified),
        }))
    }

    /// [`cmdr_fs::metadata::LOCAL_DISK_CAPS`]: birth dates and the two attributes a copy
    /// carries as flags, on files and folders.
    fn metadata_caps(&self) -> MetadataCaps {
        cmdr_fs::metadata::LOCAL_DISK_CAPS
    }

    /// ❗ A read-only FILE refuses as `PermissionDenied` (`ERROR_ACCESS_DENIED`), the way
    /// macOS's `unlink` refuses a Locked one: `std::fs::remove_file` would delete it anyway
    /// (it clears the attribute on the way, verified on Windows 10 22H2 with Rust 1.100,
    /// 2026-11-21), so a move's source sweep would take a read-only original nobody agreed
    /// to. What the person agreed to unlock is cleared before this call; what Cmdr made goes
    /// through `clear_blockers` and a retry. A folder's read-only bit is Explorer's
    /// customization marker, never a lock.
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        Box::pin(blocking("delete", move || {
            let at = at?;
            let metadata = std::fs::symlink_metadata(&at.os).map_err(|e| at.error(&e))?;
            if metadata.is_file() && metadata.permissions().readonly() {
                const ERROR_ACCESS_DENIED: i32 = 5;
                return Err(at.error(&io::Error::from_raw_os_error(ERROR_ACCESS_DENIED)));
            }
            // A folder link goes through `RemoveDirectoryW`, as the link (`remove_leaf_of`).
            links::remove_leaf_of(&at.os, &metadata).map_err(|e| {
                log::warn!(
                    target: "local_windows",
                    "delete: {} failed: {e} (kind={:?}, os error={:?})",
                    LogPrivate::path(&at.app),
                    e.kind(),
                    e.raw_os_error()
                );
                at.error(&e)
            })
        }))
    }

    /// `force` is a replacing `std::fs::rename`; everything else goes through the no-replace
    /// `rename_local_exclusive` (`rename.rs`).
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let ends = self.located(from).and_then(|from| Ok((from, self.located(to)?)));
        let barriers = Arc::clone(&self.barriers);
        Box::pin(blocking("rename", move || {
            let (from, to) = ends?;
            if !force && from.app != to.app {
                rename_native_exclusive(&from.os, &to.os)
            } else {
                for end in [&from, &to] {
                    refuse_acting_through(&end.os).map_err(|e| end.error(&e))?;
                }
                std::fs::rename(&from.os, &to.os)
            }
            .map_err(|e| match e.kind() {
                // `crate::rename_volume_error`'s rule: the destination is what's taken.
                io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty => to.error(&e),
                _ => from.error(&e),
            })?;
            // A sync failure noted under the temp's name follows it, so the flush names the
            // file the user sees.
            barriers.note_renamed(&from.os, &to.os);
            Ok(())
        }))
    }

    /// The same probe as `LocalPosixVolume`'s (`scan.rs`): one read of the folder, then a stat
    /// per name that may be taken.
    fn scan_for_conflicts<'a>(
        &'a self,
        source_items: &'a [SourceItemInfo],
        dest_path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ScanConflict>, VolumeError>> + Send + 'a>> {
        let dest = self.located(dest_path);
        let source_items = source_items.to_vec();
        Box::pin(blocking("scan_for_conflicts", move || {
            Ok(scan::conflicts_under(&dest?.app, &source_items))
        }))
    }

    fn is_writable(&self) -> bool {
        true
    }

    fn scan_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<CopyScanResult, VolumeError>> + Send + 'a>> {
        match self.subtree(path) {
            Ok(subtree) => crate::copy_scan::scan_subtree(
                subtree,
                cmdr_fs::volume::ScanStop::none(),
                None,
                cmdr_fs::os_junk_files::OsJunkFiles::Include,
            ),
            Err(e) => Box::pin(async move { Err(e) }),
        }
    }

    /// ❗ Overridden so the walk gets the stop, as on POSIX: one source can be a whole
    /// mapped share, minutes of reads with nothing in between.
    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a ScanBoundary<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<BatchScanResult, VolumeError>> + Send + 'a>> {
        crate::copy_scan::scan_batch(paths, boundary, |path| self.subtree(path))
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_unknown_length_writes(&self) -> bool {
        true
    }

    fn supports_export(&self) -> bool {
        true
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        match self.located(path) {
            Ok(at) => crate::streams::open_read_stream(at.os),
            Err(e) => Box::pin(async move { Err(e) }),
        }
    }

    fn read_range<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
        len: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, VolumeError>> + Send + 'a>> {
        match self.located(path) {
            Ok(at) => crate::streams::read_range(at.os, offset, len),
            Err(e) => Box::pin(async move { Err(e) }),
        }
    }

    fn resume_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
        version: &'a SourceVersion,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        match self.located(path) {
            Ok(at) => crate::streams::resume_read_stream(at.os, version, offset),
            Err(e) => Box::pin(async move { Err(e) }),
        }
    }

    /// In place, as on POSIX: `CreateOrReplace` truncates the name it's handed, since the
    /// engine always stages a user's file under a temp and lands it with the atomic
    /// replacing rename (`WriteMode::CreateOrReplace`). `CreateNew` is `CREATE_NEW`, refused
    /// atomically by the filesystem.
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        match self.located(dest) {
            Ok(at) => crate::streams::stream_into(
                at.os,
                Arc::clone(&self.barriers),
                crate::streams::Opening::Fresh(mode),
                length,
                stream,
                on_progress,
            ),
            Err(e) => Box::pin(async move { Err(e) }),
        }
    }

    fn flush_writes(&self) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + '_>> {
        crate::streams::flush_writes(Arc::clone(&self.barriers))
    }

    /// A local write lands its chunks in order with `write_all`, so its progress count is a
    /// prefix of the file, and a failed write leaves it.
    fn continues_writes(&self) -> bool {
        true
    }

    fn continue_write_from_stream<'a>(
        &'a self,
        target: &'a AppPath,
        at: u64,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        match self.located(target) {
            Ok(located) => crate::streams::stream_into(
                located.os,
                Arc::clone(&self.barriers),
                crate::streams::Opening::Continue(at),
                length,
                stream,
                on_progress,
            ),
            Err(e) => Box::pin(async move { Err(e) }),
        }
    }

    /// A forced rename is `std::fs::rename`, which replaces in one filesystem step
    /// (`FILE_RENAME_FLAG_REPLACE_IF_EXISTS`, or `MoveFileExW` with
    /// `MOVEFILE_REPLACE_EXISTING`): a crash leaves the old file or the new one, never
    /// neither. A destination another program holds open, or a read-only one, is refused
    /// whole (verified on Windows 10 22H2, NTFS, `local_windows_test.rs`, 2026-11-18).
    fn supports_atomic_replace_rename(&self) -> bool {
        true
    }

    fn mount_class(&self) -> Option<MountClass> {
        Some(self.mount)
    }

    /// Whether the drive under the root keeps a Recycle Bin, the ONE answer the volume list and
    /// the Recycle Bin arm's refusal read too (`recycle_bin.rs`): a removable or `subst`
    /// drive, or a bin turned off, says no though its mount class is `LocalDisk`. A share's
    /// class says no first, with no call to the drive.
    fn has_trash(&self) -> bool {
        self.mount.has_trash() && recycle_bin::has_recycle_bin_at(&self.root)
    }

    fn unicode_forms<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = UnicodeForms> + Send + 'a>> {
        let forms = (self.locate(path)).map_or(UnicodeForms::CantTell, |at| unicode_forms_of(&at.os));
        Box::pin(std::future::ready(forms))
    }

    fn supported_dates<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = SupportedDates> + Send + 'a>> {
        let at = self.locate(path);
        Box::pin(blocking("supported_dates", move || match at {
            Ok(at) => supported_dates_of(&at.os),
            Err(_) => SupportedDates::default(),
        }))
    }

    fn operations_are_local(&self) -> bool {
        true
    }

    /// The root's space; a refusal or an OS error names the root's app path (`space.rs`'s
    /// Windows arm crosses the `\\?\` path back up).
    fn get_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        let root = self.located(&self.root);
        Box::pin(blocking("get_space_info", move || get_space_info_for_path(&root?.os)))
    }

    /// The volume the folder at `path` (or the nearest one above it) is on: below a folder
    /// mount that's the mounted volume, ❌ never the root's (#1385). `GetDiskFreeSpaceExW`
    /// follows the mount point (`space_info_at_nearest_folder`).
    fn get_space_info_at<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        let at = self.located(path);
        Box::pin(blocking("get_space_info_at", move || {
            space_info_at_nearest_folder(&at?.os)
        }))
    }

    /// The volume's read-only flag and an `AccessCheck` of `FILE_ADD_FILE` against the DACL of
    /// the nearest folder at or above `path` that exists (`write_access.rs`); a path this
    /// volume can't place is `Unknown`, and so is a DACL refusal on a share.
    fn write_access_at<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = WriteAccess> + Send + 'a>> {
        let at = self.locate(path);
        Box::pin(blocking("write_access_at", move || match at {
            Ok(at) => write_access::write_access_at(&at.os),
            Err(_) => WriteAccess::Unknown,
        }))
    }

    fn get_live_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        let root = self.located(&self.root);
        Box::pin(blocking("get_live_space_info", move || {
            live_space_info_for_path(&root?.os)
        }))
    }
}
