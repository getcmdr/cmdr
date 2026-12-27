//! "Start now": a waiting operation starts beside whatever runs or is paused on
//! its drives. `../../DETAILS.md` § "Starting one now".

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

use super::super::types::LifecycleStatus;
use super::admission::Launch;
use super::footprint::OrderMatters;
use super::{Footprint, ManagerInner, OperationManager, StartNowOutcome};

impl OperationManager {
    /// Starts a waiting op without waiting for its lanes. It still RESERVES them:
    /// a lane counts its holders, so it stays busy until the last one settles, and
    /// the next in line can't slip in when only this one ends.
    ///
    /// The line keeps its order, since the started op keeps its slot like any op
    /// admitted from it.
    ///
    /// Without `confirmed`, an op that works, or may work, with the same files as an
    /// unfinished one ahead of it says so and stays put. One that rewrites an archive another
    /// op is at work on stays put even confirmed ([`StartNowOutcome::SameArchive`]).
    pub(crate) fn start_queued_now(self: &Arc<Self>, operation_id: &OperationId, confirmed: bool) -> StartNowOutcome {
        self.start_queued_now_between(operation_id, confirmed, || {})
    }

    /// [`Self::start_queued_now`], telling `compared` after each comparison, before the line
    /// is looked at again: where a test changes the line.
    ///
    /// The comparison runs outside the lock (the lists can be long). ❗ Meanwhile an op can
    /// move ahead of this one, start from behind it, or settle for another destination, so
    /// the lock that admits it asks again whether everything ahead was compared, and what
    /// wasn't goes round once more. An agent has nobody to ask, so a look that went stale
    /// would start what a person has to decide.
    pub(super) fn start_queued_now_between(
        self: &Arc<Self>,
        operation_id: &OperationId,
        confirmed: bool,
        compared: impl Fn(),
    ) -> StartNowOutcome {
        let mut cleared: HashMap<OperationId, Footprint> = HashMap::new();
        let admitted = loop {
            let (own, unseen) = {
                let mut inner = self.inner.lock_ignore_poison();
                // It may have been admitted or canceled during the comparison.
                let Some(rec) = inner.waiting(operation_id) else {
                    return StartNowOutcome::NotQueued;
                };
                // Before any question: a yes couldn't start it either.
                if inner.archive_in_use(operation_id, &rec.descriptor.footprint) {
                    return StartNowOutcome::SameArchive;
                }
                let unseen = if confirmed {
                    Vec::new()
                } else {
                    inner.ahead_of(operation_id, &cleared)
                };
                if unseen.is_empty() {
                    if self.touches_an_ejecting_volume(&rec.descriptor.volume_ids) {
                        return StartNowOutcome::DriveEjecting;
                    }
                    break inner.admit(operation_id);
                }
                (rec.descriptor.footprint.clone(), unseen)
            };
            let answers: Vec<_> = unseen.iter().map(|(_, other)| own.order_matters_with(other)).collect();
            if answers.contains(&OrderMatters::Yes) {
                return StartNowOutcome::SharesFiles;
            }
            if answers.contains(&OrderMatters::CannotTell) {
                return StartNowOutcome::MayShareFiles;
            }
            cleared.extend(unseen);
            compared();
        };
        log::info!(target: "op_manager", "start now op={operation_id}, confirmed={confirmed}");
        let launch = self.launch(admitted);
        if matches!(launch, Launch::HeldByAnEject) {
            // It held its lanes for a moment, and a pass that ran in it passed over whoever
            // needs one of them.
            self.run_admission_pass();
        }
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

    /// Whether an op that runs or is paused rewrites the archive `footprint`, the one of
    /// `operation_id`, rewrites too. Two short texts per op, so it's asked under the lock.
    fn archive_in_use(&self, operation_id: &OperationId, footprint: &Footprint) -> bool {
        self.records.iter().any(|(id, other)| {
            id != operation_id
                && other.status != LifecycleStatus::Queued
                && footprint.rewrites_the_same_archive_as(&other.descriptor.footprint)
        })
    }

    /// Every unfinished op that isn't waiting BEHIND `operation_id`, but the ones in
    /// `cleared` whose footprint is still the one compared.
    fn ahead_of(
        &self,
        operation_id: &OperationId,
        cleared: &HashMap<OperationId, Footprint>,
    ) -> Vec<(OperationId, Footprint)> {
        let place = self.order.iter().position(|id| id == operation_id);
        self.order
            .iter()
            .enumerate()
            .filter(|(_, id)| *id != operation_id)
            .filter_map(|(at, id)| Some((at, id, self.records.get(id)?)))
            .filter(|(at, _, other)| other.status != LifecycleStatus::Queued || Some(*at) < place)
            .map(|(_, id, other)| (id, &other.descriptor.footprint))
            .filter(|(id, footprint)| !cleared.get(*id).is_some_and(|seen| seen.is(footprint)))
            .map(|(id, footprint)| (id.clone(), footprint.clone()))
            .collect()
    }
}
