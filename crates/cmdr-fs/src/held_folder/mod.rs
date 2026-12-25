//! A folder held open, and files opened in THAT folder: for a caller that judged a place by its path and has
//! to read what's there, not what the path leads to a moment later.
//!
//! A path is looked up again at every open, so whoever can swap a folder on the way for a link sends the next
//! open elsewhere. [`HeldFolder::real`] is where the folder the handle holds really is, so the caller judges
//! that, and [`HeldFolder::open_file`] opens a name in it and follows no link. On Unix the open is relative to
//! the held folder (`openat`). Windows has no such call `std` can take, and needs none: while a folder is held
//! open without sharing its delete right, neither it nor a folder above it can be renamed or replaced.

use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};

mod platform;

/// A folder, held open.
#[derive(Debug)]
pub struct HeldFolder {
    folder: std::fs::File,
    /// Where the OS says the handle is, which is what a file in it is held to.
    handle_at: PathBuf,
    /// That place as a caller names it.
    real: PathBuf,
}

impl HeldFolder {
    /// Opens the folder `path` leads to, links followed.
    ///
    /// # Errors
    ///
    /// The open's own, one that isn't a folder, and [`io::ErrorKind::Unsupported`] where the OS doesn't say where
    /// a handle is.
    pub fn open(path: &Path) -> io::Result<Self> {
        let folder = platform::open_folder(path)?;
        let handle_at = platform::path_of(&folder)?;
        let real = platform::by_its_drive(path, &handle_at);
        Ok(Self {
            folder,
            handle_at,
            real,
        })
    }

    /// Where it really is, as the OS spells it (on Windows with the `\\?\` that `canonicalize` answers too, except on
    /// a network drive opened by its letter, which keeps the letter). Read when it was opened: a folder moved since is
    /// still the one held.
    pub fn real(&self) -> &Path {
        &self.real
    }

    /// Opens the file (or folder) `name` in it for reading.
    ///
    /// # Errors
    ///
    /// The open's own, [`io::ErrorKind::NotFound`] for a link, and [`io::ErrorKind::InvalidInput`] for anything
    /// but one plain name.
    pub fn open_file(&self, name: &OsStr) -> io::Result<std::fs::File> {
        // allowed-native-text: an `OsStr` name from the OS's own path, never app text.
        let mut parts = Path::new(name).components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(only)), None) if only == name => {
                platform::open_in(&self.folder, &self.handle_at, name)
            }
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }
}

#[cfg(all(test, unix))] // the cells swap real folders for links
#[path = "tests.rs"]
mod tests;

#[cfg(all(test, windows))] // junctions, and a folder nobody can move while it's held
#[path = "windows_tests.rs"]
mod windows_tests;
