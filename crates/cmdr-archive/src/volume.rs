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
//! Only a **local** parent is exercised now: the backing bytes come from a
//! [`LocalFileSource`] opened over the archive path. When remote-backed archives
//! land, a remote parent supplies bytes by implementing [`ArchiveByteSource`]
//! over its ranged reads, with no change to the index/reader layer.

use cmdr_fs::app_path::{AppPath, AppPathBuf, NativeRefusal, PathArithmetic};
use cmdr_fs::volume::Presence;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use zeroize::Zeroizing;

use super::{
    ArchiveByteSource, ArchiveError, ArchiveFormat, ArchiveIndex, ArchiveIndexCache, ArchiveNode, LocalFileSource,
};
use cmdr_fs::archive_format::has_supported_archive_extension;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{CarriedMetadata, MetadataClasses};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{
    BatchScanResult, CopyScanResult, DirectoryCreation, LaneKey, ListingProgress, LockedContainer, PasswordLocked,
    ScanBoundary, SequentialExtract, SpaceInfo, UnlockOutcome, Volume, VolumeError, VolumeReadStream, WatchCoverage,
};
use paths::{entry_path, root_row_text};
use streams::{ArchiveSequentialExtract, ArchiveVolumeReadStream, VolumeByteSource};

#[path = "volume_load.rs"]
mod load;
#[path = "volume_paths.rs"]
mod paths;
#[path = "volume_scan.rs"]
mod scan;
#[path = "volume_streams.rs"]
mod streams;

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
}

impl ArchiveVolume {
    /// Builds a read-only archive volume over `archive_path` (a `format` archive),
    /// backed by `parent`, asking `host` for whatever it can't answer itself.
    ///
    /// Cheap and infallible: the directory is parsed lazily on first use (and
    /// cached). The routing layer confirms the file is a real, supported archive
    /// (extension + magic) and picks the `format` before constructing one. A
    /// caller that only reads bytes (a test, a bench, a tool) passes
    /// [`VolumeHost::detached`], which answers everything with a no-op.
    ///
    /// `archive_path` is the `std::path` spelling today's callers hold: it stays
    /// the native path the local fast path opens, exactly as given, and its app
    /// spelling is the bridge's, so `root()` keeps its text. [`Self::new_at`] is
    /// the typed form.
    pub fn new(parent: Arc<dyn Volume>, archive_path: PathBuf, format: ArchiveFormat, host: VolumeHost) -> Self {
        let name = archive_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let app = AppPath::legacy_unchecked(&archive_path).into_owned();
        Self::assemble(parent, app, Ok(archive_path), name, format, host)
    }

    /// [`Self::new`] for an app path: the archive at `archive_path` on `parent`.
    /// A local parent's backing file crosses to the OS at
    /// [`AppPath::to_native`].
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
            name,
            cache: Arc::new(ArchiveIndexCache::new()),
            watch: Mutex::new(None),
            password: Mutex::new(None),
            host,
        }
    }

    /// Stores the password for this archive, overwriting any previous one (so a
    /// fresh attempt replaces a rejected password). The host reaches it through
    /// the [`PasswordLocked`] seam after the frontend prompts.
    pub fn set_password(&self, password: String) {
        *self.password.lock_ignore_poison() = Some(Zeroizing::new(password));
    }

    /// Forgets any stored password (the person cancelled the prompt, through the
    /// [`PasswordLocked`] seam, and the internal wrong-password reset).
    pub fn clear_password(&self) {
        *self.password.lock_ignore_poison() = None;
    }

    /// Drops the parsed index, so the next read re-parses the archive. The host
    /// calls it after its own edit: the cache key's `(size, mtime)` can come out
    /// unchanged at its resolution (a same-length rename on a remote parent,
    /// whose mtime is whole seconds), and a stale hit would show the old entries.
    pub fn forget_parsed_index(&self) {
        self.cache.clear();
    }

    /// A cloned snapshot of the stored password to move into the blocking read
    /// closure. Cloning keeps it `Zeroizing`, so the transient copy is wiped when
    /// the closure ends.
    fn password_snapshot(&self) -> Option<Zeroizing<String>> {
        self.password.lock_ignore_poison().clone()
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
    pub fn start_content_watch(&self, parent_volume_id: &str, coverage: WatchCoverage) {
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
            parent_volume_id.to_string(),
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

    /// `NotFound` for the inner path `inner`, named under the archive.
    fn not_found(&self, inner: &str) -> VolumeError {
        VolumeError::NotFound(self.entry_path(inner).row_text())
    }

    /// Why `inner` didn't list: `NestedArchive` when it is, or goes through, an
    /// archive-named FILE in this archive (its row reads as an archive, so Enter
    /// lists it, and nested archives aren't browsable yet: getcmdr/cmdr#1549),
    /// else `NotFound`. Named by the same predicate that marks a row `is_archive`.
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
    /// the parent volume's `read_range` (a [`VolumeByteSource`]).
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
            let (index, source) = self.load().await?;
            let password = self.password_snapshot();
            let password = password.as_deref().map(String::as_str);
            // The entry's xattrs ride its stream (`VolumeReadStream::metadata`),
            // so a zip sidecar is read here, before the first byte: one more
            // entry read, and only for an entry that HAS a sidecar.
            let runtime = self.host.runtime();
            let xattrs = index.item_xattrs(&inner, Arc::clone(&source), password, &runtime).await;
            // `open_read` only looks the entry up and spawns the decompress
            // producer (on the host runtime's blocking pool), so it's cheap here.
            // With no password an encrypted entry fails fast here (`Encrypted` →
            // `NeedsPassword`); a WRONG password surfaces later, during streaming
            // (the decrypt/verify runs inside the producer), as the same typed
            // signal — the frontend retries after `unlock_container`.
            let reader = index
                .open_read(&inner, source, password, &runtime)
                .map_err(to_volume_error)?;
            Ok(Box::new(ArchiveVolumeReadStream {
                reader,
                skip_remaining: offset,
                delivered: 0,
                modified_at: streams::recorded_date(index.get(&inner).and_then(|node| node.modified)),
                mode: index.get(&inner).and_then(|node| node.mode),
                xattrs,
            }) as Box<dyn VolumeReadStream>)
        })
    }
}

/// An archive stores the password unchecked: it can only tell a wrong one by
/// decrypting, which happens on the next read (`NeedsPassword { wrong_attempt:
/// true }`). It keeps the trait's `remember_password`, which files nothing: an
/// archive's password lives on this instance only and is never saved anywhere.
impl PasswordLocked for ArchiveVolume {
    fn unlock<'a>(
        &'a self,
        password: String,
    ) -> Pin<Box<dyn Future<Output = Result<UnlockOutcome, VolumeError>> + Send + 'a>> {
        // Inside the future, so a host that drops it unpolled stored nothing.
        Box::pin(async move {
            self.set_password(password);
            Ok(UnlockOutcome::Stored)
        })
    }

    fn forget_password(&self) {
        self.clear_password();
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
        let volume_name = self.name.clone();
        Box::pin(async move {
            let inner = inner?;
            let index = self.index().await?;
            let nodes = index.list(&inner).ok_or_else(|| self.unlistable(&index, &inner))?;
            let entries: Vec<FileEntry> = nodes
                .iter()
                .filter_map(|node| {
                    self.node_row(&volume_name, node)
                        .inspect_err(|why| why.skip_listed(&node.name, &self.entry_path(&node.path).row_text()))
                        .ok()
                        .map(|row| with_node_facts(row, node))
                })
                .collect();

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
            if !matches!(self.format, ArchiveFormat::Compressed(_) | ArchiveFormat::Rar) {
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
            let (index, source) = self.load().await?;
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
            Ok(
                Box::new(ArchiveSequentialExtract::new(reader, archive_path, self.format.namer()))
                    as Box<dyn SequentialExtract>,
            )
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
            let mut ordered = paths.to_vec();
            if let Ok(index) = self.index().await {
                ordered.sort_by_cached_key(|path| {
                    let position = self
                        .inner_path(path)
                        .ok()
                        .and_then(|inner| index.stream_position(&inner));
                    (position.is_none(), position)
                });
            }
            ordered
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
            let (index, source) = match self.load().await {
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
            CarriedMetadata {
                xattrs: index
                    .item_xattrs(
                        &inner,
                        source,
                        password.as_deref().map(String::as_str),
                        &self.host.runtime(),
                    )
                    .await,
                ..CarriedMetadata::default()
            }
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

    fn as_password_locked(&self) -> Option<&dyn PasswordLocked> {
        Some(self)
    }

    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }

    /// The archive file itself, when the parent stores it locally (the same test
    /// that picks the `LocalFileSource` fast path, [`Self::parent_is_local`]).
    fn local_backing_file(&self) -> Option<&AppPath> {
        self.parent_is_local().then_some(&self.archive_path)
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

/// `path`'s `std::path` spelling, for what still speaks it: the shapes the typed
/// arithmetic doesn't take (`volume_paths.rs`), the transfer engine's
/// `ScanRecorder`, and the listing seam the content watch refreshes. The
/// transition bridge, one crossing for the whole volume; it goes once callers
/// hand typed, canonical paths, escapes join as themselves, and those seams take
/// app paths.
fn std_view(path: &AppPath) -> std::borrow::Cow<'_, std::path::Path> {
    path.as_std_legacy()
}

/// [`std_view`]'s way back: an entry path spelled by `Path::join`, as the app
/// path a transfer keys on (what the listing row reads as). Goes with it.
fn from_std_view(path: &std::path::Path) -> AppPathBuf {
    AppPath::legacy_unchecked(path).into_owned()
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

/// Maps the reading core's [`ArchiveError`] onto [`VolumeError`], typed only (no
/// message-string classification).
///
/// The path-shaped errors map to their native `VolumeError` twins so
/// path-aware callers keep working. Encryption maps to the typed
/// `NeedsPassword { wrong_attempt }` the frontend prompts on; the rejection
/// family (not-a-zip / unsupported / too-large) collapses to
/// `NotSupported`, damaged data to `ArchiveDamaged`, and a faulted byte
/// source to `IoError`: this is the mid-browse **backstop**. A listing words
/// all of them as one "damaged archive" copy
/// (`ListingErrorReason::ArchiveUnreadable`): `ArchiveDamaged` by its type, the
/// other two from the path at the listing seam (`listing_host/events.rs`). A
/// copy words `ArchiveDamaged` as its own "this archive entry is damaged".
fn to_volume_error(err: ArchiveError) -> VolumeError {
    // EXHAUSTIVE on purpose (no wildcard): a new `ArchiveError` variant must fail
    // to compile here and force a conscious mapping, rather than silently
    // defaulting to `NotSupported`. A future non-rejection variant (say a
    // transient source error once remote-backed archives land) would be
    // mis-served by a catch-all.
    // This is the repo's compile-time-tripwire convention (see `analytics.rs`).
    match err {
        // Path-shaped errors keep their native `VolumeError` twins so path-aware
        // callers keep working.
        ArchiveError::NotFound(path) => VolumeError::NotFound(path),
        ArchiveError::IsADirectory(path) => VolumeError::IsADirectory(path),
        // A structurally broken archive or an entry whose bytes don't decode: a
        // fact about the data, typed so a copy says "damaged" with no Retry and
        // sends no error report (cmdr-reports#142).
        ArchiveError::Corrupt(message) => VolumeError::ArchiveDamaged(message.into()),
        // A live byte-source fault: a serious I/O condition on the path being read.
        ArchiveError::Io(message) => VolumeError::IoError {
            message,
            raw_os_error: None,
        },
        // Password-protected: a typed signal the frontend prompts on (distinct
        // from the rejection family below so it never reads as "damaged"). No
        // password tried yet vs. a rejected one:
        ArchiveError::Encrypted => VolumeError::NeedsPassword {
            container: LockedContainer::Archive,
            wrong_attempt: false,
        },
        ArchiveError::WrongPassword => VolumeError::NeedsPassword {
            container: LockedContainer::Archive,
            wrong_attempt: true,
        },
        // The rejection family — "this backend can't or won't serve this
        // archive": not-a-zip, an unsupported codec, or a synthesized tree past
        // the node-count DoS cap. All collapse to `NotSupported`.
        // A multi-volume set without one of its parts: typed, naming the part,
        // so the listing and a copy both say which one to bring back.
        ArchiveError::MissingVolume(name) => VolumeError::MissingArchivePart(name),
        ArchiveError::NotAnArchive | ArchiveError::Unsupported(_) | ArchiveError::TooLarge(_) => {
            VolumeError::NotSupported
        }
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
#[path = "volume_escape_names_test.rs"]
mod volume_escape_names_test;
