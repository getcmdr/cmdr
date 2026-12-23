//! Text the frontend sent, read as the path it names: wire text is read as an app path
//! through `AppPathBuf::from_wire`, so a trailing `/` (and a repeated `/`, a `.` name) is
//! dropped and a `..` name is refused (`apps/desktop/src-tauri/src/commands/DETAILS.md` § "Sent paths").
//! It only reads text and asks no volume; a destination box's text, whose `..` a volume
//! answers, is read in `commands::wire_path`, which re-exports the readings here.
//!
//! - **Why the trailing `/`**: POSIX resolves `x/link/` THROUGH a symlink, so a stat or a
//!   delete of it named the link's target. Without it, the path names what its last name
//!   says.
//! - **Why the `..` refusal**: the OS reads `x/link/../y` as the link TARGET's sibling, and
//!   a lexical fold names a different file. Only a volume answers it, and text a person or an
//!   agent typed goes through the typed-path resolver first, so a `..` reaching a command
//!   from a pane, a row, or a store is a sender bug: refused typed and logged as one
//!   ([`refused`]).
//! - **A write start's paths** ([`start_path`]) are read here as app paths, the type the
//!   engine's starts take; text that's no app path (relative, empty) is refused with the
//!   `..`. The rename pre-flight takes one too. The single trash and the trash-folder
//!   lookup are OS-only, so their path crosses down once here ([`local`]).
//!
//! An escape in wire text is LIVE: the lossless spelling of a native byte or unit that isn't
//! Unicode text, decoded back at `to_native`.

use std::path::PathBuf;

use cmdr_fs::app_path::{AppPathBuf, NotAnAppPath};
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeError;
use cmdr_operations::{MutationError, WriteOperationError};

/// A wire path the command edge refused: a `..` name, or (for a volume call) text that's no
/// app path. The caller turns it into its own family's typed error; [`refused`] has already
/// logged it as a bug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WirePathRefused {
    /// The text as the frontend sent it, for the error's technical details.
    pub(crate) path: String,
    /// Why it names no place a command acts on.
    pub(crate) why: NotAnAppPath,
}

impl WirePathRefused {
    /// The technical-details line: the path, then why.
    fn detail(&self) -> ErrorDetail {
        ErrorDetail::path_then(self.path.clone(), format!(": {}, which no command acts on", self.why))
    }
}

/// A write start's refusal: the generic I/O failure ("Couldn't delete the file"), whose
/// technical details name the path. A bug-class event has no copy of its own to owe.
impl From<WirePathRefused> for WriteOperationError {
    fn from(refused: WirePathRefused) -> Self {
        WriteOperationError::IoError {
            message: refused.detail(),
            path: refused.path,
        }
    }
}

/// An instant mutation's refusal: the one "something went wrong" fallback, details as above.
impl From<WirePathRefused> for MutationError {
    fn from(refused: WirePathRefused) -> Self {
        MutationError::Unexpected {
            detail: refused.detail(),
        }
    }
}

/// A volume call's refusal: "The volume couldn't finish that", details as above.
impl From<WirePathRefused> for VolumeError {
    fn from(refused: WirePathRefused) -> Self {
        VolumeError::IoError {
            message: refused.detail(),
            raw_os_error: None,
        }
    }
}

/// `text` as an app path: `Some` normalized, `None` for text that's no app path. A `..`
/// name anywhere is refused.
pub(crate) fn app_path(text: &str) -> Result<Option<AppPathBuf>, WirePathRefused> {
    match parsed(text) {
        Ok(path) => Ok(Some(path)),
        Err(_) if has_dot_dot_name(text) => Err(refused(text, NotAnAppPath::DotName)),
        Err(_) => Ok(None),
    }
}

/// Why wire text has no path this OS's files and frameworks open ([`native`]). Every caller
/// answers all three alike (nothing to open), so they carry nothing but their name for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoNativePath {
    /// A `..` name, logged as the sender bug it is.
    Refused,
    /// Text that's no app path: relative, or empty.
    NotAnAppPath,
    /// An app path this OS's files don't hold: a scheme path, or the other OS's shape.
    NotLocal,
}

/// Wire text an OS integration acts on (Finder, the shell, a framework, a `std::fs` read),
/// read at the edge as [`app_path`] reads it and crossed down once through `to_native`. A
/// trailing `/` goes, so `x/link/` names the link.
///
/// # Errors
///
/// [`NoNativePath`]: a `..` name, text that's no app path, or an app path with no native
/// form here.
pub(crate) fn native(text: &str) -> Result<PathBuf, NoNativePath> {
    let path = app_path(text)
        .map_err(|_| NoNativePath::Refused)?
        .ok_or(NoNativePath::NotAnAppPath)?;
    path.to_native().map_err(|_| NoNativePath::NotLocal)
}

/// Wire text an OS-only engine entry point acts on (the single trash, the trash-folder
/// lookup), read as [`app_path`] reads it and crossed down once through `to_native`: `None`
/// for text that names no file this OS holds (no app path, a scheme path, the other OS's
/// shape), which the caller answers as nothing there.
///
/// # Errors
///
/// [`WirePathRefused`] for a `..` name, logged as the sender bug it is.
pub(crate) fn local(text: &str) -> Result<Option<PathBuf>, WirePathRefused> {
    Ok(app_path(text)?.and_then(|path| path.to_native().ok()))
}

/// A pre-check's row (the home-folder guard, the scan preview) as an app path: read as
/// [`start_path`] reads it, `~` expanded on the local volume only (a phone's or a share's
/// path is volume-relative, `commands/CLAUDE.md`).
///
/// # Errors
///
/// As [`start_path`].
pub(crate) fn pre_check_path(row: &str, is_local: bool) -> Result<AppPathBuf, WirePathRefused> {
    if is_local {
        start_path(&cmdr_fs::tilde::expand_tilde(row))
    } else {
        start_path(row)
    }
}

/// [`pre_check_path`] over a pre-check's rows.
///
/// # Errors
///
/// As [`start_path`], refusing the set on the first refusal.
pub(crate) fn pre_check_paths(rows: &[String], is_local: bool) -> Result<Vec<AppPathBuf>, WirePathRefused> {
    rows.iter().map(|row| pre_check_path(row, is_local)).collect()
}

/// A write start's path (copy, move, delete, trash, rename, compress), as the engine's
/// starts take it: the app path [`on_volume`] reads. A trailing `/` goes, so `x/link/`
/// names the link; a `..` is refused, as is text that names no place (relative, empty),
/// which no row or pane sends.
pub(crate) fn start_path(text: &str) -> Result<AppPathBuf, WirePathRefused> {
    on_volume(text)
}

/// [`start_path`] over a start's sources, refusing the whole set on the first refusal.
pub(crate) fn start_paths<'a>(texts: impl IntoIterator<Item = &'a str>) -> Result<Vec<AppPathBuf>, WirePathRefused> {
    texts.into_iter().map(start_path).collect()
}

/// `text` as the app path a `Volume` method takes, normalized. A POSIX `/x` under the
/// Windows flavor reads as POSIX (a volume-relative path on a phone or a share). Refused
/// for a `..`, and for text that names no place (relative, empty).
pub(crate) fn on_volume(text: &str) -> Result<AppPathBuf, WirePathRefused> {
    read_on_volume(text).map_err(|why| refused(text, why))
}

/// [`on_volume`] without the bug report, for text an AGENT wrote (a stored proposal's
/// destination), where a `..` or a relative path is the agent's, not a sender bug.
pub(crate) fn read_on_volume(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    cmdr_fs::app_path::app_text::read_on_volume(text)
}

/// `text` parsed with this host's flavor ([`crate::app_text::parse`]).
pub(crate) fn parsed(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    crate::app_text::parse(text)
}

/// Whether one of `text`'s names is `..` (`/`-separated, and `\` too on Windows). `..x`
/// and `x..` are ordinary names.
pub(crate) fn has_dot_dot_name(text: &str) -> bool {
    cmdr_fs::app_path::app_text::has_dot_dot_name(text)
}

/// The refusal, logged as the bug it is: every sender of these paths builds them from rows
/// or a pane's own path, which never hold a `..`.
pub(crate) fn refused(text: &str, why: NotAnAppPath) -> WirePathRefused {
    crate::log_error!(
        target: "wire_path",
        "a command was sent a path that names no place it acts on ({why}): refused path={:?}",
        LogPrivate::path(text)
    );
    WirePathRefused {
        path: text.to_owned(),
        why,
    }
}
