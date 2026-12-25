//! The run's half of "a sync never deletes recursively": a folder delete that
//! removes the folder only once it's empty, and a type replacement as one unit
//! (its removal waits on its copies having something to land, its copies on its
//! place being empty), and one item to the OS trash. `crates/cmdr-operations/DETAILS.md` § "Synchronize".

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;
use futures_util::FutureExt as _;

use super::super::super::carry::holds_something;
use super::super::super::state::WriteOperationState;
use super::super::super::target_binding::TargetExpectation;
use super::super::super::transfer::volume::{OtherCopies, copy_would_land_nothing};
use super::super::super::types::{SourceItemOutcome, WriteOperationError, WriteOperationPhase};
use super::super::part_sink::PartSink;
use super::super::plan::Replacement;
use super::{CopyBatch, DeleteItem, DeleteVia, Ending, Plan, Runner};

impl Runner {
    /// The replacements that would land nothing, each with why the old entry stays:
    /// no copy among theirs (they may have none at all) still has its reviewed
    /// source (`Drift`), or none that does would land anything
    /// (`copy_would_land_nothing`'s reason). `Err` ends the run before anything goes:
    /// a cancel, or a link or folder that can't be read, so its copy would stop too.
    pub(super) async fn replacements_held_back(&self, plan: &Plan) -> Result<HashMap<AppPathBuf, SkipReason>, Ending> {
        let units: HashSet<&AppPathBuf> = plan.all_deletes().filter_map(|d| d.replacement.as_ref()).collect();
        let mut held = HashMap::new();
        for unit in units {
            if let Some(why) = self
                .why_it_lands_nothing(plan.all_batches(), unit, OtherCopies::StillToCome)
                .await?
            {
                held.insert(unit.clone(), why);
            }
        }
        Ok(held)
    }

    /// Why none of the copies among `batches` into the place `unit` held would land anything, or
    /// `None` at the first that would. `others` says whether the run's plain copies are done.
    ///
    /// The folder around the place is looked at first: a link's question makes a scratch link beside
    /// the old entry, ❌ never in a folder that isn't the reviewed one any more.
    pub(super) async fn why_it_lands_nothing(
        &self,
        batches: impl Iterator<Item = &CopyBatch>,
        unit: &AppPathBuf,
        others: OtherCopies,
    ) -> Result<Option<SkipReason>, Ending> {
        let mut why = SkipReason::Drift;
        for batch in batches {
            let (source, dest) = (self.volume(batch.from), self.volume(batch.from.other()));
            let state = self.state_writing_to(batch.from.other());
            let into_the_place = batch.items.iter().filter(|i| i.replacement.as_ref() == Some(unit));
            if into_the_place.clone().next().is_some()
                && let Err(why) = self.stands_in_its_folder(batch.from.other(), unit).await
            {
                return Ok(Some(why));
            }
            for item in into_the_place {
                if self.state.stop_or_park_async().await {
                    return Err(Ending::Cancelled);
                }
                if !item.source_holds(&**source).await {
                    let (_, reason) = no_longer_held(&**source, &item.source).await;
                    if reason != SkipReason::Drift {
                        why = reason;
                    }
                    continue;
                }
                match copy_would_land_nothing(&state, source, &item.source, dest, unit, &item.landing, others).await {
                    Ok(Some(reason)) => why = reason,
                    Ok(None) => return Ok(None),
                    Err(WriteOperationError::Cancelled { .. }) => return Err(Ending::Cancelled),
                    Err(error) => return Err(Ending::Failed(error)),
                }
            }
        }
        Ok(Some(why))
    }

    /// Runs `replacements` one after the other, and answers what ends the run, if anything does.
    /// `held` names the ones that would land nothing, each with why.
    ///
    /// Each is asked again as its turn comes: the run may have copied for hours since the start, and
    /// a link may lead somewhere else by now, or its target be gone. One that leads nowhere yet may
    /// lead into what a later replacement brings (`Headers` into a new `Versions/Current`), so it's
    /// asked once more after the others.
    pub(super) async fn replace_each(
        &mut self,
        replacements: &[Replacement],
        held: &HashMap<AppPathBuf, SkipReason>,
    ) -> Option<Ending> {
        let mut replaced = 0;
        let mut waiting = Vec::new();
        for unit in replacements {
            if self.state.stop_or_park_async().await {
                return Some(Ending::Cancelled);
            }
            let why = match held.get(&unit.place) {
                Some(why) => Some(*why),
                None => match self.lands_nothing_now(unit).await {
                    Ok(Some(why @ (SkipReason::BrokenLink | SkipReason::UnverifiablePrecondition))) => {
                        waiting.push((unit, why, replaced));
                        continue;
                    }
                    Ok(why) => why,
                    Err(ending) => return Some(ending),
                },
            };
            replaced += usize::from(why.is_none());
            if let Some(ending) = self.replace_or_leave(unit, held, why).await {
                return Some(ending);
            }
        }
        for (unit, why, replaced_then) in waiting {
            if self.state.stop_or_park_async().await {
                return Some(Ending::Cancelled);
            }
            let why = if replaced == replaced_then {
                Some(why)
            } else {
                match self.lands_nothing_now(unit).await {
                    Ok(why) => why,
                    Err(ending) => return Some(ending),
                }
            };
            replaced += usize::from(why.is_none());
            if let Some(ending) = self.replace_or_leave(unit, held, why).await {
                return Some(ending);
            }
        }
        None
    }

    /// Replaces the old entry of `unit`, or leaves it for `why`.
    async fn replace_or_leave(
        &mut self,
        unit: &Replacement,
        held: &HashMap<AppPathBuf, SkipReason>,
        why: Option<SkipReason>,
    ) -> Option<Ending> {
        match why {
            Some(why) => self.leave_old(unit, why).boxed().await,
            None => self.replace(unit, held).boxed().await,
        }
    }

    /// Why the copies of `unit` would land nothing, with the run's plain copies in place.
    async fn lands_nothing_now(&self, unit: &Replacement) -> Result<Option<SkipReason>, Ending> {
        self.why_it_lands_nothing(unit.batches.iter(), &unit.place, OtherCopies::Landed)
            .boxed()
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
                if holds_something(&**volume, &item.path, &error).await {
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

/// Whether a source that no longer holds is gone, and the reason that goes with it:
/// "changed" and "gone" read differently.
pub(super) async fn no_longer_held(volume: &dyn Volume, source: &AppPath) -> (bool, SkipReason) {
    if volume.exists(source).await {
        return (false, SkipReason::Drift);
    }
    // A server whose stat follows links finds nothing at one whose target is gone,
    // while the link itself still stands.
    match volume.entry_kind(source).await {
        Ok(EntryKind::Symlink) => (false, SkipReason::BrokenLink),
        _ => (true, SkipReason::Drift),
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

/// The phase a delete reports under.
pub(super) fn phase_of(item: &DeleteItem) -> WriteOperationPhase {
    match item.via {
        DeleteVia::Trash => WriteOperationPhase::Trashing,
        DeleteVia::Permanent | DeleteVia::Aside { .. } => WriteOperationPhase::Deleting,
    }
}
