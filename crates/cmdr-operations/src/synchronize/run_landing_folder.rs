//! The look at the folders a copy batch lands in, right before it runs: the review saw each as a
//! real folder or not there yet, and the copy engine takes the folder it's given for the one the
//! person picked.

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::volume::{EntryKind, Volume};
use cmdr_operation_log::types::SkipReason;

use super::{CopyBatch, Runner};
use crate::synchronize::SyncSide;
use crate::types::{SourceItemOutcome, WriteOperationPhase};

impl Runner {
    /// Leaves out every item of `batch` when the folder they land in isn't what the review saw,
    /// and answers whether it did.
    pub(super) async fn left_out_with_its_landing(&mut self, dest_volume: &dyn Volume, batch: &CopyBatch) -> bool {
        let Err(reason) = self
            .lands_in_its_folder(dest_volume, batch.from.other(), &batch.dest_parent)
            .await
        else {
            return false;
        };
        for item in &batch.items {
            self.settle_unrun(
                &item.source,
                SourceItemOutcome::Skipped,
                false,
                Some(reason),
                item.size,
                WriteOperationPhase::Copying,
            );
        }
        true
    }

    /// Whether the replaced entry at `place` still stands where the review saw it. Behind a folder
    /// that became a link stands somebody else's, however alike it looks.
    pub(super) async fn stands_in_its_folder(&self, side: SyncSide, place: &AppPath) -> Result<(), SkipReason> {
        match place.parent() {
            Some(folder) => self.lands_in_its_folder(&**self.volume(side), side, folder).await,
            None => Ok(()),
        }
    }

    /// Whether `folder` on `side`, which something is about to land in or be replaced in, and each
    /// one above it up to the side's own root, is what the review saw: a real folder, or none yet.
    pub(super) async fn lands_in_its_folder(
        &self,
        volume: &dyn Volume,
        side: SyncSide,
        folder: &AppPath,
    ) -> Result<(), SkipReason> {
        let below = folder.names().count().saturating_sub(self.root(side).names().count());
        let folders = std::iter::successors(Some(folder), |folder| folder.parent());
        for folder in folders.take(below) {
            match volume.entry_kind(folder).await {
                Ok(EntryKind::Symlink) => return Err(SkipReason::TargetChanged),
                Err(e) if e.transport_fault().is_some() => return Err(SkipReason::UnverifiablePrecondition),
                // A real one, one to make, or a file or a name that can't be a folder, which is
                // the copy engine's to refuse.
                Ok(EntryKind::Directory | EntryKind::File) | Err(_) => {}
            }
        }
        Ok(())
    }
}
