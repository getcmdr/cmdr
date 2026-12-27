//! Admission: which waiting op starts next, and how an admitted one gets going.
//! "Start now" (`start_now.rs`) shares everything here but the question whether its
//! lanes are free. The model: `../manager.rs` § "Admission".

use std::sync::Arc;
use std::sync::atomic::Ordering;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;
use cmdr_operation_log::types::OperationId;

use super::super::host::OperationErrorReport;
use super::super::types::{LifecycleStatus, WriteOperationType};
use super::{DeferredStart, ManagerInner, OperationManager};

/// An op just taken off the line, on its way to running.
pub(super) struct Admitted {
    operation_id: OperationId,
    volume_ids: Vec<VolumeId>,
    operation_type: WriteOperationType,
    deferred: Option<DeferredStart>,
}

/// What launching an admitted op came to.
pub(super) enum Launch {
    /// It left the line for good.
    Done,
    /// An eject of one of its volumes slipped in, so it waits again.
    HeldByAnEject,
}

impl ManagerInner {
    /// Takes a waiting op off the line: reserves its lanes, flips it to Running,
    /// and hands out its deferred start for `OperationManager::launch`. Whether
    /// its lanes are FREE is the caller's question (`start_now.rs` doesn't ask).
    pub(super) fn admit(&mut self, operation_id: &OperationId) -> Admitted {
        let rec = self.records.get_mut(operation_id).expect("the caller just found it");
        let lanes = rec.descriptor.lanes.clone();
        rec.status = LifecycleStatus::Running;
        rec.reserved_lanes = lanes.clone();
        let admitted = Admitted {
            operation_id: operation_id.clone(),
            volume_ids: rec.descriptor.volume_ids.clone(),
            operation_type: rec.descriptor.operation_type,
            deferred: rec.deferred.take(),
        };
        self.reserve(&lanes);
        admitted
    }
}

impl OperationManager {
    /// Walks the pending queue oldest-first and admits the first op whose every
    /// lane is free, reserving all its slots atomically and spawning its
    /// deferred start. Repeats until no further op can be admitted on this pass
    /// (admitting one frees nothing, but a single pass may admit several
    /// disjoint-lane ops). Spawns OUTSIDE the lock.
    ///
    /// Ends by bumping `admission_passes`; keep that bump last and unconditional
    /// (it's what makes "a pass ran and declined" observable to a test).
    pub(super) fn run_admission_pass(self: &Arc<Self>) {
        loop {
            let admitted = {
                let mut inner = self.inner.lock_ignore_poison();
                // Find the oldest Queued op whose every lane is free. Computed
                // without a nested borrow of `inner` (the iterator borrows
                // `order`; `records`/`lane_use` are read through `inner` in the
                // body), so resolve the id in a plain loop.
                let mut admit_id: Option<OperationId> = None;
                for id in &inner.order {
                    if let Some(rec) = inner.records.get(id)
                        && rec.status == LifecycleStatus::Queued
                        && rec.descriptor.lanes.iter().all(|l| inner.lane_free(l))
                        && !self.touches_an_ejecting_volume(&rec.descriptor.volume_ids)
                    {
                        admit_id = Some(id.clone());
                        break;
                    }
                }
                let Some(admit_id) = admit_id else {
                    break;
                };
                inner.admit(&admit_id)
            };
            self.launch(admitted);
        }
        self.admission_passes.fetch_add(1, Ordering::SeqCst);
    }

    /// Runs an op [`ManagerInner::admit`] took off the line: marks its volumes busy
    /// and spawns its deferred start. OUTSIDE the lock.
    pub(super) fn launch(self: &Arc<Self>, admitted: Admitted) -> Launch {
        let Admitted {
            operation_id: admit_id,
            volume_ids,
            operation_type,
            deferred,
        } = admitted;
        // Mark the volumes busy now that the op is actually running (a
        // Queued op isn't touching the device). The external drag-out seam
        // registers directly; together they form the busy-set union.
        self.status.register(&admit_id, operation_type, volume_ids.clone());
        // ❗ Asked again AFTER the busy mark: an eject marks its volumes
        // ejecting and THEN reads the busy set, so one of the two always sees
        // the other. Asked only before, an eject could start between that
        // question and the mark, read this op as idle, and cut it off.
        if self.touches_an_ejecting_volume(&volume_ids) {
            self.back_to_queue(&admit_id, deferred);
            return Launch::HeldByAnEject;
        }
        log::info!(target: "op_manager", "admit op={admit_id}");

        match deferred {
            Some(start) => {
                // Whoever runs a pass holds the engine (a start, a settle, a
                // registration), so it's alive here; an engine already gone has
                // nobody left to run this op for.
                let Some(inner) = self.engine.upgrade() else {
                    log::warn!(target: "op_manager", "admit op={admit_id}: the engine is gone; dropping it");
                    self.free_and_remove(&admit_id);
                    return Launch::Done;
                };
                // Spawn on the host's long-lived runtime, NOT the ambient one
                // (`tokio::spawn`). The admission pass runs on whatever runtime
                // triggered it — this op's own `spawn_managed`, or a CONCURRENT
                // op's `on_settled` that reached the pass first (admission is
                // global, and there's a lock-free window between an op's
                // registration and its own pass). In production that's always
                // the single app runtime, so this is a no-op; but under the
                // per-test-runtime harness, spawning onto a caller runtime that
                // is then torn down orphans the task, leaks its lane, and wedges
                // every later same-lane op. The host's runtime (the app's, or
                // `cmdr-fs`'s shared fallback in a test binary) pins every op to
                // one process-global runtime that outlives them all.
                self.host.runtime().spawn(start(super::super::Operations { inner }));
            }
            None => {
                // Should never happen: a Queued op always has its deferred
                // start. Free what we reserved so a logic bug can't wedge
                // the lane forever.
                self.host
                    .events()
                    .error_report(OperationErrorReport::AdmittedWithoutStart {
                        operation_id: admit_id.clone(),
                    });
                self.on_settled(&admit_id);
            }
        }
        Launch::Done
    }

    /// Whether any of `volume_ids` is being ejected (the host's answer): an op
    /// that would read or write one waits in the queue until the eject ends,
    /// ❌ never starts under it. A transfer started mid-eject would be cut off
    /// between two files, where nothing holds the drive for the OS to refuse.
    pub(super) fn touches_an_ejecting_volume(&self, volume_ids: &[VolumeId]) -> bool {
        volume_ids.iter().any(|id| self.host.volumes().is_ejecting(id))
    }

    /// Undoes an admission an eject raced: the busy mark goes, the lanes free,
    /// and the op is Queued again with its deferred start, for the pass the
    /// eject's end runs ([`Self::readmit`]).
    fn back_to_queue(&self, operation_id: &OperationId, deferred: Option<DeferredStart>) {
        self.status.unregister(operation_id);
        let mut inner = self.inner.lock_ignore_poison();
        let lanes = match inner.records.get_mut(operation_id) {
            Some(rec) => {
                rec.status = LifecycleStatus::Queued;
                rec.deferred = deferred;
                std::mem::take(&mut rec.reserved_lanes)
            }
            None => Vec::new(),
        };
        inner.release(&lanes);
        log::info!(target: "op_manager", "held back op={operation_id}: one of its volumes is being ejected");
    }

    /// Runs an admission pass, for a host whose answer to
    /// [`OperationVolumes::is_ejecting`](super::super::host::OperationVolumes::is_ejecting)
    /// just changed (its `on_eject_ended`): an op held back by an eject starts
    /// once it ends (and meets the drive gone if it went, which it words as such).
    pub(crate) fn readmit(self: &Arc<Self>) {
        self.run_admission_pass();
        self.emit_changed();
    }
}
