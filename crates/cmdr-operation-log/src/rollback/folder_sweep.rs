//! The folder rows a reversal holds back until what's inside them is dealt with, and the sweep
//! that then takes them deepest first. `DETAILS.md` § "Streaming + ordering".
//!
//! The sweep comes after every file, with one exception: a move whose names depended on each
//! other (`a → b, b → c`, `cmdr-operations`' batch renames that copy). `b` going home finds the
//! folder `a` landed as still standing on that name, so the folders on the way are swept first
//! ([`HeldFolders::in_the_way_of`]).

use std::collections::HashSet;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};

use super::super::store::{OperationRow, RollbackUnit};
use super::super::types::{OpKind, OperationId};
use super::super::writer::OperationLogWriter;
use super::bookkeeping::RunAcc;
use super::in_use::{InUseWaits, reverse_with_retries};
use super::last_try::LastTry;
use super::originals::OriginalChecks;
use super::runner::{ProgressStand, RollbackRunner, VolumeLookup};
use super::target::stored_depth;
use super::{ItemResult, ROLLBACK_PAGE, credits_progress, is_created_in_place};

/// The folder rows streamed so far, waiting for their sweep.
pub(super) struct HeldFolders {
    kind: OpKind,
    units: Vec<RollbackUnit>,
    /// Where the folders the operation made stand, for a look per file with no walk of `units`.
    made: HashSet<AppPathBuf>,
}

impl HeldFolders {
    pub(super) fn of(kind: OpKind) -> Self {
        Self {
            kind,
            units: Vec::new(),
            made: HashSet::new(),
        }
    }

    pub(super) fn hold(&mut self, unit: RollbackUnit) {
        // Only a move puts an item back where a later one of the same operation landed.
        if self.kind == OpKind::Move && is_created_in_place(&unit) {
            self.made.insert(unit.source_path.clone());
        }
        self.units.push(unit);
    }

    /// The held folders standing where `unit` goes back to, deepest first: the topmost folder
    /// this operation made at that path or above it, with everything held under it. Their
    /// contents are through already: they landed after `unit` did, and the rows stream newest
    /// first.
    pub(super) fn in_the_way_of(&mut self, unit: &RollbackUnit) -> Vec<RollbackUnit> {
        if self.made.is_empty() {
            return Vec::new();
        }
        let mut topmost = None;
        let mut at = Some(&*unit.source_path);
        while let Some(path) = at {
            if self.made.contains(path) {
                topmost = Some(path.to_owned());
            }
            at = path.parent();
        }
        let Some(topmost) = topmost else {
            return Vec::new();
        };
        let (in_the_way, rest) = std::mem::take(&mut self.units).into_iter().partition(|held| {
            held.source_volume_id == unit.source_volume_id
                && is_created_in_place(held)
                && held.source_path.starts_with(&topmost)
        });
        self.units = rest;
        self.made.retain(|path| !path.starts_with(&topmost));
        deepest_first(in_the_way)
    }

    /// Everything still held, deepest first.
    pub(super) fn rest(self) -> Vec<RollbackUnit> {
        deepest_first(self.units)
    }
}

/// A child folder before its parent.
fn deepest_first(mut units: Vec<RollbackUnit>) -> Vec<RollbackUnit> {
    units.sort_by_key(|unit| std::cmp::Reverse(stored_depth(&unit.source_path)));
    units
}

/// What a sweep reverses its folders with.
pub(super) struct FolderSweep<'a> {
    pub(super) volumes: &'a dyn VolumeLookup,
    pub(super) writer: &'a OperationLogWriter,
    pub(super) original: &'a OperationRow,
    pub(super) inverse_op_id: &'a OperationId,
    pub(super) runner: &'a dyn RollbackRunner,
    /// The waiting the run's folders have left, apart from its files'.
    pub(super) waits: InUseWaits,
}

impl FolderSweep<'_> {
    /// Reverses `folders` in the order given, answering whether a stop ended it.
    ///
    /// A trashed or moved folder is a unit here too (a big trash can put 100,000 of them in one
    /// sweep), so the sweep parks on a pause BEFORE each item is verified, as the file loop does,
    /// polls the stop, and credits each folder unit on the bar. It flushes every
    /// `ROLLBACK_PAGE` units, as the file loop does per page: a sweep dropped mid-way (pause,
    /// then quit) must leave what it put back durable, or the next launch's reconcile reads
    /// "nothing came back" and resets the op to rollbackable.
    #[must_use]
    pub(super) async fn run(
        &mut self,
        folders: &[RollbackUnit],
        originals: &mut OriginalChecks<'_>,
        stand: &mut ProgressStand,
        acc: &mut RunAcc,
    ) -> bool {
        let kind = self.original.kind;
        for (swept, unit) in folders.iter().enumerate() {
            if swept > 0 && swept % ROLLBACK_PAGE as usize == 0 {
                acc.flush(self.writer, self.inverse_op_id, &self.original.operation_id());
            }
            if self.runner.should_stop() {
                return true;
            }
            self.runner.wait_while_paused().await;
            if self.runner.should_stop() {
                return true;
            }
            let credits = credits_progress(kind, unit);
            if credits {
                stand.announce(self.runner, Some(unit));
            }
            let last_try = &mut LastTry::default();
            let result = reverse_with_retries(
                self.volumes,
                self.runner,
                kind,
                unit,
                originals,
                last_try,
                &mut self.waits,
            )
            .await;
            // As in the file loop: a skip that coincides with a stop IS the stop, so it
            // records nothing (no held-back folder with a stored reason).
            if matches!(result, ItemResult::Skipped(_)) && self.runner.should_stop() {
                return true;
            }
            if credits {
                stand.credit(unit);
            }
            acc.record(unit, result);
        }
        false
    }
}
