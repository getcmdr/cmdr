//! Windows and the browser: `std`'s reader, whose drop never panics on these targets
//! (Windows' `FindClose` answer is only `debug_assert`ed; the browser opens nothing).

use std::ffi::OsString;
use std::io;
use std::path::Path;

use super::super::Kind;
use crate::file_identity::DeviceId;

pub(crate) struct Stream(Option<std::fs::ReadDir>);

impl Stream {
    #[allow(
        clippy::disallowed_methods,
        reason = "the one door to `std`'s reader, on targets whose drop doesn't panic"
    )]
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        // `std` joins the path it was given onto `\\*`, so a name this spelling fixes stays fixed.
        Ok(Self(Some(std::fs::read_dir(super::as_listed(path))?)))
    }

    pub(crate) fn next_raw(&mut self) -> Option<io::Result<RawEntry>> {
        let entry = match self.0.as_mut()?.next()? {
            Ok(entry) => entry,
            Err(e) => return Some(Err(e)),
        };
        // From the find data on Windows: no extra call.
        let kind = entry.file_type().ok().map(|ft| super::super::FileType::from(ft).0);
        Some(Ok(RawEntry {
            name: entry.file_name(),
            kind,
            inner: entry,
        }))
    }

    /// `std` hands out no handle to ask.
    pub(crate) fn device(&self) -> Option<DeviceId> {
        None
    }

    /// Releases the stream. `std` swallows the OS's answer here, so this always succeeds.
    pub(crate) fn close(&mut self) -> io::Result<()> {
        self.0 = None;
        Ok(())
    }
}

pub(crate) struct RawEntry {
    pub(crate) name: OsString,
    pub(crate) kind: Option<Kind>,
    inner: std::fs::DirEntry,
}

impl RawEntry {
    /// From the find data on Windows, as `std` answers it.
    pub(crate) fn metadata(&self, _root: &Path) -> io::Result<std::fs::Metadata> {
        self.inner.metadata()
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the one door to `std`'s remover, on targets whose folder stream doesn't panic on close"
)]
pub(crate) fn remove_dir_all(path: &Path) -> io::Result<()> {
    std::fs::remove_dir_all(path)
}
