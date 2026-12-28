//! How one child of a rename-merge ended: at the destination, or failed. A merge that carries on past
//! one it couldn't move (`failed_item.rs`) leaves the child where it is, and with it every folder above
//! it, since [`MergeLevel::finish`] only removes an empty one.

use std::sync::atomic::Ordering;

use super::super::failed_item::{Ends, Failed};
use super::super::listed_name::{ListedName, listed_path};
use super::{DestLookup, MergeLevel, NotLanded, RenameMergeCtx, WriteOperationError, merges_as_a_directory};

impl RenameMergeCtx<'_> {
    /// One child is at the destination.
    pub(super) fn child_renamed(&self) {
        self.moved_any.store(true, Ordering::Relaxed);
        self.renamed.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether the merge goes on without `item`, nothing of which has moved.
    pub(super) async fn leaves_out(&self, item: Failed<'_>, error: &WriteOperationError) -> bool {
        let ends = Ends {
            state: self.state,
            source: self.volume,
            destination: self.volume,
        };
        if !ends.leaves_out_as(item, error).await {
            return false;
        }
        self.state.settle(NotLanded::FAILED.ending(0), 1);
        self.left_any.store(true, Ordering::Relaxed);
        self.failed_any.store(true, Ordering::Relaxed);
        true
    }
}

impl MergeLevel {
    /// Whether the merge goes on without the child `advance` just failed on, the one before `next`.
    pub(super) async fn leaves_out_child(&self, ctx: &RenameMergeCtx<'_>, error: &WriteOperationError) -> bool {
        if !ctx.state.carry_on.is_on() {
            return false;
        }
        let Some(entry) = self.next.checked_sub(1).and_then(|at| self.source_entries.get(at)) else {
            return ctx.state.carry_on.stop();
        };
        let name = entry.name.wire();
        let source = listed_path(entry);
        let met = self.dest_index.lookup(Some(&*name));
        // A look-alike has the place under a spelling of its own, as the merge addresses it.
        let (look_alike, replaces) = match &met {
            DestLookup::Present(_) => (None, true),
            DestLookup::LookAlike(hit) => (Some(hit.name.wire()), true),
            _ => (None, false),
        };
        let dest = (ListedName::new(look_alike.as_deref().unwrap_or(&name)).ok())
            .and_then(|name| name.under(&self.dest_dir_app).ok());
        let (Ok(source), Some(dest)) = (source, dest) else {
            return ctx.state.carry_on.stop();
        };
        let failed = Failed {
            source: &source,
            dest: &dest,
            is_folder: merges_as_a_directory(entry),
            // The unit of a rename is the item, whatever it holds.
            files: 1,
            is_uncounted: true,
            replaces,
        };
        ctx.leaves_out(failed, error).await
    }
}
