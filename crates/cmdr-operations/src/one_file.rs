//! Whether two paths lead to one file: asked before one of two that look alike goes, by an undo
//! (`RollbackRunner::one_file`) and by a move that finishes what a stopped one left in both places
//! (`both_places.rs`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::file_identity::{FileId, Follow, Sameness};
use cmdr_fs::metadata::MetadataComparison;
use cmdr_fs::rt::Runtime as Handle;
use cmdr_fs::volume::Volume;

use crate::local_disk::{compare_metadata, is_on_own_disk};

type Place<'a> = (&'a dyn Volume, &'a AppPath);

/// ❗ `Different` takes two node ids, on this computer's own disks or within one connection to a server.
/// Everything else can be one file under two names, so it stays `Unknown`: a mounted share or a FUSE
/// drive shows one under two ids, two connections can lead to one server, a server can share this very
/// computer's disk, and it can hold one folder at two places (a NAS's `/home` beside `/homes/<name>`),
/// so that two places prove nothing either.
pub(crate) async fn one_file(runtime: Handle, a: Place<'_>, b: Place<'_>, follow: Follow) -> Sameness {
    let native = |(volume, path): Place<'_>| crate::wire_paths::os_key_under(&volume.local_path()?, path);
    match (a.0.local_path().is_some(), b.0.local_path().is_some()) {
        (true, true) => {
            let (Some(a), Some(b)) = (native(a), native(b)) else {
                return Sameness::Unknown;
            };
            let asked = runtime.spawn_blocking(move || on_this_computer(&a, &b, follow));
            asked.await.unwrap_or(Sameness::Unknown)
        }
        (false, false) => on_a_server(a, b, follow).await,
        _ => Sameness::Unknown,
    }
}

pub(crate) fn on_this_computer(a: &Path, b: &Path, follow: Follow) -> Sameness {
    let (Some(a_id), Some(b_id)) = (FileId::at(a, follow), FileId::at(b, follow)) else {
        return Sameness::Unknown;
    };
    if a_id == b_id && !are_two_names(a, b) {
        return Sameness::Same;
    }
    if [a, b].iter().all(|path| is_on_own_disk(&where_it_is(path, follow))) {
        Sameness::Different
    } else {
        Sameness::Unknown
    }
}

/// Whether the one node at `a` and `b` has a name of its own at each (hard links), so that taking one
/// leaves the other: two folders, and no link at either path itself.
fn are_two_names(a: &Path, b: &Path) -> bool {
    let folder_of = |path: &Path| {
        let is_link = cmdr_fs::disk::symlink_metadata(path).ok()?.file_type().is_symlink();
        FileId::at(path.parent()?, Follow::Links).filter(|_| !is_link)
    };
    matches!((folder_of(a), folder_of(b)), (Some(a), Some(b)) if a != b)
}

/// The path whose disk holds the entry asked about: a link that isn't followed is on its folder's.
fn where_it_is(path: &Path, follow: Follow) -> PathBuf {
    match (follow, path.parent()) {
        (Follow::NotLinks, Some(folder)) => folder.to_path_buf(),
        _ => path.to_path_buf(),
    }
}

/// Only within one connection: another may be to the same server, under other paths.
async fn on_a_server(a: Place<'_>, b: Place<'_>, follow: Follow) -> Sameness {
    if !std::ptr::addr_eq(a.0, b.0) {
        return Sameness::Unknown;
    }
    if let (Some(real_a), Some(real_b)) = (real_place(a, follow).await, real_place(b, follow).await)
        && real_a == real_b
    {
        return Sameness::Same;
    }
    // ❌ Not where a stat describes the link itself (SMB), whose node is never the file's.
    if follow == Follow::NotLinks || !a.0.backend_kind().listings_mark_links() {
        return Sameness::Unknown;
    }
    match (a.0.reached_node(a.1).await, b.0.reached_node(b.1).await) {
        (Some(a), Some(b)) if a == b => Sameness::Same,
        (Some(_), Some(_)) => Sameness::Different,
        _ => Sameness::Unknown,
    }
}

/// Where the server says the entry really is.
async fn real_place((volume, path): Place<'_>, follow: Follow) -> Option<AppPathBuf> {
    if follow == Follow::Links {
        return volume.resolved_path(path).await.known();
    }
    let folder = volume.resolved_path(path.parent()?).await.known()?;
    folder.join(path.file_name()?).ok()
}

/// Whether two files of the same bytes on this computer's disks differ in their tags, or in another
/// attribute somebody gave them. Where nothing can say (Windows, a server), they don't.
pub(crate) async fn wear_other_metadata(
    runtime: &Handle,
    a: (&Arc<dyn Volume>, &AppPath),
    b: (&Arc<dyn Volume>, &AppPath),
) -> bool {
    let native =
        |(volume, path): (&Arc<dyn Volume>, &AppPath)| crate::wire_paths::os_key_under(&volume.local_path()?, path);
    let (Some(a), Some(b)) = (native(a), native(b)) else {
        return false;
    };
    let compared = runtime
        .spawn_blocking(move || compare_metadata(&a, &b, &|| false))
        .await;
    !matches!(compared, Ok(MetadataComparison::Same | MetadataComparison::Unknown))
}
