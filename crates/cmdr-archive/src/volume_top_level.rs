//! What an extract finds at the top of an archive, or of a folder in one: the
//! entries that can land on their own, and what stays in the archive.

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{Volume as _, VolumeError};

use super::ArchiveVolume;
use super::read_progress::reads_whole_file;
use crate::ArchiveIndex;

/// The entries directly inside one folder of an archive, as an extract takes them
/// ([`ArchiveVolume::top_level`]).
pub struct TopLevel {
    /// What can land: every entry that isn't a link, as the listing shows it.
    pub entries: Vec<FileEntry>,
    /// The links, which an extract leaves in the archive and counts.
    pub links: Vec<FileEntry>,
    /// Entries whose names no row can hold, which the listing leaves out too.
    pub unusable: usize,
    /// The index these came from, so a caller's next question reads the same parse.
    pub index: Arc<ArchiveIndex>,
}

impl ArchiveVolume {
    /// The entries directly inside `at`, the archive's own path for its top level,
    /// sorted into what an extract can land and what stays in the archive. The names
    /// an archive spells so no folder can take them (`../x`) are in none of them:
    /// [`ArchiveIndex::unlisted_files`] counts those for the whole archive.
    ///
    /// # Errors
    ///
    /// The listing's: `NeedsPassword` when not even the names read without it, and
    /// `NotFound` when `at` is no folder here.
    pub async fn top_level(&self, at: &AppPath) -> Result<TopLevel, VolumeError> {
        let inner = self.inner_path(at)?;
        let index = self.index().await?;
        let nodes = index.list(&inner).ok_or_else(|| self.unlistable(&index, &inner))?;
        let rows: Vec<FileEntry> = nodes.iter().filter_map(|node| self.listed_row(node)).collect();
        let unusable = nodes.len() - rows.len();
        let (links, entries) = rows.into_iter().partition(|row| row.is_symlink);
        Ok(TopLevel {
            entries,
            links,
            unusable,
            index,
        })
    }

    /// Asks for the password an extract of all of `index` (this archive's own) will need,
    /// before anything is written: the start of its first locked file is read with the
    /// password there is. The first in decode order, so a solid archive isn't decoded to
    /// reach it.
    ///
    /// # Errors
    ///
    /// `NeedsPassword`, ❌ nothing else: any other trouble is the extract's to report, on
    /// the entry it belongs to.
    pub async fn check_password(&self, index: &ArchiveIndex) -> Result<(), VolumeError> {
        let Some(inner) = first_locked_file(index) else {
            return Ok(());
        };
        let Ok(path) = self.entry_path(&inner).into_app() else {
            return Ok(());
        };
        let read = match self.open_read_stream(&path).await {
            Ok(mut stream) => stream.next_chunk().await.unwrap_or(Ok(Vec::new())).map(|_| ()),
            Err(error) => Err(error),
        };
        read.or_else(|error| match error {
            VolumeError::NeedsPassword { .. } => Err(error),
            _ => Ok(()),
        })
    }

    /// Whether finding out what this archive holds fetches all of it from a server or a
    /// device: a compressed tar there, whose contents list is spread over the whole stream,
    /// or an archive inside another one there, which unpacks to a local copy before it
    /// parses. Minutes for a big one, so nothing reads it before it's asked to.
    ///
    /// `on_a_mounted_share` answers for a path the OS reads: whether a server is behind it.
    /// It can block on that server.
    pub fn listing_fetches_it_whole(&self, on_a_mounted_share: impl FnOnce(&Path) -> bool) -> bool {
        if !(self.reads_through_local_copy() || reads_whole_file(self.format)) {
            return false;
        }
        let outermost = self.outermost();
        !outermost.parent_is_local() || outermost.native.as_deref().is_ok_and(on_a_mounted_share)
    }

    /// The archive on a drive that this one is in, however deep; itself when it's in none.
    fn outermost(&self) -> &ArchiveVolume {
        self.parent
            .as_any()
            .downcast_ref::<ArchiveVolume>()
            .map_or(self, ArchiveVolume::outermost)
    }
}

/// The locked file whose bytes come first, by its inner path.
fn first_locked_file(index: &ArchiveIndex) -> Option<String> {
    if !index.has_encrypted_entries() {
        return None;
    }
    let mut locked = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        for node in index.list(&folder).unwrap_or_default() {
            if node.is_dir {
                folders.push(node.path);
            } else if node.encrypted {
                locked.push(node.path);
            }
        }
    }
    let paths: Vec<&str> = locked.iter().map(String::as_str).collect();
    let positions = index.stream_positions(&paths);
    let first = (0..locked.len()).min_by_key(|&at| (positions[at].is_none(), positions[at]))?;
    Some(locked.swap_remove(first))
}

#[cfg(test)]
#[path = "volume_top_level_test.rs"]
mod tests;
