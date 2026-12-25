//! The look at the folders a copy batch lands in, right before it runs: the review saw each as a
//! real folder or not there yet, and the copy engine takes the folder it's given for the one the
//! person picked.

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::volume::{EntryKind, Volume};
use cmdr_operation_log::types::SkipReason;

use super::{CopyBatch, Runner};
use crate::share_links::is_given_away;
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
    ///
    /// ❗ A share's mount calls a link a folder, so each folder is asked about as a delete's are
    /// (`run_real_folders.rs`): the old entry goes by its own path here, which no delete step checks.
    pub(super) async fn stands_in_its_folder(&self, side: SyncSide, place: &AppPath) -> Result<(), SkipReason> {
        let Some(folder) = place.parent() else {
            return Ok(());
        };
        let volume = self.volume(side);
        self.lands_in_its_folder(&**volume, side, folder).await?;
        let runtime = self.state.scope().host().runtime();
        for folder in self.up_to_the_root(side, folder) {
            if is_given_away(&runtime, &**volume, folder).await {
                return Err(SkipReason::UnverifiablePrecondition);
            }
        }
        Ok(())
    }

    /// `folder` on `side` and each one above it, the side's own root left out.
    fn up_to_the_root<'p>(&self, side: SyncSide, folder: &'p AppPath) -> impl Iterator<Item = &'p AppPath> + use<'p> {
        let below = folder.names().count().saturating_sub(self.root(side).names().count());
        std::iter::successors(Some(folder), |folder| folder.parent()).take(below)
    }

    /// Whether `folder` on `side`, which something is about to land in or be replaced in, and each
    /// one above it up to the side's own root, is what the review saw: a real folder, or none yet.
    pub(super) async fn lands_in_its_folder(
        &self,
        volume: &dyn Volume,
        side: SyncSide,
        folder: &AppPath,
    ) -> Result<(), SkipReason> {
        for folder in self.up_to_the_root(side, folder) {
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
