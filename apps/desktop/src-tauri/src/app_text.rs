//! App-path TEXT read as the app path it spells, for any layer: a pane's row, a stored path, a
//! path the frontend sent. The command edge's door (`commands::wire_path`) reads through here,
//! and so do the subsystems below it that get rows as `String`s (the sync-status badges, a
//! favorite's folder), so there's one reading of app text, ❌ never a `Path::new` of it.
//!
//! [`parse`] and [`of_native`] live in `cmdr_fs::app_path::app_text`, shared with the Tauri-free crates
//! (the agent tools' listing gate reads through them); the readings here build on them.

use std::path::PathBuf;

pub(crate) use cmdr_fs::app_path::app_text::{of_native, parse};
use cmdr_fs::app_path::{AppPathBuf, NotAnAppPath, PathFlavor};

/// [`parse`] for the POSIX flavor, whatever the host: a volume-relative `/x` on Windows (a
/// phone's or a share's path).
///
/// # Errors
///
/// As [`parse`].
pub(crate) fn parse_posix(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    AppPathBuf::parse(text, PathFlavor::Posix)
}

/// App text that may name a place on ANY volume (a journal row, a card's place): [`parse`],
/// else [`parse_posix`], so a phone's `/DCIM/x` reads on a Windows host too.
///
/// # Errors
///
/// As [`parse_posix`].
pub(crate) fn parse_on_volume(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    parse(text).or_else(|_| parse_posix(text))
}

/// Whether a ROUTE serves the place `text` names (inside an archive, a repo's `.git` trees, a
/// snapshot), asked of its app path. Text that's no app path routes nowhere.
pub(crate) fn routes_over_its_parent(text: &str) -> bool {
    parse(text).is_ok_and(|path| crate::file_system::volume::manager::app_path_routes_over_its_parent(&path))
}

/// The last name of the app path `text` spells on any volume ([`parse_on_volume`]), `None` at
/// a root and for text that is no app path.
pub(crate) fn last_name(text: &str) -> Option<String> {
    use cmdr_fs::app_path::PathArithmetic;
    parse_on_volume(text)
        .ok()?
        .file_name()
        .map(|name| name.wire().into_owned())
}

/// The native file `text` names: [`parse`], then `to_native`. `None` for text that's no app
/// path and for an app path this OS's files don't hold (a scheme path).
pub(crate) fn native(text: &str) -> Option<PathBuf> {
    parse(text).ok()?.to_native().ok()
}

/// [`native`] in the PLAIN form (no `\\?\` on Windows), for code that compares the path with
/// spellings the OS hands out plain (the home folder, a pane's tab, a registered mount) or hands
/// it to a crate that can't take a verbatim path; the verbatim form only where no plain one names
/// the same file. Byte for byte [`native`] on macOS and Linux.
pub(crate) fn native_plain(text: &str) -> Option<PathBuf> {
    let path = parse(text).ok()?;
    path.to_native_plain().or_else(|_| path.to_native()).ok()
}

/// App text `text` with every link resolved (`realpath`), as app text ([`of_native`]). `None`
/// when the place doesn't exist or the answer has no app spelling. ❗ A `realpath` blocks on a
/// hung mount: a caller on a shared thread runs this under a deadline.
pub(crate) fn realpath(text: &str) -> Option<String> {
    let native = native(text).unwrap_or_else(|| PathBuf::from(text));
    of_native(&std::fs::canonicalize(native).ok()?)
}

#[cfg(test)]
#[path = "app_text_test.rs"]
mod tests;
