//! Where a portal listing's rows live: the app paths they carry.
//!
//! gix answers a repo's worktree root as a NATIVE path (the disk the repo is on). Every
//! row a portal lists sits under that root's `.git`, so the root crosses into an app path
//! once ([`RowPath::dot_git_of`]) and each row is app-path arithmetic below it, the same
//! on every OS: `C:/x/.git/branches/main` on Windows, where `PathBuf::join` wrote
//! `C:\x\.git\branches\main` and the app's own path rules couldn't read it back.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, Namer, PathArithmetic, unescape_bytes};
use cmdr_fs::entry::{FileEntry, NotARow};
use log::debug;

use crate::path::Cat;

/// A row's path, or the folder rows are listed under.
#[derive(Debug, Clone)]
pub(crate) enum RowPath {
    /// Every root `from_native` crosses, a name that isn't Unicode text with its escape.
    App(AppPathBuf),
    /// A root `from_native` refuses (relative, a `..`, a device path), which gix never answers
    /// for a real worktree: its rows keep the text they always had.
    Lossy(PathBuf),
}

impl RowPath {
    /// The `.git` folder of the worktree at `worktree_root` (native, as gix answers it).
    pub(crate) fn dot_git_of(worktree_root: &Path) -> Self {
        let dot_git = worktree_root.join(".git");
        match AppPathBuf::from_native(&dot_git) {
            Ok(app) => Self::App(app),
            Err(why) => {
                debug!(
                    "git portal: {} isn't an app path ({why:?}); its rows keep their lossy text",
                    cmdr_fs::log_private::LogPrivate::dir_path(&dot_git)
                );
                Self::Lossy(dot_git)
            }
        }
    }

    /// The `<cat>` folder under the worktree's `.git`.
    pub(crate) fn category_of(worktree_root: &Path, cat: Cat) -> Self {
        let dot_git = Self::dot_git_of(worktree_root);
        dot_git
            .child(cat.as_segment())
            .unwrap_or_else(|| unreachable!("a category segment is one plain name"))
    }

    /// `rel` below this path: `/`-separated names as git holds them (a ref name like
    /// `feature/foo`, a tree path), `""` for this path itself. Each name crosses through the
    /// bytes door ([`AppNameBuf::from_native_bytes`]: git names are bytes), so a literal
    /// escape-range code point is literal and the row reaches the repo as listed. `None` for a
    /// name that is no name (`..`, an empty one, a NUL), which only a hostile repo lists:
    /// logged, and no row.
    pub(crate) fn under(&self, rel: &str) -> Option<Self> {
        match self {
            Self::App(path) => {
                if rel.is_empty() {
                    return Some(self.clone());
                }
                let mut joined = Some(path.clone());
                for name in rel.split('/') {
                    joined = joined.and_then(|at| join_native(&at, name.as_bytes()));
                }
                if joined.is_none() {
                    refused(rel);
                }
                joined.map(Self::App)
            }
            Self::Lossy(path) => Some(Self::Lossy(path.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)))),
        }
    }

    /// [`under`](Self::under) for a SPELLED tree sub-path (`VirtualGitPath::RefTree`'s): each
    /// name decoded to git's bytes first, so a name that isn't UTF-8 joins as itself. A
    /// foreign (unit) escape is no git name: `None`.
    pub(crate) fn under_spelled(&self, rel: &str) -> Option<Self> {
        if rel.is_empty() {
            return Some(self.clone());
        }
        let mut at = self.clone();
        for name in rel.split('/') {
            at = at.child(unescape_bytes(name).ok()?)?;
        }
        Some(at)
    }

    /// One listed `name` below this path, git's bytes, as [`under`](Self::under) but for a
    /// single name, so a `/` in it is refused rather than read as two.
    pub(crate) fn child(&self, name: impl AsRef<[u8]>) -> Option<Self> {
        let name = name.as_ref();
        match self {
            Self::App(path) => {
                let joined = join_native(path, name);
                if joined.is_none() {
                    refused(&String::from_utf8_lossy(name));
                }
                joined.map(Self::App)
            }
            Self::Lossy(path) => Some(Self::Lossy(path.join(String::from_utf8_lossy(name).as_ref()))),
        }
    }

    /// The app path, when the root crossed.
    pub(crate) fn app(&self) -> Option<&AppPath> {
        match self {
            Self::App(path) => Some(path),
            Self::Lossy(_) => None,
        }
    }

    /// The last name as git holds it, the text a row's `name` is made from (`""` for a root,
    /// and for a name git holds no text for: a raw byte, which only a lossless listing makes).
    pub(crate) fn file_name(&self) -> String {
        match self {
            Self::App(path) => path
                .file_name()
                .and_then(|name| name.native_text_in(Namer::Bytes))
                .map(Cow::into_owned)
                .unwrap_or_default(),
            Self::Lossy(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    /// The text a `FileEntry.path` carries.
    pub(crate) fn into_text(self) -> String {
        match self {
            Self::App(path) => path.wire().into_owned(),
            Self::Lossy(path) => path.to_string_lossy().into_owned(),
        }
    }

    /// A LISTING's row named `name` (git's bytes) at this path, the name through the bytes
    /// door: `None` for one no row can hold, skipped and counted
    /// (`NotARow::skip_listed`), ❌ never failing the listing.
    pub(crate) fn listed_row(self, name: impl AsRef<[u8]>, is_dir: bool, is_symlink: bool) -> Option<FileEntry> {
        let name = name.as_ref();
        let text = String::from_utf8_lossy(name).into_owned();
        let path = self.clone().into_text();
        self.row_of(name, is_dir, is_symlink)
            .inspect_err(|why| why.skip_listed(&text, &path))
            .ok()
    }

    /// A one-row answer's row named `name` at this path (a stat, a lookup): `None` for one no
    /// row can hold, which the lookup answers as `NotFound`.
    pub(crate) fn row(self, name: impl AsRef<[u8]>, is_dir: bool, is_symlink: bool) -> Option<FileEntry> {
        self.row_of(name.as_ref(), is_dir, is_symlink).ok()
    }

    /// The row named `name` (git's bytes, through the bytes door) at this path. ❌ Never
    /// `FileEntry::from_listed_text` of the name: that reads a literal escape-range code
    /// point as a LIVE escape, a different name.
    fn row_of(self, name: &[u8], is_dir: bool, is_symlink: bool) -> Result<FileEntry, NotARow> {
        let name = AppNameBuf::from_native_bytes(name).map_err(NotARow::Name)?;
        let path = match self {
            Self::App(path) => path,
            Self::Lossy(path) => AppPath::from_listed_row(&path.to_string_lossy())
                .map_err(NotARow::Path)?
                .into_owned(),
        };
        Ok(FileEntry::new(name, path, is_dir, is_symlink))
    }
}

/// `name` (git's bytes) joined below `path` through the bytes door, or `None` for a name
/// that is no name.
fn join_native(path: &AppPath, name: &[u8]) -> Option<AppPathBuf> {
    let name = AppNameBuf::from_native_bytes(name).ok()?;
    path.join(name.as_app_name()).ok()
}

/// One debug line per name a portal listing can't address, which is the count.
fn refused(name: &str) {
    debug!(
        "git portal: {} is no name a row can carry; no row",
        cmdr_fs::log_private::LogPrivate::name(name)
    );
}

/// A path gix answers outside the portal (a linked worktree's or a submodule's working
/// folder, where a row redirects), in app spelling, a name that isn't Unicode text with its
/// escape. A path `from_native` refuses keeps the text it always had.
pub(crate) fn redirect_text(native: &Path) -> String {
    AppPathBuf::from_native(native).map_or_else(|_| native.display().to_string(), |path| path.wire().into_owned())
}

#[cfg(test)]
mod tests {
    use cmdr_fs::app_path::{AppPathBuf, PathFlavor, reading_as};

    use super::RowPath;

    fn row(text: &str, flavor: PathFlavor) -> RowPath {
        RowPath::App(AppPathBuf::parse(text, flavor).expect("an app path"))
    }

    /// A row is the app path's own arithmetic below the root on every OS: `PathBuf::join`
    /// wrote `C:\x\.git\branches\feature\foo` on Windows, which no app path reads back.
    #[test]
    fn rows_join_by_app_path_arithmetic_whatever_the_roots_shape() {
        for (dot_git, flavor, rel, expected) in [
            (
                "C:/x/.git",
                PathFlavor::Windows,
                "branches/feature/foo",
                "C:/x/.git/branches/feature/foo",
            ),
            (
                "//srv/share/r/.git",
                PathFlavor::Windows,
                "tags/v1.0",
                "//srv/share/r/.git/tags/v1.0",
            ),
            (
                "/Users/a/r/.git",
                PathFlavor::Posix,
                "commits/1234567",
                "/Users/a/r/.git/commits/1234567",
            ),
            ("/r/.git", PathFlavor::Posix, "", "/r/.git"),
        ] {
            // Each row reads as its flavor's host does: on macOS and Linux `//srv/share/r` is POSIX.
            let joined = reading_as(flavor, || {
                row(dot_git, flavor).under(rel).expect("plain names").into_text()
            });
            assert_eq!(joined, expected, "{dot_git:?} + {rel:?}");
        }
        let posix = row("/r/.git/branches/main", PathFlavor::Posix).child("a\\b.txt");
        assert_eq!(
            posix.map(RowPath::into_text).as_deref(),
            Some("/r/.git/branches/main/a\\b.txt"),
            "a tree name is one name, a `\\` in it included"
        );
        // Under a Windows root a `\` is a separator, so the name has no row there (the
        // native join made it `a`, then `b.txt`).
        assert!(
            row("C:/x/.git/branches/main", PathFlavor::Windows)
                .child("a\\b.txt")
                .is_none()
        );
    }

    /// A name that is no name (only a hostile repo lists one) is no row: `PathBuf::join`
    /// made `main/..` (the parent, which a copy or delete would act on) or replaced the
    /// whole path with `/abs`.
    #[test]
    fn a_name_that_is_no_name_is_no_row() {
        let main = row("/r/.git/branches/main", PathFlavor::Posix);
        for name in ["", ".", "..", "a/b", "/abs", "a\0b"] {
            assert!(main.child(name).is_none(), "{name:?}");
        }
        for rel in ["..", "a/../b", "a//b", "/abs", "a/"] {
            assert!(main.under(rel).is_none(), "{rel:?}");
        }
    }

    /// A row's name is its last name; the root's is empty.
    #[test]
    fn a_rows_name_is_its_last_name() {
        assert_eq!(
            row("/r/.git/branches/feature/foo", PathFlavor::Posix).file_name(),
            "foo"
        );
        assert_eq!(row("/", PathFlavor::Posix).file_name(), "");
    }
}
