//! The zip an edit started from ([`OriginalZip`]): opened once, read through
//! that one handle, and looked at again right before the edit takes its name.
//! DETAILS § "Another app saves the zip during an edit".

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use cmdr_fs::file_identity::FileId;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::changeset::MutationError;
use crate::read::ArchiveByteSource;

/// The zip an edit works on, held open from before its first read until its
/// swap. Everything the edit takes from it comes through this handle, so a file
/// another app puts at the name can't get mixed in, and the handle keeps the
/// node's number from being given to that file.
///
/// Open it BEFORE planning an edit against the archive, then hand it to
/// [`apply_to`](super::mutator::apply_to), which refuses with
/// [`MutationError::ChangedMeanwhile`] when the zip at the path isn't this one
/// any more.
pub struct OriginalZip {
    path: PathBuf,
    file: File,
    look: ZipLook,
}

impl OriginalZip {
    /// Opens the zip at `archive_path`, or the one a symlink there leads to.
    pub fn open(archive_path: &Path) -> Result<Self, MutationError> {
        let path = link_target(archive_path).map_err(MutationError::OpenOriginal)?;
        let file = cmdr_fs::disk::open(&path).map_err(MutationError::OpenOriginal)?;
        let look = ZipLook::of(&file).map_err(MutationError::OpenOriginal)?;
        Ok(Self { path, file, look })
    }

    /// Where the zip is, links at its own name resolved: the path the edit replaces.
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn file(&self) -> &File {
        &self.file
    }

    pub(super) fn metadata(&self) -> io::Result<Metadata> {
        self.file.metadata()
    }

    /// The same handle again, at the zip's start. ❗ Every reader shares ONE
    /// position, so each seeks before it reads and none is left half way
    /// through while another runs.
    pub(super) fn reader(&self) -> io::Result<File> {
        let mut file = self.file.try_clone()?;
        file.rewind()?;
        Ok(file)
    }

    /// The same handle as the reading core takes it.
    pub(super) fn source(&self) -> io::Result<Arc<dyn ArchiveByteSource>> {
        Ok(Arc::new(HeldSource {
            file: Mutex::new(self.reader()?),
            size: self.look.len,
        }))
    }

    /// Refuses once the zip at the path isn't provably the one opened: another
    /// app saved it, moved it, or deleted it, or the disk can't say.
    pub(super) fn ensure_unchanged(&self) -> Result<(), MutationError> {
        if self.is_unchanged() {
            Ok(())
        } else {
            Err(MutationError::ChangedMeanwhile)
        }
    }

    /// This zip as a disk that gave no number for it would have shown it.
    #[cfg(test)]
    pub(super) fn without_a_node(mut self) -> Self {
        self.look.node = None;
        self
    }

    fn is_unchanged(&self) -> bool {
        // Opened, ❌ not only looked up by name: on a network mount the open is what makes
        // the computer ask the server again. The link check first, since an open follows one.
        let now = cmdr_fs::disk::symlink_metadata(&self.path)
            .and_then(|metadata| match metadata.is_file() {
                true => cmdr_fs::disk::open(&self.path),
                false => Err(io::ErrorKind::InvalidInput.into()),
            })
            .and_then(|file| ZipLook::of(&file));
        now.is_ok_and(|now| self.look.is_the_same_as(&now))
    }
}

/// How a zip looked through an open handle.
#[derive(Debug, Clone, Copy)]
struct ZipLook {
    /// `None` on a filesystem that numbers nothing (some SMB servers).
    node: Option<FileId>,
    len: u64,
    modified: Option<SystemTime>,
}

impl ZipLook {
    fn of(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            node: FileId::of_open(file),
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }

    /// Whether `now` is provably the same zip, untouched. A date that can't be
    /// read proves nothing. No number both times leaves it to size and date.
    fn is_the_same_as(&self, now: &Self) -> bool {
        self.modified.is_some() && self.modified == now.modified && self.len == now.len && self.node == now.node
    }
}

/// [`OriginalZip`]'s bytes for the reading core, which asks by position.
struct HeldSource {
    file: Mutex<File>,
    size: u64,
}

impl ArchiveByteSource for HeldSource {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut file = self.file.lock_ignore_poison();
        file.seek(SeekFrom::Start(offset))?;
        let read = file.read(buf)?;
        // The zip got shorter under the edit. An end here would read as a damaged zip.
        if read == 0 && !buf.is_empty() && offset < self.size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(read)
    }
}

/// The file the edit rewrites: `archive_path` itself, or for a symlinked
/// archive the file the link resolves to, so the temp is minted beside it and
/// the rename replaces IT. Renaming over the link swapped the link for a
/// regular file holding the edit and left the real archive unedited. Only the
/// last component matters: through a linked FOLDER the rename already lands in
/// the real one, so that path stays as given (which is also the path the
/// driver's announcements name).
fn link_target(archive_path: &Path) -> io::Result<PathBuf> {
    let metadata = cmdr_fs::disk::symlink_metadata(archive_path)?;
    if metadata.file_type().is_symlink() {
        cmdr_fs::disk::canonicalize(archive_path)
    } else {
        Ok(archive_path.to_path_buf())
    }
}
