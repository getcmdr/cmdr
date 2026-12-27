//! "Start now": a waiting operation starts beside whatever runs or is paused on
//! its drives. `../../DETAILS.md` § "Starting one now".

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

use super::super::types::LifecycleStatus;
use super::admission::Launch;
use super::{ManagerInner, OperationManager, StartNowOutcome};

impl OperationManager {
    /// Starts a waiting op without waiting for its lanes. It still RESERVES them:
    /// a lane counts its holders, so it stays busy until the last one settles, and
    /// the next in line can't slip in when only this one ends.
    ///
    /// No admission pass: a start frees nothing. The line keeps its order, since
    /// the started op keeps its slot like any op admitted from it.
    ///
    /// Without `confirmed`, an op that works with the same files as an unfinished
    /// one ahead of it answers `SharesFiles` and stays put. That's compared outside
    /// the lock (the lists can be long); one that joins the line meanwhile is
    /// behind this op, so it can't change the answer.
    pub(crate) fn start_queued_now(self: &Arc<Self>, operation_id: &OperationId, confirmed: bool) -> StartNowOutcome {
        let (own, ahead) = {
            let inner = self.inner.lock_ignore_poison();
            let Some(rec) = inner.waiting(operation_id) else {
                return StartNowOutcome::NotQueued;
            };
            let own = rec.descriptor.footprint.clone();
            // Everything unfinished that isn't waiting BEHIND it.
            let place = inner.order.iter().position(|id| id == operation_id);
            let ahead: Vec<_> = inner
                .order
                .iter()
                .enumerate()
                .filter(|(_, id)| *id != operation_id)
                .filter_map(|(at, id)| Some((at, inner.records.get(id)?)))
                .filter(|(at, other)| other.status != LifecycleStatus::Queued || Some(*at) < place)
                .map(|(_, other)| other.descriptor.footprint.clone())
                .collect();
            (own, ahead)
        };
        if !confirmed && ahead.iter().any(|other| own.depends_on_order_with(other)) {
            return StartNowOutcome::SharesFiles;
        }

        let admitted = {
            let mut inner = self.inner.lock_ignore_poison();
            // It may have been admitted or canceled during the comparison.
            let Some(rec) = inner.waiting(operation_id) else {
                return StartNowOutcome::NotQueued;
            };
            if self.touches_an_ejecting_volume(&rec.descriptor.volume_ids) {
                return StartNowOutcome::DriveEjecting;
            }
            inner.admit(operation_id)
        };
        log::info!(target: "op_manager", "start now op={operation_id}, confirmed={confirmed}");
        let launch = self.launch(admitted);
        self.emit_changed();
        match launch {
            Launch::Done => StartNowOutcome::Started,
            Launch::HeldByAnEject => StartNowOutcome::DriveEjecting,
        }
    }
}

impl ManagerInner {
    fn waiting(&self, operation_id: &OperationId) -> Option<&super::OpRecord> {
        self.records
            .get(operation_id)
            .filter(|rec| rec.status == LifecycleStatus::Queued)
    }
}
