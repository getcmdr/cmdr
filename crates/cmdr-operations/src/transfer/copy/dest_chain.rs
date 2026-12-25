//! The chain of destination levels a copied file lands under, and the one
//! question the copy asks of it: is every level a directory in its own right? And back from a
//! level to the source folder that lands there.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::error_classification::IoResultExt;
use crate::types::WriteOperationError;
use cmdr_fs::dir_read::hidden_loops::leads_back_to;
use cmdr_fs::file_identity::NodeStat;
use cmdr_fs::log_private::LogPrivate;

/// The topmost entry on the way from `root` down to `dir` (inclusive) that
/// exists and ISN'T a directory in its own right: a file, or a link whatever it
/// points at. `None` when every level that exists is a real directory.
///
/// This is `validation::is_real_directory` for a whole chain. The copy walks
/// FILES and creates their parents as it goes, so "is the parent a directory?"
/// is its merge test, and `Path::is_dir()` follows links: a link standing where
/// an incoming folder lands read as that folder, and the copy wrote into the
/// link's target, a folder the user never picked. Topmost first, because
/// everything below a link lives in its target and proves nothing.
///
/// `root` itself and everything above it are never looked at: that is the
/// folder the person picked, links and all (`/tmp` is one).
///
/// `known_dirs` is the operation's set of directories already proven real or
/// created by it. Each level proven here joins it, so a tree costs one `lstat`
/// per directory; the root is the caller's to add (`copy_single_item` does,
/// once its first file lands there). An `lstat` that can't answer fails the item; ❌ never read it
/// as "nothing there".
pub(in crate::transfer) fn leaf_in_the_way(
    root: &Path,
    dir: &Path,
    known_dirs: &mut HashSet<PathBuf>,
) -> Result<Option<PathBuf>, WriteOperationError> {
    let Ok(below) = dir.strip_prefix(root) else {
        // Can't happen: every destination is `root` joined with a relative path.
        log::warn!(
            "leaf_in_the_way: {} isn't under {}, nothing checked",
            LogPrivate::dir_path(dir),
            LogPrivate::dir_path(root)
        );
        return Ok(None);
    };
    let mut level = root.to_path_buf();
    for component in below.components() {
        level.push(component);
        if known_dirs.contains(&level) {
            continue;
        }
        match NodeStat::lstat(&level) {
            // A mounted share calls a link a folder; one back up its own path is proven (#2224).
            Ok(stat) if stat.metadata().is_dir() && leads_back_to(&level).is_none() => {
                known_dirs.insert(level.clone());
            }
            Ok(_) => return Ok(Some(level)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_path(&level),
        }
    }
    Ok(None)
}

/// The source folder that lands at `blocking`, the file standing where a
/// folder→file clash needs a directory.
///
/// `blocking` is an ancestor of `dest_path`, and everything below it mirrors the
/// source tree (a `dir_remap` redirect only ever swaps a prefix ABOVE it, since
/// the redirected root is a directory the walk stops at). So the folder is
/// `source` with as many trailing components dropped as `dest_path` has below
/// `blocking`. Counting components rather than comparing names keeps it right
/// for a copy that lands under a different top-level name.
pub(super) fn incoming_folder_for(source: &Path, dest_path: &Path, blocking: &Path) -> PathBuf {
    dest_path
        .strip_prefix(blocking)
        .ok()
        .and_then(|below| source.ancestors().nth(below.components().count()))
        .map_or_else(
            // Can't happen (the walk that found `blocking` started under it).
            // The blocking path still names the clash, and the prompt keeps
            // calling the incoming side a folder: that comes from the caller.
            || blocking.to_path_buf(),
            Path::to_path_buf,
        )
}
