//! A local move's pre-flight: the start's one pass over its top-level sources
//! (`crate::preflight`), plus what only a move asks of each, in the same pass.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cmdr_fs::metadata::{FolderAcls, RemovalLock};

use crate::locked_sources::{classify_in, classify_of};
use crate::preflight::{Preflight, SourceEntry, each_source};
use crate::types::{TransferLeaves, WriteOperationError};
use crate::validation::is_already_in_place;

/// One top-level source of a local move, as its pre-flight read it.
#[derive(Debug)]
pub(crate) struct MoveSource {
    pub(crate) entry: SourceEntry,
    /// It already lives where it was asked to go (`validation::is_already_in_place`): a
    /// duplicate that reports itself done, ❌ never a conflict.
    pub(crate) lands_on_itself: bool,
    /// What `rename(2)` would meet on it (`locked_sources.rs`); `Free` for one that
    /// stays put anyway.
    pub(crate) lock: RemovalLock,
}

/// Reads each source once, its landing (one probe of `destination/<leaf>`, which on a
/// fresh destination is a single failed `stat`), and its lock off the same `lstat`.
/// Through `preflight` when the start runs it, so it can be cancelled and reports;
/// `None` for an engine entry point a test drives.
pub(crate) fn gather(
    sources: &[PathBuf],
    destination: &Path,
    leaves: &TransferLeaves,
    mut preflight: Option<&mut Preflight<'_>>,
) -> Result<Vec<MoveSource>, WriteOperationError> {
    let big_folders = folders_worth_a_bulk_read(sources);
    if !big_folders.is_empty()
        && let Some(preflight) = preflight.as_deref_mut()
    {
        // The bulk read lists whole folders before the first source counts.
        preflight.report(0);
    }
    let folder_acls = {
        let stop = || preflight.as_deref().is_some_and(Preflight::stop_requested);
        read_folder_acls(big_folders, &stop)
    };
    each_source(sources, preflight, |source| {
        let entry = SourceEntry::read(source);
        let lands_on_itself = leaves
            .leaf_of(source)
            // allowed-std-join: the local move engine's native paths
            .is_some_and(|leaf| is_already_in_place(source, &destination.join(leaf)));
        let acls = source.parent().and_then(|folder| folder_acls.get(folder));
        let lock = match entry.lstat() {
            Some(lstat) if !lands_on_itself => match acls {
                Some(acls) => classify_in(acls, source, lstat),
                None => classify_of(source, lstat),
            },
            _ => RemovalLock::Free,
        };
        MoveSource {
            entry,
            lands_on_itself,
            lock,
        }
    })
}

/// Sources one folder must hold before its ACLs are read in bulk: below it, one read
/// per source costs less than listing the folder.
const BULK_ACLS_FROM: usize = 256;
/// How many entries a bulk read may list per source it answers for: a few sources in
/// a huge folder ask one by one instead of listing all of it.
const BULK_ACLS_ENTRIES_PER_SOURCE: usize = 8;

/// The folders holding at least [`BULK_ACLS_FROM`] of `sources`, each with how many.
fn folders_worth_a_bulk_read(sources: &[PathBuf]) -> Vec<(&Path, usize)> {
    let mut per_folder: HashMap<&Path, usize> = HashMap::new();
    for folder in sources.iter().filter_map(|source| source.parent()) {
        *per_folder.entry(folder).or_default() += 1;
    }
    per_folder
        .into_iter()
        .filter(|&(_, count)| count >= BULK_ACLS_FROM)
        .collect()
}

/// Each of `folders` with its entries' ACL presence read in one pass (`FolderAcls`), so
/// its sources' Locked check reads no ACL per source (#1968). A folder that can't be read
/// that way, or a `stop`, leaves it out, and its sources ask one by one.
fn read_folder_acls<'a>(folders: Vec<(&'a Path, usize)>, stop: &dyn Fn() -> bool) -> HashMap<&'a Path, FolderAcls> {
    folders
        .into_iter()
        .filter_map(|(folder, count)| {
            FolderAcls::read(folder, count.saturating_mul(BULK_ACLS_ENTRIES_PER_SOURCE), stop)
                .map(|acls| (folder, acls))
        })
        .collect()
}

#[cfg(all(test, target_os = "macos"))] // The bulk ACL read is macOS-only; elsewhere `FolderAcls::read` is `None`.
#[path = "preflight_tests.rs"]
mod tests;
