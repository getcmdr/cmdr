//! Reading a file only when its bytes are already on this device, for a reader nobody asked to
//! download anything: a picture tile, a preview (getcmdr/cmdr#2157).
//!
//! The rule is [`read_on_device`]: ask, open, ask again, read. "Couldn't tell" never opens.
//! Asking twice is what closes the race with a provider that frees the file in between:
//!
//! - **Windows**: a provider can't free a file somebody holds open (`ERROR_CLOUD_FILE_IN_USE`),
//!   so a file still here once it's open stays here for the read. ❌ Not `FILE_FLAG_OPEN_NO_RECALL`:
//!   it speaks for the open only, and a read through it can still download.
//! - **macOS**: nothing holds the file here, so [`SystemFiles`] turns downloads off for the thread
//!   while the file is open (Apple's TN3150). A read of a stub then answers `EDEADLK`.
//!
//! ❗ A caller goes through a [`DeviceFiles`], ❌ never `is_online_only_at` and an open of its own:
//! only a cloud provider can make a stub, so a stand-in that reports one, and fails when it's
//! opened, is the only test of the rule.

use std::io::{self, Read, Seek};
use std::path::Path;

use super::{BytesPlace, platform};

/// Why [`read_on_device`] read nothing.
#[derive(Debug)]
pub enum NotRead {
    /// The bytes are only in the cloud.
    OnlineOnly,
    /// Nothing could say where the bytes are, so nothing opened the file.
    Unknown,
    /// The bytes are here, and the open or the read failed anyway.
    Failed(io::Error),
}

/// An open file, whichever system handed it out.
pub trait DeviceFile: Read + Seek {
    /// Its size in bytes.
    ///
    /// # Errors
    ///
    /// The system's own.
    fn size(&self) -> io::Result<u64>;
}

/// The files a reader that mustn't download asks and opens: [`SystemFiles`], or a test's own.
pub trait DeviceFiles: Send + Sync {
    /// Where the bytes of the file at native `path` are, a link followed. Metadata only.
    fn place_of(&self, path: &Path) -> BytesPlace;

    /// Opens the file at native `path` for reading.
    ///
    /// # Errors
    ///
    /// The system's own.
    fn open(&self, path: &Path) -> io::Result<Box<dyn DeviceFile>>;
}

/// Runs `read` over the file at native `path`, but only while its bytes are on this device.
///
/// # Errors
///
/// [`NotRead`]: the bytes aren't here, nothing can tell, or the read itself failed.
pub fn read_on_device<T>(
    files: &dyn DeviceFiles,
    path: &Path,
    read: impl FnOnce(&mut dyn DeviceFile) -> io::Result<T>,
) -> Result<T, NotRead> {
    let here = || match files.place_of(path) {
        BytesPlace::OnDevice => Ok(()),
        BytesPlace::OnlineOnly => Err(NotRead::OnlineOnly),
        BytesPlace::Unknown => Err(NotRead::Unknown),
    };
    // A failure says why only once it's known the bytes didn't leave under it.
    let failed = |error: io::Error| match files.place_of(path) {
        BytesPlace::OnlineOnly => NotRead::OnlineOnly,
        BytesPlace::OnDevice | BytesPlace::Unknown => NotRead::Failed(error),
    };
    here()?;
    let mut file = files.open(path).map_err(failed)?;
    here()?;
    read(file.as_mut()).map_err(failed)
}

/// This device's files.
pub struct SystemFiles;

impl SystemFiles {
    /// The file `open` opens, its reads kept from downloading: for a [`DeviceFiles`] of its own
    /// that's pickier about what it opens (no link, no pipe). Downloads are off before `open` runs.
    ///
    /// # Errors
    ///
    /// The system's own, or `open`'s.
    pub fn opened_by(open: impl FnOnce() -> io::Result<std::fs::File>) -> io::Result<Box<dyn DeviceFile>> {
        // Before the open, and kept for as long as the file is: a read is what downloads.
        let no_downloads = platform::NoDownloads::on_this_thread()?;
        Ok(Box::new(SystemFile {
            file: open()?,
            _no_downloads: no_downloads,
        }))
    }
}

impl DeviceFiles for SystemFiles {
    fn place_of(&self, path: &Path) -> BytesPlace {
        platform::place_of(path)
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn DeviceFile>> {
        Self::opened_by(|| crate::disk::open(path))
    }
}

/// An open file, and what keeps its reads from downloading. `NoDownloads` isn't `Send`, so the
/// file can't leave the thread it speaks for.
struct SystemFile {
    file: std::fs::File,
    _no_downloads: platform::NoDownloads,
}

impl DeviceFile for SystemFile {
    fn size(&self) -> io::Result<u64> {
        Ok(self.file.metadata()?.len())
    }
}

impl Read for SystemFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Seek for SystemFile {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

#[cfg(test)]
#[path = "on_device_test.rs"]
mod tests;
