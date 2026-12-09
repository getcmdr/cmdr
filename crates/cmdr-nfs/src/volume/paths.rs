//! Turning the paths the app addresses this volume with into export-relative
//! remote paths, and the one place a symlink's target is joined onto them.
//!
//! The translation itself is `cmdr_fs::volume::remote_paths::RemoteRoot`, shared
//! with SFTP and WebDAV: the app root carries `nfs://<host>:<port>/<export
//! segment>`, the export's tree hangs under it as `/`, and a bare
//! server-absolute path is ❌ REFUSED rather than anchored.
//!
//! ❗ **A server path here is SPELLED, its names in the bytes alphabet's app spelling**
//! (`RemoteRoot::to_remote_spelled`): NFS names are bytes, and a name that isn't UTF-8 is a
//! byte escape in this text, as a literal escape-range code point is its four byte escapes. Each
//! name becomes the server's bytes only where it goes on the wire, through [`wire_name`]. So the
//! walk, the handle cache, the poller, and every error path keep one `String` per server path,
//! and a listed `caf\xE9.txt` is read, written, renamed, and deleted as itself.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, escape_bytes, unescape_bytes};
use cmdr_fs::volume::VolumeError;

use super::NfsVolume;

impl NfsVolume {
    /// The export-relative path for `path` (`/Photos/a.jpg`), SPELLED (the module header), or
    /// `NotFound` when `path` isn't on this volume.
    pub(super) fn to_remote_path(&self, path: &AppPath) -> Result<String, VolumeError> {
        self.root
            .to_remote_spelled(path)
            .ok_or_else(|| VolumeError::NotFound(path.wire().into_owned()))
    }

    /// The path the APP addresses `remote` by, prefix and all: what a listing
    /// hands a pane and what the pane hands back. `None` off the export.
    ///
    /// ❗ Text, ❌ not a parsed app path: a row's `FileEntry.path` is the wire,
    /// and the export root's own row keeps its trailing `/`
    /// (`nfs://h:2049/Public/`), which a canonical app path drops.
    pub(super) fn app_path_of(&self, remote: &str) -> Option<String> {
        self.root
            .to_app_path(remote)
            .map(|path| path.to_string_lossy().into_owned())
    }

    /// The app spelling of `path`, for the listing-cache patcher. A refusal is
    /// "no patch to make": a patch is a courtesy, and ❌ must never fail a
    /// mutation that already landed.
    pub(super) fn display_path_for(&self, path: &Path) -> Option<PathBuf> {
        self.root
            .to_remote_path(path)
            .and_then(|remote| self.root.to_app_path(&remote))
    }

    /// [`display_path_for`](Self::display_path_for) for an app path, by the app
    /// path's own arithmetic. A server name no app path holds (a NUL) is no patch
    /// either.
    pub(super) fn app_path_for(&self, path: &AppPath) -> Option<AppPathBuf> {
        self.root
            .to_remote_spelled(path)
            .and_then(|remote| self.root.spelled_to_app(&remote).ok())
    }
}

/// The spelled name of a name the server lists in raw `bytes`: the bytes door, a byte that
/// isn't UTF-8 as its escape, a literal escape-range code point as its four.
pub(super) fn spelled_name(bytes: &[u8]) -> Cow<'_, str> {
    escape_bytes(bytes)
}

/// The bytes the server holds for one SPELLED name, what every name-taking call sends: each
/// byte escape decoded. Borrowed when the name holds none (nearly every name).
///
/// Every server path here is in the bytes alphabet's spelling (`to_remote_path` refuses a unit
/// escape; a listing and a link target spell through [`spelled_name`]), so the decode can't
/// meet a foreign escape. Should one ever slip in, the name goes out EMPTY, which every server
/// refuses, ❌ never as the escape's own UTF-8 (a file literally named with it).
pub(super) fn wire_name(name: &str) -> Cow<'_, [u8]> {
    unescape_bytes(name).unwrap_or(Cow::Borrowed(b""))
}

/// `parent/name` in remote-path spelling.
pub(super) fn child_of(parent: &str, name: &str) -> String {
    if parent.ends_with('/') {
        format!("{parent}{name}")
    } else {
        format!("{parent}/{name}")
    }
}

/// The components of a normalized remote path (`/a/b` → `["a", "b"]`; `/` →
/// none).
pub(super) fn components(remote: &str) -> impl Iterator<Item = &str> {
    remote.split('/').filter(|part| !part.is_empty())
}

/// `/` plus `parts` joined.
pub(super) fn path_of(parts: &[&str]) -> String {
    if parts.is_empty() {
        return "/".to_string();
    }
    let mut out = String::new();
    for part in parts {
        out.push('/');
        out.push_str(part);
    }
    out
}

/// Where a symlink in `parent` pointing at `target` leads, followed by `rest`,
/// as one export-relative path. `None` when the link can't be followed here:
/// its target is absolute (it names the SERVER's tree, which the export may
/// not even contain), it climbs out of the export, or it isn't UTF-8.
///
/// ❗ Lexical, the way the server's own `..` would read inside the export, and
/// checked as it goes: `../../etc` from `/a` leaves at its second `..`, ❌
/// never silently absorbed at the root the way a path's own `..` is. The answer is SPELLED
/// (the module header): a literal escape-range code point in the target is its byte escapes.
pub(super) fn follow_link(parent: &[&str], target: &[u8], rest: &[&str]) -> Option<String> {
    std::str::from_utf8(target).ok()?;
    let target = spelled_name(target);
    let target = target.as_ref();
    if target.starts_with('/') || target.is_empty() {
        return None;
    }
    let mut out: Vec<&str> = parent.to_vec();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            name => out.push(name),
        }
    }
    out.extend_from_slice(rest);
    Some(path_of(&out))
}

#[cfg(test)]
#[path = "paths_test.rs"]
mod paths_test;
