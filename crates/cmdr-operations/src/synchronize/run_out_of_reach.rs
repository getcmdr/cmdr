//! The run's half of "whatever no path reaches stays where it is" (`../out_of_reach.rs`): the
//! steps it leaves out on a mounted share that lists two files under one name, each named by the
//! completion. `crates/cmdr-operations/DETAILS.md` § "Two files under one listed name".

use cmdr_fs::app_path::{AppPath, PathArithmetic as _};
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

use super::super::super::transfer::volume::failed_path_text;
use super::super::super::twin_names::lands_beside_unreached;
use super::super::super::types::{SourceItemOutcome, WriteOperationPhase};
use super::{CopyItem, Runner};

impl Runner {
    /// Leaves a step's item, which a lookup just didn't find, where it is when it's there all the
    /// same (its folder lists it), or when nothing says it isn't. `false` when it's really gone.
    pub(super) async fn left_unreached(
        &mut self,
        volume: &dyn Volume,
        path: &AppPath,
        size: u64,
        phase: WriteOperationPhase,
    ) -> bool {
        match self.is_listed(volume, path).await {
            Ok(false) => return false,
            Ok(true) => self.leave_unreached(path, size, phase),
            Err(_) => self.settle_left(path, size, phase),
        }
        true
    }

    /// Leaves out a copy into a free name its folder lists for an item no path reaches: it would
    /// stand a second one beside it. `false` when the name is really free.
    pub(super) async fn name_taken(
        &mut self,
        volume: &dyn Volume,
        item: &CopyItem,
        phase: WriteOperationPhase,
    ) -> bool {
        match self.is_listed(volume, &item.landing).await {
            Ok(false) => return false,
            Ok(true) => {
                let folder = item.landing.parent().map(failed_path_text).unwrap_or_default();
                self.state
                    .note_name_taken_out_of_reach(failed_path_text(&item.source), &folder);
                self.state.note_out_of_reach_skips(1);
            }
            // Unread, so nothing says it's free.
            Err(_) => {}
        }
        self.settle_left(&item.source, item.size, phase);
        true
    }

    async fn is_listed(&self, volume: &dyn Volume, path: &AppPath) -> Result<bool, VolumeError> {
        match (path.parent(), path.file_name()) {
            (Some(dir), Some(name)) => lands_beside_unreached(&self.state, volume, dir, name).await,
            _ => Ok(false),
        }
    }

    /// How many of what the run and its parts skipped so far no path reaches.
    pub(super) fn skipped_out_of_reach(&self) -> usize {
        self.state.out_of_reach([]).map_or(0, |items| items.skipped_files)
    }

    /// Notes the item at `path` that no path reaches, and counts it as skipped.
    pub(super) fn note_unreached(&mut self, path: &AppPath) {
        self.state.note_unreached(failed_path_text(path), 1);
        self.tally.note_unreached(self.state.unreached_as_skipped());
    }

    /// Leaves a step's item where it is, since no path can be trusted to reach it.
    pub(super) fn leave_unreached(&mut self, path: &AppPath, size: u64, phase: WriteOperationPhase) {
        self.state.note_unreached(failed_path_text(path), 1);
        // The step's own skip is this item's.
        self.state.unreached_as_skipped();
        self.settle_left(path, size, phase);
    }

    /// Leaves out a step whose item, or its place, nobody could check.
    pub(super) fn settle_left(&mut self, path: &AppPath, size: u64, phase: WriteOperationPhase) {
        self.settle_unrun(
            path,
            SourceItemOutcome::Skipped,
            false,
            Some(SkipReason::UnverifiablePrecondition),
            size,
            phase,
        );
    }
}
