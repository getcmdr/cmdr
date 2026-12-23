//! The run's half of "a sync never deletes recursively": a folder delete that
//! removes the folder only once it's empty, and a type replacement as one unit
//! (its removal waits on its copies having something to land, its copies on its
//! place being empty), and one item to the OS trash. `crates/cmdr-operations/DETAILS.md` § "Synchronize".

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

use super::super::super::state::WriteOperationState;
use super::super::super::target_binding::TargetExpectation;
use super::super::super::transfer::volume::leaves_out_a_broken_link;
use super::super::super::types::{SourceItemOutcome, WriteOperationError, WriteOperationPhase};
use super::super::part_sink::PartSink;
use super::{CopyItem, DeleteItem, Plan, Runner, SyncSide};

impl Runner {
    /// The replacements that would land nothing, each with why the old entry stays:
    /// no copy among theirs (they may have none at all) still has its reviewed
    /// source (`Drift`), or each that does is a link whose target is gone, which the
    /// copy leaves out (`NoContent`). `None` when cancelled.
    pub(super) async fn replacements_held_back(&self, plan: &Plan) -> Option<HashMap<AppPathBuf, SkipReason>> {
        let units: HashSet<&AppPathBuf> = plan.deletes.iter().filter_map(|d| d.replacement.as_ref()).collect();
        let mut held = HashMap::new();
        for unit in units {
            let mut lands = false;
            let mut why = SkipReason::Drift;
            for batch in &plan.batches {
                for item in batch.items.iter().filter(|i| i.replacement.as_ref() == Some(unit)) {
                    if self.state.stop_or_park_async().await {
                        return None;
                    }
                    if !item.source_holds(&**self.volume(batch.from)).await {
                        continue;
                    }
                    if self.lands_nothing(batch.from, item, unit).await {
                        why = SkipReason::NoContent;
                        continue;
                    }
                    lands = true;
                    break;
                }
                if lands {
                    break;
                }
            }
            if !lands {
                held.insert(unit.clone(), why);
            }
        }
        Some(held)
    }

    /// Whether `item`, copied into the place `unit` held, is a link the copy would
    /// leave out: clearing the place for it would cost the old entry for nothing.
    async fn lands_nothing(&self, from: SyncSide, item: &CopyItem, unit: &AppPathBuf) -> bool {
        // The folder the replaced entry sits in, which is there as long as it is.
        let Some(folder) = unit.parent().filter(|_| !item.fingerprint.is_directory()) else {
            return false;
        };
        leaves_out_a_broken_link(
            &self.state,
            self.volume(from),
            &item.source,
            self.volume(from.other()),
            folder,
        )
        .await
    }

    /// The replaced places that are empty now: their copies may land.
    pub(super) async fn replacements_cleared(&self, plan: &Plan) -> HashSet<AppPathBuf> {
        let mut cleared = HashSet::new();
        for batch in &plan.batches {
            let dest_volume = self.volume(batch.from.other());
            for unit in batch.items.iter().filter_map(|i| i.replacement.as_ref()) {
                if cleared.contains(unit) {
                    continue;
                }
                if matches!(
                    TargetExpectation::read(&**dest_volume, unit).await,
                    Ok(TargetExpectation::Absent)
                ) {
                    cleared.insert(unit.clone());
                }
            }
        }
        cleared
    }

    /// A folder delete: the folder goes only if it's empty now, by the volume's
    /// non-recursive delete (`Volume::delete_directory`, which every backend
    /// refuses for a folder holding anything). A folder still holding something
    /// is kept and reported so (`DirNotEmpty`), never a failure: what's in it is
    /// either new since the review, never named by the plan, or a child the run
    /// left. The empty folder holds nothing to trash or set aside, so the route
    /// doesn't apply, and nothing is journaled.
    pub(super) async fn remove_empty_folder(
        &mut self,
        volume: &Arc<dyn Volume>,
        item: &DeleteItem,
        phase: WriteOperationPhase,
    ) {
        match volume.delete_directory(&item.path, None).await {
            Ok(()) | Err(VolumeError::NotFound(_)) => {
                self.settle_unrun(&item.path, SourceItemOutcome::Done, true, None, item.size, phase);
            }
            // A backend that can't remove a folder by itself leaves it, kept.
            Err(VolumeError::NotSupported) => {
                self.settle_unrun(
                    &item.path,
                    SourceItemOutcome::Skipped,
                    false,
                    Some(SkipReason::UnverifiablePrecondition),
                    item.size,
                    phase,
                );
            }
            Err(error) => {
                // Kept when it holds something: the backend's own class, or a
                // listing that still finds an entry. ❌ Never the message's words.
                let holds = matches!(error, VolumeError::HoldsUnlistedItems(_))
                    || error.os_class() == Some(cmdr_fs::os_error::OsErrorClass::NotEmpty)
                    || volume
                        .list_directory(&item.path, None)
                        .await
                        .is_ok_and(|entries| !entries.is_empty());
                if holds {
                    self.settle_unrun(
                        &item.path,
                        SourceItemOutcome::Skipped,
                        false,
                        Some(SkipReason::DirNotEmpty),
                        item.size,
                        phase,
                    );
                } else {
                    log::warn!(
                        target: "sync",
                        "sync {}: an empty folder wouldn't go: {}",
                        self.id,
                        cmdr_fs::log_error::LogError(&error)
                    );
                    self.settle_unrun(&item.path, SourceItemOutcome::Failed, false, None, item.size, phase);
                }
            }
        }
    }
}

/// One item to the OS trash, on the blocking pool (`trashItemAtURL` blocks).
#[cfg(not(target_family = "wasm"))]
pub(super) async fn trash_one(
    part: &Arc<WriteOperationState>,
    sink: Arc<PartSink>,
    operation_id: &str,
    path: std::path::PathBuf,
) -> Result<(), WriteOperationError> {
    let runtime = part.scope().host().runtime();
    let state = Arc::clone(part);
    let operation_id = operation_id.to_string();
    let shown = crate::wire_paths::engine_text(&path);
    runtime
        .spawn_blocking(move || {
            crate::delete::trash::trash_files_with_progress(
                &*sink,
                &operation_id,
                &state,
                &[path],
                None,
                crate::delete::trash::FinderFallback::Off,
            )
        })
        .await
        .unwrap_or_else(|_| {
            Err(WriteOperationError::IoError {
                path: shown,
                message: "the trash stopped before it answered".into(),
            })
        })
}

/// The browser build has no OS trash; the start refused any trash step.
#[cfg(target_family = "wasm")]
pub(super) async fn trash_one(
    _part: &Arc<WriteOperationState>,
    _sink: Arc<PartSink>,
    _operation_id: &str,
    path: std::path::PathBuf,
) -> Result<(), WriteOperationError> {
    Err(WriteOperationError::TrashNotSupported {
        path: crate::wire_paths::engine_text(&path),
    })
}
