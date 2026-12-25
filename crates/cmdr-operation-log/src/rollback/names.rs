//! Whose item sits at a name while a rename is undone. A batch hands names on
//! (`a → b, b → c`), and a folder's row has neither size nor date to know it by, so a name
//! alone can't say which item is there. The batch's own rows can. `DETAILS.md` § "A name the
//! batch handed on".

use std::collections::HashSet;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::name_fold::normalize_for_comparison;
use cmdr_fs::volume::VolumeError;

use super::super::store::RollbackUnit;
use super::super::types::{EntryType, OpKind, SkipReason};
use super::live_roots::LiveRoots;
use super::page::GivenBack;
use super::runner::VolumeLookup;
use super::target::removal_target;
use super::{ItemResult, SnapshotVerdict, verify_snapshot};

/// Two spellings of one name share it, as they do in the plan that ordered the batch
/// (`crates/cmdr-operations/src/rename/bulk/plan.rs`).
fn key(path: &AppPath) -> String {
    normalize_for_comparison(&path.wire())
}

/// Whether what sits at `unit`'s new name is the item that had it first (`given_back`), so ❌ not
/// `unit`'s. A folder has only the rows to go by. A file must look like that item: version 0.65
/// called one back that was gone when another was at its old name.
pub(super) async fn is_given_back(
    unit: &RollbackUnit,
    given_back: Option<&GivenBack>,
    live_roots: &mut LiveRoots<'_>,
    volumes: &dyn VolumeLookup,
) -> bool {
    // Written down while its rotation was under way (`Rotations::settle`).
    if unit.rollback_skip_reason == Some(SkipReason::AlreadyGone) {
        return true;
    }
    let Some(first) = given_back else {
        return false;
    };
    if let Some((volume_id, path)) = &first.left {
        let (Ok(path), Some(volume)) = (live_roots.place(volume_id, path.clone()), volumes.get(volume_id)) else {
            return false;
        };
        if !matches!(volume.get_metadata(&path).await, Err(VolumeError::NotFound(_))) {
            return false;
        }
    }
    if unit.entry_type == EntryType::Dir {
        return true;
    }
    let (volume_id, path) = removal_target(unit);
    let Some(volume) = volumes.get(volume_id) else {
        return false;
    };
    volume.get_metadata(path).await.is_ok_and(|there| {
        verify_snapshot(first.size, first.mtime, there.size, there.modified_at) == SnapshotVerdict::Match
    })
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
