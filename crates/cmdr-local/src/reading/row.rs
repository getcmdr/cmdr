//! Where a listed entry is, both ways: the path the OS opens to stat it, and the name and app
//! path its row carries.
//!
//! The row is built by the app path's own join (`AppPath::join`, one allocation), so a row
//! never takes `std::path`'s host rules: on Windows a child of `C:/x` is `C:/x/a.txt`, ❌ never
//! `C:/x\a.txt`. The OS path joins the raw name, so the stat reaches the file the OS listed,
//! whatever its name.
//!
//! A name that isn't Unicode text (a Linux name that isn't UTF-8, a Windows name holding an
//! unpaired surrogate) is spelled losslessly (`AppNameBuf::from_native_os`'s escape), so its row
//! names it exactly and `FileEntry.name == path.file_name()`. A folder the reader can't spell as
//! a canonical app path (a transition-bridge value: `/x/link/..`, a trailing `/`) keeps its OS
//! path's own text, each name spelled losslessly (`AppPathBuf::from_native_row`).

use std::borrow::Cow;
use std::io;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppName, AppNameBuf, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::NotARow;
use cmdr_fs::volume::{NotAChildName, VolumeError};

/// What an entry's row says it is: its name and its app path, typed. The row's wire text is
/// their `wire()`, the app spelling.
pub(crate) struct Row {
    pub(crate) name: AppNameBuf,
    pub(crate) path: AppPathBuf,
}

impl Row {
    /// The row of the entry at `os`, spelled `app` where the caller has one that rows can
    /// carry ([`rows_can_carry`]), else its OS path's own text, losslessly
    /// (`AppPathBuf::from_native_row`).
    ///
    /// # Errors
    ///
    /// [`NotARow`] where no row can hold the entry: a root, whose name would be its whole
    /// path (`/`), or a path that climbs (`/x/link/..`).
    pub(crate) fn of(os: &Path, app: Option<&AppPath>) -> Result<Row, NotARow> {
        match app.filter(|app| rows_can_carry(app)) {
            Some(app) => Ok(Row {
                name: match app.file_name() {
                    Some(name) => name.to_owned(),
                    None => return Err(NotARow::Name(NotAChildName(app.wire().into_owned()))),
                },
                path: app.to_owned(),
            }),
            None => {
                let name = match os.file_name() {
                    Some(name) => AppNameBuf::from_native_os(name).map_err(NotARow::Name)?,
                    None => return Err(NotARow::Name(NotAChildName(os.to_string_lossy().into_owned()))),
                };
                let path = AppPathBuf::from_native_row(os).map_err(NotARow::Path)?;
                Ok(Row { name, path })
            }
        }
    }
}

/// A row [`Row::of`] refused, as the `io::Error` a single-entry stat answers: `InvalidInput`.
pub(crate) fn refused_row(why: NotARow) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

/// How a failure names a local path, as its caller reads it: on macOS and Linux the OS path's
/// text (the app path's own bytes, lossy only where a name isn't UTF-8, as every local error
/// was before app paths), on Windows the app path (`C:/x`), ❌ never the `\\?\` form only the
/// OS reads.
pub(crate) struct Named(String);

impl Named {
    /// A label for errors about the path spelled `text`.
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }

    /// `err` as a `VolumeError` naming this path. The text only labels the error
    /// (`from_io_at` reads it as a path's display); it never reaches a file API.
    pub(crate) fn error(&self, err: &io::Error) -> VolumeError {
        VolumeError::from_io_at(err, self.0.as_str())
    }
}

/// Whether rows may spell entries under `app` by the app path's own join: it's canonical (a
/// bridge value's text isn't the place it names). An escape is fine: it's the name's lossless
/// spelling.
pub(crate) fn rows_can_carry(app: &AppPath) -> bool {
    app.is_canonical()
}

/// A folder the reader lists: the path the OS opens, and the app path its rows join under.
pub(crate) struct ListingDir<'a> {
    os: Cow<'a, Path>,
    /// `None` where rows keep the OS path's own text (see the module doc).
    app: Option<Cow<'a, AppPath>>,
}

impl<'a> ListingDir<'a> {
    /// `os`, whose rows join under `app` when it can carry them ([`rows_can_carry`]).
    pub(crate) fn new(os: Cow<'a, Path>, app: Option<Cow<'a, AppPath>>) -> Self {
        Self {
            os,
            app: app.filter(|app| rows_can_carry(app)),
        }
    }

    /// The path the OS lists.
    pub(crate) fn os(&self) -> &Path {
        &self.os
    }

    /// The entry the OS listed as `raw`: the path to stat it through (the raw name) and its
    /// row, the name spelled losslessly. `None` for an entry no row can hold (a row path that
    /// climbs, under a folder spelled `/x/link/..`): skipped and counted
    /// (`NotARow::skip_listed`), ❌ never failing the listing.
    pub(crate) fn child(&self, raw: &std::ffi::OsStr) -> Option<(PathBuf, Row)> {
        let os = self.os.join(raw);
        if let Some(dir) = &self.app
            && let Ok(name) = AppNameBuf::from_native_os(raw)
            && let Ok(path) = dir.join(&name)
        {
            // The typed values ARE the row, ❌ no second allocation per name
            // (`list_alloc_ceiling_test`).
            return Some((os, Row { name, path }));
        }
        let row = Row::of(&os, None)
            .inspect_err(|why| why.skip_listed(&raw.to_string_lossy(), &os.to_string_lossy()))
            .ok()?;
        Some((os, row))
    }

    /// The entry named `name` (a mutation's created or renamed name, a conflict scan's source
    /// name), in its app spelling: by the typed join when this folder's rows join typed, its
    /// escapes decoded to the native name it stands for (`to_native`), else the folder's OS path
    /// joined with the name's TEXT. `None` only on Windows, whose `\\?\` path has no text join
    /// (`platform::text_child`).
    pub(crate) fn named_child(&self, name: &str) -> Option<(PathBuf, Row)> {
        if let Some(dir) = &self.app
            && let Ok(name) = AppName::from_app_spelling(name)
            && let Ok(path) = dir.join(name)
            && let Ok(os) = path.to_native()
        {
            let row = Row::of(&os, Some(&path)).ok()?;
            return Some((os, row));
        }
        let os = super::platform::text_child(&self.os, name)?;
        let row = Row::of(&os, None).ok()?;
        Some((os, row))
    }
}
