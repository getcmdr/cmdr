//! Whether a delete's path still runs through folders, on a share that lists a link as one.
//!
//! A run deletes item by item, by path, off a plan somebody reviewed a while ago. A folder on
//! the way that has become a link since leads the delete to another folder's file, which can look
//! exactly like the one reviewed. So each folder between the root and the item is asked about
//! right before, and the answer is kept only for a moment (#2298).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic as _};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

use super::super::super::share_links::refuse_picked_links;
use super::super::super::types::{SourceItemOutcome, WriteOperationPhase};
use super::super::SyncSide;
use super::{DeleteItem, Runner};

/// How long a folder counts as one after the server said so. The packed sweep's rule for a
/// listing (`delete/packed_sweep.rs`): a folder of many files is asked about once in a while,
/// ❌ never once per file.
const STAYS_A_FOLDER: Duration = Duration::from_secs(5);

// DEFAULT-OK: nothing has been asked yet.
#[derive(Default)]
pub(super) struct RealFolders {
    seen: HashMap<(SyncSide, AppPathBuf), crate::rt::Instant>,
}

impl Runner {
    /// Leaves a delete's item where it is when a folder on the way is a link by now, which leads to
    /// files nobody reviewed.
    pub(super) async fn left_behind_a_link(
        &mut self,
        volume: &Arc<dyn Volume>,
        item: &DeleteItem,
        phase: WriteOperationPhase,
    ) -> bool {
        let reason = match self.real_folders.link_on_the_way(volume, item).await {
            Some(reason) => reason,
            // Or the item itself is one its mount gives away: a delete there takes what it leads to.
            None if self.is_a_link_given_away(volume, item).await => SkipReason::UnverifiablePrecondition,
            None => return false,
        };
        let skipped = SourceItemOutcome::Skipped;
        self.settle_unrun(&item.path, skipped, false, Some(reason), item.size, phase);
        true
    }

    async fn is_a_link_given_away(&self, volume: &Arc<dyn Volume>, item: &DeleteItem) -> bool {
        let (volume_id, picked) = (self.volume_id(item.side), std::slice::from_ref(&item.path));
        refuse_picked_links(&self.state, volume_id, &**volume, picked)
            .await
            .is_err()
    }
}

impl RealFolders {
    /// Why `item` stays: a folder on its way is a link now, or won't say. `None` when it may go,
    /// with no question at all where listings show their links.
    async fn link_on_the_way(&mut self, volume: &Arc<dyn Volume>, item: &DeleteItem) -> Option<SkipReason> {
        if volume.backend_kind().listings_mark_links() {
            return None;
        }
        let mut on_the_way: Vec<AppPathBuf> = Vec::new();
        let mut folder = item.path.parent();
        // `depth` names below the root, the item's own among them.
        for _ in 1..item.depth {
            let Some(at) = folder else { break };
            on_the_way.push(at.to_owned());
            folder = at.parent();
        }
        // From the top: below a link, every answer is the target's.
        for folder in on_the_way.into_iter().rev() {
            let key = (item.side, folder);
            if self
                .seen
                .get(&key)
                .is_some_and(|at| crate::rt::since(*at) < STAYS_A_FOLDER)
            {
                continue;
            }
            match volume.entry_kind(&key.1).await {
                Ok(EntryKind::Directory) => {
                    self.seen.insert(key, crate::rt::now());
                }
                // The item went with its folder, which its own check settles.
                Err(VolumeError::NotFound(_)) => return None,
                Ok(EntryKind::Symlink | EntryKind::File) => return Some(SkipReason::TargetChanged),
                Err(_) => return Some(SkipReason::UnverifiablePrecondition),
            }
        }
        None
    }
}
