//! Reading a file for a caller with a grant: the file that's IN the folder the grant holds, whatever its path
//! leads to by then.
//!
//! The path door judged where a path leads and handed on that place, with no link left in it. But a path is looked
//! up again at every open, and a program running as the person can swap a folder of its own for a link between the
//! two, as often as it likes. So every open here holds the file's folder first ([`HeldFolder`]), judges where THAT
//! is, and opens the file in it, following no link. Each open is judged for itself: a reader that opens a file
//! three times reads what's inside three times, never something else.
//!
//! - ❗ **A place that leads out reads as nothing there** (`missing`), the same whether something is there or not.
//! - An archive is read through a disk of its own ([`HeldDisk`]), so its later parts and the archives in it are
//!   opened the same way. ❌ Never through the volume the panes read it by, which opens by path.
//! - Only on ground whose links are this computer's to follow ([`Held::covers`]). On a server Cmdr reaches over its
//!   own connection, links are the server's, and the volume reads the file.
//!
//! What's built on it, a row and a temp copy, is `held_rows.rs`: every reader opens its file through this module, so
//! it knows none of them.

use std::fs::{File, Metadata};
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::held_folder::HeldFolder;
use cmdr_fs::volume::{ListingProgress, Volume, VolumeError, VolumeRandomReader};
use cmdr_grants::Containment;

use super::modified_secs;
use crate::file_viewer::encoding::FileEncoding;
use crate::file_viewer::headless::{HeadlessBackend, open_scan_backend, open_text_backend};
use crate::file_viewer::media::{read_image_dimensions, read_source_image_dimensions};
use crate::file_viewer::source::{ByteSource, LocalFileSource, OpenedFile, file_name_of};
use crate::file_viewer::{FileViewerBackend, ViewerError};
use crate::grants::scope::{AgentScope, plain};

/// The ground one granted call reads on.
#[derive(Debug, Clone)]
pub(crate) struct Held(AgentScope);

impl Held {
    pub(crate) fn of(scope: &AgentScope) -> Self {
        Self(scope.clone())
    }

    /// Whether `place` is on ground where links are this computer's to follow, so a folder on the way can be
    /// swapped for one.
    pub(crate) fn covers(&self, place: &Path) -> bool {
        self.0.judge(place).walkable
    }

    /// The disk below `root` as this caller reads files on it, for a reader that takes a volume.
    pub(crate) fn disk(&self, root: AppPathBuf) -> Arc<dyn Volume> {
        Arc::new(HeldDisk::new(self.clone(), root))
    }

    /// Opens what's at `place`, in the folder that holds it now, when that is inside.
    ///
    /// # Errors
    ///
    /// The file's own, and [`io::ErrorKind::NotFound`] for anything outside, there or not.
    pub(crate) fn open(&self, place: &Path) -> io::Result<File> {
        // ❗ One answer for every way of not being inside, the folder's own failure included: it can be a folder
        // outside that isn't there, or won't open.
        let nothing_there = || io::Error::from(io::ErrorKind::NotFound);
        let (folder, name) = place.parent().zip(place.file_name()).ok_or_else(nothing_there)?;
        let folder = HeldFolder::open(folder).map_err(|_| nothing_there())?;
        let real = plain(&folder.real().join(name)).ok_or_else(nothing_there)?;
        match self.0.judge(&real).containment {
            Containment::Inside(_) => folder.open_file(name),
            Containment::Outside | Containment::Never(_) => Err(nothing_there()),
        }
    }
}

/// A file's metadata, read off the opened file under a grant.
pub(super) fn metadata(held: Option<&Held>, file: &Path) -> io::Result<Metadata> {
    match held {
        Some(held) => held.open(file)?.metadata(),
        None => std::fs::metadata(file),
    }
}

/// One file a reader opens, as often as it needs.
#[derive(Clone, Copy)]
pub(super) struct FileAt<'a> {
    path: &'a Path,
    held: Option<&'a Held>,
}

impl<'a> FileAt<'a> {
    pub(super) fn of(path: &'a Path, held: Option<&'a Held>) -> Self {
        Self { path, held }
    }

    /// A file for a caller without a grant.
    #[cfg(test)]
    pub(super) fn anyones(path: &'a Path) -> Self {
        Self { path, held: None }
    }

    /// Its path, for its name alone.
    pub(super) fn path(&self) -> &'a Path {
        self.path
    }

    pub(super) fn open(&self) -> io::Result<File> {
        match self.held {
            Some(held) => held.open(self.path),
            None => File::open(self.path),
        }
    }

    /// The file as the viewer's backends read one, `None` for one they open by its path.
    fn opened(&self) -> Result<Option<OpenedFile>, ViewerError> {
        let Some(held) = self.held else { return Ok(None) };
        let file = held.open(self.path)?;
        let metadata = file.metadata()?;
        if metadata.is_dir() {
            return Err(ViewerError::IsDirectory);
        }
        Ok(Some(OpenedFile {
            source: Arc::new(LocalFileSource::from(file)),
            total_bytes: metadata.len(),
            file_name: file_name_of(self.path),
        }))
    }

    pub(super) fn text_backend(
        &self,
        encoding: FileEncoding,
        cancel: &AtomicBool,
    ) -> Result<HeadlessBackend, ViewerError> {
        match self.opened()? {
            Some(file) => open_text_backend(file, encoding, cancel),
            None => open_text_backend(self.path, encoding, cancel),
        }
    }

    pub(super) fn scan_backend(&self, encoding: FileEncoding) -> Result<Box<dyn FileViewerBackend>, ViewerError> {
        match self.opened()? {
            Some(file) => open_scan_backend(file, encoding),
            None => open_scan_backend(self.path, encoding),
        }
    }

    pub(super) fn image_dimensions(&self) -> Option<(u32, u32)> {
        match self.opened().ok()? {
            Some(file) => read_source_image_dimensions(file.source.as_ref(), file.total_bytes),
            None => read_image_dimensions(self.path),
        }
    }
}

/// This computer's disk as a granted caller's archives and media fields read it: a file is opened where the grant holds it, or it
/// isn't there. Nothing else is on offer.
pub(super) struct HeldDisk {
    held: Held,
    root: AppPathBuf,
}

impl HeldDisk {
    pub(super) fn new(held: Held, root: AppPathBuf) -> Self {
        Self { held, root }
    }

    fn open(&self, path: &AppPath) -> Result<File, VolumeError> {
        let native =
            crate::app_text::native(&path.wire()).ok_or_else(|| VolumeError::NotFound(path.wire().into_owned()))?;
        self.held
            .open(&native)
            .map_err(|error| VolumeError::from_io_at(&error, &native))
    }
}

type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

impl Volume for HeldDisk {
    fn name(&self) -> &str {
        "Disk"
    }

    fn root(&self) -> &AppPath {
        &self.root
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// ❗ `false`: the archive layer then reads through this volume, ❌ never the path.
    fn supports_local_fs_access(&self) -> bool {
        false
    }

    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Answer<'a, Vec<FileEntry>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Answer<'a, FileEntry> {
        Box::pin(async move {
            let metadata = self
                .open(path)?
                .metadata()
                .map_err(|_| VolumeError::NotFound(path.wire().into_owned()))?;
            let name = path
                .file_name()
                .ok_or_else(|| VolumeError::NotFound(path.wire().into_owned()))?;
            let mut entry = FileEntry::new(name.to_owned(), path.to_owned(), metadata.is_dir(), false);
            entry.size = Some(metadata.len());
            entry.modified_at = modified_secs(&metadata);
            Ok(entry)
        })
    }

    fn read_range<'a>(&'a self, path: &'a AppPath, offset: u64, len: usize) -> Answer<'a, Vec<u8>> {
        Box::pin(async move { self.open_random_reader(path).await?.read_at(offset, len).await })
    }

    fn open_random_reader<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Box<dyn VolumeRandomReader>> {
        Box::pin(async move {
            let file = self.open(path)?;
            let size = file
                .metadata()
                .map_err(|_| VolumeError::NotFound(path.wire().into_owned()))?
                .len();
            let reader: Box<dyn VolumeRandomReader> = Box::new(HeldReader {
                source: LocalFileSource::from(file),
                size,
            });
            Ok(reader)
        })
    }
}

/// One file [`HeldDisk`] opened.
struct HeldReader {
    source: LocalFileSource,
    size: u64,
}

impl VolumeRandomReader for HeldReader {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, offset: u64, len: usize) -> Answer<'_, Vec<u8>> {
        Box::pin(async move {
            let left = usize::try_from(self.size.saturating_sub(offset)).unwrap_or(usize::MAX);
            let mut bytes = vec![0; len.min(left)];
            let read = self
                .source
                .read_at(offset, &mut bytes)
                .map_err(|error| VolumeError::IoError {
                    message: error.to_string().into(),
                    raw_os_error: None,
                })?;
            bytes.truncate(read);
            Ok(bytes)
        })
    }

    fn close(self: Box<Self>) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send>> {
        Box::pin(async { Ok(()) })
    }
}
