//! The zip an edit started from ([`OriginalZip`]): read through one handle
//! ([`HeldZip`]), and looked at again right before the edit takes its name.
//! DETAILS § "Another app saves the zip during an edit".

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use cmdr_fs::app_path::PathFlavor;
use cmdr_fs::file_identity::FileId;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::changeset::MutationError;
use crate::read::ArchiveByteSource;

/// The zip an edit is about, as it was before the edit's plan.
///
/// Open it BEFORE planning an edit against the archive, then hand it to
/// [`apply_to`](super::mutator::apply_to), which refuses with
/// [`MutationError::ChangedMeanwhile`] when the zip at the path isn't this one
/// any more.
pub struct OriginalZip {
    path: PathBuf,
    look: ZipLook,
    /// Keeps the node's number from being given to another app's file. `None` on
    /// Windows, where an open file can refuse that app's save and a plan can wait
    /// hours for an answer: NTFS counts a number's uses into the number instead.
    pinned: Option<File>,
}

impl OriginalZip {
    /// Looks at the zip at `archive_path`, or the one a symlink there leads to.
    pub fn open(archive_path: &Path) -> Result<Self, MutationError> {
        Self::open_pinning(archive_path, PathFlavor::HOST != PathFlavor::Windows)
    }

    fn open_pinning(archive_path: &Path, pin: bool) -> Result<Self, MutationError> {
        let path = link_target(archive_path).map_err(MutationError::OpenOriginal)?;
        let file = cmdr_fs::disk::open(&path).map_err(MutationError::OpenOriginal)?;
        let mut look = ZipLook::of(&file).map_err(MutationError::OpenOriginal)?;
        let again = open_the_zip_itself(&path).ok().and_then(|file| FileId::of_open(&file));
        look.keep_a_steady_number(again);
        let pinned = pin.then_some(file);
        Ok(Self { path, look, pinned })
    }

    /// Refuses once the zip at the path isn't provably this one, for an edit that
    /// turns out to need no rewrite and still acts on what the zip holds.
    pub fn ensure_unchanged(&self) -> Result<(), MutationError> {
        self.look.look_again(&self.path).refuse_unless_the_same()
    }

    /// The zip held open, for the edit to read.
    pub(super) fn hold(self) -> Result<HeldZip, MutationError> {
        let Self { path, look, pinned } = self;
        let file = match pinned {
            Some(file) => file,
            None => {
                let file = open_the_zip_itself(&path).map_err(|error| match error.kind() {
                    io::ErrorKind::NotFound => MutationError::ChangedMeanwhile,
                    _ => MutationError::OpenOriginal(error),
                })?;
                let now = ZipLook::of(&file).map_err(MutationError::OpenOriginal)?;
                look.compare(&now).refuse_unless_the_same()?;
                file
            }
        };
        Ok(HeldZip { path, file, look })
    }

    /// This zip as Windows sees it: nothing keeps it open.
    #[cfg(test)]
    pub(super) fn open_unpinned(archive_path: &Path) -> Self {
        Self::open_pinning(archive_path, false).expect("the zip opens")
    }

    /// This zip on a disk that numbers it anew each time it's opened, `another` file's
    /// number the second time.
    #[cfg(test)]
    pub(super) fn renumbered_as(mut self, another: &Path) -> Self {
        self.look
            .keep_a_steady_number(FileId::at(another, cmdr_fs::file_identity::Follow::NotLinks));
        self
    }

    /// This zip as a disk that couldn't give its date would have shown it.
    #[cfg(test)]
    pub(super) fn without_a_date(mut self) -> Self {
        self.look.modified = None;
        self
    }
}

/// An [`OriginalZip`] held open while the edit runs. Everything the edit takes
/// from the zip comes through this handle, so a file another app puts at the name
/// can't get mixed in.
pub(super) struct HeldZip {
    path: PathBuf,
    file: File,
    look: ZipLook,
}

impl HeldZip {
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
        self.look.look_again(&self.path).refuse_unless_the_same()
    }

    /// Whether the zip at the path is provably another one now.
    pub(super) fn has_changed(&self) -> bool {
        self.look.look_again(&self.path) == Verdict::Changed
    }

    /// The last look, with the path the edit takes next. ❗ The handle closes with
    /// it: Windows renames onto an open file on NTFS alone, so on a FAT, exFAT, or
    /// network drive a handle left open would refuse the edit's own swap.
    pub(super) fn into_unchanged_path(self) -> Result<PathBuf, MutationError> {
        self.ensure_unchanged()?;
        Ok(self.path)
    }
}

/// What a second look at a zip came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    TheSame,
    Changed,
    /// The disk didn't answer, or left out what would tell.
    CantTell,
}

impl Verdict {
    /// No proof that it's the same zip refuses an edit as a change does.
    fn refuse_unless_the_same(self) -> Result<(), MutationError> {
        match self {
            Self::TheSame => Ok(()),
            Self::Changed | Self::CantTell => Err(MutationError::ChangedMeanwhile),
        }
    }
}

/// How a zip looked through an open handle.
#[derive(Debug, Clone, Copy)]
struct ZipLook {
    /// `None` on a filesystem that numbers nothing (some SMB servers), or whose numbers
    /// say nothing ([`Self::keep_a_steady_number`]).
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

    /// A second open of the zip right after the first gave `again`. A disk that numbers a
    /// file anew on each open would make every later look at an untouched zip a change, so
    /// there size and date decide.
    fn keep_a_steady_number(&mut self, again: Option<FileId>) {
        self.node = self.node.filter(|node| Some(*node) == again);
    }

    /// Looks at what's at `path` now.
    fn look_again(&self, path: &Path) -> Verdict {
        match open_the_zip_itself(path).and_then(|file| Self::of(&file)) {
            Ok(now) => self.compare(&now),
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => Verdict::Changed,
            // Gone from a folder that's still there. With the folder gone too, the drive may be.
            Err(error) if error.kind() == io::ErrorKind::NotFound && folder_is_there(path) => Verdict::Changed,
            Err(_) => Verdict::CantTell,
        }
    }

    /// No number to begin with leaves it to size and date.
    fn compare(&self, now: &Self) -> Verdict {
        if self.len != now.len {
            return Verdict::Changed;
        }
        let same_node = match (self.node, now.node) {
            (Some(was), Some(is)) => was == is,
            (None, _) => true,
            (Some(_), None) => return Verdict::CantTell,
        };
        match (self.modified, now.modified) {
            (Some(was), Some(is)) if same_node && is_one_date(was, is) => Verdict::TheSame,
            (Some(_), Some(_)) => Verdict::Changed,
            _ => Verdict::CantTell,
        }
    }
}

fn folder_is_there(path: &Path) -> bool {
    path.parent()
        .is_some_and(|folder| cmdr_fs::disk::metadata(folder).is_ok())
}

/// Opened, ❌ not only looked up by name: on a network mount the open is what makes
/// the computer ask the server again. The link check first, since an open follows
/// one: anything but a file there is `InvalidInput`.
fn open_the_zip_itself(path: &Path) -> io::Result<File> {
    match cmdr_fs::disk::symlink_metadata(path)?.is_file() {
        true => cmdr_fs::disk::open(path),
        false => Err(io::ErrorKind::InvalidInput.into()),
    }
}

/// In nanoseconds, as [`COARSE_CLOCKS`].
const SECOND: u128 = 1_000_000_000;

/// What a date gets rounded to: Windows' ticks, micro- and milliseconds, seconds, and
/// FAT's two.
const COARSE_CLOCKS: [u128; 5] = [100, 1_000, 1_000_000, SECOND, 2 * SECOND];

/// Whether two dates are one, given back coarser: a sync app that puts the date its
/// server keeps on a file it uploaded changed nothing in it. That's an exact date and
/// one within a tick of it that sits on that tick. ❗ Two whole seconds are never one,
/// so a disk that keeps only those still tells a save a second later.
fn is_one_date(was: SystemTime, is: SystemTime) -> bool {
    let nanos = |date: SystemTime| date.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_nanos());
    let (Some(was_at), Some(is_at)) = (nanos(was), nanos(is)) else {
        return was == is;
    };
    let is_rounded = |exact: u128, coarse: u128| {
        COARSE_CLOCKS.iter().any(|&tick| {
            coarse.is_multiple_of(tick) && !exact.is_multiple_of(tick.min(SECOND)) && exact.abs_diff(coarse) < tick
        })
    };
    was_at == is_at || is_rounded(was_at, is_at) || is_rounded(is_at, was_at)
}

/// [`HeldZip`]'s bytes for the reading core, which asks by position.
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
