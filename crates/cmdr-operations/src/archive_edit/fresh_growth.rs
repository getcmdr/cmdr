//! A source file that holds more than the plan says, like a log an app keeps writing to.
//!
//! The archive takes the planned bytes and the compress goes on. Two things ride on noticing it:
//! another file under the same name can only LOOK grown, and the first bytes of that one are no
//! version of either, so it stops the compress; and the archive doesn't hold all of a file that
//! really grew, so "Move into the archive" has to keep its original
//! (`../packed_originals.rs`).

use std::collections::BTreeSet;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::file_identity::{FileId, Follow};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::rt::Runtime as Handle;
use cmdr_fs::volume::Volume;

use super::fresh_zip_error::FreshZipError;
use crate::wire_paths::os_key_under;

/// The plan's entries, by index, whose file held more than the run underway packed of it.
pub(super) type GrownEntries = Arc<Mutex<BTreeSet<usize>>>;

/// What one entry's reader does about a file that grew.
// DEFAULT-OK: an entry no plan made knows no node, and its note goes nowhere
#[derive(Clone, Default)]
pub(super) struct Growth {
    index: usize,
    /// Which file the plan saw, where its volume can say.
    planned: Option<ListedNode>,
    grown: GrownEntries,
}

impl Growth {
    pub(super) fn of(index: usize, planned: Option<ListedNode>, grown: &GrownEntries) -> Self {
        Self {
            index,
            planned,
            grown: Arc::clone(grown),
        }
    }

    /// Looks for a byte past the planned ones, which have all been read off `file`.
    ///
    /// # Errors
    ///
    /// [`FreshZipError::SourceReplaced`] when it isn't the file the plan saw.
    pub(super) fn check_local(&self, entry: &str, file: &mut std::fs::File) -> Result<(), FreshZipError> {
        // A read that fails here can't rule growth out, and noting it only keeps an original.
        if matches!(file.read(&mut [0u8; 1]), Ok(0)) {
            return Ok(());
        }
        let now = FileId::of_open(file)
            .and_then(FileId::node_u64)
            .map(ListedNode::InFolder);
        self.note(entry, now)
    }

    /// The file at `path` on `volume` had more to give than the planned bytes.
    ///
    /// # Errors
    ///
    /// [`FreshZipError::SourceReplaced`] when it isn't the file the plan saw.
    pub(super) async fn note_remote(
        &self,
        entry: &str,
        volume: &dyn Volume,
        path: &AppPath,
    ) -> Result<(), FreshZipError> {
        let now = match self.planned {
            Some(_) => node_at(volume, path).await,
            None => None,
        };
        self.note(entry, now)
    }

    fn note(&self, entry: &str, now: Option<ListedNode>) -> Result<(), FreshZipError> {
        if let (Some(planned), Some(now)) = (self.planned, now)
            && is_another(planned, now)
        {
            return Err(FreshZipError::SourceReplaced { entry: entry.into() });
        }
        self.grown.lock_ignore_poison().insert(self.index);
        Ok(())
    }
}

/// Notes on each of `rows`, files on the local disk rooted at `root`, which file it is
/// (`FileEntry::node_id`), which a local listing leaves out. One trip to the blocking pool for a
/// whole folder: an `lstat` a file, or on Windows a handle, beside the open and the read the
/// packing pays for each anyway.
///
/// ❗ Nothing else can tell a file that grew from a longer one an app saved in its place: an app
/// that saves safely carries the creation date over, and Windows does it for any of them.
pub(super) async fn name_local_files(runtime: &Handle, root: &AppPath, rows: &mut [FileEntry]) {
    let unnamed = |row: &FileEntry| !row.is_directory && !row.is_symlink && row.node_id.is_none();
    let files: Vec<(usize, PathBuf)> = (rows.iter().enumerate())
        .filter(|(_, row)| unnamed(row))
        .filter_map(|(at, row)| Some((at, os_key_under(root, &row.path)?)))
        .collect();
    if files.is_empty() {
        return;
    }
    let named = runtime.spawn_blocking(move || {
        let node_of = |file: PathBuf| FileId::at(&file, Follow::NotLinks)?.node_u64();
        files
            .into_iter()
            .map(|(at, file)| (at, node_of(file)))
            .collect::<Vec<_>>()
    });
    // A file that couldn't be asked stays unnamed, so a longer one in its place reads as growth.
    for (at, node) in named.await.unwrap_or_default() {
        rows[at].node_id = node.map(ListedNode::InFolder);
    }
}

/// Whether two answers about one path name two files. Two kinds of answer can't be compared, so
/// they prove nothing.
fn is_another(planned: ListedNode, now: ListedNode) -> bool {
    match (planned, now) {
        (ListedNode::InFolder(planned), ListedNode::InFolder(now)) => planned != now,
        (ListedNode::Whole(planned), ListedNode::Whole(now)) => planned != now,
        _ => false,
    }
}

/// Which file `path` is now: off its own row, or its folder's listing where only that says (SMB).
async fn node_at(volume: &dyn Volume, path: &AppPath) -> Option<ListedNode> {
    if let Some(node) = volume.get_metadata(path).await.ok()?.node_id {
        return Some(node);
    }
    let rows = volume.list_directory(path.parent()?, None).await.ok()?;
    rows.into_iter()
        .find(|row| *row.path.as_app_path() == *path)
        .and_then(|row| row.node_id)
}
