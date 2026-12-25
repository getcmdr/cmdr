//! Which ground a volume still owes a rescan, for a reader outside the live loop.
//!
//! A queued anchor means "the OS lost track of changes under here, and nothing has
//! re-read it yet", so an index answer about that ground may be wrong. The queue
//! itself belongs to the reconciler the live loop owns, so each loop's reconciler
//! shares it here, by volume id: ❌ never a copy, which could go on naming an anchor
//! after its walk. [`StillOwed`] holds the ground that's in neither the queue nor
//! the active slot and still isn't caught up.
//!
//! A loop that stopped goes on owing what it left, until the volume's next loop
//! takes over: that one starts once a scan, or a journal replay, has caught up.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, LazyLock, Mutex};

use cmdr_fs::firmlinks;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;

use crate::indexing::paths::app_text::native_text;
use crate::indexing::paths::path_prefix;

/// Ground a loop owes outside its queue: walks whose writes haven't landed, walks
/// that failed, and the signal a whole-volume sweep was asked for.
#[derive(Default)]
pub(in crate::indexing::reconcile::reconciler) struct StillOwed(Vec<Owed>);

struct Owed {
    anchor: PathBuf,
    /// Answers once the writer has committed the anchor's walk. `None`: nothing this loop
    /// does catches it up.
    landed: Option<Receiver<()>>,
}

impl StillOwed {
    /// `anchor`'s walk is over, and its writes are in the database once `landed` answers.
    /// Whatever was owed at or under it, this walk re-read.
    pub(super) fn until_written(&mut self, anchor: &Path, landed: Receiver<()>) {
        let walked = native_text(anchor);
        self.0
            .retain(|owed| !path_prefix::is_at_or_under(&native_text(&owed.anchor), &walked));
        self.settle();
        self.0.push(Owed {
            anchor: anchor.to_path_buf(),
            landed: Some(landed),
        });
    }

    /// Nothing re-read `anchor`, and only another walk of it, or the volume's next scan, will.
    pub(super) fn until_rescanned(&mut self, anchor: &Path) {
        self.0.retain(|owed| owed.anchor != anchor);
        self.0.push(Owed {
            anchor: anchor.to_path_buf(),
            landed: None,
        });
    }

    /// Drops what has landed. A writer that went away never answers, and its writes never landed.
    fn settle(&mut self) {
        self.0
            .retain(|owed| owed.landed.as_ref().is_none_or(|landed| landed.try_recv().is_err()));
    }
}

/// One reconciler's queue: the anchors waiting, the one walking, and what else it owes.
#[derive(Clone)]
struct QueueView {
    pending: Arc<Mutex<HashSet<PathBuf>>>,
    active: Arc<Mutex<Option<PathBuf>>>,
    owed: Arc<Mutex<StillOwed>>,
}

/// The view each volume's latest live loop published. A leaf lock: a reader clones
/// its view out before it takes the queue's own locks.
static QUEUES: LazyLock<Mutex<HashMap<VolumeId, QueueView>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Publish a live loop's queue as `volume_id`'s, replacing the last loop's.
pub(in crate::indexing::reconcile::reconciler) fn publish(
    volume_id: &VolumeId,
    pending: &Arc<Mutex<HashSet<PathBuf>>>,
    active: &Arc<Mutex<Option<PathBuf>>>,
    owed: &Arc<Mutex<StillOwed>>,
) {
    let view = QueueView {
        pending: Arc::clone(pending),
        active: Arc::clone(active),
        owed: Arc::clone(owed),
    };
    QUEUES.lock_ignore_poison().insert(volume_id.clone(), view);
}

/// The anchors `volume_id` still owes a rescan, as absolute app paths in the spelling the
/// index stores. Sorted, each once.
pub(in crate::indexing) fn rescans_due(volume_id: &VolumeId) -> Vec<String> {
    let Some(view) = QUEUES.lock_ignore_poison().get(volume_id).cloned() else {
        return Vec::new();
    };
    // In the order an anchor moves through them (queued, walking, owed), each hand-over made
    // before the anchor leaves the slot it was in, so one on the move is never missed.
    let pending = view.pending.lock_ignore_poison();
    let active = view.active.lock_ignore_poison().clone();
    let mut owed = view.owed.lock_ignore_poison();
    owed.settle();
    let mut due: Vec<String> = pending
        .iter()
        .chain(active.as_ref())
        .chain(owed.0.iter().map(|owed| &owed.anchor))
        .map(|anchor| firmlinks::normalize_path(&native_text(anchor)))
        .collect();
    due.sort_unstable();
    due.dedup();
    due
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexing::IndexPathSpace;
    use crate::indexing::hold::VolumeWork;
    use crate::indexing::reconcile::reconciler::EventReconciler;
    use crate::indexing::watch::branches::{WatchScope, live_for};
    use cmdr_fs::testing::test_volume_id;

    /// A live loop's reconciler on a volume id of the test's own: the views are process-wide.
    fn live_reconciler(volume_id: &VolumeId) -> EventReconciler {
        let mut reconciler = EventReconciler::new_for(
            volume_id.clone(),
            IndexPathSpace::root(),
            VolumeWork::for_test(volume_id),
        );
        reconciler.within(WatchScope::WholeVolume(live_for(volume_id)));
        reconciler
    }

    #[test]
    fn a_volume_owes_the_anchors_queued_and_the_one_walking() {
        let volume_id = test_volume_id("rescans-due-queued");
        let reconciler = live_reconciler(&volume_id);
        assert!(rescans_due(&volume_id).is_empty(), "nothing lost, nothing owed");

        reconciler.insert_pending_rescan_for_test(PathBuf::from("/data/b"));
        reconciler.insert_pending_rescan_for_test(PathBuf::from("/data/a"));
        reconciler.set_active_rescan_path_for_test(Some(PathBuf::from("/data/c")));
        assert_eq!(rescans_due(&volume_id), ["/data/a", "/data/b", "/data/c"]);

        // A storm re-queues the anchor being walked: one place, said once.
        reconciler.insert_pending_rescan_for_test(PathBuf::from("/data/c"));
        assert_eq!(rescans_due(&volume_id), ["/data/a", "/data/b", "/data/c"]);
        assert!(
            rescans_due(&test_volume_id("rescans-due-someone-else")).is_empty(),
            "another volume's queue is its own"
        );
    }

    /// A stopped loop's queue is work nobody did. What takes over is the next loop, which starts
    /// once a scan or a journal replay has caught up.
    #[test]
    fn a_stopped_loop_still_owes_its_queue_until_the_next_one_starts() {
        let volume_id = test_volume_id("rescans-due-restarted");
        let first = live_reconciler(&volume_id);
        first.insert_pending_rescan_for_test(PathBuf::from("/data/old"));
        drop(first);
        assert_eq!(rescans_due(&volume_id), ["/data/old"], "a scan is only starting");

        let second = live_reconciler(&volume_id);
        assert!(
            rescans_due(&volume_id).is_empty(),
            "the next loop begins with nothing owed"
        );
        second.insert_pending_rescan_for_test(PathBuf::from("/data/new"));
        assert_eq!(rescans_due(&volume_id), ["/data/new"]);
    }
}
