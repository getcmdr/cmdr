//! Which version of a source a copied-out file holds, so a kept copy (`copy_cache.rs`) is
//! reused only while its source is unchanged.

use cmdr_fs::app_path::AppPath;

use super::materialize::StatedPull;
use crate::volume_registry::{app_path_routes_over_its_parent, get_volume_manager};

/// The file's size and modified time (Unix seconds), plus, for an entry inside an archive,
/// the archive file's own size and modified time.
///
/// Not `cmdr_fs::volume::SourceVersion`: that one is named by an OPEN read stream (what a
/// resumed copy proves against), and opening a stream is the cost a reuse skips. This one
/// comes from the stat the pull takes anyway.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SourceStamp {
    size: u64,
    modified_at: Option<u64>,
    container: Option<(u64, u64)>,
}

impl SourceStamp {
    /// A stamp from its parts, for tests.
    #[cfg(test)]
    pub(crate) fn of(size: u64, modified_at: Option<u64>, container: Option<(u64, u64)>) -> Self {
        Self {
            size,
            modified_at,
            container,
        }
    }
}

/// The stamp of `stated` (`requested` on `volume_id`), or `None` when it can't be told, so no
/// copy of it may be reused. A phone or server file needs a size and a modified time; an
/// archive entry needs its archive's (one more stat, of the archive file). A blob in a repo's
/// `.git` trees and a file in a restic snapshot answer `None`: neither route promises a stamp
/// that moves when the content does (a branch tip moves under the same path), so they're
/// pulled every time. Blocking.
pub(crate) fn stamp_of(stated: &StatedPull, requested: &AppPath, volume_id: &str) -> Option<SourceStamp> {
    let size = stated.entry.size?;
    match stated.source.routed {
        None => Some(SourceStamp {
            size,
            modified_at: Some(stated.entry.modified_at?),
            container: None,
        }),
        Some(kind) if kind.is_archive() => Some(SourceStamp {
            size,
            modified_at: stated.entry.modified_at,
            container: Some(archive_stamp(requested, volume_id)?),
        }),
        Some(_) => None,
    }
}

/// The size and modified time of the archive file `requested` sits in: the leftmost archive in
/// the path, which an edit anywhere inside it (a nested archive's included) rewrites.
fn archive_stamp(requested: &AppPath, volume_id: &str) -> Option<(u64, u64)> {
    let (archive, _inner) = cmdr_fs::archive_format::archive_boundary_candidate_at(requested)?;
    // The archive FILE: its own volume's, unless a route serves it too (an archive inside a
    // restic snapshot). `resolve` on a plain archive's path would answer its root folder.
    let (volume, at) = if app_path_routes_over_its_parent(&archive) {
        let resolved = tauri::async_runtime::block_on(get_volume_manager().resolve(volume_id, &archive));
        (resolved.volume?, resolved.path)
    } else {
        (get_volume_manager().get(volume_id)?, archive)
    };
    let meta = tauri::async_runtime::block_on(volume.get_metadata(&at)).ok()?;
    // A real folder named like an archive, with the archive deeper: its date doesn't move
    // when a file inside changes, so it can't vouch for one.
    if meta.is_directory {
        return None;
    }
    Some((meta.size?, meta.modified_at?))
}
