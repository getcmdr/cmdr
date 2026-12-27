//! Turning the paths the app addresses this volume with into remote paths.
//!
//! Every session-touching method starts here, so a wrong answer sends a real
//! request to a real, wrong place. The translation itself is
//! `cmdr_fs::volume::remote_paths`, shared with WebDAV: the app root carries the
//! `sftp://<user>@<host>:<port>` prefix, the server's tree hangs under it, and a
//! bare server-absolute path is ❌ REFUSED rather than anchored. That module's
//! header has the reasoning and the two ways of guessing that would each send a
//! request somewhere wrong.
//!
//! Server paths are POSIX bytes on every host: split on `/` alone, so a `\` or a
//! `:` the server lists is part of a name, ❌ never a `std::path` separator or drive.
//!
//! ❗ **A name's bytes may not be UTF-8**, so a server path travels as a [`ServerPath`]:
//! the text everything here compares, logs, and reports, in the app's own spelling (each
//! byte that isn't UTF-8 as its escape), beside the raw bytes the client sends. The client
//! takes the type itself, ❌ never its text: the escape's own UTF-8 names another file.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, path_of_server_bytes, shown_name, unescape_bytes};
use cmdr_fs::volume::{NotAChildName, VolumeError};

use super::SftpVolume;

/// One absolute path on the server, in both its spellings (the module header).
///
/// ❗ `AsRef<Path>` is the wire's: every `fs()` call takes the value itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServerPath {
    spelled: String,
    wire: PathBuf,
}

impl ServerPath {
    /// The server path `spelled` names, each byte escape decoded to its byte.
    ///
    /// # Errors
    ///
    /// `InvalidName` for a name this host can't send: on Windows, where the client's
    /// paths are text, one that isn't UTF-8. ❌ Never a look-alike in its place.
    pub(super) fn of(spelled: String) -> Result<Self, VolumeError> {
        let bytes = unescape_bytes(&spelled).ok().map(|bytes| bytes.into_owned());
        match bytes.and_then(path_of_server_bytes) {
            Some(wire) => Ok(Self { spelled, wire }),
            None => Err(NotAChildName(shown_name(&spelled).into_owned()).into()),
        }
    }

    /// The app's spelling: for a log line, an error's path, and the way back to an app path.
    /// ❌ Never for the client.
    pub(super) fn spelled(&self) -> &str {
        &self.spelled
    }
}

impl AsRef<Path> for ServerPath {
    fn as_ref(&self) -> &Path {
        &self.wire
    }
}

#[cfg(test)]
impl PartialEq<&str> for ServerPath {
    fn eq(&self, other: &&str) -> bool {
        self.spelled == *other
    }
}

impl SftpVolume {
    /// The absolute server-side path for `path`, or `NotFound` when `path` isn't
    /// on this volume.
    pub(super) fn to_remote_path(&self, path: &AppPath) -> Result<ServerPath, VolumeError> {
        self.spelled_remote_path(path).and_then(ServerPath::of)
    }

    /// [`Self::to_remote_path`]'s text alone, for the shared walks that compare paths.
    pub(super) fn spelled_remote_path(&self, path: &AppPath) -> Result<String, VolumeError> {
        self.root
            .to_remote_spelled(path)
            .ok_or_else(|| VolumeError::NotFound(path.wire().into_owned()))
    }

    /// The app path's TEXT for a spelled server path, as a row's `FileEntry.path` carries it, or
    /// `None` when the server path is off this volume's root (that entry is dropped).
    ///
    /// ❗ `RemoteRoot`'s own text (`<prefix><normalized server path>`), ❌ never the typed
    /// `to_app`'s canonical one: the root's row keeps its trailing `/`, and a server name
    /// the app path can't hold (a NUL) still gets its row, so one odd name never hides a file
    /// or fails a folder that opened before.
    pub(super) fn app_text_of(&self, remote: &str) -> Option<String> {
        self.root
            .to_app_path(remote)
            .map(|app| app.to_string_lossy().into_owned())
    }

    /// The path the APP addresses `path` by: the prefixed spelling the panes
    /// hold, so the listing-cache patcher and a pane agree on what a file is
    /// called.
    ///
    /// A refusal becomes "no patch to make": a listing-cache patch is a
    /// courtesy, and ❌ must never fail a mutation that already landed. That
    /// includes a server path no app path holds (`NotAppText`, a NUL): the pane
    /// re-lists it.
    pub(super) fn display_path_for(&self, path: &AppPath) -> Option<AppPathBuf> {
        self.root
            .to_remote_spelled(path)
            .and_then(|remote| self.root.spelled_to_app(&remote).ok())
    }
}

/// The last name of a normalized server path (`/srv/data/a.txt` → `a.txt`), or
/// `None` at the server's root. Split on `/` alone: a `\` is part of the name.
pub(super) fn remote_file_name(remote: &str) -> Option<&str> {
    remote.rsplit('/').next().filter(|name| !name.is_empty())
}

/// `parent/name` on the server, with the root's own slash not doubled.
pub(super) fn join_remote(parent: &str, name: &str) -> String {
    if parent.ends_with('/') {
        format!("{parent}{name}")
    } else {
        format!("{parent}/{name}")
    }
}

#[cfg(test)]
#[path = "paths_test.rs"]
mod paths_test;
