//! What [`InMemoryVolume`] counts and records for a copy's scan: the subtree
//! below a path, read from the store, as `scan_for_copy` and the scan boundary's
//! recorder see it.

use super::{InMemoryEntry, InMemoryVolume, join_tail};
use crate::app_path::{AppPath, AppPathBuf, PathArithmetic};
use crate::ignore_poison::RwLockIgnorePoison;
use crate::volume::VolumeError;

impl InMemoryVolume {
    /// Hands `recorder` the entry at `path` and every one below it, each named
    /// under `path` as the caller spelled it. Counted the way `scan_for_copy`
    /// counts: a directory flag makes a folder, anything else a file.
    /// `scan_for_copy`'s count of `path`, leaving out what `os_junk` says to
    /// below it (never `path` itself: a selected file goes).
    pub(super) fn scan_subtree(
        &self,
        path: &AppPath,
        os_junk: crate::os_junk_files::OsJunkFiles,
        unreadable: Option<&crate::volume::UnreadableFolders>,
    ) -> Result<crate::volume::CopyScanResult, VolumeError> {
        let normalized = self.normalize(path);
        let entries = self.entries.read().map_err(|_| VolumeError::IoError {
            message: "Lock poisoned".into(),
            raw_os_error: None,
        })?;

        // Check if the path is a file
        if let Some(entry) = entries.get(&*normalized)
            && !entry.metadata.is_directory
        {
            return Ok(crate::volume::CopyScanResult {
                file_count: 1,
                dir_count: 0,
                total_bytes: entry.metadata.size.unwrap_or(0),
                // In-memory volume has no hardlinks: footprints are equal.
                dedup_bytes: entry.metadata.size.unwrap_or(0),
                top_level_is_directory: false,
                top_level_modified_at: entry.metadata.modified_at,
                top_level_created_at: entry.metadata.created_at,
            });
        }

        let closed = self.closed_under(&normalized);
        for folder in &closed {
            let as_called = folder
                .strip_prefix(&normalized)
                .and_then(|relative| join_tail(path, &relative))
                .unwrap_or_else(|| path.to_owned());
            let error = no_rights(&as_called);
            if !unreadable.is_some_and(|unreadable| unreadable.goes_on_without(&as_called, &error)) {
                return Err(error);
            }
        }

        // The scanned folder itself, then every descendant.
        let mut file_count = 0;
        let mut dir_count = 1;
        let mut total_bytes = 0u64;

        for (entry_path, entry) in entries.iter() {
            // The scanned folder is counted already.
            if **entry_path == *normalized || !entry_path.starts_with(&normalized) {
                continue;
            }
            if Self::left_out(entry_path, entry, os_junk) || is_in_one_of(&closed, entry_path) {
                continue;
            }
            if entry.metadata.is_directory {
                dir_count += 1;
            } else {
                file_count += 1;
                total_bytes += entry.metadata.size.unwrap_or(0);
            }
        }

        Ok(crate::volume::CopyScanResult {
            file_count,
            dir_count,
            total_bytes,
            // In-memory volume has no hardlinks: footprints are equal.
            dedup_bytes: total_bytes,
            // We only reach this branch if the path isn't a known file
            // entry. In-memory roots and unknown paths both report `true`
            // to match how callers use the flag (fall through to the
            // directory-recursion path). Empty roots or unknown paths
            // behave like empty directories, which is the existing
            // contract on this backend.
            top_level_is_directory: true,
            top_level_modified_at: entries.get(&*normalized).and_then(|entry| entry.metadata.modified_at),
            top_level_created_at: entries.get(&*normalized).and_then(|entry| entry.metadata.created_at),
        })
    }

    /// The folders at or under `root` that won't list ([`Self::set_unreadable_folder`]), in path order,
    /// without the ones inside another.
    fn closed_under(&self, root: &AppPath) -> Vec<AppPathBuf> {
        let folders = self.unreadable_folders.read_ignore_poison();
        let mut under: Vec<_> = folders
            .iter()
            .filter(|folder| folder.starts_with(root))
            .cloned()
            .collect();
        under.sort_unstable();
        let mut closed: Vec<AppPathBuf> = Vec::new();
        for folder in under {
            if !is_in_one_of(&closed, &folder) {
                closed.push(folder);
            }
        }
        closed
    }

    /// Whether a scan under `os_junk` leaves out the descendant at `path`.
    fn left_out(path: &AppPath, entry: &InMemoryEntry, os_junk: crate::os_junk_files::OsJunkFiles) -> bool {
        path.file_name()
            .is_some_and(|name| os_junk.leaves_out_str(name.spelling(), entry.metadata.is_directory))
    }

    pub(super) fn record_subtree(
        &self,
        path: &AppPath,
        recorder: &dyn crate::volume::ScanRecorder,
        os_junk: crate::os_junk_files::OsJunkFiles,
    ) {
        let normalized = self.normalize(path);
        let entries = self.entries.read_ignore_poison();
        match entries.get(&*normalized) {
            Some(entry) if !entry.metadata.is_directory => {
                recorder.file(path, entry.metadata.size.unwrap_or(0));
                return;
            }
            _ => recorder.dir(path),
        }
        // In path order, as a walking backend lists, ❌ never the map's: a
        // `HashMap` reseeds per map, so the tree (and the tallies the boundary
        // reports from it) would arrive in a different order every run.
        let closed = self.closed_under(&normalized);
        let mut descendants: Vec<_> = entries
            .iter()
            .filter(|(path, _)| !is_in_one_of(&closed, path))
            .collect();
        descendants.sort_unstable_by_key(|(path, _)| *path);
        for (entry_path, entry) in descendants {
            let Some(relative) = entry_path.strip_prefix(&normalized) else {
                continue;
            };
            if relative.is_empty() || Self::left_out(entry_path, entry, os_junk) {
                continue;
            }
            let Some(as_called) = join_tail(path, &relative) else {
                continue;
            };
            if entry.metadata.is_directory {
                recorder.dir(&as_called);
            } else {
                recorder.file(&as_called, entry.metadata.size.unwrap_or(0));
            }
        }
    }
}

/// Whether `path` is somewhere inside one of `folders`, ❌ not one of them itself.
fn is_in_one_of(folders: &[AppPathBuf], path: &AppPath) -> bool {
    folders
        .iter()
        .any(|folder| path.starts_with(folder) && *path != **folder)
}

/// What a folder that won't list answers.
pub(super) fn no_rights(folder: &AppPath) -> VolumeError {
    VolumeError::PermissionDenied {
        path: folder.wire().into_owned(),
        raw_os_error: None,
    }
}
