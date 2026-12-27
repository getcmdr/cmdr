//! The index's crossings from an app path (a volume's root, as its `Volume` names it) to
//! what the index holds: the TEXT its stores, path spaces, and exclusion rules compare, and
//! the NATIVE path its local walker and watcher open.
//!
//! The index keeps text in its stores (rows, `volume_path` meta, mount roots, read-side
//! strips), and [`stored_text`] / [`stored_name`] are the ONE key function for all of it: the
//! value's `wire()`, the canonical escaped text a pane sends.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppName, AppNameBuf, AppPath, AppPathBuf, PathFlavor};

/// The text the index stores and compares for `path`, the key of every index key that
/// starts from an app path: a volume's root (its `volume_path` meta, its mount-root strip
/// on the read side and in `IndexPathSpace`) and a scan root (`ScanContext::new`). Rows
/// written from a listed name key through [`stored_name`], the same rule for one name.
///
/// `path.wire()`: the canonical escaped text, which is what a pane sends and what every escaped
/// row name is stored as.
pub(crate) fn stored_text(path: &AppPath) -> Cow<'_, str> {
    path.wire()
}

/// [`stored_text`] for one listed name (`FileEntry.name`), the text a trait walk's row is
/// keyed by: `name.wire()`.
pub(crate) fn stored_name(name: &AppName) -> Cow<'_, str> {
    name.wire()
}

/// Where a volume rooted at `root` sits on this machine's disk, for the local walker, the
/// watcher, and the host's space and mount answers: `root`'s one native crossing.
///
/// `None` for a root no OS opens: a phone's `mtp://` or `adb://` root, which the index walks
/// over the `Volume` trait alone, or one holding a `..`.
///
/// A root is the row-spelled text of what its registration got
/// (`LocalPosixVolume::on_mount`), which `to_native` refuses as not canonical, so it
/// crosses as its canonical twin: a trailing `/`, `//`, or `.` folds to the place the OS
/// opens for that text, where the local walker ran before the root was typed. ❌ Never a
/// `None` for those: a local drive would fall through to the SMB gate and never index.
///
/// On Windows the PLAIN form (`D:\src`, `\\server\share`) when the root has one, the
/// verbatim one (`\\?\D:\…`) only for a root past what a plain path can spell. The host's
/// mount answers compare `Path`s, and a verbatim prefix never equals a plain one
/// (`\\?\UNC\nas\s` is no child of `\\nas\s`), so a share classified as a local drive and
/// a drive's mount identity went unanswered; every walked child's text inherits the
/// root's form, and only the plain one takes `native_text`'s cheap respelling. `std::fs`
/// adds the verbatim prefix itself for a long path under a plain root, and a name only the
/// verbatim form can spell (`new.`) opens through `cmdr_fs::dir_read::as_listed`, ❌ never by
/// changing the root's form. macOS and Linux have no second form, so nothing changes there.
pub(crate) fn native_root(root: &AppPath) -> Option<PathBuf> {
    let canonical = root.to_canonical().ok()?;
    canonical.to_native_plain().or_else(|_| canonical.to_native()).ok()
}

/// Stored `text` (an absolute path the index holds, such as a frontier root on a share) as
/// the app path a `Volume` method takes: the text itself when it's canonical, which every
/// row a backend lists is, else the canonical place it names. `None` for text that names no
/// place (no root, a `..`), and for non-canonical text holding an escape-range code point.
///
/// On a trait-scanned volume (a share, a phone) the stored text IS the listed rows' own text
/// (`FileEntry.path` and `.name`, as the backend spelled them), so reading it back as app
/// spelling names the very row it came from.
///
/// ❗ The respelling may fold separators (`//`, `/./`, a trailing `/`), which names the same
/// place, but never escapes: canonicalizing the two byte escapes of `é`'s UTF-8 spells
/// `xé`, a DIFFERENT folder, whose children a walk would file under the literal folder's
/// row (#1310). Such text names no place a walk may list.
pub(crate) fn app_path_of(text: &str) -> Option<Cow<'_, AppPath>> {
    match AppPath::from_normalized(text) {
        Ok(path) => Some(Cow::Borrowed(path)),
        Err(_) if text.chars().any(cmdr_fs::app_path::is_escape) => None,
        Err(_) => AppPathBuf::from_wire(text).ok().map(Cow::Owned),
    }
}

/// Stored `text` on a LOCAL volume (the boot disk, a local drive) as the native path the
/// local pipeline opens, stats, rescans, or hands the OS watcher: the one crossing down for
/// text the local pipeline put in the index ([`native_text`], [`native_name`]), and for a
/// frontier or branch root the index got from a pane. ❌ Never `Path::new` on stored text
/// anywhere else: this is where an escape decodes.
///
/// Text holding no escape is the text itself, borrowed. Text holding one crosses through
/// `AppPath::to_native`, which decodes each escape back to its byte (POSIX) or unit (Windows),
/// so the OS gets the name the walk met, ❌ never the escape's own UTF-8.
///
/// `None` only for escaped text no OS path spells here: not canonical (an escape
/// can't be canonicalized faithfully, `app_path_of`'s rule), or escaped by the other OS's
/// alphabet, which the local pipeline never writes. A caller treats it as a path it can't
/// read, ❌ never as the literal text.
pub(crate) fn local_path(text: &str) -> Option<Cow<'_, Path>> {
    if !holds_escape(text) {
        return Some(Cow::Borrowed(Path::new(text)));
    }
    let path = AppPath::from_normalized(text).ok()?;
    path.to_native().ok().map(Cow::Owned)
}

/// The path of the child of `folder` a row names `name`: [`local_path`] for one name, and the
/// inverse of [`native_name`]. ❌ Never `folder.join(name)` with a row's name: joined as text, an
/// escape names no file, so one that's there stats as deleted and its row goes (#2037).
///
/// A name no OS name spells here (the other OS's alphabet, which the local pipeline never
/// writes) is joined as its text.
pub(crate) fn native_child(folder: &Path, name: &str) -> PathBuf {
    if !holds_escape(name) {
        return folder.join(name);
    }
    let text = native_text(folder);
    local_path(&format!("{}/{name}", text.trim_end_matches('/'))).map_or_else(|| folder.join(name), Cow::into_owned)
}

/// What a discovered entry carries in `CoveredEntry.path` for stored `text` on a volume the
/// index reaches only through its `Volume` (a share, a phone), and in everything a ground read
/// hands a search: the app text itself, held in a `PathBuf`. Text in a carrier, ❌ never opened.
/// It stays while `CoveredEntry.path` is a `PathBuf`.
pub(crate) fn carried_path(text: &str) -> PathBuf {
    PathBuf::from(text)
}

/// [`carried_path`] for a NATIVE path the local walker met. A path that already is its own text
/// (nearly every one on macOS and Linux) is handed on as it is, with no copy.
pub(crate) fn carried_native(native: PathBuf) -> PathBuf {
    let respelled = match native_text(&native) {
        Cow::Borrowed(_) => None,
        Cow::Owned(text) => Some(PathBuf::from(text)),
    };
    respelled.unwrap_or(native)
}

/// The text the index stores and compares for a NATIVE path its local pipeline holds (a
/// walked child, a watcher event, a scan or rescan root): the one crossing up from the OS, so
/// on Windows `D:\x` is stored as the app spelling `D:/x` the rest of the index (roots,
/// strips, `resolve_path`) splits on `/`.
///
/// On macOS and Linux a Unicode path's native text IS its app text (a non-canonical shape
/// such as a trailing `/` kept as spelled, as the index always stored it), borrowed, so the hot
/// walk loop pays one byte scan. A path holding a name that isn't Unicode text (or a literal
/// escape-range code point) is spelled losslessly, its shape kept
/// (`AppPathBuf::from_native_row`): the same escaped text a pane sends, which [`local_path`]
/// decodes back to the native bytes. On Windows a path already spelled with `/` is borrowed, a
/// plain drive path takes a separator swap, and anything else crosses through `from_native`.
/// A path no crossing reads (a `..`, only from a caller's own literal) keeps its lossy text,
/// what it always stored.
pub(crate) fn native_text(native: &Path) -> Cow<'_, str> {
    if PathFlavor::HOST != PathFlavor::Windows {
        if let Some(text) = native.to_str()
            && !holds_escape(text)
        {
            return Cow::Borrowed(text);
        }
        return match AppPathBuf::from_native_row(native) {
            Ok(app) => Cow::Owned(app.wire().into_owned()),
            Err(_) => native.to_string_lossy(),
        };
    }
    if let Some(text) = native.to_str()
        && !holds_escape(text)
        && let Some(spelled) = plain_drive_text(text)
    {
        return spelled;
    }
    match AppPathBuf::from_native(native).or_else(|_| AppPathBuf::from_native_row(native)) {
        Ok(app) => Cow::Owned(app.wire().into_owned()),
        Err(_) => native.to_string_lossy(),
    }
}

/// The text the index stores for a NATIVE name (a walked child's `file_name()`): the name's
/// own text, borrowed, when it is Unicode text holding no escape-range code point (nearly
/// every name, with no allocation); else its lossless app spelling
/// (`AppNameBuf::from_native_os`), the name its row and a pane carry.
pub(crate) fn native_name(name: &OsStr) -> Cow<'_, str> {
    if let Some(text) = name.to_str()
        && !holds_escape(text)
    {
        return Cow::Borrowed(text);
    }
    match AppNameBuf::from_native_os(name) {
        Ok(app) => Cow::Owned(app.wire().into_owned()),
        Err(_) => name.to_string_lossy(),
    }
}

/// A plain Windows drive path (`D:\src\x`, the walker's every child; `D:/src/x` borrowed) in
/// the app spelling, by swapping its separators: exactly what `from_native` answers
/// for it (a Windows name holds no `/` or `\`), at the cost of one byte scan and, for a `\`
/// path, one copy, where the full crossing (and `from_normalized`'s check) measured about
/// 1 µs and 0.8 µs a path (macOS 27 proxy over 1,000,000 real paths spelled `D:\…`,
/// 2026-11-21); a verbatim `\\?\` drive path is read the same. `None` for any other shape (a UNC lead, a lowercase
/// drive, an empty, `.`, or `..` name), which takes the full crossing.
fn plain_drive_text(text: &str) -> Option<Cow<'_, str>> {
    // A verbatim drive path (`\\?\D:\x`, what `canonicalize` and a long root hand back)
    // names the same place; NT reads its `/` as a name character, so one holding any takes
    // the full crossing.
    let text = match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.contains('/') => return None,
        Some(rest) => rest,
        None => text,
    };
    let bytes = text.as_bytes();
    let [letter, b':', b'\\' | b'/', ..] = bytes else {
        return None;
    };
    if !letter.is_ascii_uppercase() {
        return None;
    }
    let names = &text[3..];
    if !names.is_empty() && names.split(['\\', '/']).any(|name| matches!(name, "" | "." | "..")) {
        return None;
    }
    Some(if bytes.contains(&b'\\') {
        Cow::Owned(text.replace('\\', "/"))
    } else {
        Cow::Borrowed(text)
    })
}

/// Stored `text`'s folder and last name, for a test that builds an index tree from fixture
/// paths: the app path's own arithmetic through the listed-row door, which keeps the text as
/// spelled, so the answers are `Path`'s (`/a` sits in `/`, a relative `a` in the
/// empty folder, and the empty or a climbing text has no folder and an empty name).
#[cfg(test)]
pub(crate) fn parent_and_name(text: &str) -> (Option<String>, String) {
    use cmdr_fs::app_path::PathArithmetic;
    let Ok(path) = AppPath::from_listed_row(text) else {
        return (None, String::new());
    };
    let parent = path.parent().map(|parent| parent.wire().into_owned());
    (
        parent,
        path.file_name()
            .map(|name| name.wire().into_owned())
            .unwrap_or_default(),
    )
}

/// Whether `text` holds an escape-range code point. Every one is in plane 16, whose UTF-8
/// starts with `0xF4`, so nearly every path answers from one byte scan.
fn holds_escape(text: &str) -> bool {
    text.as_bytes().contains(&0xF4) && text.chars().any(cmdr_fs::app_path::is_escape)
}

#[cfg(test)]
#[path = "app_text_tests.rs"]
mod tests;
