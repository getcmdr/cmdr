//! Whose item sits at a name while a rename is undone. A batch hands names on
//! (`a → b, b → c`), and a folder's row has neither size nor date to know it by, so a name
//! alone can't say which item is there. The batch's own rows can. `DETAILS.md` § "A name the
//! batch handed on".

use std::collections::HashSet;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::name_fold::normalize_for_comparison;

use super::super::store::RollbackUnit;
use super::super::types::{OpKind, SkipReason};
use super::ItemResult;

/// Two spellings of one name share it, as they do in the plan that ordered the batch
/// (`crates/cmdr-operations/src/rename/bulk/plan.rs`).
pub(super) fn key(path: &AppPath) -> String {
    normalize_for_comparison(&path.wire())
}

/// The names whose item this run couldn't take back, so it still sits there.
#[derive(Default)]
pub(super) struct StayedNames {
    keys: HashSet<String>,
}

impl StayedNames {
    /// `result` of undoing `unit`, corrected: an item found neither at its new name nor,
    /// since another that stayed holds it, at its old one is gone, ❌ not home already.
    pub(super) fn judge(&mut self, kind: OpKind, unit: &RollbackUnit, result: ItemResult) -> ItemResult {
        if kind != OpKind::Rename {
            return result;
        }
        match result {
            ItemResult::Skipped(SkipReason::AlreadyGone) if self.keys.contains(&key(&unit.source_path)) => {
                ItemResult::Skipped(SkipReason::Vanished)
            }
            ItemResult::Skipped(reason) if !reason.counts_as_reversed() && reason != SkipReason::Vanished => {
                if let Some(dest) = &unit.dest_path {
                    self.keys.insert(key(dest));
                }
                result
            }
            _ => result,
        }
    }
}
