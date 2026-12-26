//! App-path TEXT read as the app path it spells, and an OS answer written back as app text:
//! the readings every layer shares (the app's command edge and subsystems, and the
//! Tauri-free agent tools), so there's one reading of app text, ❌ never a `Path::new` of it.
//! The app re-exports them from its `app_text` module.
//!
//! An escape in the text is LIVE: the lossless spelling of a native byte or unit that isn't
//! Unicode text, which `to_native` decodes back. [`parse`] is [`AppPathBuf::from_text`], whose
//! pair `AppPath::to_text` is the text a value is written back as.

use super::{AppPathBuf, NotAnAppPath, PathFlavor};

/// `text` as an app path, with this host's flavor, normalized (a trailing `/` and `.` names
/// dropped).
///
/// # Errors
///
/// [`NotAnAppPath`]: relative or empty text, a `..` name, the other OS's shape.
pub fn parse(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    AppPathBuf::from_text(text)
}

/// Whether one of `text`'s names is `..` (`/`-separated, and `\` too on Windows). `..x` and `x..`
/// are ordinary names.
pub fn has_dot_dot_name(text: &str) -> bool {
    has_dot_dot_name_in(text, PathFlavor::HOST)
}

/// [`has_dot_dot_name`] read with `flavor`, for a host whose paths aren't this OS's (the browser
/// demo's volume is POSIX everywhere).
pub fn has_dot_dot_name_in(text: &str, flavor: PathFlavor) -> bool {
    let windows = flavor == PathFlavor::Windows;
    text.split(|c| c == '/' || (windows && c == '\\'))
        .any(|name| name == "..")
}

/// `text` as the app path a `Volume` method takes, normalized: this host's flavor, else POSIX (a
/// volume-relative `/x` on a phone or a share, read on Windows too).
///
/// # Errors
///
/// [`NotAnAppPath`]: a `..` name, relative or empty text.
pub fn read_on_volume(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    if has_dot_dot_name(text) {
        return Err(NotAnAppPath::DotName);
    }
    parse(text).or_else(|_| AppPathBuf::parse(text, PathFlavor::Posix))
}

/// The app text for a path the OS reported (a `realpath`, a resolved link), through
/// `AppPathBuf::from_native`: the one way an OS answer becomes app text. ❌ Never
/// `to_string_lossy` of one: on Windows `std::fs::canonicalize` answers the verbatim
/// `\\?\C:\…`, which no index row, mount root, or pane path spells (#1430). `None` for a device
/// path or one `from_native` refuses (relative, a `..`): the caller keeps the text it had. A
/// name that isn't Unicode text crosses with its escape. Host-only: the browser build has no
/// native paths.
#[cfg(cmdr_host)]
pub fn of_native(native: &std::path::Path) -> Option<String> {
    AppPathBuf::from_native(native).ok().map(|app| app.wire().into_owned())
}

/// [`parse`] for the POSIX flavor, whatever the host: a volume-relative `/x` on Windows (a
/// phone's or a share's path).
///
/// # Errors
///
/// As [`parse`].
pub fn parse_posix(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    AppPathBuf::parse(text, PathFlavor::Posix)
}

/// App text that may name a place on ANY volume (a journal row, a card's place): [`parse`],
/// else [`parse_posix`], so a phone's `/DCIM/x` reads on a Windows host too.
///
/// # Errors
///
/// As [`parse_posix`].
pub fn parse_on_volume(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    parse(text).or_else(|_| parse_posix(text))
}

/// The last name of the app path `text` spells on any volume ([`parse_on_volume`]), `None` at
/// a root and for text that is no app path.
pub fn last_name(text: &str) -> Option<String> {
    use super::PathArithmetic;
    parse_on_volume(text)
        .ok()?
        .file_name()
        .map(|name| name.wire().into_owned())
}

/// The native file `text` names: [`parse`], then `to_native`. `None` for text that's no app
/// path and for an app path this OS's files don't hold (a scheme path).
#[cfg(cmdr_host)]
pub fn native(text: &str) -> Option<std::path::PathBuf> {
    parse(text).ok()?.to_native().ok()
}

/// [`native`] in the PLAIN form (no `\\?\` on Windows), for code that compares the path with
/// spellings the OS hands out plain (the home folder, a pane's tab, a registered mount) or hands
/// it to a crate that can't take a verbatim path; the verbatim form only where no plain one names
/// the same file. Byte for byte [`native`] on macOS and Linux.
#[cfg(cmdr_host)]
pub fn native_plain(text: &str) -> Option<std::path::PathBuf> {
    let path = parse(text).ok()?;
    path.to_native_plain().or_else(|_| path.to_native()).ok()
}

/// App text `text` with every link resolved (`realpath`), as app text ([`of_native`]). `None`
/// when the place doesn't exist or the answer has no app spelling. ❗ A `realpath` blocks on a
/// hung mount: a caller on a shared thread runs this under a deadline.
#[cfg(cmdr_host)]
pub fn realpath(text: &str) -> Option<String> {
    let native = native(text).unwrap_or_else(|| std::path::PathBuf::from(text));
    of_native(&std::fs::canonicalize(native).ok()?)
}

#[cfg(all(test, cmdr_host))]
#[path = "app_text_test.rs"]
mod tests;
