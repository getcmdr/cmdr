//! A run's start: everything it refuses before it is queued, and its spawn.
//!
//! The refusals are the engine's last line of defence, not the plan's checks
//! (the app's `cmdr-sync` guards run first and say more): two roots where one
//! is or holds the other on the same storage, a side that takes writes in a root
//! a route serves (a zip, a repo's `.git`, a restic snapshot) or can't take any, a step whose path leaves its root, a trash on a side with none,
//! and the person's home folder. Each refuses the WHOLE run with the typed error
//! the single-verb starts already use, so nothing half-starts.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, Namer, PathArithmetic as _, RelativeAppPath, respelled_text};
use cmdr_fs::file_identity::FileId;
use cmdr_fs::volume::{EntryKind, RealPath, Volume, VolumeError, WriteAccess};
use cmdr_operation_log::types::Initiator;

use super::super::event_sinks::OperationEventSink;
use super::super::manager::{OperationDescriptor, OperationSummaryText};
use super::super::routed_writes::RoutedAway;
use super::super::share_links::{WayIn, way_into_parts_of};
use super::super::summary::volume_location;
use super::super::target_binding::ExpectedTargets;
use super::super::transfer::volume::{
    PathRole, failed_path_text, map_volume_error, share_one_namespace, unregistered_volume_error,
};
use super::super::twin_names::shared_names;
use super::super::types::{HomeFolderAction, ReadOnlySide, RollbackSupport, WriteOperationError, WriteOperationType};
use super::parts::Parts;
use super::plan::{CopyBatch, CopyItem, DeleteItem, DeleteVia, Plan};
use super::run::drive;
use super::{SyncDeleteHow, SyncRun, SyncSide, SyncStarted, SyncStep, root_of, volume_id_of};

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
    /// ([`WriteOperationError::DestinationInsideSource`]), a side that takes writes in a root a
    /// route serves ([`WriteOperationError::ReadOnlyDevice`]), one that takes writes and can't ([`WriteOperationError::DestinationNotWritable`]), a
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
        // Each root where its share answers now (`serving_root.rs`): one folder under two spellings
        // is an overlap the check below has to see.
        run.left_root = self.serving_root(&run.left_volume_id).await.place(run.left_root);
        run.right_root = self.serving_root(&run.right_volume_id).await.place(run.right_root);
        // Before a side's volume is taken: this may put a share's direct connection in its place.
        for side in [SyncSide::Left, SyncSide::Right] {
            self.settle_hidden_links(&mut run, side).await?;
        }
        // ❗ Asked of the drives, before a route takes a side's place: an archive can't say where
        // it really is, and a mirror onto the folder it's in would delete it.
        let left = self.sync_drive(&run, SyncSide::Left).await?;
        let right = self.sync_drive(&run, SyncSide::Right).await?;
        refuse_overlapping_roots(&run, &left, &right).await?;
        let left = self.serving_volume(&run, SyncSide::Left).await?;
        let right = self.serving_volume(&run, SyncSide::Right).await?;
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
        // Either folder can gain, lose, and replace files.
        let footprint = crate::manager::Footprint::changing(vec![
            crate::manager::place_on(&*left, &run.left_root),
            crate::manager::place_on(&*right, &run.right_root),
        ]);
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::Sync,
            lanes,
            volume_ids,
            summary: OperationSummaryText {
                // The folders, ❌ not the drives they're on: a run on one of them would read as if
                // the whole disk were being synchronized.
                source: Some(volume_location(&*left, &run.left_root)),
                destination: Some(volume_location(&*right, &run.right_root)),
                items: None,
            },
            footprint,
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
            operation_id,
            part_operation_ids,
        })
    }

    /// The volume that serves `side`'s folder, as the comparison read it: an archive's insides, a
    /// repo's `.git` trees, or a restic snapshot are the route's, and the drive underneath finds
    /// none of their entries. A side the run writes to is refused there, and so is any root whose
    /// route couldn't be asked.
    async fn serving_volume(&self, run: &SyncRun, side: SyncSide) -> Result<Arc<dyn Volume>, WriteOperationError> {
        let root = root_of(run, side);
        // For a folder, so the archive's own path is its top folder, ❌ never the file.
        let volumes = self.host().volumes();
        let resolved = volumes.resolve_folder(volume_id_of(run, side), root).await;
        let (undecided, volume) = (resolved.unconfirmed.is_some(), resolved.volume.clone());
        if (undecided || writes_on(run, side))
            && let Some(routed) = RoutedAway::of(resolved, root)
        {
            return Err(routed.transfer_refusal(ReadOnlySide::Destination));
        }
        match volume {
            Some(volume) => Ok(volume),
            None => self.sync_drive(run, side).await,
        }
    }

    /// The volume that holds `side`'s folder, or the refusal for an unregistered one. Plain
    /// `get`: what a route serves is [`Self::serving_volume`]'s.
    async fn sync_drive(&self, run: &SyncRun, side: SyncSide) -> Result<Arc<dyn Volume>, WriteOperationError> {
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
        // Every folder on the way to a delete, each once: a link among them leads it to a file that
        // may be meant to stay, and one to the folder beside it only shows against that one.
        let mut folders: Vec<AppPathBuf> = Vec::new();
        let mut seen = HashSet::new();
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
            let own = matches!(target, super::TargetExpectation::Directory).then_some(&*path);
            let mut at = own.or(path.parent());
            while let Some(folder) = at.filter(|folder| **folder != *root && seen.insert((*folder).to_owned())) {
                folders.push(folder.to_owned());
                at = folder.parent();
            }
        }
        let way = way_into_parts_of(self.host(), volume_id_of(run, side), &folders, run.accept_hidden_links).await?;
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

    /// The side-level refusals: a side that takes writes and can't, a trash where there is none, and the home folder.
    async fn refuse_unsafe_sides(
        &self,
        run: &SyncRun,
        plan: &Plan,
        volumes: [&Arc<dyn Volume>; 2],
    ) -> Result<(), WriteOperationError> {
        for (side, volume) in [SyncSide::Left, SyncSide::Right].into_iter().zip(volumes) {
            let volume_id = volume_id_of(run, side);
            let root = root_of(run, side);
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
    Ok(Plan::new(deletes, batches))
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
    // As each volume's rows spell it: a phone's `/DCIM` and `mtp://…/DCIM` are one folder.
    let left_root = left.listing_path(&run.left_root);
    let right_root = right.listing_path(&run.right_root);
    let ends = [(&**left, &*left_root), (&**right, &*right_root)];
    let [real_left, real_right] = [where_it_really_is(ends[0]).await, where_it_really_is(ends[1]).await];
    let unsure = real_left.is_none() || real_right.is_none();
    let real_left = real_left.as_deref().unwrap_or(&left_root);
    let real_right = real_right.as_deref().unwrap_or(&right_root);
    if roots_overlap(&left_root, &right_root)
        || roots_overlap(real_left, real_right)
        || (unsure && may_overlap_unseen(ends, removes_anything(run)).await?)
    {
        return Err(WriteOperationError::DestinationInsideSource {
            source: failed_path_text(&run.left_root),
            destination: failed_path_text(&run.right_root),
        });
    }
    Ok(())
}

/// A run's root, and the drive it's on.
type End<'a> = (&'a dyn Volume, &'a AppPath);

/// The root with its links resolved, as far up as there's something to ask about: a folder inside an
/// archive is nothing to the drive, while the archive's own path is. `None` where the drive can't
/// say where a path leads.
async fn where_it_really_is((drive, root): End<'_>) -> Option<AppPathBuf> {
    let mut above = Some(root);
    while let Some(at) = above {
        match drive.resolved_path(at).await {
            RealPath::At(real) => return Some(root.rebase(at, &real).unwrap_or_else(|| root.to_owned())),
            RealPath::NotThere => above = at.parent(),
            RealPath::CantSay => return None,
        }
    }
    Some(root.to_owned())
}

/// Whether the roots may be one folder, or one inside the other, on a drive that names no place for a
/// link's end (SMB, NFS).
///
/// - No link on the way to either: they're where they say. The nodes aren't asked, since a share
///   spanning filesystems repeats the numbers.
/// - One root's node on the way to the other: they overlap.
/// - Otherwise a root behind a link may still sit deep in the other one, and nothing here says
///   whether it does. A run that `removes` something is refused for it, since what it removes may
///   be the other side's only copy; one that only copies goes on.
///
/// # Errors
///
/// The connection went before the drive could say, so the run waits for it to be back.
async fn may_overlap_unseen([left, right]: [End<'_>; 2], removes: bool) -> Result<bool, WriteOperationError> {
    let (by_left, by_right) = (link_on_the_way(left).await?, link_on_the_way(right).await?);
    if by_left == LinkOnTheWay::No && by_right == LinkOnTheWay::No {
        return Ok(false);
    }
    let (left, right) = (nodes_up_from(left).await, nodes_up_from(right).await);
    let reaches = |root: &[Option<FileId>], chain: &[Option<FileId>]| {
        root.first().is_some_and(|node| node.is_some() && chain.contains(node))
    };
    Ok(reaches(&left, &right)
        || reaches(&right, &left)
        || (removes && (by_left == LinkOnTheWay::Yes || by_right == LinkOnTheWay::Yes)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkOnTheWay {
    Yes,
    No,
    /// The drive can't tell a link from a folder, or wouldn't say.
    Untold,
}

/// Whether the root, or a folder on the way to it, is a link.
///
/// ❗ A connection that went is no answer, ❌ never `Untold`: a drive that does tell links apart
/// would then let through a run that removes things, on a link it never got to name.
async fn link_on_the_way((drive, root): End<'_>) -> Result<LinkOnTheWay, WriteOperationError> {
    let unless_cut_off = |at: &AppPath, error: VolumeError| match error.transport_fault() {
        Some(_) => Err(map_volume_error(&failed_path_text(at), PathRole::Source, error)),
        None => Ok(LinkOnTheWay::Untold),
    };
    let mut answer = match drive.tells_links_apart().await {
        Ok(true) => LinkOnTheWay::No,
        Ok(false) => LinkOnTheWay::Untold,
        Err(error) => unless_cut_off(root, error)?,
    };
    for at in std::iter::successors(Some(root), |at| at.parent()) {
        match drive.entry_kind(at).await {
            Ok(EntryKind::Symlink) => return Ok(LinkOnTheWay::Yes),
            Ok(EntryKind::File | EntryKind::Directory) | Err(VolumeError::NotFound(_)) => {}
            Err(error) => answer = unless_cut_off(at, error)?,
        }
    }
    Ok(answer)
}

/// The node the root reaches, then each folder's above it.
async fn nodes_up_from((drive, root): End<'_>) -> Vec<Option<FileId>> {
    let mut nodes = Vec::new();
    for at in std::iter::successors(Some(root), |at| at.parent()) {
        nodes.push(drive.reached_node(at).await);
    }
    nodes
}

fn removes_anything(run: &SyncRun) -> bool {
    run.steps.iter().any(|step| matches!(step, SyncStep::Delete { .. }))
}

/// Whether the run copies or deletes anything on `side`.
fn writes_on(run: &SyncRun, side: SyncSide) -> bool {
    run.steps.iter().any(|step| match step {
        SyncStep::Copy { from, .. } => *from != side,
        SyncStep::Delete { side: at, .. } => *at == side,
    })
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
