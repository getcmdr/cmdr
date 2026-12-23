//! App-path TEXT read as the app path it spells, and an OS answer written back as app text:
//! the two readings every layer shares (the app's command edge and subsystems, and the
//! Tauri-free agent tools), so there's one reading of app text, ❌ never a `Path::new` of it.
//! The app re-exports both from its `app_text` module, beside the readings only it needs.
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

#[cfg(all(test, cmdr_host))]
#[path = "app_text_test.rs"]
mod tests;
