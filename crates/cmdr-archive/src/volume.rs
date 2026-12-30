//! `ArchiveVolume`: a read-only [`Volume`] over a zip file, built on the
//! decoupled archive reading core in this module.
//!
//! The volume presents the archive as if it were a folder: `root()` is the real
//! `.zip` path, and inner entries live under it (`/path/to/foo.zip/dir/a.txt`),
//! so the transparent path bar renders for free. Browsing reads the cached
//! central-directory index ([`ArchiveIndex`]); extraction streams one entry at a
//! time through an [`ArchiveEntryReader`](crate::ArchiveEntryReader) wrapped as
//! a [`VolumeReadStream`] (the adapters live in `volume_streams.rs`).
//!
//! It is read-only for now: every mutation method returns
//! [`VolumeError::NotSupported`] until zip mutation (add/delete/rename via
//! temp+rename) lands. Registration, refcounting, and LRU eviction are the
//! routing layer's job; this type is headless and constructed directly.
//!
//! ## Parent volume
//!
//! An `ArchiveVolume` holds an `Arc<dyn Volume>` **parent** (the volume that
//! physically stores the `.zip`) plus the archive's path. The parent is the seam
//! for two things a read-only archive can't answer itself:
//!
//! - [`lane_key`](ArchiveVolume::lane_key) returns the **parent's** lane key, so
//!   the operation manager serializes archive work against other work on the same
//!   device/session (an archive on one SMB share must share that share's lane).
//! - [`get_space_info`](ArchiveVolume::get_space_info) delegates to the parent:
//!   any archive edit (the planned temp+rename mutation) builds on the parent drive, so the
//!   parent's free space is the honest constraint — and delegating avoids
//!   reporting `available = 0`, which the pre-copy space check reads as "disk
//!   full" and would use to block a paste.
//!
//! A **local** parent's bytes come from a `LocalFileSource` opened over the
//! archive path, any other parent's from its ranged reads (`VolumeByteSource`).
//! Both are an [`ArchiveByteSource`], so the index and
//! reader layer doesn't know which it has.

use cmdr_fs::app_path::{AppPath, AppPathBuf, NativeRefusal, PathArithmetic};
use cmdr_fs::volume::Answering;
use cmdr_fs::volume::Presence;
use cmdr_fs::volume::RealPath;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use zeroize::Zeroizing;

use super::{ArchiveByteSource, ArchiveFormat, ArchiveIndex, ArchiveIndexCache, ArchiveNode, LinkPointsAt};
use crate::read::HeaderTarget;
use cmdr_fs::archive_format::has_supported_archive_extension;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{CarriedMetadata, MetadataClasses};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{
    BatchScanResult, CopyScanResult, DirectoryCreation, LaneKey, ListingProgress, PasswordLocked, ScanBoundary,
    SequentialExtract, SourceCheckProgress, SpaceInfo, Volume, VolumeError, VolumeId, VolumeReadStream, WatchCoverage,
    XattrNames,
};
use errors::to_volume_error;
use paths::{entry_path, root_row_text};
use streams::{ArchiveSequentialExtract, ArchiveVolumeReadStream};

#[path = "volume_check.rs"]
mod check;
#[path = "volume_errors.rs"]
mod errors;
#[path = "volume_load.rs"]
mod load;
#[path = "volume_local_copy.rs"]
mod local_copy;
#[path = "volume_password.rs"]
mod password;
#[path = "volume_paths.rs"]
mod paths;
#[path = "volume_read_progress.rs"]
mod read_progress;
#[path = "volume_remote_source.rs"]
mod remote_source;
#[path = "volume_scan.rs"]
mod scan;
#[path = "volume_streams.rs"]
mod streams;
#[path = "volume_top_level.rs"]
mod top_level;
#[path = "volume_wanted_source.rs"]
mod wanted_source;

pub use top_level::TopLevel;

/// A live content watch on the backing archive, paired with what it observes.
///
/// The two travel together because coverage is a property of THIS watch: it
/// comes from the mount the backing file sits on, which the caller resolves once
/// when arming it. Dropping the pair stops the OS watch and drops the claim
/// with it, so a stale coverage answer can't outlive the watch that earned it.
struct LiveContentWatch {
    /// Held to keep the OS watch alive; dropping it stops watching.
    #[allow(dead_code, reason = "The watch is kept alive by being held, not by being read")]
    watch: super::watch::ArchiveContentWatch,
    /// What this watch reports, capped by the backing file's storage.
    coverage: WatchCoverage,
}

/// A read-only [`Volume`] that presents a zip archive as a browsable folder.
pub struct ArchiveVolume {
    /// The volume physically holding the `.zip`. Source of the shared lane key
    /// and the space-info answer; later also the byte source for a remote parent.
    parent: Arc<dyn Volume>,
    /// Absolute path of the `.zip` on the parent volume. This is `root()`, and
    /// every inner entry's path joins under it.
    archive_path: AppPathBuf,
    /// The `.zip`'s native spelling, for a LOCAL parent's fast path (the `std::fs`
    /// stat, the `pread` source, the content watch): the local backing file
    /// crosses to the OS here, once. A refusal (a scheme path, a Windows name the
    /// OS can't hold) is kept and answered at the first local read, ❌ never a
    /// fallback to the app text.
    native: Result<PathBuf, NativeRefusal>,
    /// Which archive format (zip / tar+codec / 7z) — decided from the path at
    /// resolve time and threaded into every parse. Also drives the sequential
    /// access class ([`ArchiveFormat::is_sequential`]).
    format: ArchiveFormat,
    /// Where a self-extracting RAR's archive starts inside its `.exe` (`None` for every
    /// ordinary archive, which starts at byte 0). Every byte source this volume opens is
    /// shifted by it ([`ArchiveVolume::shifted`]), so the parser and the entry reads see a
    /// plain RAR. Always paired with `ArchiveFormat::Rar`, which is read-only.
    sfx_offset: Option<u64>,
    /// Display name: the archive file's own name.
    name: String,
    /// Parsed-index cache keyed by `(path, size, mtime)`. Shared as `Arc` so the
    /// blocking parse can run inside `spawn_blocking`; an external edit to the
    /// `.zip` (size/mtime change) is a natural miss and re-parse.
    cache: Arc<ArchiveIndexCache>,
    /// Live content watch on the backing `.zip`, and what it can observe. `None`
    /// until [`start_content_watch`](Self::start_content_watch) runs (the routing
    /// layer starts it once, when the volume first registers), or when the watch
    /// can't be established. Its presence is what
    /// [`listing_watch_coverage`](Volume::listing_watch_coverage) reports;
    /// dropping it (on LRU eviction) stops the OS watch.
    watch: Mutex<Option<LiveContentWatch>>,
    /// The password for a password-protected archive, remembered for the lifetime
    /// of THIS `ArchiveVolume` instance. `VolumeManager::resolve` mints one per
    /// archive and LRU-caches it, so this is exactly "remember for this archive"
    /// — and it's gone when the LRU evicts (a re-minted instance starts empty, so
    /// the frontend re-prompts). `Zeroizing` wipes the bytes on drop. A wrong
    /// password never persists: `set_password` overwrites, and a detected wrong
    /// attempt clears it (see [`clear_password`](Self::clear_password)).
    password: Mutex<Option<Zeroizing<String>>>,
    /// Everything this backend needs from the app around it. Only the content
    /// watch uses it today (the runtime it spawns on, and the listing seam its
    /// refresh goes through), but it's a constructor argument rather than a
    /// `start_content_watch` one because that's the shape every backend takes:
    /// the host is a value the app hands down, never a static a backend reaches.
    host: VolumeHost,
    /// The local copy an archive inside another archive reads through, made on
    /// first use and held for this volume's life (`volume_local_copy.rs`).
    /// Async-locked so concurrent reads wait for one unpack, not start two.
    local_copy: tokio::sync::Mutex<Option<local_copy::LocalCopy>>,
    /// Slows or holds a listing's parse, for a test ([`with_read_hook`](Self::with_read_hook)).
    #[cfg(any(test, feature = "testing"))]
    read_hook: Option<read_progress::ReadHook>,
}

impl ArchiveVolume {
    /// Builds a read-only archive volume over `archive_path` (a `format` archive
    /// on `parent`), asking `host` for whatever it can't answer itself.
    ///
    /// Cheap and infallible: the directory is parsed lazily on first use (and
    /// cached). The routing layer confirms the file is a real, supported archive
    /// (extension + magic) and picks the `format` before constructing one. A
    /// caller that only reads bytes (a test, a bench, a tool) passes
    /// [`VolumeHost::detached`], which answers everything with a no-op. A local
    /// parent's backing file crosses to the OS at [`AppPath::to_native`].
    pub fn new_at(parent: Arc<dyn Volume>, archive_path: AppPathBuf, format: ArchiveFormat, host: VolumeHost) -> Self {
        let name = archive_path
            .file_name()
            .map(|name| name.wire().into_owned())
            .unwrap_or_default();
        let native = crate::boundary::native_of(&archive_path);
        Self::assemble(parent, archive_path, native, name, format, host)
    }

    fn assemble(
        parent: Arc<dyn Volume>,
        archive_path: AppPathBuf,
        native: Result<PathBuf, NativeRefusal>,
        name: String,
        format: ArchiveFormat,
        host: VolumeHost,
    ) -> Self {
        Self {
            parent,
            archive_path,
            native,
            format,
            sfx_offset: None,
            name,
            cache: Arc::new(ArchiveIndexCache::new()),
            watch: Mutex::new(None),
            password: Mutex::new(None),
            host,
            local_copy: tokio::sync::Mutex::new(None),
            #[cfg(any(test, feature = "testing"))]
            read_hook: None,
        }
    }

    /// Runs `hook` on the parse's thread before each read a listing makes of the archive's
    /// file, so a test can play a slow or a silent drive.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_read_hook(mut self, hook: read_progress::ReadHook) -> Self {
        self.read_hook = Some(hook);
        self
    }

    /// A fresh count for one parse.
    fn read_meter(&self) -> Arc<read_progress::ReadMeter> {
        let meter = read_progress::ReadMeter::of(self.format);
        #[cfg(any(test, feature = "testing"))]
        let meter = meter.with_hook(self.read_hook.clone());
        Arc::new(meter)
    }

    /// Reads this volume's archive from `offset` on: a self-extracting RAR, whose archive
    /// starts after its `.exe` stub (the host passes what the probe found). The format must
    /// be [`ArchiveFormat::Rar`], so the volume stays read-only like every RAR.
    #[must_use]
    pub fn with_sfx_offset(mut self, offset: u64) -> Self {
        debug_assert!(self.format == ArchiveFormat::Rar, "only a RAR can be self-extracting");
        self.sfx_offset = Some(offset);
        self
    }

    /// The format this volume reads its archive as: what the host registered it with,
    /// which for a name the person added is the one its BYTES were confirmed as. The
    /// host's write guard and its archive-writability answer ask this, ❌ never the
    /// name, for such an archive (`DETAILS.md` § "Archive extensions the person added").
    pub fn format(&self) -> ArchiveFormat {
        self.format
    }

    /// Whether this volume reads its archive through `parent`, that very instance: a share
    /// that left and came back is another one, and this volume still reads through the old.
    pub fn reads_through(&self, parent: &Arc<dyn Volume>) -> bool {
        Arc::ptr_eq(&self.parent, parent)
    }

    /// `source` as this volume's archive: shifted past a self-extracting stub, else as is.
    pub(super) fn shifted(&self, source: Arc<dyn ArchiveByteSource>) -> Arc<dyn ArchiveByteSource> {
        shifted_by(self.sfx_offset, source)
    }

    /// Drops the parsed index, so the next read re-parses the archive. The host
    /// calls it after its own edit: the cache key's `(size, mtime)` can come out
    /// unchanged at its resolution (a same-length rename on a remote parent,
    /// whose mtime is whole seconds), and a stale hit would show the old entries.
    pub fn forget_parsed_index(&self) {
        self.cache.clear();
    }

    /// Starts the live content watch on the backing `.zip` so an external edit
    /// (an editor rewriting it, a `cp` over it, a future in-app mutation's final
    /// rename) refreshes any open listing inside the zip.
    ///
    /// Called once by the app's archive routing layer (`VolumeManager::resolve`)
    /// when this volume first registers, so repeated resolves of an
    /// already-registered archive don't churn watchers; a no-op if a watch is
    /// already live. `parent_volume_id` is the drive id the listing cache keys
    /// on, threaded through so the refresh re-resolves back to this archive.
    ///
    /// `coverage` is what a watch on the backing file can see, which only the
    /// caller can know: this watch is an OS directory watch on the archive's
    /// parent, so an archive on an OS-mounted network share earns
    /// [`WatchCoverage::ThisMachineOnly`] (FSEvents there is blind to other
    /// clients), and one on local disk earns [`WatchCoverage::EveryWriter`].
    /// The mount probe is per-platform and lives app-side, which is why this
    /// crate takes the answer rather than computing it.
    ///
    /// A REMOTE parent has no local path for `notify` to watch, so this returns
    /// without arming one and `listing_watch_coverage` stays
    /// [`WatchCoverage::None`]. Asked anyway, `notify` would refuse an
    /// `sftp://…` / `smb://…` directory and log a warning per archive
    /// registration, which reads like a broken watch in an error report rather
    /// than the expected answer.
    pub fn start_content_watch(&self, parent_volume_id: &VolumeId, coverage: WatchCoverage) {
        if !self.parent_is_local() {
            return;
        }
        let mut watch = self.watch.lock_ignore_poison();
        if watch.is_some() {
            return;
        }
        let Ok(native) = self.native.clone() else {
            return;
        };
        *watch = super::watch::start_watch(
            native,
            self.archive_path.clone(),
            parent_volume_id.clone(),
            Arc::clone(&self.cache),
            self.host.clone(),
        )
        .map(|watch| LiveContentWatch { watch, coverage });
    }

    /// Whether this volume's content watch is live AND holds an OS stream. A test build
    /// arms a scripted one unless the archive opted in with
    /// [`watch_for_real`](crate::watch::watch_for_real).
    #[cfg(any(test, feature = "testing"))]
    pub fn content_watch_has_os_stream(&self) -> bool {
        self.watch
            .lock_ignore_poison()
            .as_ref()
            .is_some_and(|live| live.watch.has_os_stream())
    }

    /// Maps a path from the volume's namespace to the archive-inner path the
    /// index keys on (`/`-separated, no surrounding slashes, root is `""`).
    ///
    /// The rule, and the spellings it accepts: `volume_paths.rs`.
    ///
    /// # Errors
    ///
    /// `NotFound` for a path holding a name with no text in the archive's alphabet (a raw
    /// byte in a zip, an unpaired surrogate in a 7z): no entry is named that, and a lossy
    /// look-alike could name another one.
    fn inner_path(&self, path: &AppPath) -> Result<String, VolumeError> {
        paths::inner_path(&self.archive_path, path, self.format.namer())
            .ok_or_else(|| VolumeError::NotFound(path.wire().into_owned()))
    }

    /// The path of the entry at `inner` under the archive, spelled through its alphabet.
    fn entry_path(&self, inner: &str) -> paths::EntryPath {
        entry_path(&self.archive_path, inner, self.format.namer())
    }

    /// The `.zip`'s native path, for the local fast path.
    fn native_backing(&self) -> Result<PathBuf, VolumeError> {
        self.native.clone().map_err(|why| VolumeError::IoError {
            message: why.to_string().into(),
            raw_os_error: None,
        })
    }

    /// The row of `node`: its name spelled through the archive's alphabet (❌ never read as
    /// the app spelling, which would turn a literal escape-range code point into a LIVE
    /// escape, a different name) and its path the inner path joined under the archive path,
    /// so it renders transparently as `/path/to/foo.zip/inner`. The archive root (`""`)
    /// carries the archive's own name and path.
    fn node_row(&self, volume_name: &str, node: &ArchiveNode) -> Result<FileEntry, cmdr_fs::entry::NotARow> {
        use cmdr_fs::entry::NotARow;
        let (name, path) = if node.path.is_empty() {
            let name = cmdr_fs::app_path::AppName::from_listed_text(volume_name)
                .map_err(NotARow::Name)?
                .into_owned();
            (name, root_row_text(&self.archive_path))
        } else {
            let name = cmdr_fs::app_path::AppNameBuf::from_native_text(&node.name, self.format.namer())
                .map_err(NotARow::Name)?;
            (name, self.entry_path(&node.path).row_text())
        };
        let path = AppPath::from_listed_row(&path).map_err(NotARow::Path)?.into_owned();
        Ok(FileEntry::new(name, path, node.is_dir, node.is_symlink))
    }

    /// The listing's row of `node`, or `None` (logged) for one whose name no row holds.
    fn listed_row(&self, node: &ArchiveNode) -> Option<FileEntry> {
        self.node_row(&self.name, node)
            .inspect_err(|why| why.skip_listed(&node.name, &self.entry_path(&node.path).row_text()))
            .ok()
            .map(|row| with_node_facts(row, node))
    }

    /// `NotFound` for the inner path `inner`, named under the archive.
    fn not_found(&self, inner: &str) -> VolumeError {
        VolumeError::NotFound(self.entry_path(inner).row_text())
    }

    /// Why `inner` didn't list: `NestedArchive` when it is, or goes through, an
    /// archive-named FILE in this archive (its row reads as an archive, so Enter
    /// lists it; the host's routing serves nested archives up to
    /// `MAX_ARCHIVE_NESTING`, getcmdr/cmdr#1549, so one reaching here is one routing
    /// didn't take, past that cap for one), else `NotFound`. Named by the same predicate that marks a row `is_archive`.
    fn unlistable(&self, index: &ArchiveIndex, inner: &str) -> VolumeError {
        let mut prefix_end = 0;
        for part in inner.split('/') {
            prefix_end += part.len();
            let prefix = &inner[..prefix_end];
            prefix_end += 1;
            match index.get(prefix) {
                Some(node) if node.is_dir => {}
                Some(node) if has_supported_archive_extension(&node.name) => {
                    return VolumeError::NestedArchive(self.entry_path(prefix).row_text());
                }
                _ => break,
            }
        }
        self.not_found(inner)
    }

    /// Whether the parent stores the `.zip` on the local filesystem — a plain
    /// local drive OR an OS-mounted share (both served by `LocalPosixVolume`,
    /// which reports `supports_local_fs_access() = true`). Then the fast local
    /// path applies: `std::fs` stat + a `LocalFileSource` `pread`. Otherwise the
    /// archive is remote-backed (direct SMB / MTP) and every read flows through
    /// the parent volume (a `VolumeByteSource`).
    fn parent_is_local(&self) -> bool {
        self.parent.supports_local_fs_access()
    }

    /// Loads the index + byte source and opens a streaming reader for `path`.
    /// `offset` is the decompressed byte offset the returned stream starts at
    /// (0 = the whole entry). Streams at once, a copy's read as much as a
    /// viewer's: an entry whose size the archive doesn't record exactly (a
    /// single `.gz`) declares no length and reports its decode's progress
    /// through the compressed bytes instead (`VolumeReadStream::stored_progress`).
    #[allow(
        clippy::type_complexity,
        reason = "mirrors the VolumeReadStream trait method's pinned-boxed-future return shape"
    )]
    fn open_stream<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let inner = self.inner_path(path);
        Box::pin(async move {
            let inner = inner?;
            let (index, source, lease) = self.load().await?;
            let password = self.password_snapshot();
            let password = password.as_deref().map(String::as_str);
            // The entry's xattrs ride its stream (`VolumeReadStream::metadata`),
            // so a zip sidecar is read here, before the first byte: one more
            // entry read, and only for an entry that HAS a sidecar.
            let runtime = self.host.runtime();
            let xattrs = match index
                .copied_xattrs(&inner, Arc::clone(&source), password, &runtime)
                .await
            {
                Ok(xattrs) => xattrs,
                Err(err) => {
                    lease.close().await;
                    return Err(to_volume_error(err));
                }
            };
            // `open_read` only looks the entry up and spawns the decompress
            // producer (on the host runtime's blocking pool), so it's cheap here.
            // With no password an encrypted entry fails fast here (`Encrypted` →
            // `NeedsPassword`); a WRONG password surfaces later, during streaming
            // (the decrypt/verify runs inside the producer), as the same typed
            // signal — the frontend retries after `unlock_container`.
            let reader = match index.open_read(&inner, source, password, &runtime) {
                Ok(reader) => reader,
                Err(err) => {
                    lease.close().await;
                    return Err(to_volume_error(err));
                }
            };
            Ok(Box::new(ArchiveVolumeReadStream {
                reader,
                skip_remaining: offset,
                delivered: 0,
                modified_at: streams::recorded_date(index.get(&inner).and_then(|node| node.modified)),
                mode: index.get(&inner).and_then(|node| node.mode),
                xattrs,
                lease,
            }) as Box<dyn VolumeReadStream>)
        })
    }
}

impl Volume for ArchiveVolume {
    fn name(&self) -> &str {
        &self.name
    }

    fn backend_kind(&self) -> cmdr_fs::volume::BackendKind {
        cmdr_fs::volume::BackendKind::Archive
    }

    /// The format's own: a 7z names entries in UTF-16, a zip or tar in bytes.
    fn namer(&self) -> cmdr_fs::app_path::Namer {
        self.format.namer()
    }

    fn root(&self) -> &AppPath {
        &self.archive_path
    }

    /// An entry is its path.
    fn node_identity<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Answering<'a, Result<Option<cmdr_fs::volume::NodeIdentity>, VolumeError>> {
        Box::pin(async { Ok(None) })
    }

    /// Nothing is written here.
    fn flush_writes(&self) -> Answering<'_, Result<cmdr_fs::volume::Flushed, VolumeError>> {
        Box::pin(async { Ok(cmdr_fs::volume::Flushed::ItsWord) })
    }

    /// Nothing can be made here.
    fn create_directory_errors_on_existing_dir(&self) -> bool {
        false
    }

    /// Nothing here can be deleted.
    fn delete_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _cancel: Option<&'a cmdr_fs::volume::CancellationToken>,
    ) -> Answering<'a, Result<(), VolumeError>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// The **parent's** lane key: archive work shares the physical device's lane
    /// so the operation manager can't run it in parallel with other work on the
    /// same mount, USB pipe, or SMB session. Never the archive path.
    fn lane_key(&self) -> LaneKey {
        self.parent.lane_key()
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        let inner = self.inner_path(path);
        Box::pin(async move {
            let inner = inner?;
            let index = self.index_reporting(on_progress).await?;
            let nodes = index.list(&inner).ok_or_else(|| self.unlistable(&index, &inner))?;
            let entries: Vec<FileEntry> = nodes.iter().filter_map(|node| self.listed_row(node)).collect();

            // One cumulative progress tick, as the trait asks (backends call
            // `on_progress` at least once; the archive listing is atomic so
            // there's nothing incremental to report).
            if let Some(callback) = on_progress {
                callback(ListingProgress::of(&entries));
            }
            Ok(entries)
        })
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        let inner = self.inner_path(path);
        let volume_name = self.name.clone();
        Box::pin(async move {
            let inner = inner?;
            let index = self.index().await?;
            let node = index.get(&inner).ok_or_else(|| self.not_found(&inner))?;
            let row = self
                .node_row(&volume_name, &node)
                .map_err(cmdr_fs::entry::NotARow::into_volume_error)?;
            Ok(with_node_facts(row, &node))
        })
    }

    /// Each entry says what it is.
    fn tells_links_apart<'a>(&'a self) -> Answering<'a, Result<bool, VolumeError>> {
        Box::pin(async { Ok(true) })
    }

    fn presence<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Presence> + Send + 'a>> {
        let inner = self.inner_path(path);
        Box::pin(async move {
            // An archive that won't open (it needs a password, it doesn't parse,
            // its remote is lost) can't say what's inside: `Unknown`, ❌ never
            // `Absent`, which walked a pane out of a locked archive as if its
            // folder were deleted.
            match self.index().await {
                // A name with no text in the archive's alphabet names no entry.
                Ok(index) if inner.as_deref().is_ok_and(|inner| index.exists(inner)) => Presence::Present,
                Ok(_) => Presence::Absent,
                Err(_) => Presence::Unknown,
            }
        })
    }

    fn is_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        let inner = self.inner_path(path);
        Box::pin(async move {
            let inner = inner?;
            let index = self.index().await?;
            index.is_directory(&inner).ok_or_else(|| self.not_found(&inner))
        })
    }

    /// [`entry_kind`](Volume::entry_kind) settles it by itself.
    fn undecided_folder<'a>(
        &'a self,
        _picked: &'a [AppPathBuf],
        _go: cmdr_fs::volume::FoldersGo,
    ) -> Answering<'a, Result<Option<cmdr_fs::volume::FolderTwins>, VolumeError>> {
        Box::pin(async { Ok(None) })
    }

    // ---- Read-only: mutations are unsupported until zip mutation lands ------

    /// ❌ Never flip this to track "the user can edit this zip". Writing INTO a
    /// zip is the app's managed archive-edit flow (rewrite the whole archive
    /// through a staged temp, then rename), which never mutates through this
    /// volume; this answers only for the volume, and the volume mutates nothing.
    fn is_writable(&self) -> bool {
        false
    }

    // `create_file`, `create_directory`, `delete`, `rename`, and
    // `write_from_stream` inherit the trait's `NotSupported` default. Only
    // `create_directory_all` is overridden: its default would walk `exists()`
    // and return `Ok(())` for an already-present directory, silently claiming
    // success on a read-only volume. Every mutation is pinned by
    // `volume_test.rs::every_mutation_is_unsupported`.
    fn create_directory_all<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<DirectoryCreation, VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    // ---- Extract-out: streaming reads + copy scanning -----------------------

    fn supports_export(&self) -> bool {
        true
    }

    /// Reports the mode (zip external attributes, the tar header, 7z's unix
    /// extension) and the xattrs an AppleDouble sidecar or a pax record carries.
    /// Keeps nothing: a copy INTO an archive goes through the mutator.
    fn metadata_caps(&self) -> cmdr_fs::metadata::MetadataCaps {
        cmdr_fs::metadata::MetadataCaps {
            reports: MetadataClasses::MODE.union(MetadataClasses::XATTRS),
            ..cmdr_fs::metadata::MetadataCaps::NONE
        }
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    /// One at a time for now (the plan pins a single stream in flight against an
    /// archive for the read-only phase). The core supports concurrent independent
    /// reads, so raising this later is a one-line change.
    fn max_concurrent_ops(&self) -> usize {
        1
    }

    /// A compressed tar or 7z is sequential-access (see
    /// [`Volume::extraction_is_sequential`] and [`ArchiveFormat::is_sequential`]);
    /// a plain `.tar` and a zip are random-access.
    ///
    /// A single compressed file is sequential too, but it holds ONE file, so its
    /// per-entry read is already the one decode a one-pass extract would be.
    /// Answering `false` sends a copy of its folder through the per-file pipe,
    /// the one path that copies a file of unknown length (and measures it first
    /// for a destination that needs the length: `transfer/volume/DETAILS.md` §
    /// "A source of unknown length").
    fn extraction_is_sequential(&self, _path: &AppPath) -> bool {
        self.format.is_sequential() && !matches!(self.format, ArchiveFormat::Compressed(_))
    }

    /// The files whose format records no exact size: a single compressed file's
    /// one (`.gz`, `.bz2`, `.br`, `.Z`, a zstd or LZ4 frame without one), and a
    /// RAR entry of unknown size (`rar -si`), read off the parsed index.
    fn unknown_length_files<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = usize> + Send + 'a>> {
        Box::pin(async move {
            if !matches!(
                self.format,
                ArchiveFormat::Compressed(_) | ArchiveFormat::Rar | ArchiveFormat::DiskImage(_)
            ) {
                return 0;
            }
            match self.index().await {
                Ok(index) => self
                    .inner_path(path)
                    .map_or(0, |inner| index.unknown_length_files(&inner)),
                // The scan that just ran read this same index; one that can't be
                // read now fails the copy's own open the same way.
                Err(_) => 0,
            }
        })
    }

    /// Off the index the last lookup answered with: a listing, a scan, or a read of any entry.
    fn unlisted_files(&self) -> usize {
        self.cache.latest().map_or(0, |index| index.unlisted_files())
    }

    fn check_before_copying_out<'a>(
        &'a self,
        on_progress: &'a (dyn Fn(SourceCheckProgress) + Sync),
    ) -> Answering<'a, Result<(), VolumeError>> {
        Box::pin(self.check_image(on_progress))
    }

    /// A disk image nobody compared with its checksums.
    fn copies_go_unchecked(&self) -> bool {
        self.cache.latest().is_some_and(|index| index.goes_unchecked())
    }

    fn scan_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<CopyScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.scan_subtree(path, cmdr_fs::os_junk_files::OsJunkFiles::Include)
                .await
        })
    }

    /// Overridden so a transfer's tree gets every entry, not one opaque row per
    /// source (`volume_scan.rs`).
    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a ScanBoundary<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<BatchScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.scan_batch(paths, boundary).await })
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        self.open_stream(path, 0)
    }

    fn open_read_stream_at_offset<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        self.open_stream(path, offset)
    }

    /// Opens the one-pass extractor over `paths` (files and folders) for a
    /// compressed tar, 7z, cab, or RAR, so a bulk extract decodes the stream ONCE
    /// instead of once per file. Parses the index (cached) and opens a byte
    /// source, then hands both to [`ArchiveIndex::open_members_extract`]. The
    /// returned [`ArchiveSequentialExtract`] yields the files in archive order.
    fn open_sequential_extract<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn SequentialExtract>, VolumeError>> + Send + 'a>> {
        let inner: Result<Vec<String>, VolumeError> = paths.iter().map(|path| self.inner_path(path)).collect();
        let archive_path = self.archive_path.clone();
        Box::pin(async move {
            let inner = inner?;
            let (index, source, lease) = self.load().await?;
            // A random-access zip never routes here. A content-encrypted 7z or
            // RAR is decryptable, so the per-archive password is threaded; a
            // plaintext tar ignores it.
            let password = self.password_snapshot();
            let roots: Vec<&str> = inner.iter().map(String::as_str).collect();
            let reader = index.open_members_extract(
                &roots,
                source,
                password.as_deref().map(String::as_str),
                &self.host.runtime(),
            );
            Ok(Box::new(ArchiveSequentialExtract::new(
                reader,
                archive_path,
                self.format.namer(),
                lease,
            )) as Box<dyn SequentialExtract>)
        })
    }

    /// The files in the order their bytes come in the archive's decode, off the
    /// parsed index (cached by the copy's scan). An index that can't be read now
    /// leaves the order as given: the one-pass open then fails the same way, and
    /// each file reads alone.
    fn sequential_extract_order<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<AppPathBuf>> + Send + 'a>> {
        Box::pin(async move {
            let Ok(index) = self.index().await else {
                return paths.to_vec();
            };
            // A path outside this archive names nothing in it, like the root.
            let inner: Vec<String> = paths
                .iter()
                .map(|path| self.inner_path(path).unwrap_or_default())
                .collect();
            let inner: Vec<&str> = inner.iter().map(String::as_str).collect();
            let mut ordered: Vec<_> = index.stream_positions(&inner).into_iter().zip(paths).collect();
            ordered.sort_by_key(|(position, _)| (position.is_none(), *position));
            ordered.into_iter().map(|(_, path)| path.clone()).collect()
        })
    }

    /// Where a link points, exactly as the archive stores it. One nobody could make a
    /// link of has nothing to copy (`NoContent`), a counted skip like a link the
    /// destination can't hold.
    fn read_link_target<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<PathBuf>, VolumeError>> + Send + 'a>> {
        let inner = self.inner_path(path);
        Box::pin(async move {
            let inner = inner?;
            let index = self.index().await?;
            let points_at = match index.link_target_from_headers(&inner).map_err(to_volume_error)? {
                HeaderTarget::Said(points_at) => points_at,
                HeaderTarget::InData => {
                    let (index, source, lease) = self.load().await?;
                    let password = self.password_snapshot();
                    let password = password.as_deref().map(String::as_str);
                    let read = index.link_target(&inner, source, password, &self.host.runtime()).await;
                    lease.close().await;
                    read.map_err(to_volume_error)?
                }
            };
            match points_at {
                None => Ok(None),
                Some(LinkPointsAt::Target(target)) => Ok(Some(PathBuf::from(&*target))),
                Some(LinkPointsAt::Unreadable) => Err(VolumeError::NoContent(self.entry_path(&inner).row_text())),
            }
        })
    }

    /// An archive's links are leaves, which nothing here follows.
    fn resolved_path<'a>(&'a self, _path: &'a AppPath) -> Answering<'a, RealPath> {
        Box::pin(async { RealPath::CantSay })
    }

    /// An archive's links are leaves.
    fn reached_node<'a>(&'a self, _path: &'a AppPath) -> Answering<'a, Option<cmdr_fs::file_identity::FileId>> {
        Box::pin(async { None })
    }

    /// An archive comes from anyone.
    fn links_land_last(&self) -> bool {
        true
    }

    /// Off the index the scan right before read, with no round trip to check it: a copy
    /// that acts on a stale answer gets no bytes for a link all the same.
    fn links_among<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<AppPathBuf>> + Send + 'a>> {
        Box::pin(async move {
            let index = match self.cache.latest() {
                Some(index) => index,
                None => match self.index().await {
                    Ok(index) => index,
                    // Each source's own read says what's wrong.
                    Err(_) => return Vec::new(),
                },
            };
            let is_link = |path: &&AppPathBuf| {
                let inner = self.inner_path(path).ok();
                inner
                    .and_then(|inner| index.get(&inner))
                    .is_some_and(|node| node.is_symlink)
            };
            paths.iter().filter(is_link).cloned().collect()
        })
    }

    /// A folder's xattrs, from its `__MACOSX` sidecar (read now, one entry read)
    /// or its tar pax records (held since the parse). A folder with neither
    /// costs no byte source and no read.
    fn folder_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        wanted: MetadataClasses,
    ) -> Pin<Box<dyn Future<Output = CarriedMetadata> + Send + 'a>> {
        let inner = self.inner_path(path);
        Box::pin(async move {
            let Ok(inner) = inner else {
                return CarriedMetadata::default();
            };
            if !wanted.contains(MetadataClasses::XATTRS) {
                return CarriedMetadata::default();
            }
            let carries = self.index().await.is_ok_and(|index| index.has_carried_xattrs(&inner));
            if !carries {
                return CarriedMetadata::default();
            }
            let (index, source, lease) = match self.load().await {
                Ok(loaded) => loaded,
                Err(e) => {
                    log::debug!(
                        target: "archive",
                        "Couldn't read the folder {}'s xattrs: {}",
                        LogPrivate::dir_path(&inner),
                        LogError(&e)
                    );
                    return CarriedMetadata::default();
                }
            };
            let password = self.password_snapshot();
            let xattrs = index
                .item_xattrs(
                    &inner,
                    source,
                    password.as_deref().map(String::as_str),
                    &self.host.runtime(),
                )
                .await;
            lease.close().await;
            CarriedMetadata {
                xattrs,
                ..CarriedMetadata::default()
            }
        })
    }

    /// The names a person would miss an entry for, from the index and, for an entry that has one, its
    /// `__MACOSX` sidecar. One load for all of `paths`.
    fn list_xattrs_many<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<XattrNames>> + Send + 'a>> {
        Box::pin(async move {
            let (index, source, lease) = match self.load().await {
                Ok(loaded) => loaded,
                Err(e) => return paths.iter().map(|_| Err(e.clone())).collect(),
            };
            let password = self.password_snapshot();
            let password = password.as_deref().map(String::as_str);
            let runtime = self.host.runtime();
            let mut answers = Vec::with_capacity(paths.len());
            for path in paths {
                answers.push(match self.inner_path(path) {
                    Ok(inner) if index.has_carried_xattrs(&inner) => index
                        .item_xattr_names(&inner, Arc::clone(&source), password, &runtime)
                        .await
                        .ok_or(VolumeError::NotSupported),
                    Ok(_) => Ok(Vec::new()),
                    Err(e) => Err(e),
                });
            }
            lease.close().await;
            answers
        })
    }

    // ---- Capability flags: set explicitly, don't inherit defaults -----------

    /// `None`: an archive isn't a local FS path. Inner entries aren't reachable
    /// via `std::fs`, so there's no `copyfile(2)` fast path to advertise.
    /// `true`: this volume's root is the `.zip` FILE, which lives inside the
    /// volume that holds it. See [`Volume::routes_over_a_parent`].
    fn routes_over_a_parent(&self) -> bool {
        true
    }

    /// Off the parsed index. One that can't be read says nothing was left out: its listings fail.
    fn listings_end_early<'a>(&'a self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move { self.index().await.is_ok_and(|index| index.ends_early()) })
    }

    fn as_password_locked(&self) -> Option<&dyn PasswordLocked> {
        Some(self)
    }

    /// `true`: an entry comes out as a decode stream only, so an archive inside
    /// this one reads through a local copy (`volume_local_copy.rs`).
    fn reads_need_a_local_copy(&self) -> bool {
        true
    }

    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }

    /// The archive file itself, when the parent stores it locally (the same test
    /// that picks the `LocalFileSource` fast path, [`Self::parent_is_local`]).
    fn local_backing_file(&self) -> Option<&Path> {
        // Inside another archive, that one is the file. Any other parent has none.
        let own = self.parent_is_local().then_some(&self.native);
        own.map_or_else(|| self.parent.local_backing_file(), |native| native.as_deref().ok())
    }

    /// `false`: inner paths can't be stat'd or read via `std::fs` (they live
    /// inside the zip), so the legacy synthetic-diff path must be skipped.
    fn supports_local_fs_access(&self) -> bool {
        false
    }

    /// `None`: a read-only archive's space never changes, so don't poll it (the
    /// trait default `Some(2s)` would poll pointlessly).
    fn space_poll_interval(&self) -> Option<std::time::Duration> {
        None
    }

    /// Delegates to the parent volume. An archive isn't a disk with its own free
    /// space; any edit (temp+rename) lands on the parent drive, so the
    /// parent's space is the honest, non-blocking answer.
    fn get_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.parent.get_space_info().await })
    }

    /// The parent's answer for the filesystem holding the `.zip`, whatever `path`
    /// inside it is asked about: an edit lands beside the `.zip` (temp+rename), so
    /// that's the filesystem a copy into the archive fills, and on a phone it can
    /// be an SD card the parent's volume-wide figure doesn't describe.
    fn get_space_info_at<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.parent.get_space_info_at(&self.archive_path).await })
    }

    /// Covered only while the content watch is genuinely live (established by
    /// [`start_content_watch`](Self::start_content_watch) and not yet dropped by
    /// LRU eviction). If the watch failed to establish, this stays
    /// [`WatchCoverage::None`], so a listing never claims freshness the backend
    /// can't back.
    ///
    /// A live watch reports whatever ceiling the caller armed it with, so an
    /// archive on an OS-mounted network share answers `ThisMachineOnly` (the
    /// watch is FSEvents on the archive's parent directory, which is blind to
    /// other clients on the share) while one on local disk answers
    /// `EveryWriter`. A remote-BACKED archive never arms a watch at all, so it
    /// stays `None` by construction (`volume_test.rs`).
    fn listing_watch_coverage(&self, _path: &AppPath) -> WatchCoverage {
        self.watch
            .lock_ignore_poison()
            .as_ref()
            .map_or(WatchCoverage::None, |live| live.coverage)
    }
}

/// `source` read from `offset` on when there is one, else as is.
pub(super) fn shifted_by(offset: Option<u64>, source: Arc<dyn ArchiveByteSource>) -> Arc<dyn ArchiveByteSource> {
    match offset {
        Some(offset) => Arc::new(crate::sfx::OffsetSource::new(source, offset)),
        None => source,
    }
}

/// Runs a blocking archive-parse closure on `runtime`'s blocking pool (the
/// host's, never an ambient one), mapping a `JoinError` — a PANIC inside the
/// closure — to a typed [`VolumeError`] instead of `expect`-aborting the whole
/// process.
///
/// This DELIBERATELY differs from the repo's usual expect-on-join idiom
/// (`spawn_blocking(...).await.expect("…the task is uncancelable")`): every path
/// here parses UNTRUSTED bytes, and a malformed archive can panic deep in the
/// zip decoder. That must surface as a handled error on the one path being read,
/// never take the app down. The closure is uncancelable, so the only `JoinError`
/// is a panic.
async fn parse_blocking<T, F>(runtime: &Runtime, closure: F) -> Result<T, VolumeError>
where
    F: FnOnce() -> Result<T, VolumeError> + Send + 'static,
    T: Send + 'static,
{
    match runtime.spawn_blocking(closure).await {
        Ok(result) => result,
        Err(join_err) => Err(VolumeError::IoError {
            message: join_err.to_string().into(),
            raw_os_error: None,
        }),
    }
}

/// Fills `row` (made by `ArchiveVolume::node_row`) with the rest of what
/// `node` says.
fn with_node_facts(row: FileEntry, node: &ArchiveNode) -> FileEntry {
    FileEntry {
        size: node.size,
        // `ArchiveNode::modified` is Unix seconds, matching `FileEntry`; a
        // negative (pre-1970) timestamp is dropped rather than wrapped.
        modified_at: node.modified.and_then(|secs| u64::try_from(secs).ok()),
        // The mode the archive recorded, or `FileEntry`'s "no permission
        // concept" sentinel when it recorded none. The copy engine reads this to
        // decide what an extracted file lands as, so ❌ never a plausible
        // default: a fabricated `0o644` would widen a landed file under a strict
        // umask on the word of an archive that said nothing.
        permissions: node.mode.unwrap_or(0),
        // The archive listing is complete in one pass — no deferred metadata.
        ..row
    }
}

#[cfg(test)]
#[path = "volume_test.rs"]
mod volume_test;

#[cfg(test)]
#[path = "volume_apple_double_test.rs"]
mod volume_apple_double_test;

#[cfg(test)]
#[path = "volume_runtime_test.rs"]
mod volume_runtime_test;

#[cfg(test)]
#[path = "volume_compressed_test.rs"]
mod volume_compressed_test;

#[cfg(test)]
#[path = "volume_lha_test.rs"]
mod volume_lha_test;

#[cfg(test)]
#[path = "volume_cab_test.rs"]
mod volume_cab_test;

#[cfg(test)]
#[path = "volume_rar_test.rs"]
mod volume_rar_test;

#[cfg(test)]
#[path = "volume_rar_password_test.rs"]
mod volume_rar_password_test;

#[cfg(test)]
#[path = "volume_rar_volumes_test.rs"]
mod volume_rar_volumes_test;

#[cfg(test)]
#[path = "volume_remote_source_test.rs"]
mod volume_remote_source_test;

#[cfg(test)]
#[path = "volume_escape_names_test.rs"]
mod volume_escape_names_test;

#[cfg(test)]
#[path = "volume_nested_test.rs"]
mod volume_nested_test;

#[cfg(test)]
#[path = "volume_disk_image_test.rs"]
mod volume_disk_image_test;
