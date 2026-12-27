//! The volume engines' half of `../../carry_on.rs`: what a copy or a move looks at before it goes on
//! without an item that failed, and what it records for it.
//!
//! Who asks is whoever knows the ONE item the failure is about: the merge walk for a leaf and for a
//! folder it couldn't open, the one-pass extract for a member, and the driver's closure for a picked
//! source. ❌ Never a frame further up, which only knows that something in it failed.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use super::super::super::carry_on::{AtItsPlace, FailedItem, SourceLook};
use super::super::super::endings::NotLanded;
use super::super::super::state::WriteOperationState;
use super::super::super::types::WriteOperationError;
use super::super::transfer_driver::SourceLeaves;
use super::transfer_error::{PathedVolumeError, failed_path_text};

/// Both ends of a transfer, for the looks a failed item needs.
#[derive(Clone, Copy)]
pub(super) struct Ends<'a> {
    pub(super) state: &'a WriteOperationState,
    pub(super) source: &'a Arc<dyn Volume>,
    pub(super) destination: &'a Arc<dyn Volume>,
}

/// An item that failed, as its route knows it.
#[derive(Clone, Copy)]
pub(super) struct Failed<'a> {
    pub(super) source: &'a AppPath,
    /// The place it was to take.
    pub(super) dest: &'a AppPath,
    pub(super) is_folder: bool,
    /// The files a scan counted in a folder. 0 where nobody could.
    pub(super) files: usize,
    /// Whether it was to replace what has that place.
    pub(super) replaces: bool,
}

impl Ends<'_> {
    /// Whether the operation goes on without `item`, which is then on its list. The caller keeps it
    /// out of every ledger of what was carried.
    pub(super) async fn leaves_out(&self, item: Failed<'_>, error: &PathedVolumeError) -> bool {
        self.leaves_out_as(item, &error.clone().into_write_error()).await
    }

    /// [`Self::leaves_out`] for a route whose failures are the operation's own type.
    pub(super) async fn leaves_out_as(&self, item: Failed<'_>, error: &WriteOperationError) -> bool {
        // ❗ Before the looks: a copy that stops asks its volumes nothing more.
        if !self.state.carry_on.is_on() || self.state.work_stopped() {
            return false;
        }
        let source = match error {
            WriteOperationError::SourceNotFound { .. } => self.look_at_source(item.source).await,
            _ => SourceLook::NotAsked,
        };
        // By what the entry is: a link there is what was there, wherever it leads.
        let stands = self.destination.entry_kind(item.dest).await.is_ok();
        self.state.leaves_out(FailedItem {
            path: failed_path_text(item.source),
            is_folder: item.is_folder,
            files: item.files,
            place: failed_path_text(item.dest),
            error,
            source,
            at_its_place: AtItsPlace::of(item.replaces, stands),
        })
    }

    async fn look_at_source(&self, item: &AppPath) -> SourceLook {
        if !matches!(self.source.entry_kind(item).await, Err(VolumeError::NotFound(_))) {
            return SourceLook::CantTell;
        }
        let Some(folder) = item.parent() else {
            return SourceLook::CantTell;
        };
        match self.source.entry_kind(folder).await {
            Ok(EntryKind::Directory) => SourceLook::OnlyTheItemLeft,
            _ => SourceLook::CantTell,
        }
    }

    /// [`Self::leaves_out`] for a picked source, as the scan counted it (`leaves`). `landed_any`:
    /// something of it is at the destination, which no failure of the source as a whole leaves, so the
    /// operation stops on it.
    pub(super) async fn leaves_out_source(
        &self,
        source: Failed<'_>,
        leaves: SourceLeaves,
        landed_any: bool,
        error: &PathedVolumeError,
    ) -> bool {
        !landed_any
            && self.state.carry_on.is_on()
            && self
                .leaves_out_source_as(source, leaves, &error.clone().into_write_error())
                .await
    }

    /// [`Self::leaves_out_source`] for one nothing was written of yet.
    pub(super) async fn leaves_out_source_as(
        &self,
        source: Failed<'_>,
        leaves: SourceLeaves,
        error: &WriteOperationError,
    ) -> bool {
        let files = if source.is_folder { leaves.files } else { 1 };
        if !self.leaves_out_as(Failed { files, ..source }, error).await {
            return false;
        }
        // The caller counts a source left out whole as one item, and here its files are known.
        let more = files.saturating_sub(1);
        self.state.endings.record(NotLanded::FAILED.ending(0), more);
        true
    }
}
