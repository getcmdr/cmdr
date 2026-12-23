//! The look at the folders a copy batch lands in, right before it runs: the review saw each as a
//! real folder or not there yet, and the copy engine takes the folder it's given for the one the
//! person picked.

use cmdr_fs::app_path::PathArithmetic;
use cmdr_fs::volume::{EntryKind, Volume};
use cmdr_operation_log::types::SkipReason;

use super::{CopyBatch, Runner};
use crate::synchronize::SyncSide;
use crate::types::{SourceItemOutcome, WriteOperationPhase};

impl Runner {
    /// Leaves out every item of `batch` when the folder they land in isn't what the review saw,
    /// and answers whether it did.
    pub(super) async fn left_out_with_its_landing(&mut self, dest_volume: &dyn Volume, batch: &CopyBatch) -> bool {
        let Err(reason) = self.lands_in_its_folder(dest_volume, batch).await else {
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

    /// Whether the folder `batch` lands in, and each one above it up to the side's own root, is
    /// what the review saw: a real folder, or none yet.
    async fn lands_in_its_folder(&self, dest_volume: &dyn Volume, batch: &CopyBatch) -> Result<(), SkipReason> {
        let root = match batch.from.other() {
            SyncSide::Left => &self.left_root,
            SyncSide::Right => &self.right_root,
        };
        let below = batch.dest_parent.names().count().saturating_sub(root.names().count());
        let folders = std::iter::successors(Some(&*batch.dest_parent), |folder| folder.parent());
        for folder in folders.take(below) {
            match dest_volume.entry_kind(folder).await {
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
