//! How the journal splits one end of a row into the (folder text, name) it stores:
//! a `std::path` end ([`journal_split`]), and an end the volume engine joined typed
//! ([`journal_split_app`]). Split out of `journal.rs`, whose job is the rows.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic, PathFlavor, is_scheme_url};

/// Split one end of a row into the (folder text, name) the journal stores: the APP
/// path's folder and last name, so a Windows drive row reads `C:/Users/x` (the store
/// interns by `/`, `cmdr-operation-log`'s `store/dirs.rs`), ❌ never the native
/// `C:\Users\x`, which interned as one name under `/` and read back as
/// `/C:\Users\x`, a path no volume answers (#1351). A path with no last name yields
/// empty strings.
///
/// The engine's ends are still `std::path` values, so each crosses here once, through
/// `from_native`, a name that isn't Unicode text (or holds an escape-range code point)
/// with its escape, so the row names that file losslessly. One it refuses keeps the text it
/// always had ([`std_split`]): a relative or `..` path, and a remote volume's `sftp://…`
/// or, on Windows, POSIX `/device/…` text, which isn't a native path. On macOS and Linux an absolute
/// Unicode path's app text IS its native text, so those rows keep every byte
/// (`journal_split_tests.rs`).
pub(super) fn journal_split(path: &Path) -> (String, String) {
    // A remote volume's `scheme://` text is no native path.
    if !path.to_str().is_some_and(is_scheme_url)
        && let Some(split) = native_split(path)
    {
        return split;
    }
    std_split(&separated(path))
}

/// [`journal_split`] for an end the volume engine holds as an app path, which it
/// joined typed, so every `\` in it is a name character. On Windows such an end
/// splits by the app path's own `/` (a POSIX server's `a\b` is ONE name), where
/// [`separated`] reads every `\` of a `std::path` end as a separator. Everywhere
/// else, and for an end holding no `\`, it is the row `journal_split` of the end's
/// native spelling made, byte for byte: a canonical path's app split, and a remote volume's
/// `scheme://` text (or a non-canonical row spelling) split as `std::path` split it
/// ([`text_split`]), escapes kept.
pub(super) fn journal_split_app(path: &AppPath) -> (String, String) {
    journal_split_app_as(path, PathFlavor::HOST)
}

/// [`journal_split_app`] as a `host` build splits it, whatever this build's host is (so
/// every OS tests both).
fn journal_split_app_as(path: &AppPath, host: PathFlavor) -> (String, String) {
    // Canonical only: a row-spelled value still spelled natively (`C:\x\f.txt`, a Windows
    // suite's root) holds its `\` as separators, which `journal_split` reads as such.
    if host == PathFlavor::Windows && path.wire().contains('\\') && path.is_canonical() {
        let name = path
            .file_name()
            .map(|name| name.wire().into_owned())
            .unwrap_or_default();
        let dir = path
            .parent()
            .map(|parent| parent.wire().into_owned())
            .unwrap_or_default();
        return (dir, name);
    }
    if path.is_canonical() && !is_scheme_url(&path.wire()) {
        return app_split(path.to_owned());
    }
    text_split(&crate::wire_paths::text_without_trailing_separators(
        path.wire().into_owned(),
    ))
}

/// The source end of `leaf`, a leaf the walk joined under `dest_root`, rebased onto
/// `source_root` by text, for roots with no typed place (a row spelling): the tail after the
/// destination root's text, joined under the source root's with a `/`, as POSIX's `Path::join`
/// joined it. A leaf outside the root is its own source.
pub(super) fn rebased_by_text(source_root: &AppPath, dest_root: &AppPath, leaf: &AppPath) -> (String, String) {
    let (source_text, dest_text, leaf_text) = (source_root.wire(), dest_root.wire(), leaf.wire());
    let source = match leaf_text.strip_prefix(dest_text.trim_end_matches('/')) {
        Some("") => source_text.into_owned(),
        Some(tail) if tail.starts_with('/') => format!("{}{tail}", source_text.trim_end_matches('/')),
        _ => return journal_split_app(leaf),
    };
    match AppPath::from_listed_row(&source) {
        Ok(source) => journal_split_app(&source),
        Err(_) => journal_split_app(leaf),
    }
}

/// [`std_split`] of `text` as a POSIX `std::path`, by text: the last name after the last `/`,
/// and the folder before it with its trailing `/` dropped (`/` for a name under the root, an
/// empty folder and name for the root itself). A name holding an escape keeps it, where the
/// lossy `std::path` split spelled U+FFFD.
fn text_split(text: &str) -> (String, String) {
    let trimmed = text.trim_end_matches('/');
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    match trimmed.rfind('/') {
        Some(at) => {
            let dir = trimmed[..at].trim_end_matches('/');
            let dir = if dir.is_empty() { &trimmed[..1] } else { dir };
            (dir.to_owned(), trimmed[at + 1..].to_owned())
        }
        None => (String::new(), trimmed.to_owned()),
    }
}

/// A volume engine's `std::path` end as `/`-separated text. On Windows `std::path` joined its
/// names with `\`, and a `std::path` end the engine hands here holds no name with one (the
/// ends it joins typed, where `\` is a name character, come through [`journal_split_app`]),
/// so every `\` separates: a cross-volume move's `/photos\sub\b.txt` stores under
/// `/photos/sub`, ❌ never a folder named `photos\sub`, which a POSIX server's undo would
/// read as one name. Elsewhere `\` is a name character, as every POSIX row always read it.
fn separated(path: &Path) -> Cow<'_, Path> {
    match path.to_str() {
        Some(text) if PathFlavor::HOST == PathFlavor::Windows && text.contains('\\') => {
            Cow::Owned(PathBuf::from(text.replace('\\', "/")))
        }
        _ => Cow::Borrowed(path),
    }
}

/// A native end's app split, or `None` for one `from_native` refuses.
#[cfg(not(target_family = "wasm"))]
fn native_split(path: &Path) -> Option<(String, String)> {
    AppPathBuf::from_native(path).ok().map(app_split)
}

/// The browser build has no native paths: its every volume is in memory or remote.
#[cfg(target_family = "wasm")]
fn native_split(_path: &Path) -> Option<(String, String)> {
    None
}

/// [`journal_split`] for an end already typed. The folder text reuses the path's own
/// buffer (its parent is a prefix of it), so a row costs the two allocations the
/// `std::path` split always did: this runs once per journaled item.
fn app_split(path: AppPathBuf) -> (String, String) {
    let name = path
        .file_name()
        .map(|name| name.wire().into_owned())
        .unwrap_or_default();
    let dir_len = path.parent().map(|parent| {
        debug_assert!(path.wire().starts_with(&*parent.wire()), "a parent is a prefix");
        parent.wire().len()
    });
    let mut dir = path.wire().into_owned();
    dir.truncate(dir_len.unwrap_or(0));
    (dir, name)
}

#[cfg(test)]
#[path = "journal_split_tests.rs"]
mod journal_split_tests;

/// The split every row had before ends were typed: `std::path`'s, as lossy text.
fn std_split(path: &Path) -> (String, String) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    (dir, name)
}
