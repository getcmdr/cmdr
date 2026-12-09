//! The stream adapters behind [`ArchiveVolume`](super::ArchiveVolume): the
//! reading core's readers wrapped as the `Volume` trait's streams, and the
//! parent-backed byte source a remote archive reads through.
//!
//! None of them touches `ArchiveVolume`'s fields; they depend only on the
//! reading core's types and [`to_volume_error`].

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, Namer, PathArithmetic, is_escape};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::paths::entry_path;
use super::to_volume_error;
use crate::read::ExtractStep as CoreStep;
use crate::{ArchiveByteSource, ArchiveEntryReader, LocalFileSource, SubtreeExtractReader};
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::metadata::{CarriedMetadata, MetadataClasses, Xattr};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{
    ExtractStep, ExtractedFile, SequentialExtract, StoredProgress, StreamLength, Volume, VolumeError, VolumeReadStream,
};

/// Wraps an [`ArchiveEntryReader`] as a [`VolumeReadStream`], mapping the core's
/// [`ArchiveError`](crate::ArchiveError) to [`VolumeError`] and, for a resumed read, discarding the
/// leading `skip_remaining` decompressed bytes before yielding.
///
/// A compressed entry has no random access, so a non-zero start offset means
/// "decompress from the beginning and drop the prefix" — correct, if not cheap.
/// Nothing calls the at-offset path with a non-zero offset today (see the trait
/// docs), so the common `skip_remaining == 0` path never drops anything.
pub(super) struct ArchiveVolumeReadStream {
    pub(super) reader: ArchiveEntryReader,
    pub(super) skip_remaining: u64,
    /// Decompressed bytes handed to the consumer (this segment), for progress.
    pub(super) delivered: u64,
    /// The entry's date as the archive's index recorded it.
    pub(super) modified_at: Option<SystemTime>,
    /// The entry's mode as the archive's index recorded it.
    pub(super) mode: Option<u32>,
    /// The entry's xattrs, from its sidecar or its pax records, read at open.
    pub(super) xattrs: Vec<Xattr>,
}

/// What an archive member carries beyond its bytes and its date: the mode the
/// archive recorded and the xattrs its sidecar or pax records hold. No creation
/// date (zip and tar record none) and no flags.
fn member_metadata(mode: Option<u32>, xattrs: &[Xattr], wanted: MetadataClasses) -> CarriedMetadata {
    CarriedMetadata {
        mode,
        xattrs: if wanted.contains(MetadataClasses::XATTRS) {
            xattrs.to_vec()
        } else {
            Vec::new()
        },
        ..CarriedMetadata::default()
    }
    .restricted_to(wanted)
}

/// An archive's recorded Unix-seconds date as a `SystemTime`. A pre-1970 date is
/// dropped, the same as the listing does (`node_to_entry`), so the stream and
/// the listing never disagree.
pub(super) fn recorded_date(unix_secs: Option<i64>) -> Option<SystemTime> {
    let secs = u64::try_from(unix_secs?).ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(secs))
}

impl VolumeReadStream for ArchiveVolumeReadStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            loop {
                match self.reader.next_chunk().await {
                    Some(Ok(mut chunk)) => {
                        if self.skip_remaining > 0 {
                            let drop_count = (self.skip_remaining as usize).min(chunk.len());
                            self.skip_remaining -= drop_count as u64;
                            chunk.drain(..drop_count);
                            if chunk.is_empty() {
                                continue;
                            }
                        }
                        self.delivered += chunk.len() as u64;
                        return Some(Ok(chunk));
                    }
                    Some(Err(err)) => return Some(Err(to_volume_error(err))),
                    None => return None,
                }
            }
        })
    }

    /// The entry's FULL uncompressed size (not the remaining tail), so a resumed
    /// transfer's progress stays anchored to the whole file, per the trait.
    fn total_size(&self) -> StreamLength {
        self.reader
            .total_size()
            .map_or(StreamLength::Unknown, StreamLength::Known)
    }

    fn bytes_read(&self) -> u64 {
        self.delivered
    }

    fn modified_at(&self) -> Option<SystemTime> {
        self.modified_at
    }

    fn metadata(&self, wanted: MetadataClasses) -> CarriedMetadata {
        member_metadata(self.mode, &self.xattrs, wanted)
    }

    /// How far the decode is through the compressed file, for an entry the
    /// archive records no exact size for (a single `.gz`).
    fn stored_progress(&self) -> Option<StoredProgress> {
        self.reader.stored_progress()
    }
}

/// The [`SequentialExtract`] over an archive subtree: the [`Volume`] adapter for
/// the reading core's one-pass [`SubtreeExtractReader`]. Maps the core's
/// [`ArchiveError`](crate::ArchiveError) to [`VolumeError`] and each core member's inner path back to a
/// full source path (`archive_path/inner`, matching what `list_directory`
/// reports, so the copy planner's per-file lookup keys line up).
///
/// The core reader is shared behind an `Arc<tokio::sync::Mutex<…>>` so
/// [`current_stream`](SequentialExtract::current_stream) can hand out an OWNED
/// [`VolumeReadStream`] (what `write_from_stream` takes) that still pulls from the
/// one decoder. Usage is strictly serial (advance, then drain the member's
/// stream, then advance), so the mutex is never contended — it's there for
/// ownership and `Send`, not concurrency.
pub(super) struct ArchiveSequentialExtract {
    reader: Arc<tokio::sync::Mutex<SubtreeExtractReader>>,
    archive_path: AppPathBuf,
    /// The archive's alphabet, which spells a member's path as the listing spells its row.
    namer: Namer,
    /// Uncompressed size of the member the last `next_file` returned, so
    /// `current_stream` can report `total_size()` without touching the reader.
    current_size: u64,
    /// That member's date, for the same reason.
    current_modified_at: Option<SystemTime>,
    /// And its mode.
    current_mode: Option<u32>,
    /// And its xattrs, which the parse already read.
    current_xattrs: Vec<Xattr>,
}

impl ArchiveSequentialExtract {
    pub(super) fn new(reader: SubtreeExtractReader, archive_path: AppPathBuf, namer: Namer) -> Self {
        Self {
            reader: Arc::new(tokio::sync::Mutex::new(reader)),
            archive_path,
            namer,
            current_size: 0,
            current_modified_at: None,
            current_mode: None,
            current_xattrs: Vec::new(),
        }
    }
}

impl SequentialExtract for ArchiveSequentialExtract {
    fn step(&mut self) -> Pin<Box<dyn Future<Output = Result<ExtractStep, VolumeError>> + Send + '_>> {
        Box::pin(async move {
            let mut reader = self.reader.lock().await;
            match reader.advance().await.map_err(to_volume_error)? {
                CoreStep::Member(member) => {
                    self.current_size = member.size;
                    self.current_modified_at = recorded_date(member.modified);
                    self.current_mode = member.mode;
                    self.current_xattrs = member.xattrs;
                    Ok(ExtractStep::File(ExtractedFile {
                        source_path: entry_path(&self.archive_path, &member.inner_path, self.namer).into_app(),
                        size: member.size,
                    }))
                }
                CoreStep::Draining => Ok(ExtractStep::Draining),
                CoreStep::Done => Ok(ExtractStep::Done),
            }
        })
    }

    fn current_stream(&self) -> Box<dyn VolumeReadStream> {
        Box::new(MemberStream {
            reader: Arc::clone(&self.reader),
            total: self.current_size,
            delivered: 0,
            modified_at: self.current_modified_at,
            mode: self.current_mode,
            xattrs: self.current_xattrs.clone(),
        })
    }
}

/// A [`VolumeReadStream`] over ONE member of the shared one-pass extractor. Pulls
/// the current member's chunks from the shared core reader until it ends (the
/// core's `next_chunk` returns `None` on the member's end frame, which comes
/// only after its integrity check passed), then reports EOF. A failure past
/// that end belongs to the next `next_file`, ❌ never to this file.
struct MemberStream {
    reader: Arc<tokio::sync::Mutex<SubtreeExtractReader>>,
    total: u64,
    delivered: u64,
    modified_at: Option<SystemTime>,
    mode: Option<u32>,
    xattrs: Vec<Xattr>,
}

impl VolumeReadStream for MemberStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            let mut reader = self.reader.lock().await;
            match reader.next_chunk().await {
                Ok(Some(chunk)) => {
                    self.delivered += chunk.len() as u64;
                    Some(Ok(chunk))
                }
                Ok(None) => None,
                Err(err) => Some(Err(to_volume_error(err))),
            }
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Known(self.total)
    }

    fn bytes_read(&self) -> u64 {
        self.delivered
    }

    fn modified_at(&self) -> Option<SystemTime> {
        self.modified_at
    }

    fn metadata(&self, wanted: MetadataClasses) -> CarriedMetadata {
        member_metadata(self.mode, &self.xattrs, wanted)
    }
}

/// An [`ArchiveByteSource`] backed by a parent [`Volume`]'s ranged read, for a
/// zip that lives on a REMOTE backend (direct SMB or MTP), where there's no
/// local file to `pread`.
///
/// The core's `read_at` is **blocking** (the parse and decompress run on
/// `spawn_blocking`), but a `Volume`'s [`read_range`](Volume::read_range) is
/// async. This bridges the two: it holds the host's runtime (handed down from
/// the `VolumeHost` in
/// [`open_remote_source`](super::ArchiveVolume::open_remote_source), never an
/// ambient lookup) and `block_on`s the parent's `read_range` from inside the
/// blocking read. That's sound because
/// `read_at` only ever runs on a `spawn_blocking` thread — never a runtime worker
/// — so `block_on` doesn't reenter the executor (the same bridge the viewer's
/// archive extractor uses). Shared as `Arc` across concurrent reads; `read_at`
/// takes `&self` with no shared cursor, so parallel entry reads are independent.
pub(super) struct VolumeByteSource {
    parent: Arc<dyn Volume>,
    /// Absolute path of the `.zip` on the parent volume.
    path: AppPathBuf,
    /// The archive's size, from the parent's metadata at construction. A read at
    /// or past it returns EOF, matching a local `pread`.
    size: u64,
    /// The archive's mtime from the same metadata, in nanoseconds, for the
    /// index cache's check on a multi-volume set's later parts.
    modified_nanos: Option<i128>,
    runtime: Runtime,
}

impl VolumeByteSource {
    pub(super) fn new(
        parent: Arc<dyn Volume>,
        path: AppPathBuf,
        size: u64,
        modified_nanos: Option<i128>,
        runtime: Runtime,
    ) -> Self {
        Self {
            parent,
            path,
            size,
            modified_nanos,
            runtime,
        }
    }
}

/// `name`'s path beside the archive at `path`, by app-path arithmetic. `name` is
/// native text, generated from the archive's own native name: text with no
/// escape-range character spells itself in the app, and one with such a
/// character is refused (`InvalidInput`), ❌ never read as an escape.
fn sibling_path(path: &AppPath, name: &str) -> std::io::Result<AppPathBuf> {
    let refused = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    if name.chars().any(is_escape) {
        return Err(refused());
    }
    let name = AppName::from_app_spelling(name).map_err(|_| refused())?;
    path.with_file_name(name).map_err(std::io::Error::other)
}

impl ArchiveByteSource for VolumeByteSource {
    fn size(&self) -> u64 {
        self.size
    }

    /// A later part, through the same parent: one `get_metadata` for its size,
    /// then ranged reads. A part the parent says isn't there is `None`; any
    /// other failure (a dropped session) stays an error, ❌ never "missing".
    fn sibling(&self, name: &str) -> std::io::Result<Option<Arc<dyn ArchiveByteSource>>> {
        let path = sibling_path(&self.path, name)?;
        let parent = Arc::clone(&self.parent);
        let at = path.clone();
        let meta = match block_on(&self.runtime, async move { parent.get_metadata(&at).await }) {
            // A folder under the part's name is no part.
            Ok(meta) if meta.is_directory => return Ok(None),
            Ok(meta) => meta,
            Err(VolumeError::NotFound(_)) => return Ok(None),
            Err(err) => return Err(std::io::Error::other(ErrorDetail::of(err))),
        };
        Ok(Some(Arc::new(VolumeByteSource::new(
            Arc::clone(&self.parent),
            path,
            meta.size.unwrap_or(0),
            meta.modified_at.map(|secs| i128::from(secs) * 1_000_000_000),
            self.runtime.clone(),
        ))))
    }

    fn modified_nanos(&self) -> Option<i128> {
        self.modified_nanos
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() || offset >= self.size {
            return Ok(0);
        }
        // Clamp the request to the known size so read-ahead past EOF (rc-zip's
        // fsm always leaves buffer room) doesn't ask the backend for bytes that
        // don't exist.
        let want = buf.len().min((self.size - offset) as usize);
        let parent = Arc::clone(&self.parent);
        let path = self.path.clone();
        let data = block_on(
            &self.runtime,
            async move { parent.read_range(&path, offset, want).await },
        )
        // Typed, so the archive error it becomes still marks the parent's path.
        .map_err(|err| std::io::Error::other(ErrorDetail::of(err)))?;
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        Ok(n)
    }
}

/// A LOCAL archive file: a `pread` over it ([`LocalFileSource`]), which opens
/// the files beside it (a multi-volume set's later parts) by app-path
/// arithmetic on its app path, each crossing to native once.
pub(super) struct LocalArchiveFile {
    file: LocalFileSource,
    /// The file's app path, which its siblings' paths derive from.
    path: AppPathBuf,
    modified_nanos: Option<i128>,
}

impl LocalArchiveFile {
    /// Opens the file at `path` (app spelling) through its `native` path.
    pub(super) fn open(path: &AppPath, native: &Path) -> std::io::Result<Self> {
        let file = LocalFileSource::open(native)?;
        let modified_nanos = std::fs::metadata(native)
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|since| since.as_nanos() as i128);
        Ok(Self {
            file,
            path: path.to_owned(),
            modified_nanos,
        })
    }
}

impl ArchiveByteSource for LocalArchiveFile {
    fn size(&self) -> u64 {
        self.file.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        self.file.read_at(offset, buf)
    }

    /// A part that isn't there (or a folder under its name) is `None`; any
    /// other failure to open it stays an error.
    fn sibling(&self, name: &str) -> std::io::Result<Option<Arc<dyn ArchiveByteSource>>> {
        let path = sibling_path(&self.path, name)?;
        let native = crate::boundary::native_of(&path).map_err(std::io::Error::other)?;
        if native.is_dir() {
            return Ok(None);
        }
        match LocalArchiveFile::open(&path, &native) {
            Ok(part) => Ok(Some(Arc::new(part))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn modified_nanos(&self) -> Option<i128> {
        self.modified_nanos
    }
}

/// Runs `future` to completion on `runtime`, blocking this (blocking-pool) thread.
#[cfg(not(target_family = "wasm"))]
fn block_on<T>(runtime: &Runtime, future: impl Future<Output = Result<T, VolumeError>>) -> Result<T, VolumeError> {
    runtime.block_on(future)
}

/// A page can't block on a remote read, so a remote-backed archive answers
/// `NotSupported` in the browser build.
#[cfg(target_family = "wasm")]
fn block_on<T>(_runtime: &Runtime, _future: impl Future<Output = Result<T, VolumeError>>) -> Result<T, VolumeError> {
    Err(VolumeError::NotSupported)
}
