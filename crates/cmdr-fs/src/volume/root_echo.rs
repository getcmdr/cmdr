//! Spotting a typed path that repeats its volume's own root folder.
//!
//! [`super::root_anchored`] reads the transfer dialog's box as volume-relative,
//! always. On a place rooted at a server folder (`sftp://test_user_1@nas:22/srv/data`),
//! a user who types the full server path they know (`/srv/data/photos`) gets it
//! anchored under the root: `/srv/data/srv/data/photos`. Guessing the other
//! reading would be wrong whenever that doubled folder really exists, so the
//! anchoring stays and the dialog warns instead, naming both readings.

use crate::app_path::{AppPath, AppPathBuf, PathArithmetic, PathFlavor};

/// A typed path that starts with its volume's root folder, in both readings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootEcho {
    /// The server-side folder the volume is rooted at (`/srv/data`).
    pub root_folder: AppPathBuf,
    /// Where the path goes as typed, spelled server-side
    /// (`/srv/data/srv/data/photos`).
    pub resolved: AppPathBuf,
    /// The path with the repeated root folder taken off, in the box's own
    /// volume-relative dialect (`/photos`).
    pub stripped: AppPathBuf,
}

/// The two readings of the box's `typed` text (volume-relative or absolute, unnormalized, as
/// the person typed it) when it starts with `root`'s own folder, or `None` when it can't be
/// read two ways.
///
/// Only a scheme-shaped root (`sftp://`, `webdav://`, `adb://`, `mtp://`) has a folder separate
/// from its app spelling; a mounted root (`/Volumes/testshare`) is matched by
/// [`super::root_anchored`] itself and passes through untouched. A root at the server's `/`
/// reads both ways to the same place, so it never echoes. Folders match by whole COMPONENTS,
/// so `/srv/data-1` isn't a repeat of `/srv/data`. The server side is POSIX on every host, so
/// both readings are spelled by the app path's own arithmetic, ❌ never a `std::path` join (a
/// `\` on Windows). Text holding a `..` name has no reading, so it never echoes.
pub fn root_echo(root: &AppPath, typed: &str) -> Option<RootEcho> {
    let root_text = root.spelling();
    let root_folder = scheme_root_folder(root_text)?;
    if typed.is_empty() || typed == "." || typed == "/" || spells_under(typed, root_text) {
        return None;
    }
    let server = AppPathBuf::parse(
        &format!("/{}", typed.strip_prefix('/').unwrap_or(typed)),
        PathFlavor::Posix,
    )
    .ok()?;
    let rest = server.strip_prefix(&root_folder)?;
    let under_slash = server.strip_prefix(server.root())?;
    Some(RootEcho {
        resolved: root_folder.join_relative(&under_slash).ok()?,
        stripped: server.root().join_relative(&rest).ok()?,
        root_folder,
    })
}

/// Whether `typed` is the root's own spelling or a path under it, by whole names: a pane's own
/// path passes through anchoring untouched, so it's unambiguous.
fn spells_under(typed: &str, root: &str) -> bool {
    typed
        .strip_prefix(root.trim_end_matches('/'))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The folder part of a `<scheme>://<authority>/<folder>` root, or `None` for a
/// mounted root and for one at the server's `/`.
fn scheme_root_folder(root: &str) -> Option<AppPathBuf> {
    let (_scheme, rest) = root.split_once("://")?;
    let folder = AppPathBuf::parse(&rest[rest.find('/')?..], PathFlavor::Posix).ok()?;
    (!folder.is_root()).then_some(folder)
}
