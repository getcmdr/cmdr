//! Local POSIX file system volume implementation.
//!
//! The struct, the rename primitive, and the query/mutation half of
//! `impl Volume` live here. The concerns big enough to read on their own sit
//! beside it, the way the MTP backend splits: `scan` (the copy-scan family),
//! `links`, `xattrs`, and `attributes` (what "Change attributes" offers on a path).
//! Byte movement in and out of a file is `crate::streams`, and a landed item's metadata
//! `crate::item_metadata`, both shared with the Windows sibling. A trait impl can't span
//! files, so those methods stay here as one-line delegations to the bodies over
//! there.

mod attributes;
mod links;
pub use links::refused_by_a_fat_driver;
mod scan;
mod xattrs;

use crate::reading::{
    LinkFollow, ListingDir, ListingTally, Named, Pick, Row, list_reporting_progress, single_entry, supported_dates_of,
    unicode_forms_of,
};
use crate::rename_volume_error;
use crate::space::{get_space_info_for_path, live_space_info_for_path, space_info_at_nearest_folder};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::app_path::NativeRefusal;
use cmdr_fs::app_path::PathArithmetic;
use cmdr_fs::dir_read::hidden_loops::refuse_acting_through;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::file_identity::NodeStat;
#[cfg(feature = "playwright-e2e")]
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{
    AttributeModelAnswer, AttributeState, AttributeWriteError, CarriedMetadata, MetadataCaps, MetadataClasses,
    MetadataReport, Unblock,
};
use cmdr_fs::volume::MountClass;
use cmdr_fs::volume::Presence;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{
    CopyScanResult, ScanConflict, SourceItemInfo, SpaceInfo, Volume, VolumeError, VolumeId, VolumeReadStream,
    WatchCoverage,
};
use cmdr_fs::volume::{
    EntryKind, ListingProgress, NodeIdentity, StreamLength, StreamWriteProgress, StreamWritten, SupportedDates,
    UnicodeForms, WriteMode, XattrAnswer, XattrNames, XattrReadMode,
};
use std::borrow::Cow;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
// An ambient `spawn_blocking`, not the host's runtime: a `Volume` method runs on its
// caller's. `DETAILS.md` § "Decisions".
use tokio::task::spawn_blocking;

/// The POSIX arm of `crate::rename_local_exclusive`: the kernel flag, degrading where a
/// filesystem has none.
pub fn rename_local_exclusive(source: &Path, destination: &Path) -> io::Result<()> {
    refuse_acting_through(source)?;
    rename_exclusive_with(source, destination, rename_exclusive_syscall)
}

/// The POSIX arm of `crate::remove_leaf`: `unlink`, which removes a symlink itself, a link to
/// a folder included.
pub fn remove_leaf(path: &Path) -> io::Result<()> {
    refuse_acting_through(path)?;
    std::fs::remove_file(path)
}

/// The POSIX arm of `crate::rename_local_exclusive_at`: each app path's bytes, each escape
/// decoded.
pub fn rename_local_exclusive_at(source: &AppPath, destination: &AppPath) -> io::Result<()> {
    let native = |path: &AppPath| {
        path.to_native()
            .map_err(|why| io::Error::new(io::ErrorKind::InvalidInput, why))
    };
    rename_local_exclusive(&native(source)?, &native(destination)?)
}

/// The kernel's atomic no-replace rename: `RENAME_EXCL` on macOS,
/// `RENAME_NOREPLACE` on Linux.
fn rename_exclusive_syscall(source: &Path, destination: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let source = CString::new(source.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source path contains a null byte"))?;
    let destination = CString::new(destination.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "destination path contains a null byte"))?;
    // SAFETY: Both live C strings remain valid for the call. RENAME_EXCL makes
    // destination absence and the rename one kernel operation.
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) };
    // SAFETY: as above; `AT_FDCWD` makes both paths cwd-relative, matching the
    // absolute paths we pass. RENAME_NOREPLACE is Linux's no-overwrite contract.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// [`rename_local_exclusive`] over an injectable `attempt`, which is how the
/// no-flag degradation is testable on a filesystem that has the flag.
///
/// ❗ **The flag is not universal, and a filesystem without it must still be
/// renameable.** APFS, HFS+, and ext4 take it; macOS's smbfs answers `ENOTSUP`,
/// and other non-native mounts answer `EINVAL` or `ENOSYS`. Only those three
/// degrade, to a check-then-rename that is racy but still strictly better than
/// the unconditional clobber a bare `rename(2)` performs. Every other errno is
/// the filesystem's own answer and reaches the caller unchanged.
pub(crate) fn rename_exclusive_with(
    source: &Path,
    destination: &Path,
    attempt: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let Err(err) = attempt(source, destination) else {
        return Ok(());
    };
    let no_such_flag = matches!(
        err.raw_os_error(),
        Some(libc::ENOTSUP) | Some(libc::EINVAL) | Some(libc::ENOSYS)
    );
    if !no_such_flag {
        return Err(err);
    }
    log::debug!(
        target: "volume",
        "rename_local_exclusive: {} doesn't support an atomic no-replace rename ({err}); checking first instead",
        LogPrivate::path(destination)
    );

    rename_if_free(source, destination, name_state(std::fs::symlink_metadata(destination)))
}

/// What a stat of a rename destination proved about the name.
///
/// ❗ **Three answers, never two.** A stat that failed for any reason other than
/// the name being free has proved nothing, and folding that into [`Self::Free`]
/// is how a check-then-rename destroys the file it exists to protect. The
/// exposed filesystems are the ones most likely to answer with something else:
/// a reconnecting share, a marginal stick, a mount on its way out.
pub(crate) enum NameState {
    /// Something is there, so an exclusive rename has to refuse.
    Occupied,
    /// Nothing is there, so the rename may go ahead.
    Free,
    /// The filesystem wouldn't say, carrying the reason it gave instead.
    Unknown(io::Error),
}

/// Reads a destination stat as the answer it actually carries.
///
/// Takes the result rather than the path so the three-way fold stays pure, and
/// so [`rename_if_free`] can be handed an `Unknown` a real filesystem only
/// produces transiently.
pub(crate) fn name_state(stat: io::Result<std::fs::Metadata>) -> NameState {
    match stat {
        Ok(_) => NameState::Occupied,
        Err(err) if err.kind() == io::ErrorKind::NotFound => NameState::Free,
        Err(err) => NameState::Unknown(err),
    }
}

/// Renames onto a name a stat has just reported on, refusing unless it is free.
///
/// Still racy, irreducibly: the name can be taken in the gap between the stat
/// and the rename, and without the kernel flag there is no way to close that.
/// What it does guarantee is that the gap is the ONLY way through.
pub(crate) fn rename_if_free(source: &Path, destination: &Path, state: NameState) -> io::Result<()> {
    match state {
        NameState::Occupied => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "destination already exists",
        )),
        NameState::Unknown(err) => Err(err),
        NameState::Free => std::fs::rename(source, destination),
    }
}

/// A volume backed by the local POSIX file system.
///
/// This implementation wraps the real filesystem, with a configurable root path.
/// For example:
/// - Root "/" represents "Macintosh HD"
/// - Root "/Users/you/Dropbox" represents "Dropbox" as a volume
pub struct LocalPosixVolume {
    name: String,
    /// The root as an app path, what `Volume::root` answers.
    root: AppPathBuf,
    /// The root as the OS opens it: the same bytes on macOS and Linux, each escape decoded.
    /// A canonical root with no native spelling (an SMB unit escape) makes every call refuse
    /// typed, as the Windows sibling's does.
    root_os: Result<PathBuf, NativeRefusal>,
    /// The mount this volume sits on, which decides whether a drive index can
    /// serve it (`capabilities`).
    mount: MountClass,
    /// Whether the kernel keeps AppleDouble sidecars on the volume holding a
    /// path. The real probe outside tests, which inject one to play a FAT
    /// volume on APFS. See [`Volume::list_directory_as_source`].
    sidecar_probe: fn(&Path) -> bool,
    /// The app around this volume: the pane listings it patches after a
    /// mutation, the watch coverage it reports, and the name order its listings
    /// come back in. ❗ A required argument, never a default: a volume built with
    /// a detached host silently turns off the scan oracle's fast path and leaves
    /// panes stale after every local copy.
    host: VolumeHost,
    /// The device barriers this volume's finished writes still owe, run on an
    /// interval and by [`Volume::flush_writes`] (`crate::streams`).
    /// Shared with the blocking threads each write syncs on.
    barriers: Arc<cmdr_fs::durable::DeviceBarriers>,
    /// Handed to every `list_directory` tally: see [`Self::with_listing_hook`].
    #[cfg(any(test, feature = "testing"))]
    listing_hook: Option<crate::reading::ListingHook>,
    /// Raw errno to inject on the next `list_directory` call. Cleared after use.
    #[cfg(feature = "playwright-e2e")]
    injected_error: std::sync::Mutex<Option<i32>>,
}

impl LocalPosixVolume {
    /// A volume for a folder on a local disk: the boot volume, a cloud-sync
    /// folder.
    ///
    /// # Arguments
    /// * `name` - Display name (like "Macintosh HD", "Dropbox")
    /// * `root` - Absolute path to the volume root (like "/", "/Users/you/Dropbox")
    /// * `host` - The app around it (`volume_host::host()` in Cmdr)
    ///
    /// ❗ Named for what it assumes. A MOUNT goes through [`Self::on_mount`] with
    /// the class its registration probed: a network mount built here would
    /// publish itself as indexable, and the user would be offered indexing that
    /// could only be refused.
    pub fn local_folder(name: impl Into<String>, root: impl Into<PathBuf>, host: VolumeHost) -> Self {
        Self::on_mount(name, root, MountClass::LocalDisk, host)
    }

    /// A volume rooted at a mount, with the [`MountClass`] its registration found
    /// (`index_provider::mount_class_at`). The root keeps the spelling it was given
    /// (`AppPathBuf::from_native_row`: `/Volumes/X/` stays as written), and the OS opens
    /// its canonical twin.
    ///
    /// # Panics
    ///
    /// On a root the native row door refuses: empty, or holding a `..` (no lexical fold, which
    /// could retarget across a link). For a test's root; a root the mount table reported goes
    /// through [`Self::try_on_mount`], which refuses instead.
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
    ) -> Result<Self, cmdr_fs::app_path::NotAnAppPath> {
        let root = AppPathBuf::from_native_row(root)?;
        Ok(Self::on_mount_at(name, root, mount, host))
    }

    /// [`Self::local_folder`] at an app path.
    pub fn local_folder_at(name: impl Into<String>, root: AppPathBuf, host: VolumeHost) -> Self {
        Self::on_mount_at(name, root, MountClass::LocalDisk, host)
    }

    /// [`Self::on_mount`] at an app path.
    pub fn on_mount_at(name: impl Into<String>, root: AppPathBuf, mount: MountClass, host: VolumeHost) -> Self {
        let root_os = os_of(&root);
        Self::with_roots(name.into(), root, root_os, mount, host)
    }

    fn with_roots(
        name: String,
        root: AppPathBuf,
        root_os: Result<PathBuf, NativeRefusal>,
        mount: MountClass,
        host: VolumeHost,
    ) -> Self {
        Self {
            name,
            root,
            root_os,
            mount,
            sidecar_probe: cmdr_fs::apple_double::volume_keeps_sidecars,
            host,
            barriers: Arc::new(cmdr_fs::durable::DeviceBarriers::new()),
            #[cfg(any(test, feature = "testing"))]
            listing_hook: None,
            #[cfg(feature = "playwright-e2e")]
            injected_error: std::sync::Mutex::new(None),
        }
    }

    /// This volume with `hook` run on the lister's thread after each entry a
    /// `list_directory` counts, so a test can hold a read partway until its
    /// progress tick lands. The ticks are sampled on a timer, and a starved async
    /// side can wake only after a fast read is done, so without a hold no tick is
    /// guaranteed.
    #[cfg(any(test, feature = "testing"))]
    pub fn with_listing_hook(mut self, hook: crate::reading::ListingHook) -> Self {
        self.listing_hook = Some(hook);
        self
    }

    /// How many device barriers this volume's writes have issued, so a test can
    /// pin "one per interval and one at the close, never one per file".
    #[cfg(any(test, feature = "testing"))]
    pub fn barriers_issued(&self) -> u64 {
        self.barriers.barriers_issued()
    }

    /// This volume's barriers, so a test can see which files they synced and
    /// script a sync to fail (`DeviceBarriers::script_syncs`).
    #[cfg(any(test, feature = "testing"))]
    pub fn barriers(&self) -> &cmdr_fs::durable::DeviceBarriers {
        &self.barriers
    }

    /// This volume with its barrier pass every `interval` instead of
    /// [`cmdr_fs::durable::BARRIER_INTERVAL`], so a test can leave only the
    /// closing one (`Duration::MAX`).
    #[cfg(any(test, feature = "testing"))]
    pub fn with_barrier_interval(mut self, interval: std::time::Duration) -> Self {
        self.barriers = Arc::new(cmdr_fs::durable::DeviceBarriers::with_interval(interval));
        self
    }

    /// This volume with an injected sidecar probe, so a test on APFS can read
    /// it as a FAT volume.
    #[cfg(any(test, feature = "testing"))]
    pub fn with_sidecar_probe(mut self, probe: fn(&Path) -> bool) -> Self {
        self.sidecar_probe = probe;
        self
    }

    /// A caller's path as the absolute path the OS opens under this volume's root. The one
    /// crossing down: `AppPath::to_native` for every canonical path (the bytes, each escape
    /// decoded), which is every path a pane or a listing hands in.
    ///
    /// # Errors
    ///
    /// ❗ A canonical path with no POSIX spelling (an SMB or Windows unit escape, a scheme path, a
    /// drive path) is refused with its typed [`NativeRefusal`] (`super::native_refusal`), ❌
    /// never written as the escape's own UTF-8: that would land `a` + U+10E800 for an SMB
    /// `a<U+D800>`, a different file, and a cross-volume move would then delete the source.
    /// A non-canonical spelling crosses at its canonical twin, so `x/link/` names the link
    /// itself (`lstat("x/link")`), ❌ never its target; one with no twin (a relative path, a
    /// `..`, which by text can name another file across a link) is refused as
    /// `NativeRefusal::NotCanonical` (the pins in `wire_path_shape_test.rs`).
    pub(crate) fn os_path(&self, path: &AppPath) -> Result<PathBuf, VolumeError> {
        self.located(path).map(|(os, _)| os)
    }

    /// [`Self::os_path`], plus the canonical app path when it sits under this volume's root:
    /// the spelling rows and entries built under it carry.
    pub(crate) fn located<'p>(&self, path: &'p AppPath) -> Result<(PathBuf, Option<Cow<'p, AppPath>>), VolumeError> {
        let canonical = path
            .to_canonical()
            .map_err(|_| refusal_at(path, NativeRefusal::NotCanonical))?;
        let os = canonical.to_native().map_err(|why| refusal_at(path, why))?;
        if self.root.to_canonical().is_ok_and(|root| canonical.starts_with(&root)) {
            return Ok((os, Some(canonical)));
        }
        // A path off the root (`local_folder("/tmp")` handed `/x`) anchors under it, as
        // before app paths, by its native bytes.
        let root_os = self.root_os.as_ref().map_err(|why| refusal_at(path, *why))?;
        Ok((cmdr_fs::volume::root_anchored(root_os, &os), None))
    }

    /// The root as the OS opens it, or its refusal named after the root.
    fn root_os(&self) -> Result<PathBuf, VolumeError> {
        self.root_os.clone().map_err(|why| refusal_at(&self.root, why))
    }

    /// The listing folder at `path`, owned for a blocking thread.
    fn listing_dir(&self, path: &AppPath) -> Result<ListingDir<'static>, VolumeError> {
        let (os, app) = self.located(path)?;
        Ok(ListingDir::new(
            Cow::Owned(os),
            app.map(|app| Cow::Owned(app.into_owned())),
            LinkFollow::of(self.host.listings()),
        ))
    }
}

/// `why` as a `VolumeError` naming `path` as the caller spelled it (`super::native_refusal`'s
/// kinds: a name the OS can't spell is `InvalidName`).
fn refusal_at(path: &AppPath, why: NativeRefusal) -> VolumeError {
    Named::new(path.wire().into_owned()).error(&super::native_refusal(why))
}

/// The path the OS opens for `root`, the volume's root: its canonical twin's bytes (a root
/// spelled `/Volumes/X/` opens `/Volumes/X`), each escape decoded, or its typed refusal; a
/// root with no canonical twin (a relative one) is `NotCanonical`.
fn os_of(root: &AppPath) -> Result<PathBuf, NativeRefusal> {
    root.to_canonical()
        .map_err(|_| NativeRefusal::NotCanonical)?
        .to_native()
}

impl LocalPosixVolume {
    /// What local disk keeps of a copy routed through the volume engine
    /// ([`cmdr_fs::metadata::LOCAL_DISK_CAPS`], per OS beside the classes it describes).
    pub const METADATA_CAPS: MetadataCaps = cmdr_fs::metadata::LOCAL_DISK_CAPS;

    /// Both listings' body: `list_directory`'s with `Pick::ByFilesystem`, the refresh's with
    /// `Pick::Refresh`.
    fn list_through<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        pick: Pick,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        #[cfg(feature = "playwright-e2e")]
        {
            let mut injected = self.injected_error.lock_ignore_poison();
            if let Some(errno) = injected.take() {
                return Box::pin(async move {
                    Err(VolumeError::IoError {
                        message: format!("Injected error for testing (os error {})", errno).into(),
                        raw_os_error: Some(errno),
                    })
                });
            }
        }
        let dir = match self.listing_dir(path) {
            Ok(dir) => dir,
            Err(e) => return Box::pin(async move { Err(e) }),
        };
        // The one place Cmdr knows a directory IS a volume root, not merely
        // somewhere under one: `/.hidden` (`read_dot_hidden_names`) means nothing
        // anywhere else, so this is threaded through rather than re-derived below.
        let is_volume_root = self.root_os.as_deref().is_ok_and(|root| dir.os() == root);
        #[cfg(any(test, feature = "testing"))]
        let tally = Arc::new(ListingTally::with_hook(self.listing_hook.clone()));
        #[cfg(not(any(test, feature = "testing")))]
        let tally = Arc::new(ListingTally::default());
        let named = Named::new(dir.os().to_string_lossy().into_owned());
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

impl Volume for LocalPosixVolume {
    fn name(&self) -> &str {
        &self.name
    }

    fn root(&self) -> &AppPath {
        &self.root
    }

    /// The root is pure addressing here (every method resolves against it and
    /// calls `std::fs`), so a re-root is a new instance at the new prefix. That
    /// is what lets the registry hand a doubly-mounted share's ID to the mount
    /// that's still live when the active one goes away. The new instance keeps
    /// this one's host.
    fn rerooted(&self, new_root: &AppPath) -> Option<Arc<dyn Volume>> {
        Some(Arc::new(LocalPosixVolume::on_mount_at(
            self.name.clone(),
            new_root.to_owned(),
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

    /// The same listing: a POSIX lister reads each entry's own record, so nothing lags.
    fn list_directory_for_refresh<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_through(path, None, Pick::Refresh)
    }

    fn list_directory_as_source<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory_as_source_impl(path)
    }

    #[cfg(feature = "playwright-e2e")]
    fn inject_error(&self, errno: i32) {
        *self.injected_error.lock_ignore_poison() = Some(errno);
    }

    /// `xattr` on the path, whatever the mount under it: a share the OS mounted reads
    /// through `smbfs`, one round trip per file, and each call can block on a hung
    /// mount, so the caller bounds the wait (`Volume::read_xattr_many`).
    fn supports_xattrs(&self) -> bool {
        true
    }

    fn read_xattr_many<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        name: &'a str,
        mode: XattrReadMode,
    ) -> Pin<Box<dyn Future<Output = Vec<XattrAnswer>> + Send + 'a>> {
        Box::pin(xattrs::read_many(
            paths.iter().map(|path| self.os_path(path)).collect(),
            name.to_string(),
            mode,
        ))
    }

    fn list_xattrs_many<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<XattrNames>> + Send + 'a>> {
        Box::pin(xattrs::list_many(paths.iter().map(|path| self.os_path(path)).collect()))
    }

    fn write_xattr<'a>(
        &'a self,
        path: &'a AppPath,
        name: &'a str,
        value: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { xattrs::write(self.os_path(path)?, name.to_string(), value.to_vec()).await })
    }

    fn remove_xattr<'a>(
        &'a self,
        path: &'a AppPath,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { xattrs::remove(self.os_path(path)?, name.to_string()).await })
    }

    /// Per path, from the filesystem under it (`crate::attributes`): an exFAT stick or an
    /// smbfs mount under the root offers nothing.
    fn supports_attribute_changes(&self) -> bool {
        true
    }

    fn attribute_model_at<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = AttributeModelAnswer> + Send + 'a>> {
        Box::pin(crate::attributes::model_on_pool(
            self.os_path(path),
            attributes::model_at,
        ))
    }

    fn read_attributes<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, VolumeError>> + Send + 'a>> {
        Box::pin(crate::attributes::read_on_pool(self.os_path(path)))
    }

    fn write_attributes<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a AttributeState,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, AttributeWriteError>> + Send + 'a>> {
        Box::pin(crate::attributes::write_on_pool(self.os_path(path), *target))
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        let located = self
            .located(path)
            .map(|(abs_path, app)| (abs_path, app.map(Cow::into_owned)));
        let follow = LinkFollow::of(self.host.listings());
        Box::pin(async move {
            let (abs_path, app) = located?;
            spawn_blocking(move || {
                let row = Row::of(&abs_path, app.as_deref()).map_err(cmdr_fs::entry::NotARow::into_volume_error)?;
                single_entry(&abs_path, row, &follow).map_err(|e| VolumeError::from_io_at(&e, &abs_path))
            })
            .await
            .expect("spawn_blocking metadata closure doesn't panic and the task is uncancelable")
        })
    }

    fn presence<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Presence> + Send + 'a>> {
        // `symlink_metadata`, ❌ not `Path::exists()`, which follows a link and
        // answers false for a broken one. Only ENOENT / ENOTDIR are a definite
        // miss: EACCES, EIO, or a stalled FUSE daemon say nothing about the path.
        // A path this volume can't place says nothing about the path.
        let Ok(abs_path) = self.os_path(path) else {
            return Box::pin(async { Presence::Unknown });
        };
        Box::pin(async move {
            spawn_blocking(move || match std::fs::symlink_metadata(abs_path) {
                Ok(_) => Presence::Present,
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                    Presence::Absent
                }
                Err(_) => Presence::Unknown,
            })
            .await
            .expect("spawn_blocking symlink_metadata closure doesn't panic and the task is uncancelable")
        })
    }

    fn is_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        let abs_path = self.os_path(path);
        Box::pin(async move {
            let abs_path = abs_path?;
            spawn_blocking(move || {
                let stat = NodeStat::lstat(&abs_path).map_err(|e| VolumeError::from_io_at(&e, &abs_path))?;
                Ok(stat.metadata().is_dir())
            })
            .await
            .expect("spawn_blocking is_directory closure doesn't panic and the task is uncancelable")
        })
    }

    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        // One bare `lstat`: `get_metadata` also stats a link's target and looks
        // up owner names, none of which answers this.
        let abs_path = self.os_path(path);
        Box::pin(async move {
            let abs_path = abs_path?;
            spawn_blocking(move || {
                let file_type = NodeStat::lstat(&abs_path)
                    .map_err(|e| VolumeError::from_io_at(&e, &abs_path))?
                    .metadata()
                    .file_type();
                Ok(if file_type.is_symlink() {
                    EntryKind::Symlink
                } else if file_type.is_dir() {
                    // An OS-mounted share calls a link a folder: one that leads back up its
                    // own path is the one kind a local path can prove (#2224).
                    if cmdr_fs::dir_read::hidden_loops::leads_back_to(&abs_path).is_some() {
                        EntryKind::Symlink
                    } else {
                        EntryKind::Directory
                    }
                } else {
                    EntryKind::File
                })
            })
            .await
            .expect("spawn_blocking entry_kind closure doesn't panic and the task is uncancelable")
        })
    }

    fn node_identity<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<NodeIdentity>, VolumeError>> + Send + 'a>> {
        // One bare `lstat`, the same read the trash journals the identity from.
        let abs_path = self.os_path(path);
        Box::pin(async move {
            let abs_path = abs_path?;
            spawn_blocking(move || {
                std::fs::symlink_metadata(&abs_path)
                    .map(|metadata| NodeIdentity::of(&metadata))
                    .map_err(|e| VolumeError::from_io_at(&e, &abs_path))
            })
            .await
            .expect("spawn_blocking node_identity closure doesn't panic and the task is uncancelable")
        })
    }

    fn reached_node<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Option<cmdr_fs::file_identity::FileId>> + Send + 'a>> {
        // One `stat`, following links, as the walk reaches the path.
        let Ok(abs_path) = self.os_path(path) else {
            return Box::pin(async { None });
        };
        Box::pin(async move {
            spawn_blocking(move || cmdr_fs::dir_read::hidden_loops::reached_node(&abs_path))
                .await
                .expect("spawn_blocking reached_node closure doesn't panic and the task is uncancelable")
        })
    }

    fn resolved_path<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<AppPathBuf>> + Send + 'a>> {
        Box::pin(self.resolved_path_impl(path))
    }

    fn notify_mutation<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        parent_path: &'a AppPath,
        mutation: cmdr_fs::volume::MutationEvent,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            // The listing host is told the folder by its canonical app path; a folder off the
            // root (anchored under it) by the app path of where it landed on disk.
            let listings = self.host.listings();
            let (os, app) = match self.located(parent_path) {
                Ok((os, Some(app))) => (os, app.into_owned()),
                Ok((os, None)) => match AppPathBuf::from_native(&os) {
                    Ok(app) => (os, app),
                    Err(_) => return,
                },
                // A folder this volume can't place holds no row a pane shows.
                Err(_) => return,
            };
            let parent = ListingDir::new(
                Cow::Borrowed(os.as_path()),
                Some(Cow::Borrowed(app.as_app_path())),
                LinkFollow::of(listings),
            );
            crate::mutation::patch_after_local_mutation(listings, volume_id, &app, &parent, mutation);
        })
    }

    fn can_watch_listings(&self) -> bool {
        true
    }

    fn listing_watch_coverage(&self, path: &AppPath) -> WatchCoverage {
        // Resolve relative-to-volume paths to their absolute form so the comparison
        // against the listing cache (which stores absolute app paths) lines up. By path:
        // this volume doesn't know its own id (the registry assigns it).
        match self.located(path) {
            Ok((_, Some(app))) => self.host.listings().local_watch_coverage(&app),
            Err(_) => WatchCoverage::None,
            // A path off the root, anchored under it: its OS path crosses as its app path (a
            // name that isn't Unicode text with its escape). One `from_native` refuses keys no
            // listing, so no watch.
            Ok((abs_path, None)) => match AppPathBuf::from_native(&abs_path) {
                Ok(app) => self.host.listings().local_watch_coverage(&app),
                Err(_) => WatchCoverage::None,
            },
        }
    }

    fn local_path(&self) -> Option<AppPathBuf> {
        Some(self.root.clone())
    }

    fn read_link_target<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<PathBuf>, VolumeError>> + Send + 'a>> {
        Box::pin(self.read_link_target_impl(path))
    }

    fn parent_for_dot_dot<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AppPathBuf, VolumeError>> + Send + 'a>> {
        Box::pin(self.parent_for_dot_dot_impl(path))
    }

    fn can_hold_links(&self) -> bool {
        true
    }

    fn create_symlink<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(self.create_symlink_impl(path, target))
    }

    fn create_file<'a>(
        &'a self,
        path: &'a AppPath,
        content: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let abs_path = self.os_path(path);
        let content = content.to_vec();
        Box::pin(async move {
            let abs_path = abs_path?;
            spawn_blocking(move || -> Result<(), VolumeError> {
                use std::io::Write;
                // `create_new(true)` is the no-clobber contract the IPC layer
                // and frontend assume: an `AlreadyExists` errno surfaces as
                // `VolumeError::AlreadyExists`, which the New File command
                // maps to a friendly "already exists" error. A plain
                // `std::fs::write` would silently truncate the user's file.
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&abs_path)
                    .map_err(|e| VolumeError::from_io_at(&e, &abs_path))?;
                file.write_all(&content)
                    .map_err(|e| VolumeError::from_io_at(&e, &abs_path))?;
                Ok(())
            })
            .await
            .expect("spawn_blocking create_file closure doesn't panic and the task is uncancelable")
        })
    }

    fn create_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let abs_path = self.os_path(path);
        Box::pin(async move {
            let abs_path = abs_path?;
            spawn_blocking(move || {
                std::fs::create_dir(&abs_path).map_err(|e| VolumeError::from_io_at(&e, &abs_path))?;
                Ok(())
            })
            .await
            .expect("spawn_blocking create_dir closure doesn't panic and the task is uncancelable")
        })
    }

    /// The folder's xattrs (Finder tags, comments, the FinderInfo of a custom
    /// icon) and its flags (Hidden, Locked), the classes a folder reports beyond
    /// its listing entry: one `lstat`, which answers the flags, and one
    /// `listxattr` plus a read per name when the xattrs are asked for.
    fn folder_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        wanted: MetadataClasses,
    ) -> Pin<Box<dyn Future<Output = CarriedMetadata> + Send + 'a>> {
        let Ok(abs_path) = self.os_path(path) else {
            return Box::pin(async { CarriedMetadata::default() });
        };
        Box::pin(async move {
            if wanted
                .intersection(MetadataClasses::XATTRS | MetadataClasses::FLAGS)
                .is_empty()
            {
                return CarriedMetadata::default();
            }
            spawn_blocking(move || crate::item_metadata::folder_metadata_at(&abs_path, wanted))
                .await
                .expect("spawn_blocking folder_metadata closure doesn't panic and the task is uncancelable")
        })
    }

    /// Every class, through the host helper: xattrs, the folded mode, then
    /// birth and mtime in one call, then the flags last (Locked would refuse the
    /// others).
    fn apply_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        carried: &'a CarriedMetadata,
        modified: Option<std::time::SystemTime>,
    ) -> Pin<Box<dyn Future<Output = MetadataReport> + Send + 'a>> {
        let carried = carried.clone();
        // A path this volume can't place holds nothing it was handed.
        let Ok(abs_path) = self.os_path(path) else {
            return Box::pin(async move { MetadataReport::none_applicable(&carried, modified) });
        };
        Box::pin(async move {
            spawn_blocking(move || crate::item_metadata::apply_metadata_at(&abs_path, &carried, modified))
                .await
                .expect("spawn_blocking apply_metadata closure doesn't panic and the task is uncancelable")
        })
    }

    /// Clears the item's own `uchg`/`uappnd` and strips its ACL
    /// (`cmdr_fs::metadata::clear_blockers`), never through a symlink. A
    /// Locked FOLDER refusing its child's removal is the caller's to open
    /// (`open_parent_folder`), since only it knows when to close it again.
    fn clear_blockers<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Unblock> + Send + 'a>> {
        let Ok(abs_path) = self.os_path(path) else {
            return Box::pin(async { Unblock::NothingToClear });
        };
        Box::pin(async move {
            spawn_blocking(move || cmdr_fs::metadata::clear_blockers(&abs_path))
                .await
                .expect("spawn_blocking clear_blockers closure doesn't panic and the task is uncancelable")
        })
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let abs_path = self.os_path(path);
        Box::pin(async move {
            let abs_path = abs_path?;
            spawn_blocking(move || {
                let metadata = std::fs::symlink_metadata(&abs_path).map_err(|e| {
                    log::warn!(
                        target: "local_posix",
                        "delete: stat failed for {}: {} (kind={:?}, errno={:?})",
                        LogPrivate::path(&abs_path),
                        e,
                        e.kind(),
                        e.raw_os_error()
                    );
                    VolumeError::from_io_at(&e, &abs_path)
                })?;
                let result = refuse_acting_through(&abs_path).and_then(|()| match metadata.is_dir() {
                    true => std::fs::remove_dir(&abs_path),
                    false => std::fs::remove_file(&abs_path),
                });
                result.map_err(|e| {
                    log::warn!(
                        target: "local_posix",
                        "delete: {} {} failed: {} (kind={:?}, errno={:?})",
                        if metadata.is_dir() { "remove_dir" } else { "remove_file" },
                        LogPrivate::path(&abs_path),
                        e,
                        e.kind(),
                        e.raw_os_error()
                    );
                    VolumeError::from_io_at(&e, &abs_path)
                })?;
                Ok(())
            })
            .await
            .expect("spawn_blocking delete closure doesn't panic and the task is uncancelable")
        })
    }

    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let ends = self
            .os_path(from)
            .and_then(|from_abs| Ok((from_abs, self.os_path(to)?)));
        let barriers = Arc::clone(&self.barriers);
        Box::pin(async move {
            let (from_abs, to_abs) = ends?;
            spawn_blocking(move || {
                if !force && from_abs != to_abs {
                    rename_local_exclusive(&from_abs, &to_abs)
                        .map_err(|e| rename_volume_error(&e, &from_abs, &to_abs))?;
                } else {
                    for end in [&from_abs, &to_abs] {
                        refuse_acting_through(end).map_err(|e| VolumeError::from_io_at(&e, end))?;
                    }
                    std::fs::rename(&from_abs, &to_abs).map_err(|e| rename_volume_error(&e, &from_abs, &to_abs))?;
                }
                // A sync failure noted under the temp's name follows it, so
                // the flush names the file the user sees.
                barriers.note_renamed(&from_abs, &to_abs);
                Ok(())
            })
            .await
            .expect("spawn_blocking rename closure doesn't panic and the task is uncancelable")
        })
    }

    fn is_writable(&self) -> bool {
        true
    }

    fn mount_class(&self) -> Option<MountClass> {
        Some(self.mount)
    }

    /// From the mount its registration probed: a local disk keeps a Trash, a
    /// network or FUSE mount doesn't (the OS refuses each item there).
    fn has_trash(&self) -> bool {
        self.mount.has_trash()
    }

    fn supports_export(&self) -> bool {
        true
    }

    /// [`Self::METADATA_CAPS`].
    fn metadata_caps(&self) -> MetadataCaps {
        Self::METADATA_CAPS
    }

    /// Per folder, from what the listers fill there (`supported_dates_of`): an
    /// APFS folder carries both dates, an smbfs or exFAT one only Created.
    fn supported_dates<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = SupportedDates> + Send + 'a>> {
        let Ok(abs_path) = self.os_path(path) else {
            return Box::pin(async { SupportedDates::default() });
        };
        Box::pin(async move {
            spawn_blocking(move || supported_dates_of(&abs_path))
                .await
                .expect("spawn_blocking supported_dates closure doesn't panic and the task is uncancelable")
        })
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

    /// ❗ Overridden so the walk gets the stop. The trait default loops
    /// `scan_for_copy` per path, which asks only BETWEEN paths — and one path here
    /// can be a whole mounted share: `/Volumes/testshare` over a sleeping NAS is
    /// minutes of `readdir` with nothing in between, which is precisely the scan
    /// somebody cancels.
    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a cmdr_fs::volume::ScanBoundary<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::BatchScanResult, VolumeError>> + Send + 'a>> {
        crate::copy_scan::scan_batch(paths, boundary, |path| self.subtree(path))
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_unknown_length_writes(&self) -> bool {
        true
    }

    fn supports_atomic_replace_rename(&self) -> bool {
        true
    }

    fn operations_are_local(&self) -> bool {
        // Every operation here is a syscall against a mounted filesystem, so a
        // per-file `get_metadata` is a microsecond `stat` and the cap below is a
        // statement about this Mac, not about any peer. Both facts matter to the
        // transfer driver; see `Volume::operations_are_local`.
        true
    }

    /// Per folder, from the filesystem it's on (`unicode_forms_of`): the root volume lists
    /// folders on other ones, an SMB mount or an exFAT stick under `/Volumes`.
    fn unicode_forms<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = UnicodeForms> + Send + 'a>> {
        let Ok(abs_path) = self.os_path(path) else {
            return Box::pin(async { UnicodeForms::CantTell });
        };
        Box::pin(async move {
            spawn_blocking(move || unicode_forms_of(&abs_path))
                .await
                .expect("spawn_blocking unicode_forms closure doesn't panic and the task is uncancelable")
        })
    }

    fn matches_names_in_any_unicode_form(&self) -> bool {
        // APFS keeps the spelling a name was created with and finds it in either
        // form (verified on macOS 27.0: a decomposed `café.txt` stats under its
        // composed spelling and lists decomposed, 2026-09-23). A Linux disk
        // matches bytes, so it gets the byte-exact default.
        cfg!(target_os = "macos")
    }

    fn max_concurrent_ops(&self) -> usize {
        // Local disk can handle several concurrent I/O streams; clamp to
        // physical-ish core count so we never spawn hundreds of tasks for
        // huge batches. `available_parallelism` returns logical CPUs, so we
        // halve it as a cheap stand-in for "physical cores" (no num_cpus dep).
        // Minimum of 4 keeps the behavior reasonable on single-core boxes.
        //
        // This is a guard-rail, NOT a capacity claim, which is why
        // `operations_are_local` above stops it from bounding a network peer.
        let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
        let approx_physical = (logical / 2).max(1);
        approx_physical.clamp(4, 16)
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move { crate::streams::open_read_stream(self.os_path(path)?).await })
    }

    fn read_range<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
        len: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, VolumeError>> + Send + 'a>> {
        Box::pin(async move { crate::streams::read_range(self.os_path(path)?, offset, len).await })
    }

    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let opening = crate::streams::Opening::Fresh(mode);
            let barriers = Arc::clone(&self.barriers);
            crate::streams::stream_into(self.os_path(dest)?, barriers, opening, length, stream, on_progress).await
        })
    }

    fn flush_writes(&self) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + '_>> {
        crate::streams::flush_writes(Arc::clone(&self.barriers))
    }

    fn resume_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
        version: &'a cmdr_fs::volume::SourceVersion,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move { crate::streams::resume_read_stream(self.os_path(path)?, version, offset).await })
    }

    /// A local write lands its chunks in order with `write_all`, so its
    /// progress count is a prefix of the file, and a failed write leaves it.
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
        Box::pin(async move {
            let opening = crate::streams::Opening::Continue(at);
            let barriers = Arc::clone(&self.barriers);
            crate::streams::stream_into(self.os_path(target)?, barriers, opening, length, stream, on_progress).await
        })
    }

    fn scan_for_conflicts<'a>(
        &'a self,
        source_items: &'a [SourceItemInfo],
        dest_path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ScanConflict>, VolumeError>> + Send + 'a>> {
        self.scan_for_conflicts_impl(source_items, dest_path)
    }

    fn get_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        let root = self.root_os();
        Box::pin(async move {
            let root = root?;
            spawn_blocking(move || get_space_info_for_path(&root))
                .await
                .expect("spawn_blocking get_space_info closure doesn't panic and the task is uncancelable")
        })
    }

    /// The filesystem the folder at `path` (or the nearest one above it) is on, which below
    /// another mount isn't the root's (`space_info_at_nearest_folder`).
    fn get_space_info_at<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        let target = self.os_path(path);
        Box::pin(async move {
            let target = target?;
            spawn_blocking(move || space_info_at_nearest_folder(&target))
                .await
                .expect("spawn_blocking get_space_info_at closure doesn't panic and the task is uncancelable")
        })
    }

    fn get_live_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        let root = self.root_os();
        Box::pin(async move {
            let root = root?;
            spawn_blocking(move || live_space_info_for_path(&root))
                .await
                .expect("spawn_blocking get_live_space_info closure doesn't panic and the task is uncancelable")
        })
    }

    /// `statvfs` and `access(W_OK)` on the nearest folder at or above `path` that
    /// exists, off the async runtime (`write_access_for_path`).
    fn write_access_at<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = cmdr_fs::volume::WriteAccess> + Send + 'a>> {
        // A path this volume can't place has no answer here.
        let Ok(target) = self.os_path(path) else {
            return Box::pin(async { cmdr_fs::volume::WriteAccess::Unknown });
        };
        Box::pin(async move {
            spawn_blocking(move || write_access_for_path(&target))
                .await
                .expect("spawn_blocking write_access closure doesn't panic and the task is uncancelable")
        })
    }
}

/// Whether a write into `path` would be taken, answered for the nearest folder at
/// or above it that exists (a copy creates the rest).
///
/// A read-only filesystem is the `statvfs` `ST_RDONLY` flag, or `access(W_OK)`
/// refused with `EROFS`; a missing permission is `access` refused with `EACCES` or
/// `EPERM`. Anything the two calls can't answer is `Unknown`, ❌ never a guess.
pub(crate) fn write_access_for_path(path: &Path) -> cmdr_fs::volume::WriteAccess {
    use cmdr_fs::volume::{UnwritableReason, WriteAccess};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Some(folder) = path.ancestors().find(|ancestor| ancestor.is_dir()) else {
        return WriteAccess::Unknown;
    };
    let Ok(c_path) = CString::new(folder.as_os_str().as_bytes()) else {
        return WriteAccess::Unknown;
    };
    let read_only = WriteAccess::Unwritable {
        reason: UnwritableReason::ReadOnlyFilesystem,
    };

    // SAFETY: `c_path` is a valid NUL-terminated C string; `stat` is a zeroed,
    // correctly-typed `libc::statvfs` out-buffer, and its flags are read only on the
    // `== 0` branch, where the kernel filled them.
    let mount_is_read_only = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        libc::statvfs(c_path.as_ptr(), &mut stat) == 0 && (stat.f_flag & libc::ST_RDONLY) != 0
    };
    if mount_is_read_only {
        return read_only;
    }
    // SAFETY: `c_path` is a valid NUL-terminated C string, and `access` only reads it.
    if unsafe { libc::access(c_path.as_ptr(), libc::W_OK) } == 0 {
        return WriteAccess::Writable;
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::EROFS) => read_only,
        Some(libc::EACCES | libc::EPERM) => WriteAccess::Unwritable {
            reason: UnwritableReason::NoPermission,
        },
        _ => WriteAccess::Unknown,
    }
}
