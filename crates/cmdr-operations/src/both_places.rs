//! What a stopped move left in both places, which "Move the rest" (or a Retry) finishes: the original
//! goes once the two files were compared, whole, and are the same (#261, David's decision).
//!
//! ❗ **Only a file the stopped move brought itself** (`brought_before.rs`), at the place it landed. Its
//! original goes when all of this holds, and any doubt keeps both, still "already there":
//!
//! 1. Both are plain files with a size and a date, and a cloud provider has the bytes of neither.
//! 2. They're two files: not one node (a hard link too), and not one folder by two routes.
//! 3. Every byte matches, read in this run, and the tags and other attributes do too, where the copy's side
//!    keeps any. What it can't keep is told, as for any other file.
//! 4. The copy is on its drive, not only in this computer's memory.
//! 5. The original is where the person picked it, ❌ not behind a link to a folder, whose files a move leaves.
//! 6. Neither changed since right before the comparison, asked again right before the delete.
//!
//! A link has no bytes to compare: it goes when both lead to the same place, by their own words, and 2, 4, 5, and 6
//! hold. ❗ Never anything behind it. A volume move takes its links on its walk already
//! (`transfer/volume/merge_leaves.rs::take_landed_link`).
//!
//! Each engine does it by its own ways to read and delete: `transfer/volume/both_places.rs` and
//! `transfer/move_op/both_places.rs`. This is what they share, with `comparing_progress.rs`.
//! `DETAILS.md` § "Files in both places".

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::durable;
use cmdr_fs::file_identity::device_at;
use cmdr_fs::ignore_poison::IgnorePoison;

use crate::brought_before::is_a_missing_right;
use crate::types::WriteOperationError;

/// One file in both places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InBoth<P> {
    pub(crate) original: P,
    /// Where the stopped move put its copy, under another name than the original's too.
    pub(crate) copy: P,
    pub(crate) size: u64,
    /// For two links, which only the local move has here: where both lead, in their own words.
    pub(crate) link_to: Option<PathBuf>,
}

/// How finishing one of them ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Finished {
    /// The original is gone, so the file is moved.
    Moved,
    /// Both stay.
    BothStay,
    /// The operation stopped first, and both stay.
    Stopped,
}

/// The pairs a volume move's clash resolver met, for the end of the move, and on both engines what refused to let
/// an original of one go.
// DEFAULT-OK: nothing met yet, and only a move that removes its originals asks for them.
#[derive(Debug, Default)]
pub(crate) struct BothPlaces {
    finishes: AtomicBool,
    met: Mutex<Vec<InBoth<AppPathBuf>>>,
    /// Why the first original stays that only a missing right keeps ([`Self::may_not_go`]).
    refused: Mutex<Option<WriteOperationError>>,
}

impl BothPlaces {
    /// This operation removes its originals once they're copied, so it finishes these too.
    pub(crate) fn finish_from_here(&self) {
        self.finishes.store(true, Ordering::Relaxed);
    }

    /// Notes one for later. A copy, whose originals stay anyway, drops it.
    pub(crate) fn note(&self, original: &AppPath, copy: &AppPath, size: u64) {
        if self.finishes.load(Ordering::Relaxed) {
            self.met.lock_ignore_poison().push(InBoth {
                original: original.to_owned(),
                copy: copy.to_owned(),
                size,
                link_to: None,
            });
        }
    }

    /// An original that's the same as its copy stays, since its side refused to let it go with `error`. A missing
    /// right is what the move stops with once it's done with everything else, as the run before it did (#261), so
    /// that the person reads why and has "Move the rest" once more. ❗ Said only for one that was compared and
    /// would have gone: any other that stays is no reason to stop.
    pub(crate) fn may_not_go(&self, error: WriteOperationError) {
        if is_a_missing_right(&error) {
            self.refused.lock_ignore_poison().get_or_insert(error);
        }
    }

    /// What a move that got through everything stops with all the same.
    pub(crate) fn first_refusal(&self) -> Option<WriteOperationError> {
        self.refused.lock_ignore_poison().clone()
    }

    /// Whether any is `source` or in it.
    pub(crate) fn any_in(&self, source: &AppPath) -> bool {
        let met = self.met.lock_ignore_poison();
        met.iter().any(|pair| pair.original.starts_with(source))
    }

    /// Takes all that are left.
    pub(crate) fn take_all(&self) -> Vec<InBoth<AppPathBuf>> {
        std::mem::take(&mut *self.met.lock_ignore_poison())
    }

    /// Takes the ones that are `source` or in it.
    pub(crate) fn take_in(&self, source: &AppPath) -> Vec<InBoth<AppPathBuf>> {
        let mut met = self.met.lock_ignore_poison();
        let (these, others) = std::mem::take(&mut *met)
            .into_iter()
            .partition(|pair| pair.original.starts_with(source));
        *met = others;
        these
    }
}

/// The folders on `path`'s own drive whose entries lead to it, the nearest first. ❗ All of them: a move
/// that stopped before its closing flush synced none of the folders it made, and a disk without a journal
/// (FAT, exFAT) loses the whole folder with its entry.
fn folders_to_sync(path: &Path) -> Vec<&Path> {
    // ❗ By path: Windows answers no device from a file's metadata.
    let drive_of = |path: &Path| device_at(path);
    let folders = path.ancestors().skip(1).filter(|folder| !folder.as_os_str().is_empty());
    let drive = path.parent().and_then(drive_of);
    folders
        .enumerate()
        .take_while(|(above, folder)| *above == 0 || (drive.is_some() && drive_of(folder) == drive))
        .map(|(_, folder)| folder)
        .collect()
}

/// The copy at native `path` is on its drive, with its name, however the run that brought it ended: until
/// then the bytes just compared may be in this computer's memory alone. Blocking.
///
/// # Errors
///
/// The drive's own. A drive that has no such sync to offer is no error, as for every copy.
pub(crate) fn sync_copy(path: &Path) -> std::io::Result<()> {
    sync_folders_to(path)?;
    let file = durable::open_to_sync(path)?;
    or_unsupported(durable::sync_to_drive(&file))?;
    or_unsupported(durable::device_barrier(&file))
}

/// [`sync_copy`] for a link, which is all in its folder's entry. ❌ Never opened: that's what it leads to.
pub(crate) fn sync_link(path: &Path) -> std::io::Result<()> {
    sync_folders_to(path)?;
    let folder = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    or_unsupported(durable::device_barrier(&durable::open_dir_to_sync(folder)?))
}

fn or_unsupported(synced: std::io::Result<()>) -> std::io::Result<()> {
    match synced {
        Err(e) if !durable::is_sync_unsupported(&e) => Err(e),
        _ => Ok(()),
    }
}

fn sync_folders_to(path: &Path) -> std::io::Result<()> {
    for (above, folder) in folders_to_sync(path).into_iter().enumerate() {
        let synced = durable::open_dir_to_sync(folder).and_then(|folder| durable::sync_dir_to_drive(&folder));
        match synced {
            // Cmdr made no folder in one it may not even open, so nothing new is named there.
            Err(e) if above > 0 && e.kind() == std::io::ErrorKind::PermissionDenied => break,
            synced => or_unsupported(synced)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The folder a stopped move made is named in the one above it.
    #[test]
    fn every_folder_up_to_the_drives_root_is_synced() {
        let dir = cmdr_fs::testing::TestDir::new("both-places-sync");
        let folder = dir.join("made").join("deeper");
        std::fs::create_dir_all(&folder).expect("mkdir");
        let file = folder.join("a.txt");
        std::fs::write(&file, b"a").expect("write");

        let folders = folders_to_sync(&file);

        assert_eq!(folders[..2], [&*folder, &*dir.join("made")]);
        assert!(
            folders.contains(&dir.join("made").parent().expect("a folder")),
            "❗ {folders:?}"
        );
        sync_copy(&file).expect("a disk of our own syncs");
    }
}
