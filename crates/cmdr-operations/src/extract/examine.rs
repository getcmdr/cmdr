//! What an extract would do, before anyone starts one.

use std::sync::Arc;

use cmdr_archive::volume::TopLevel;
use cmdr_archive::{ArchiveIndex, ArchiveVolume};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{RoutedKind, Volume, VolumeError};

use super::plan::{own_folder, top_level_of};
use crate::Operations;
use crate::types::ArchiveExamination;

impl Operations {
    /// What extracting the archive file at `archive_path` would do, read from the archive. An
    /// archive whose contents list means fetching all of it from a server isn't read
    /// ([`ArchiveExamination::Unknown`]).
    ///
    /// ❗ Unbounded: a server can stop answering halfway, and a big compressed tar on a slow
    /// disk takes minutes. A caller puts a deadline around it, and leaves the read to finish
    /// behind one that passed: what it parsed is kept for the extract.
    pub async fn examine_archive(&self, volume_id: &str, archive_path: AppPathBuf) -> ArchiveExamination {
        let path = self.serving_root(volume_id).await.place(archive_path);
        let resolved = self.host().volumes().resolve_folder(volume_id, &path).await;
        let Some(archive) = resolved.volume.filter(|_| resolved.unconfirmed.is_none()) else {
            return ArchiveExamination::Unknown;
        };
        if !resolved.routed.is_some_and(RoutedKind::is_archive) {
            return ArchiveExamination::NotAnArchive;
        }
        if self.would_fetch_it_whole(&archive).await {
            return ArchiveExamination::Unknown;
        }
        match top_level_of(&archive).await {
            Ok(top) => found(&archive, &top),
            Err(error) => unread(&error),
        }
    }

    /// [`ArchiveVolume::listing_fetches_it_whole`], off the runtime's workers: a mount whose
    /// server is gone can hold the question up.
    async fn would_fetch_it_whole(&self, archive: &Arc<dyn Volume>) -> bool {
        let archive = Arc::clone(archive);
        let asked = self.host().runtime().spawn_blocking(move || {
            archive
                .as_any()
                .downcast_ref::<ArchiveVolume>()
                .is_some_and(|volume| volume.listing_fetches_it_whole(crate::local_disk::is_on_network_mount))
        });
        asked.await.unwrap_or(true)
    }
}

fn found(archive: &Arc<dyn Volume>, top: &TopLevel) -> ArchiveExamination {
    if top.entries.is_empty() {
        return ArchiveExamination::Empty;
    }
    let (_, folder, has_own_folder) = own_folder(archive.root(), top);
    let (files, bytes) = what_lands(&top.index);
    ArchiveExamination::Ready {
        folder,
        has_own_folder,
        files,
        bytes,
        left_out: (top.links.len() + top.unusable + top.index.unlisted_files()) as u64,
    }
}

/// How many files an extract lands, and their size together where the archive says every
/// one's. Everything but the top-level links, which stay.
fn what_lands(index: &ArchiveIndex) -> (u64, Option<u64>) {
    let (mut files, mut bytes) = (0, Some(0u64));
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        for node in index.list(&folder).unwrap_or_default() {
            if node.is_dir {
                folders.push(node.path);
            } else if !(folder.is_empty() && node.is_symlink) {
                files += 1;
                // A tar's hard links count one file's size many times, so no sum may wrap
                // round to something small.
                bytes = bytes
                    .zip(index.copy_size(node.size))
                    .map(|(sum, size)| sum.saturating_add(size));
            }
        }
    }
    (files, bytes)
}

/// Why the archive didn't read: what it is, or that its drive didn't say.
fn unread(error: &VolumeError) -> ArchiveExamination {
    match error {
        VolumeError::NeedsPassword { .. } => ArchiveExamination::Locked,
        VolumeError::NotSupported
        | VolumeError::ArchiveDamaged(_)
        | VolumeError::ArchiveTooLarge(_)
        | VolumeError::MissingArchivePart(_)
        | VolumeError::NestedArchive(_)
        | VolumeError::NestedArchiveTooLarge { .. } => ArchiveExamination::Unreadable,
        _ => ArchiveExamination::Unknown,
    }
}
