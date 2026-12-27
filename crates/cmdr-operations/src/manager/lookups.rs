//! What the manager answers about the ops it holds, straight off the records: each question
//! takes the lock, reads, and changes nothing.

use super::super::types::{LifecycleStatus, WriteOperationType};
use super::OperationManager;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;
use cmdr_operation_log::types::OperationId;

impl OperationManager {
    /// The preview this op claimed, if it still holds one.
    pub(crate) fn claimed_preview_of(&self, operation_id: &OperationId) -> Option<String> {
        self.inner
            .lock_ignore_poison()
            .records
            .get(operation_id)?
            .claimed_preview
            .clone()
    }

    /// This op's type, for a surface that has only its id. `None` once the
    /// record is gone.
    pub(crate) fn operation_type_of(&self, operation_id: &OperationId) -> Option<WriteOperationType> {
        self.inner
            .lock_ignore_poison()
            .records
            .get(operation_id)
            .map(|rec| rec.descriptor.operation_type)
    }

    /// Whether the op is parked on its scan preview. The progress bridge reads
    /// it so a tick that raced the end of the wait can't land afterwards and
    /// drag the phase back to `scanning`.
    pub(crate) fn is_in_scan_wait(&self, operation_id: &OperationId) -> bool {
        self.inner
            .lock_ignore_poison()
            .records
            .get(operation_id)
            .is_some_and(|rec| rec.in_scan_wait)
    }

    /// Ids of all currently `Running` (not Paused) ops, for `pause_all`.
    pub(crate) fn running_ids(&self) -> Vec<OperationId> {
        let inner = self.inner.lock_ignore_poison();
        inner
            .order
            .iter()
            .filter(|id| {
                inner
                    .records
                    .get(*id)
                    .is_some_and(|r| r.status == LifecycleStatus::Running)
            })
            .cloned()
            .collect()
    }

    /// Ids of all currently `Paused` ops, for `resume_all`.
    pub(super) fn paused_ids(&self) -> Vec<OperationId> {
        let inner = self.inner.lock_ignore_poison();
        inner
            .order
            .iter()
            .filter(|id| {
                inner
                    .records
                    .get(*id)
                    .is_some_and(|r| r.status == LifecycleStatus::Paused)
            })
            .cloned()
            .collect()
    }

    /// Whether any op the manager holds, Queued, Running, or Paused, names
    /// `volume_id` as its source or destination.
    pub(super) fn names_volume(&self, volume_id: &VolumeId) -> bool {
        self.inner
            .lock_ignore_poison()
            .records
            .values()
            .any(|r| r.descriptor.volume_ids.iter().any(|id| id == volume_id))
    }

    /// The lifecycle status of a LIVE record, or `None` once the op has settled
    /// and left the registry.
    ///
    /// Deliberately records-only, so `None` means one thing: the manager no
    /// longer tracks this operation. A retained failure is not consulted because
    /// it can't be reached this way — a failure is retained from the same
    /// cleanup that unregisters the status-cache row, so the one caller that
    /// joins by id (`status_cache::get_operation_status`) has already returned
    /// `None` by then. `snapshot()` is where the two sources are joined.
    pub(crate) fn lifecycle_status(&self, operation_id: &OperationId) -> Option<LifecycleStatus> {
        self.inner
            .lock_ignore_poison()
            .records
            .get(operation_id)
            .map(|r| r.status)
    }
}
