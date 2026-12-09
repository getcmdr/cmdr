//! How [`ArchiveVolume`](super::ArchiveVolume) names things: the inner path a
//! volume path asks the index for, and the path an entry gets under the archive.
//!
//! Both are app-path arithmetic over the archive's own path (`strip_prefix`,
//! `join`), so a remote archive's `sftp://…/a.zip` keeps its `//` and a Windows
//! `C:/x/a.zip` never gains a `\`.
//!
//! ❗ **The archive's own alphabet, both ways** (#1310, `crates/cmdr-fs/DETAILS.md` §
//! "App paths"): an index name is the text the reading core decoded, and it enters an app
//! path through the format's namer (`ArchiveFormat::namer`: bytes for zip, tar, LZH, and cab,
//! UTF-16 units for 7z and RAR) with [`AppNameBuf::from_native_text`], so a literal
//! escape-range code point in an entry name stays literal. The way back is the exact inverse,
//! [`AppName::native_text_in`]; a name with no text in that alphabet (a raw byte, an unpaired
//! surrogate) names no entry, ❌ never a lossy look-alike that could name another one.
//!
//! A bridge value that isn't canonical (only `ArchiveVolume::new`'s `PathBuf` or a caller's
//! raw text makes one) keeps the `std::path` answer it had, so its wire stays
//! byte-identical; every caller hands a typed, canonical path once the app converts.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppName, AppNameBuf, AppPath, AppPathBuf, Namer, PathArithmetic};

use super::{from_std_view, std_view};

/// The archive-inner path the index keys on for `path` (`/`-separated, no
/// surrounding slashes, root is `""`): `path` below `archive`, or `path`'s own
/// names when it isn't under it, each name decoded through `namer`. `None` for a path
/// holding a name with no text in that alphabet: it names no entry. The index re-trims
/// slashes, so a rough result is fine. A bridge caller may also hand the root itself (empty,
/// `.`) or an already-inner relative path, which `Path`'s rules read as before.
pub(super) fn inner_path(archive: &AppPath, path: &AppPath, namer: Namer) -> Option<String> {
    if archive.is_canonical() && path.is_canonical() {
        let relative = path.strip_prefix(archive);
        let names: Vec<&str> = match relative.as_deref() {
            Some(relative) => relative.names().collect(),
            None => path.names().collect(),
        };
        let mut inner = Vec::with_capacity(names.len());
        for name in names {
            inner.push(AppName::from_app_spelling(name).ok()?.native_text_in(namer)?);
        }
        return Some(inner.join("/"));
    }
    let path = std_view(path);
    if path.as_os_str().is_empty() || path.as_ref() == Path::new(".") {
        return Some(String::new());
    }
    let archive = std_view(archive);
    let relative = path.strip_prefix(archive.as_ref()).unwrap_or(&path);
    Some(trimmed(&relative.to_string_lossy()))
}

/// The index's spelling of a relative path: `/` separators, no surrounding `/`.
fn trimmed(text: &str) -> String {
    text.replace('\\', "/").trim_matches('/').to_string()
}

/// The path of the entry at the inner path `inner` (as the index spells it)
/// under `archive`, each name spelled through `namer`.
pub(super) fn entry_path(archive: &AppPath, inner: &str, namer: Namer) -> EntryPath {
    if archive.is_canonical()
        && !inner.is_empty()
        && let Some(joined) = joined_native(archive, inner, namer)
    {
        return EntryPath::Typed(joined);
    }
    EntryPath::Native(std_view(archive).join(inner))
}

/// `inner`'s names joined under `archive`, each through `namer`'s door, or `None` for a name
/// that is no name.
fn joined_native(archive: &AppPath, inner: &str, namer: Namer) -> Option<AppPathBuf> {
    let mut at = archive.to_owned();
    for name in inner.split('/') {
        at = at.join(&AppNameBuf::from_native_text(name, namer).ok()?).ok()?;
    }
    Some(at)
}

/// The text a row carries for the archive itself (`root()`'s, as a row).
pub(super) fn root_row_text(archive: &AppPath) -> String {
    if archive.is_canonical() {
        return archive.wire().into_owned();
    }
    std_view(archive).to_string_lossy().into_owned()
}

/// An entry's path, typed, or as `Path::join` spelled it for a shape the type
/// doesn't take (see the module docs).
pub(super) enum EntryPath {
    Typed(AppPathBuf),
    Native(PathBuf),
}

impl EntryPath {
    /// The row's `FileEntry.path` text, and the path a `NotFound` names.
    pub(super) fn row_text(self) -> String {
        match self {
            Self::Typed(path) => path.wire().into_owned(),
            Self::Native(path) => path.to_string_lossy().into_owned(),
        }
    }

    /// The typed path, for what a transfer keys on (a sequential extract's
    /// `source_path`), matching what the listing reports.
    pub(super) fn into_app(self) -> AppPathBuf {
        match self {
            Self::Typed(path) => path,
            Self::Native(path) => from_std_view(&path),
        }
    }
}
