//! A run's start: everything it refuses before it is queued, and its spawn.
//!
//! The refusals are the engine's last line of defence, not the plan's checks
//! (the app's `cmdr-sync` guards run first and say more): two roots where one
//! is or holds the other on the same storage, a root a route serves
//! (inside a zip, a repo's `.git`, a restic snapshot), a side that takes writes
//! and can't, a step whose path leaves its root, a trash on a side with none,
//! and the person's home folder. Each refuses the WHOLE run with the typed error
//! the single-verb starts already use, so nothing half-starts.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, Namer, PathArithmetic as _, RelativeAppPath, respelled_text};
use cmdr_fs::volume::{Volume, WriteAccess};
use cmdr_operation_log::types::Initiator;

use super::super::event_sinks::OperationEventSink;
use super::super::manager::{OperationDescriptor, OperationSummaryText};
use super::super::routed_writes::first_routed;
use super::super::share_links::{WayIn, way_into};
use super::super::target_binding::ExpectedTargets;
use super::super::transfer::volume::{PathRole, failed_path_text, share_one_namespace, unregistered_volume_error};
use super::super::twin_names::shared_names;
use super::super::types::{HomeFolderAction, ReadOnlySide, RollbackSupport, WriteOperationError, WriteOperationType};
use super::parts::{PartKind, Parts};
use super::plan::{CopyBatch, CopyItem, DeleteItem, DeleteVia, Plan};
use super::run::drive;
use super::{SyncDeleteHow, SyncRun, SyncSide, SyncStarted, SyncStep, root_of, volume_id_of};

/// How many of a side's folders its start asks about: the first one that's still a folder settles
/// it, so this many leave room for some gone since the review.
const FOLDERS_ASKED_ABOUT: usize = 32;

impl crate::Operations {
    /// Starts a synchronize run: the reviewed `run`'s deletes, then its copies,
    /// as ONE managed operation over both folders' lanes (`synchronize.rs`).
    ///
    /// Every item is re-checked right before it acts, against what the plan saw:
    /// a copy's source against its fingerprint and its landing against its
    /// expectation, a delete's item against its expectation. A mismatch skips that
    /// item (`source_item_done` with its typed `skip_reason`) and the run
    /// goes on. One terminal event and one `write-settled` end it.
    ///
    /// # Errors
    ///
    /// Refuses the whole run before anything is queued: an unregistered volume,
    /// roots where one is or holds the other on the same storage
    /// ([`WriteOperationError::DestinationInsideSource`]), a root a route serves ([`WriteOperationError::ReadOnlyDevice`]), a side that
    /// takes writes and can't ([`WriteOperationError::DestinationNotWritable`]), a
    /// step path that isn't plain names under its root
    /// ([`WriteOperationError::InvalidName`]), a trash on a side with none
    /// ([`WriteOperationError::TrashNotSupported`]), and a delete of the home
    /// folder or a folder holding it ([`WriteOperationError::HomeFolder`]).
    pub async fn start_sync(
        &self,
        events: Arc<dyn OperationEventSink>,
        run: SyncRun,
        initiator: Initiator,
    ) -> Result<SyncStarted, WriteOperationError> {
        let started = self
            .start_sync_unattached(Arc::clone(&events), run.clone(), initiator)
            .await?;
        super::retry::attach(self, &started.operation_id, events, run);
        Ok(started)
    }

    /// [`Self::start_sync`] without the retry recipe: what a retry itself runs.
    pub(super) async fn start_sync_unattached(
        &self,
        events: Arc<dyn OperationEventSink>,
        mut run: SyncRun,
        initiator: Initiator,
    ) -> Result<SyncStarted, WriteOperationError> {
        // Before a side's volume is taken: this may put a share's direct connection in its place.
        for side in [SyncSide::Left, SyncSide::Right] {
            self.settle_hidden_links(&mut run, side).await?;
        }
        let left = self.sync_volume(&run, SyncSide::Left).await?;
        let right = self.sync_volume(&run, SyncSide::Right).await?;
        refuse_overlapping_roots(&run, &left, &right).await?;
        let mut plan = plan_of(&run, |side| match side {
            SyncSide::Left => left.namer(),
            SyncSide::Right => right.namer(),
        })?;
        self.refuse_unsafe_sides(&run, &plan, [&left, &right]).await?;
        for (side, volume) in [(SyncSide::Left, &left), (SyncSide::Right, &right)] {
            let touched = plan.removed_on(side).chain(plan.copied_from(side));
            let shared = shared_names(self.host(), volume.as_ref(), touched).await?;
            plan.mark_shared_names(side, &shared);
        }

        let operation_id = cmdr_operation_log::new_operation_id();
        let parts = Parts::minted(plan.part_order());
        let part_operation_ids = parts.ids();
        let targets = Arc::new(ExpectedTargets::new(plan.copy_landings()));
        let state = Arc::new(
            self.new_operation_state(Duration::from_millis(run.progress_interval_ms))
                .with_expected_targets(targets),
        );
        // Every part inherits it, a copy that replaces a folder among them.
        state.note_hidden_links_accepted(run.accept_hidden_links);

        let mut lanes = vec![left.lane_key()];
        if right.lane_key() != left.lane_key() {
            lanes.push(right.lane_key());
        }
        let mut volume_ids = vec![run.left_volume_id.clone()];
        if run.right_volume_id != run.left_volume_id {
            volume_ids.push(run.right_volume_id.clone());
        }
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::Sync,
            lanes,
            volume_ids,
            summary: OperationSummaryText {
                source: Some(left.name().to_string()),
                destination: Some(right.name().to_string()),
                items: None,
            },
            rollback_support: RollbackSupport::Synchronize,
            preview_id: None,
            reverses: None,
        };

        let op_state = Arc::clone(&state);
        let op_id = operation_id.clone();
        let settle_volume = run.left_volume_id.clone();
        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(drive(super::run::Admitted {
                ops,
                events,
                operation_id: op_id,
                state: op_state,
                left,
                right,
                run,
                plan,
                parts,
                initiator,
                settle_volume,
            }))
        };
        self.manager().spawn_managed(descriptor, state, Box::new(deferred));

        Ok(SyncStarted {
            operation_id: operation_id.to_string(),
            part_operation_ids,
        })
    }

    /// The volume `side` runs on, or the refusal for an unregistered one. Plain
    /// `get`: a root a route serves is refused by [`Self::refuse_unsafe_sides`].
    async fn sync_volume(&self, run: &SyncRun, side: SyncSide) -> Result<Arc<dyn Volume>, WriteOperationError> {
        let volume_id = volume_id_of(run, side);
        match self.host().volumes().get(volume_id) {
            Some(volume) => Ok(volume),
            None => {
                let role = match side {
                    SyncSide::Left => PathRole::Source,
                    SyncSide::Right => PathRole::Destination,
                };
                Err(unregistered_volume_error(self.host(), volume_id, &root_of(run, side).wire(), role).await)
            }
        }
    }

    /// Makes sure `side`'s deletes can't go through a link its share hides: over the share's
    /// direct connection, or refused (`share_links.rs`). A side that only loses files lying right
    /// in its root, or gets files replaced, holds no folder to ask about, and goes over the
    /// connection where there can be one.
    async fn settle_hidden_links(&self, run: &mut SyncRun, side: SyncSide) -> Result<(), WriteOperationError> {
        let root = root_of(run, side).clone();
        let mut folders = Vec::new();
        // A file a copy replaces can be a link as much as one a delete takes.
        let replaces = run.steps.iter().any(|step| match step {
            SyncStep::Copy { from, overwrite, .. } => *overwrite && *from != side,
            SyncStep::Delete { side: at, .. } => *at == side,
        });
        for step in &run.steps {
            let SyncStep::Delete { side: at, target, .. } = step else {
                continue;
            };
            if *at != side {
                continue;
            }
            let path = joined(&root, plain_rel_path(step.rel_path())?)?;
            let folder = match (target, path.parent()) {
                (super::TargetExpectation::Directory, _) => path,
                (_, Some(parent)) if *parent != *root => parent.to_owned(),
                _ => continue,
            };
            if !folders.contains(&folder) {
                folders.push(folder);
            }
            if folders.len() == FOLDERS_ASKED_ABOUT {
                break;
            }
        }
        let way = way_into(self.host(), volume_id_of(run, side), &folders, run.accept_hidden_links).await?;
        match (way, side) {
            (WayIn::Direct { volume_id, .. }, SyncSide::Left) => run.left_volume_id = volume_id,
            (WayIn::Direct { volume_id, .. }, SyncSide::Right) => run.right_volume_id = volume_id,
            (WayIn::AsAsked, _) if replaces && !run.accept_hidden_links => {
                let volumes = self.host().volumes();
                volumes.connect_share_soon(volume_id_of(run, side)).await;
            }
            (WayIn::AsAsked, _) => {}
        }
        Ok(())
    }

    /// The side-level refusals: a routed root, a side that takes writes and
    /// can't, a trash where there is none, and the home folder.
    async fn refuse_unsafe_sides(
        &self,
        run: &SyncRun,
        plan: &Plan,
        volumes: [&Arc<dyn Volume>; 2],
    ) -> Result<(), WriteOperationError> {
        for (side, volume) in [SyncSide::Left, SyncSide::Right].into_iter().zip(volumes) {
            let volume_id = volume_id_of(run, side);
            let root = root_of(run, side);
            // A zip, a repo's `.git` trees, or a restic snapshot serve their paths
            // read-only, and the drive underneath would take the writes instead.
            if let Some(routed) = first_routed(self.host(), volume_id, std::slice::from_ref(root)).await {
                return Err(routed.transfer_refusal(ReadOnlySide::Destination));
            }
            if !plan.writes_on(side) {
                continue;
            }
            if let WriteAccess::Unwritable { reason } = volume.write_access_at(root).await {
                return Err(WriteOperationError::DestinationNotWritable {
                    path: failed_path_text(root),
                    reason,
                });
            }
            let removed: Vec<AppPathBuf> = plan.removed_on(side).cloned().collect();
            if let Some(refusal) = self.home_folder_guard(volume_id, &removed, HomeFolderAction::Delete) {
                return Err(refusal);
            }
            if plan.trashes_on(side) && !(volume.has_trash() && volume.local_path().is_some()) {
                return Err(WriteOperationError::TrashNotSupported {
                    path: failed_path_text(root),
                });
            }
        }
        Ok(())
    }
}

/// The run's plan: its steps resolved to paths under their roots, deletes first,
/// copies batched per (direction, destination folder, overwrite) in the order
/// each batch first appears.
///
/// # Errors
///
/// [`WriteOperationError::InvalidName`] for a step path (or set-aside folder)
/// that isn't plain names: empty, `.`, `..`, absolute, or not canonical.
fn plan_of(run: &SyncRun, namer_of: impl Fn(SyncSide) -> Namer) -> Result<Plan, WriteOperationError> {
    let mut deletes = Vec::new();
    let mut batches: Vec<CopyBatch> = Vec::new();
    for step in &run.steps {
        let rel = plain_rel_path(step.rel_path())?;
        match step {
            SyncStep::Delete {
                side,
                how,
                target,
                replacement,
                ..
            } => {
                let root = root_of(run, *side);
                let via = match how {
                    SyncDeleteHow::Trash => DeleteVia::Trash,
                    SyncDeleteHow::Permanent => DeleteVia::Permanent,
                    SyncDeleteHow::MoveAside { folder_rel_path } => {
                        let folder = plain_rel_path(folder_rel_path)?;
                        let aside_root = joined(root, folder)?;
                        let into = match rel.parent() {
                            Some(parent) => joined(&aside_root, parent)?,
                            None => aside_root,
                        };
                        DeleteVia::Aside { into }
                    }
                };
                deletes.push(DeleteItem {
                    side: *side,
                    path: joined(root, rel)?,
                    via,
                    target: target.clone(),
                    size: step.size_hint(),
                    replacement: unit_path(root, replacement.as_deref())?,
                    depth: rel.names().count(),
                    shares_its_name: false,
                });
            }
            SyncStep::Copy {
                from,
                landing_rel_path,
                overwrite,
                source,
                target,
                replacement,
                ..
            } => {
                let to = from.other();
                // As the side it lands on spells its names, which is where the copy puts it
                // and where the target's check looks.
                let landing_rel = landing_of(rel, landing_rel_path.as_deref())?.respelled_for(namer_of(to));
                let dest_parent = match landing_rel.parent() {
                    Some(parent) => joined(root_of(run, to), parent)?,
                    None => root_of(run, to).clone(),
                };
                let item = CopyItem {
                    source: joined(root_of(run, *from), rel)?,
                    landing: joined(root_of(run, to), &landing_rel)?,
                    fingerprint: source.clone(),
                    target: target.clone(),
                    size: step.size_hint(),
                    replacement: unit_path(root_of(run, to), replacement.as_deref())?,
                    shares_its_name: false,
                };
                match batches
                    .iter_mut()
                    .find(|b| b.from == *from && b.overwrite == *overwrite && b.dest_parent == dest_parent)
                {
                    Some(batch) => batch.items.push(item),
                    None => batches.push(CopyBatch {
                        from: *from,
                        overwrite: *overwrite,
                        dest_parent,
                        items: vec![item],
                    }),
                }
            }
        }
    }
    // Every file first, in plan order; then the folders, deepest first, each
    // only once it's empty (`run.rs`). A stable sort keeps the plan's order within.
    deletes.sort_by_key(|d| match d.target {
        super::TargetExpectation::Directory => (1, std::cmp::Reverse(d.depth)),
        _ => (0, std::cmp::Reverse(0)),
    });
    Ok(Plan { deletes, batches })
}

/// The replaced entry's place under `root`, for a step that belongs to a type
/// replacement.
fn unit_path(root: &AppPath, replacement: Option<&str>) -> Result<Option<AppPathBuf>, WriteOperationError> {
    replacement
        .map(|rel| plain_rel_path(rel).and_then(|rel| joined(root, rel)))
        .transpose()
}

/// Refuses a run whose roots are one folder, or one inside the other, on the same
/// storage: the same volume, or two whose paths are both this machine's own
/// (`share_one_namespace`). Compared as given and as they really are
/// (`Volume::resolved_path`), since a root may be reached through a link. Names
/// compare folded (`fold_name`: Unicode form and case), so a case-insensitive
/// volume can't slip `/L` past `/l/sub`; on a case-sensitive one that refuses a
/// pair that differs only in case, the safe mistake. Typed as the copy's own
/// `DestinationInsideSource`: a mirror would delete what it just copied.
async fn refuse_overlapping_roots(
    run: &SyncRun,
    left: &Arc<dyn Volume>,
    right: &Arc<dyn Volume>,
) -> Result<(), WriteOperationError> {
    if run.left_volume_id != run.right_volume_id && !share_one_namespace(left, right) {
        return Ok(());
    }
    let real_left = left.resolved_path(&run.left_root).await;
    let real_right = right.resolved_path(&run.right_root).await;
    let (real_left, real_right) = (
        real_left.as_deref().unwrap_or(&run.left_root),
        real_right.as_deref().unwrap_or(&run.right_root),
    );
    if roots_overlap(&run.left_root, &run.right_root) || roots_overlap(real_left, real_right) {
        return Err(WriteOperationError::DestinationInsideSource {
            source: failed_path_text(&run.left_root),
            destination: failed_path_text(&run.right_root),
        });
    }
    Ok(())
}

/// Whether one path is the other or under it, by root and folded names.
fn roots_overlap(a: &AppPath, b: &AppPath) -> bool {
    use cmdr_fs::name_fold::fold_name;
    a.same_root(b) && a.names().zip(b.names()).all(|(x, y)| fold_name(x) == fold_name(y))
}

/// `text` as names under a root, or the typed refusal: a step never reaches
/// outside its root.
fn plain_rel_path(text: &str) -> Result<&RelativeAppPath, WriteOperationError> {
    match RelativeAppPath::new(text) {
        Ok(rel) if !rel.is_empty() => Ok(rel),
        _ => Err(not_under_its_root(text)),
    }
}

/// Where a copy at `rel` lands: `landing` when given, held to name the same place
/// (the same names, folded, in either side's alphabet), else `rel`. A landing that folds to
/// anything else would steer a copy somewhere the person never reviewed, so it refuses the run.
fn landing_of<'a>(
    rel: &'a RelativeAppPath,
    landing: Option<&'a str>,
) -> Result<&'a RelativeAppPath, WriteOperationError> {
    use cmdr_fs::name_fold::fold_name;
    let Some(text) = landing else {
        return Ok(rel);
    };
    let landing = plain_rel_path(text)?;
    let same_place = landing.names().count() == rel.names().count()
        && landing
            .names()
            .zip(rel.names())
            .all(|(a, b)| fold_name(&respelled_text(a, Namer::Bytes)) == fold_name(&respelled_text(b, Namer::Bytes)));
    if same_place {
        Ok(landing)
    } else {
        Err(not_under_its_root(text))
    }
}

/// `rel` under `root`, by the typed join.
fn joined(root: &AppPath, rel: &RelativeAppPath) -> Result<AppPathBuf, WriteOperationError> {
    root.join_relative(rel).map_err(|_| not_under_its_root(&rel.wire()))
}

fn not_under_its_root(text: &str) -> WriteOperationError {
    WriteOperationError::InvalidName {
        path: text.to_string(),
        message: "a synchronize step names a place under its folder, as plain names".into(),
    }
}

impl CopyItem {
    /// The source and the name the target has for it, when that isn't the source's own: rows pair
    /// by folded name, so `café.txt` may be listed there in another Unicode form or letter case.
    /// ❌ Without it the copy asks for the source's spelling, which the target binding doesn't
    /// know, or which a case-sensitive server takes as a second file.
    pub(super) fn landing_name(&self) -> Option<(AppPathBuf, String)> {
        let landing = self.landing.file_name()?;
        (self.source.file_name() != Some(landing)).then(|| (self.source.clone(), landing.wire().into_owned()))
    }
}

impl Plan {
    /// Each part kind in the order the run first reaches it, with how many
    /// items it plans.
    pub(super) fn part_order(&self) -> Vec<(PartKind, u64)> {
        let mut order: Vec<(PartKind, u64)> = Vec::new();
        let kinds = self
            .deletes
            .iter()
            .map(|d| (d.part_kind(), 1))
            .chain(self.batches.iter().map(|b| {
                let kind = PartKind::Copy {
                    from: b.from,
                    overwrite: b.overwrite,
                };
                (kind, b.items.len() as u64)
            }));
        for (kind, items) in kinds {
            match order.iter_mut().find(|(k, _)| *k == kind) {
                Some((_, planned)) => *planned += items,
                None => order.push((kind, items)),
            }
        }
        order
    }

    /// Every copy's landing and what it held at review time: the run's target
    /// binding (`target_binding.rs`).
    pub(super) fn copy_landings(&self) -> Vec<(AppPathBuf, super::TargetExpectation)> {
        self.batches
            .iter()
            .flat_map(|b| &b.items)
            .map(|item| (item.landing.clone(), item.target.clone()))
            .collect()
    }

    /// Whether the run writes anything on `side`.
    fn writes_on(&self, side: SyncSide) -> bool {
        self.deletes.iter().any(|d| d.side == side) || self.batches.iter().any(|b| b.from.other() == side)
    }

    /// Whether the run trashes anything on `side`.
    fn trashes_on(&self, side: SyncSide) -> bool {
        self.deletes
            .iter()
            .any(|d| d.side == side && matches!(d.via, DeleteVia::Trash))
    }

    /// Marks the steps on `side` whose path is one of `shared`, the names two files share. Two
    /// steps for one such path are one: a path reaches one file.
    fn mark_shared_names(&mut self, side: SyncSide, shared: &HashSet<AppPathBuf>) {
        if shared.is_empty() {
            return;
        }
        let mut met = HashSet::new();
        self.deletes.retain_mut(|item| {
            item.shares_its_name |= item.side == side && shared.contains(&item.path);
            item.side != side || !item.shares_its_name || met.insert(item.path.clone())
        });
        let mut met = HashSet::new();
        for batch in self.batches.iter_mut().filter(|batch| batch.from == side) {
            batch.items.retain_mut(|item| {
                item.shares_its_name = shared.contains(&item.source);
                !item.shares_its_name || met.insert(item.source.clone())
            });
        }
    }

    /// The paths the run copies off `side`.
    fn copied_from(&self, side: SyncSide) -> impl Iterator<Item = &AppPathBuf> {
        (self.batches.iter().filter(move |b| b.from == side)).flat_map(|b| b.items.iter().map(|item| &item.source))
    }

    /// The paths the run removes from `side`.
    fn removed_on(&self, side: SyncSide) -> impl Iterator<Item = &AppPathBuf> {
        self.deletes.iter().filter(move |d| d.side == side).map(|d| &d.path)
    }
}
