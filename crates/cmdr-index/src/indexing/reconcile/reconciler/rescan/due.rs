//! Which ground a volume still owes a rescan, for a reader outside the live loop.
//!
//! A queued anchor means "the OS lost track of changes under here, and nothing has
//! re-read it yet", so an index answer about that ground may be wrong. The queue
//! itself belongs to the reconciler the live loop owns, so each loop's reconciler
//! publishes a WEAK view of it here, by volume id: ❌ never a copy, which could go
//! on naming an anchor after its walk. A view whose loop is gone reads as nothing
//! owed.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use cmdr_fs::firmlinks;
use cmdr_fs::ignore_poison::IgnorePoison;

use crate::indexing::paths::app_text::native_text;

/// One reconciler's queue: the anchors waiting, and the one walking.
#[derive(Clone)]
struct QueueView {
    pending: Weak<Mutex<HashSet<PathBuf>>>,
    active: Weak<Mutex<Option<PathBuf>>>,
}

/// The view each volume's current live loop published. A leaf lock: a reader clones
/// its view out before it takes the queue's own locks.
static QUEUES: LazyLock<Mutex<HashMap<String, QueueView>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Publish a live loop's queue as `volume_id`'s, replacing the last loop's.
pub(in crate::indexing::reconcile::reconciler) fn publish(
    volume_id: &str,
    pending: &Arc<Mutex<HashSet<PathBuf>>>,
    active: &Arc<Mutex<Option<PathBuf>>>,
) {
    let view = QueueView {
        pending: Arc::downgrade(pending),
        active: Arc::downgrade(active),
    };
    QUEUES.lock_ignore_poison().insert(volume_id.to_string(), view);
}

/// The anchors `volume_id` still owes a rescan, queued or walking, as absolute app
/// paths in the spelling the index stores. Sorted, each once.
pub(in crate::indexing) fn rescans_due(volume_id: &str) -> Vec<String> {
    let Some(view) = QUEUES.lock_ignore_poison().get(volume_id).cloned() else {
        return Vec::new();
    };
    let Some(pending) = view.pending.upgrade() else {
        return Vec::new();
    };
    // Both under the `pending` lock, the queue's own order: the pick moves an anchor from one to
    // the other under it, so an anchor about to walk is never in neither.
    let pending = pending.lock_ignore_poison();
    let active = view
        .active
        .upgrade()
        .and_then(|active| active.lock_ignore_poison().clone());
    let mut due: Vec<String> = pending
        .iter()
        .chain(active.as_ref())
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

    /// A live loop's reconciler on a volume id of the test's own: the views are process-wide.
    fn live_reconciler(volume_id: &str) -> EventReconciler {
        let mut reconciler = EventReconciler::new_for(
            volume_id.to_string(),
            IndexPathSpace::root(),
            VolumeWork::for_test(volume_id),
        );
        reconciler.within(WatchScope::WholeVolume(live_for(volume_id)));
        reconciler
    }

    #[test]
    fn a_volume_owes_the_anchors_queued_and_the_one_walking() {
        let volume_id = "rescans-due-queued";
        let reconciler = live_reconciler(volume_id);
        assert!(rescans_due(volume_id).is_empty(), "nothing lost, nothing owed");

        reconciler.insert_pending_rescan_for_test(PathBuf::from("/data/b"));
        reconciler.insert_pending_rescan_for_test(PathBuf::from("/data/a"));
        reconciler.set_active_rescan_path_for_test(Some(PathBuf::from("/data/c")));
        assert_eq!(rescans_due(volume_id), ["/data/a", "/data/b", "/data/c"]);

        // A storm re-queues the anchor being walked: one place, said once.
        reconciler.insert_pending_rescan_for_test(PathBuf::from("/data/c"));
        assert_eq!(rescans_due(volume_id), ["/data/a", "/data/b", "/data/c"]);
        assert!(
            rescans_due("rescans-due-someone-else").is_empty(),
            "another volume's queue is its own"
        );
    }

    #[test]
    fn a_stopped_loop_owes_nothing_and_a_new_one_answers_for_itself() {
        let volume_id = "rescans-due-restarted";
        let first = live_reconciler(volume_id);
        first.insert_pending_rescan_for_test(PathBuf::from("/data/old"));
        assert_eq!(rescans_due(volume_id), ["/data/old"]);

        // A full scan ends one loop and starts the next, which begins with nothing owed.
        let second = live_reconciler(volume_id);
        assert!(rescans_due(volume_id).is_empty());
        drop(first);
        second.insert_pending_rescan_for_test(PathBuf::from("/data/new"));
        assert_eq!(rescans_due(volume_id), ["/data/new"]);

        drop(second);
        assert!(rescans_due(volume_id).is_empty(), "no loop, no queue");
    }
}
