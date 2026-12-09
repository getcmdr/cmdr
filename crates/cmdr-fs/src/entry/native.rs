//! A row a remote or device backend lists in its own protocol's text, spelled through that
//! backend's alphabet (#1310, `crates/cmdr-fs/DETAILS.md` § "App paths").

use crate::app_path::{AppNameBuf, AppPath, Namer, literal_in};

use super::{FileEntry, NotARow};

impl FileEntry {
    /// A row a remote or device backend lists in its OWN protocol's text: `name` as the server
    /// or device names it, and `path` the app path text the backend built around the server's
    /// path (`<prefix><server path>`), both spelled through `namer`, the backend's alphabet
    /// (#1310: `Namer::Bytes` for SFTP, NFS, ADB, WebDAV, S3; `Namer::Units` for MTP), so an
    /// escape-range code point the backend lists is literal and spells one way on every host.
    /// The backend's way back (`RemoteRoot::to_remote`, MTP's `to_mtp_path`) decodes the same
    /// alphabet. Borrowed doors, no copy, for every name and path holding no escape-range code
    /// point.
    ///
    /// # Errors
    ///
    /// As [`Self::from_listed_text`].
    pub fn from_native_text(
        name: &str,
        path: &str,
        namer: Namer,
        is_dir: bool,
        is_symlink: bool,
    ) -> Result<Self, NotARow> {
        let name = AppNameBuf::from_native_text(name, namer).map_err(NotARow::Name)?;
        let spelled = literal_in(path, namer);
        let path = AppPath::from_listed_row(&spelled).map_err(NotARow::Path)?.into_owned();
        Ok(Self::new(name, path, is_dir, is_symlink))
    }

    /// [`Self::from_native_text`] for one row of a backend's LISTING: skipped, counted, and
    /// logged as [`Self::listed_or_skipped`] skips one.
    pub fn native_or_skipped(name: &str, path: &str, namer: Namer, is_dir: bool, is_symlink: bool) -> Option<Self> {
        Self::from_native_text(name, path, namer, is_dir, is_symlink)
            .inspect_err(|why| why.skip_listed(name, path))
            .ok()
    }
}
