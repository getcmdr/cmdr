//! "Will this local move rename in place?", asked before anything walks.
//!
//! A local move whose every source sits on the destination's filesystem takes
//! `move_op::same_fs`, which builds its tree from the sources and never reads a scan
//! preview. So a preview walk for one is pure waste, and the move used to wait on it:
//! 19 s for 200,000 files in one folder (#1949). Two callers ask:
//!
//! - The Move dialog, at mount and per destination ([`local_move_is_rename`]):
//!   on a yes it starts no preview and confirms with none.
//! - `local_move_start`, of a preview it was handed anyway ([`folders_share_destination_filesystem`]):
//!   on a yes it frees that preview, so the move never waits on it.
//!
//! The answer is a HINT, ❌ never the engine's choice: `move_gathered` still checks every
//! source (`validation::shares_filesystem`, off its pre-flight read) and picks the engine from that.
//! It's asked of the folders that HOLD the sources, one `stat` each (usually one folder),
//! so a source that is itself a mount point reads "rename" here and takes `cross_fs` there.
//! That engine then finds no preview and walks for itself, the fail-closed miss every
//! walker has. A wrong "no" costs only the wait it always cost.

use cmdr_fs::disk as fs;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use super::validation::is_same_filesystem;
use super::wire_paths::start_native;

/// Whether a local move from the folders in `source_folders` (the folders holding the
/// sources, not the sources themselves) into `destination` renames in place: every
/// folder on the filesystem of the destination's nearest existing folder. `false` when
/// any path can't be read or crossed (`wire_paths::start_native`), so a doubt scans.
///
/// ❗ Blocks on a `stat` per folder: an async caller runs it on the blocking pool.
pub fn local_move_is_rename(source_folders: &[AppPathBuf], destination: &AppPath) -> bool {
    let Ok(destination) = start_native(destination) else {
        return false;
    };
    let Ok(folders) = source_folders
        .iter()
        .map(|folder| start_native(folder))
        .collect::<Result<Vec<_>, _>>()
    else {
        return false;
    };
    folders_share_destination_filesystem(&folders, &destination)
}

/// Whether every one of `folders` sits on the filesystem of `destination`'s nearest
/// existing ancestor (a move may create the destination; what it creates lands on that
/// ancestor's filesystem). `false` for no folders, or for any that can't be read.
pub(crate) fn folders_share_destination_filesystem(folders: &[PathBuf], destination: &Path) -> bool {
    if folders.is_empty() {
        return false;
    }
    let Some(anchor) = destination.ancestors().find(|ancestor| fs::metadata(ancestor).is_ok()) else {
        return false;
    };
    folders
        .iter()
        .all(|folder| is_same_filesystem(folder, anchor).unwrap_or(false))
}

/// The distinct folders holding `sources`, in first-seen order: 200,000 siblings are one
/// folder. A source with no parent (a root) stands for itself.
pub(crate) fn holding_folders(sources: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    sources
        .iter()
        .map(|source| source.parent().unwrap_or(source))
        .filter(|folder| seen.insert(*folder))
        .map(Path::to_path_buf)
        .collect()
}

#[cfg(test)]
#[path = "rename_probe_tests.rs"]
mod tests;
