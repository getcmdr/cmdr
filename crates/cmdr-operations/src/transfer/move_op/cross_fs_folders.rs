//! The history rows of the folders a staged move made at the destination, under the names they
//! landed with. A child of `cross_fs.rs`.
//!
//! Most say "made here, remove it when it's empty": their files bring them home. An EMPTY one has
//! no file to do that, so its row names where it came from, and an undo moves it back.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use cmdr_fs::disk as fs;
use cmdr_operation_log::types::{EntryType, ItemOutcome};

use super::super::super::copy::apply_dir_remap;
use super::super::super::named_destination::Landings;
use crate::journal;
use crate::journal_landed::landed_node;
use crate::scan_cache::ScanResult;
use crate::scope::OpScope;

/// The folders a move staged, and where.
pub(super) struct StagedFolders<'a> {
    pub(super) scan: &'a ScanResult,
    pub(super) staged_at: &'a Landings,
    pub(super) dir_remap: &'a HashMap<PathBuf, PathBuf>,
    /// Those the move made, by their staged paths.
    pub(super) made: &'a [PathBuf],
}

/// Journals `landed`, every folder the move made, by where each one is now. `as_itself` answers
/// where a staged folder is, if it wasn't merged into one that stood there already. ❗ Only once
/// they have their final dates, which the row's node is read after.
pub(super) fn journal_made_folders(
    scope: &OpScope,
    staged: &StagedFolders<'_>,
    as_itself: impl Fn(&Path) -> Option<PathBuf>,
    landed: &[PathBuf],
) {
    let made: HashSet<&Path> = staged.made.iter().map(PathBuf::as_path).collect();
    let mut come_home: HashSet<PathBuf> = HashSet::new();
    for source in empty_folders(staged.scan) {
        let Some(at) = staged.staged_at.of(source) else {
            continue;
        };
        let at = apply_dir_remap(&at, staged.dir_remap);
        let Some(now) = made.contains(at.as_path()).then(|| as_itself(&at)).flatten() else {
            continue;
        };
        let look = fs::symlink_metadata(&now).ok();
        journal::record_local_leaf(
            scope,
            EntryType::Dir,
            source,
            Some(&now),
            None,
            None,
            None,
            false,
            ItemOutcome::Done,
            landed_node(scope, &now, look.as_ref()),
        );
        come_home.insert(now);
    }
    let others: Vec<PathBuf> = landed.iter().filter(|dir| !come_home.contains(*dir)).cloned().collect();
    journal::record_created_dirs(scope, &others);
}

/// The scanned folders with no file and no folder in them.
fn empty_folders(scan: &ScanResult) -> impl Iterator<Item = &Path> {
    let holding: HashSet<&Path> = (scan.files.iter())
        .map(|file| file.path.as_path())
        .chain(scan.dirs.iter().map(PathBuf::as_path))
        .filter_map(Path::parent)
        .collect();
    scan.dirs
        .iter()
        .map(PathBuf::as_path)
        .filter(move |dir| !holding.contains(dir))
}
