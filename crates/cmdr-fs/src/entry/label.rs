//! Label rows: a row whose shown name isn't a file name ([`FileEntry::label`]).

use super::{FileEntry, NotARow, name_flags};
use crate::app_path::{AppName, AppNameBuf, AppPath, AppPathBuf};
use std::borrow::Cow;

impl FileEntry {
    /// A row at `path` that shows `label` in place of a file name ([`Self::label`]): `name` is the
    /// path's own last name, or, at a root (which has none), the label when it's one plain name, else
    /// a scheme root's authority (`host` of `sftp://host`).
    /// The flags a name decides ([`Self::is_hidden`], `is_package`, `is_archive`, the icon key)
    /// read the label, the text the row shows, as they read the `String` name it held before.
    ///
    /// # Errors
    ///
    /// [`NotARow::Name`] for a path whose last name isn't one plain name, or a root whose label
    /// isn't one and that has no authority (`/`): no row can stand there.
    pub fn labeled(
        label: impl Into<String>,
        path: AppPathBuf,
        is_dir: bool,
        is_symlink: bool,
    ) -> Result<Self, NotARow> {
        use crate::app_path::PathArithmetic as _;
        let label = label.into();
        let name = match path.file_name() {
            Some(last) => AppName::from_app_spelling(last.spelling())
                .map_err(NotARow::Name)?
                .to_owned(),
            None => match AppName::from_listed_text(&label) {
                Ok(name) => name.into_owned(),
                Err(refused) => authority_of(&path).ok_or(NotARow::Name(refused))?,
            },
        };
        let mut row = Self::new(name, path, is_dir, is_symlink);
        (row.icon_id, row.is_archive, row.is_package, row.is_hidden) =
            name_flags(is_dir, is_symlink, &label, &row.path.wire());
        row.label = Some(label);
        Ok(row)
    }

    /// [`Self::labeled`] at a row path held as TEXT, read through the listed-row door
    /// (`AppPath::from_listed_row`).
    ///
    /// # Errors
    ///
    /// [`NotARow::Path`] for a path that's empty or climbs, else as [`Self::labeled`].
    pub fn labeled_at_text(
        label: impl Into<String>,
        path: &str,
        is_dir: bool,
        is_symlink: bool,
    ) -> Result<Self, NotARow> {
        let path = AppPath::from_listed_row(path).map_err(NotARow::Path)?.into_owned();
        Self::labeled(label, path, is_dir, is_symlink)
    }

    /// [`Self::labeled_at_text`] for one row of a backend's LISTING: a row no row can hold is
    /// skipped, counted, and logged, as [`Self::listed_or_skipped`] skips one.
    pub fn labeled_or_skipped(label: impl Into<String>, path: &str, is_dir: bool, is_symlink: bool) -> Option<Self> {
        let label = label.into();
        match Self::labeled_at_text(label.clone(), path, is_dir, is_symlink) {
            Ok(row) => Some(row),
            Err(why) => {
                why.skip_listed(&label, path);
                None
            }
        }
    }

    /// The text the wire sends as this row's `name`, so the text the frontend knows the row by:
    /// its [`label`](Self::label) when it has one, else its name's [`wire`](AppName::wire) text.
    /// A reader that shows, sorts, filters, or keys a row by the name the frontend sent reads
    /// this; arithmetic that addresses the file (a join, a rename) reads `name`.
    pub fn listed_name(&self) -> Cow<'_, str> {
        match &self.label {
            Some(label) => Cow::Borrowed(label),
            None => self.name.wire(),
        }
    }
}

/// A scheme root's authority (`host` of `sftp://host`) as a name: what a root row whose label
/// is no plain name stands on. `None` for a root with no authority (`/`, `C:/`).
fn authority_of(root: &AppPath) -> Option<AppNameBuf> {
    let text = root.wire();
    let (_, rest) = text.split_once("://")?;
    let authority = rest.split('/').next()?;
    AppName::from_listed_text(authority).ok().map(Cow::into_owned)
}
