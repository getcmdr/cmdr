//! Bytes from outside the store: a file or folder a visitor dropped into the
//! browser demo from their own computer (`crates/cmdr-demo/src/imports.rs`).
//! An imported file holds its real bytes ([`InMemoryContent::Bytes`]) beside the
//! seeded files' synthetic ones, so a read, a copy, a search, and a folder size
//! treat it like any other file.
//!
//! Both doors keep the no-clobber promise `create_file` makes: a taken name is
//! refused, never replaced. Putting it beside a name that's there is the
//! caller's choice (the demo stages each drop in a fresh folder and lets the
//! app's transfer dialog settle collisions).

use std::path::Path;

use crate::app_path::{AppPath, AppPathBuf};

use super::{InMemoryContent, InMemoryEntry, InMemoryVolume};
use crate::entry::FileEntry;
use crate::ignore_poison::RwLockIgnorePoison;
use crate::volume::VolumeError;

impl InMemoryVolume {
    /// Puts a folder at `path`, dated `modified_at` (seconds; now when `None`).
    ///
    /// Refuses a taken name (`AlreadyExists`) and a parent the store doesn't
    /// hold as a folder (`NotFound`).
    pub async fn import_folder(&self, path: &Path, modified_at: Option<u64>) -> Result<(), VolumeError> {
        self.import_folder_at(&super::app_of(path), modified_at).await
    }

    /// [`Self::import_folder`] at an app path.
    pub async fn import_folder_at(&self, path: &AppPath, modified_at: Option<u64>) -> Result<(), VolumeError> {
        let normalized = self.normalize(path).into_owned();
        {
            let mut entries = self.entries.write_ignore_poison();
            Self::check_import_target(&entries, &normalized)?;
            let metadata = FileEntry {
                modified_at: Some(modified_at.unwrap_or_else(|| self.now_secs())),
                created_at: Some(self.now_secs()),
                permissions: 0o755,
                ..super::listed_row(&normalized, true, false)?
            };
            self.touch_parent_of(&mut entries, &normalized);
            entries.insert(normalized.clone(), InMemoryEntry::new(metadata, None));
        }
        self.patch_created_at(&normalized).await;
        Ok(())
    }

    /// Puts a file holding `bytes` at `path`, dated `modified_at` (seconds; now
    /// when `None`), stored as real bytes.
    ///
    /// Refuses a taken name (`AlreadyExists`), a parent the store doesn't hold
    /// as a folder (`NotFound`), and bytes the disk has no room for
    /// (`StorageFull`, under [`with_capacity`](Self::with_capacity)), all
    /// before it stores anything.
    pub async fn import_file(&self, path: &Path, bytes: Vec<u8>, modified_at: Option<u64>) -> Result<(), VolumeError> {
        self.import_file_at(&super::app_of(path), bytes, modified_at).await
    }

    /// [`Self::import_file`] at an app path.
    pub async fn import_file_at(
        &self,
        path: &AppPath,
        bytes: Vec<u8>,
        modified_at: Option<u64>,
    ) -> Result<(), VolumeError> {
        let normalized = self.normalize(path).into_owned();
        let content = InMemoryContent::bytes(bytes);
        self.check_room_for(content.len())?;
        {
            let mut entries = self.entries.write_ignore_poison();
            Self::check_import_target(&entries, &normalized)?;
            let metadata = FileEntry {
                size: Some(content.len()),
                modified_at: Some(modified_at.unwrap_or_else(|| self.now_secs())),
                created_at: Some(self.now_secs()),
                permissions: 0o644,
                ..super::listed_row(&normalized, false, false)?
            };
            self.touch_parent_of(&mut entries, &normalized);
            entries.insert(normalized.clone(), InMemoryEntry::new(metadata, Some(content)));
        }
        self.patch_created_at(&normalized).await;
        Ok(())
    }

    /// Test seam: an outside writer replaces the file at `path` with `bytes`,
    /// dated `modified_at` (seconds), whatever faults the double was told to
    /// have (a delete-refusing share still sees other clients change files).
    /// Panics if `path` isn't a file the store holds.
    #[cfg(any(test, feature = "testing"))]
    pub fn replace_file_from_outside(&self, path: &AppPath, bytes: Vec<u8>, modified_at: u64) {
        let normalized = self.normalize(path).into_owned();
        let content = InMemoryContent::bytes(bytes);
        let mut entries = self.entries.write_ignore_poison();
        let held = entries
            .get_mut(&normalized)
            .filter(|held| !held.metadata.is_directory)
            .expect("replace_file_from_outside: a file the store holds");
        held.metadata.size = Some(content.len());
        held.metadata.modified_at = Some(modified_at);
        held.content = Some(content);
    }

    /// The refusals both doors share: a taken name, and a parent that isn't a
    /// folder here. The volume root counts as held.
    fn check_import_target(
        entries: &std::collections::HashMap<AppPathBuf, InMemoryEntry>,
        normalized: &AppPath,
    ) -> Result<(), VolumeError> {
        if entries.contains_key(normalized) {
            return Err(VolumeError::AlreadyExists(super::shown(normalized)));
        }
        let parent = Self::parent_of(normalized);
        let parent_held = *parent == *super::slash() || entries.get(parent).is_some_and(|e| e.metadata.is_directory);
        if !parent_held {
            return Err(VolumeError::NotFound(super::shown(parent)));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "imports_test.rs"]
mod tests;
