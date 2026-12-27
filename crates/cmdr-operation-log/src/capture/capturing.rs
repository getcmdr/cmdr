use std::collections::HashSet;
use std::sync::Mutex;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;

use super::{FinalizeInputs, IssuedCounts, OperationJournal, OwnRollback};
use crate::types::{NotRollbackableReason, OperationId, SearchCoverage, SearchCoverageReason};
use crate::writer::{FinalizeOutcome, JournalItem, OpenOperation, SourceItem, SourceItems};

/// A test journal that records every call for assertions, with no DB. Lets a
/// pipeline test install a journal without a sink or a store.
#[derive(Default)]
pub struct CapturingJournal {
    /// Every operation opened, in order.
    pub opens: Mutex<Vec<OpenOperation>>,
    /// Every item recorded, across operations, in order.
    pub items: Mutex<Vec<JournalItem>>,
    /// Every original recorded, across operations, in order.
    pub originals: Mutex<Vec<JournalItem>>,
    /// Every finalize, keyed by `op_id`.
    pub finalizes: Mutex<Vec<(OperationId, FinalizeInputs)>>,
    /// Every search-coverage note, keyed by `op_id`.
    pub coverage_notes: Mutex<Vec<(OperationId, SearchCoverage, Option<SearchCoverageReason>)>>,
    /// Every not-rollbackable note, keyed by `op_id`.
    pub not_rollbackable_notes: Mutex<Vec<(OperationId, NotRollbackableReason)>>,
    /// Every rollback that was part of a cancel, keyed by `op_id`.
    pub own_rollbacks: Mutex<Vec<(OperationId, OwnRollback)>>,
    /// Every retraction asked for, as `(op_id, volume id, "dir/name")`.
    pub retractions: Mutex<Vec<(OperationId, VolumeId, String)>>,
    /// The operations whose rows are held right now ([`OperationJournal::hold_rows`]).
    pub held: Mutex<HashSet<OperationId>>,
}

impl CapturingJournal {
    /// A journal that has captured nothing yet.
    pub fn new() -> Self {
        Self::default()
    }
}

impl OperationJournal for CapturingJournal {
    fn open(&self, open: OpenOperation) {
        self.opens.lock_ignore_poison().push(open);
    }
    fn record_items(&self, _op_id: &OperationId, items: Vec<JournalItem>) {
        self.items.lock_ignore_poison().extend(items);
    }
    fn record_originals(&self, _op_id: &OperationId, _total: u64, originals: Vec<JournalItem>) {
        self.originals.lock_ignore_poison().extend(originals);
    }
    fn note_search_coverage(
        &self,
        op_id: &OperationId,
        coverage: SearchCoverage,
        reason: Option<SearchCoverageReason>,
    ) {
        self.coverage_notes
            .lock_ignore_poison()
            .push((op_id.clone(), coverage, reason));
    }
    fn note_not_rollbackable(&self, op_id: &OperationId, reason: NotRollbackableReason) {
        self.not_rollbackable_notes
            .lock_ignore_poison()
            .push((op_id.clone(), reason));
    }
    fn retract_sources(
        &self,
        op_id: &OperationId,
        volume_id: &VolumeId,
        sources: Vec<(String, String)>,
    ) -> Option<Vec<u64>> {
        let sources = SourceItem::on_volume(volume_id, sources);
        let keyed = SourceItems::new(&sources);
        let mut taken = vec![0; sources.len()];
        self.items
            .lock_ignore_poison()
            .retain(|item| match keyed.covering(item) {
                Some(at) => {
                    taken[at] += 1;
                    false
                }
                None => true,
            });
        let named = sources.iter().map(|source| {
            let path = format!("{}/{}", source.dir, source.name);
            (op_id.clone(), source.volume_id.clone(), path)
        });
        self.retractions.lock_ignore_poison().extend(named);
        Some(taken)
    }
    fn record_own_rollback(&self, op_id: &OperationId, own: OwnRollback) {
        self.own_rollbacks.lock_ignore_poison().push((op_id.clone(), own));
    }
    fn hold_rows(&self, op_id: &OperationId) {
        self.held.lock_ignore_poison().insert(op_id.clone());
    }
    fn release_rows(&self, op_id: &OperationId) {
        self.held.lock_ignore_poison().remove(op_id);
    }
    fn finalize(&self, op_id: &OperationId, inputs: FinalizeInputs) -> FinalizeOutcome {
        let counts = {
            let items = self.items.lock_ignore_poison();
            let mut c = IssuedCounts::default();
            for it in items.iter().filter(|i| i.seq >= 0) {
                c.add(it.row_role, 1);
            }
            c
        };
        self.finalizes.lock_ignore_poison().push((op_id.clone(), inputs));
        FinalizeOutcome {
            rollback_unit_rows: counts.rollback_unit,
            search_only_rows: counts.search_only,
            awaits_undo: counts.rollback_unit > 0,
        }
    }
}
