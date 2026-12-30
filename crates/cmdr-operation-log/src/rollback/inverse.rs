//! The per-item inverse acts: recheck one journaled item against its snapshot and
//! its restore target, and only when both hold hand the decided act to the runner
//! (`DETAILS.md` § "The two data-safety guards"). Each is an
//! `async fn(volumes, runner, unit) -> ItemResult`, reached through one `match` on
//! [`InverseAction`] in [`reverse_item`].
//!
//! **Data-safety-critical**: every act here fails safe. Drift, an unverifiable
//! precondition, an occupied target, or a gone original is a SKIP, never an act.

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use super::super::store::RollbackUnit;
use super::super::types::{EntryType, OpKind, SkipReason};
use super::came_home::{End, home_with_its_copy, remove_moved_copy};
use super::copy_links::LinksSinceCopy;
use super::last_try::{LastTry, WaitingCopy};
use super::originals::{OriginalChecks, PackedOriginals, original_stays};
use super::target::{missing_item, removal_target, vanished_item};
use super::{
    ActRefusal, InverseAct, InverseAction, ItemResult, RollbackRunner, SnapshotVerdict, VolumeLookup,
    is_created_in_place, is_self_collision, item_action, restore_attributes, restore_original, restore_tags,
    verify_snapshot,
};

/// Reverse one item: derive the inverse action, recheck against the snapshot, and
/// (only if it verifies AND the target is clear) hand the decided act to the
/// runner. Every read here goes through the `Volume` trait, so local and remote
/// verify uniformly. `last_try` is what an earlier try saw of the item, when one met
/// something that held it.
pub(super) async fn reverse_item(
    volumes: &dyn VolumeLookup,
    runner: &dyn RollbackRunner,
    kind: OpKind,
    unit: &RollbackUnit,
    originals: &mut OriginalChecks<'_>,
    last_try: &mut LastTry,
) -> ItemResult {
    let Some(action) = item_action(kind, unit.entry_type, is_created_in_place(unit)) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    match action {
        InverseAction::RemoveFileIfUnchanged => {
            remove_file_if_unchanged(volumes, runner, unit, Redundant::Always, last_try).await
        }
        InverseAction::RemoveCopyIfOriginalStays => {
            let redundant = Redundant::WhileItsOriginalStays(&mut originals.links);
            remove_file_if_unchanged(volumes, runner, unit, redundant, last_try).await
        }
        InverseAction::RemoveArchiveIfOriginalsStay => {
            let redundant = Redundant::WhileEveryOriginalStays(originals.packed);
            remove_file_if_unchanged(volumes, runner, unit, redundant, last_try).await
        }
        InverseAction::RemoveDirIfEmpty => remove_dir_if_empty(volumes, runner, unit, &mut originals.links).await,
        InverseAction::RestoreMove => restore_move(volumes, runner, kind, unit, &mut originals.links, last_try).await,
        InverseAction::RestoreTags => restore_tags(volumes, runner, unit).await,
        InverseAction::RestoreAttributes => restore_attributes(volumes, runner, unit).await,
        InverseAction::RestoreOriginal => restore_original(volumes, runner, unit).await,
    }
}

/// What must hold beyond the file's own snapshot before a removal takes it.
enum Redundant<'a> {
    /// Nothing: the operation made the file from nothing (a new file).
    Always,
    /// A copy: its original is still where it was copied from.
    WhileItsOriginalStays(&'a mut LinksSinceCopy),
    /// A compress's archive: every original it packed is still in place.
    WhileEveryOriginalStays(PackedOriginals<'a>),
}

/// Remove the file a removal inverse targets, once it verifies against its snapshot and
/// `redundant` holds. The originals are checked after the file verifies, so one already
/// gone stays an idempotent no-op whatever happened to its originals.
async fn remove_file_if_unchanged(
    volumes: &dyn VolumeLookup,
    runner: &dyn RollbackRunner,
    unit: &RollbackUnit,
    redundant: Redundant<'_>,
    last_try: &mut LastTry,
) -> ItemResult {
    let (vol_id, app) = removal_target(unit);
    let Some(volume) = volumes.get(vol_id) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    let live = match landed_file_unchanged(&*volume, app, unit).await {
        Ok(entry) => entry,
        Err(left) => return left,
    };
    if !last_try.saw_the_same(&live) {
        return ItemResult::Skipped(SkipReason::Drift);
    }
    // Checking a big compress's originals can take minutes, long enough for someone to
    // add to the archive, so its own check runs again right before the act.
    let recheck = matches!(redundant, Redundant::WhileEveryOriginalStays(_));
    let kept = match redundant {
        Redundant::Always => Ok(()),
        Redundant::WhileItsOriginalStays(links) => original_stays(volumes, unit, &live, runner, links).await,
        Redundant::WhileEveryOriginalStays(packed) => packed.stay(volumes, runner).await,
    };
    if let Err(reason) = kept {
        return ItemResult::Skipped(reason);
    }
    if recheck && let Err(left) = landed_file_unchanged(&*volume, app, unit).await {
        return left;
    }
    let removed = runner
        .perform(InverseAct::RemoveFile {
            volume: &volume,
            path: app,
        })
        .await;
    removal_verdict(removed, &*volume, app)
}

/// The live entry at `app`, once it's proven to be what `unit`'s operation landed there,
/// unchanged; else what the undo records for it. ❗ A phone answers a plain stat from a listing up to
/// five seconds old, so the file itself is asked.
async fn landed_file_unchanged(
    volume: &dyn Volume,
    app: &AppPath,
    unit: &RollbackUnit,
) -> Result<FileEntry, ItemResult> {
    let live = match volume.fresh_metadata(app).await {
        Ok(entry) => entry,
        // Already gone ⇒ the desired end state already holds (idempotent), as long
        // as the volume still reaches the path.
        Err(VolumeError::NotFound(_)) => return Err(missing_item(&[(volume, app)])),
        Err(e) => return Err(ItemResult::Skipped(SkipReason::of_refusal(&e))),
    };
    // It must be the very node the op landed, when the op recorded which: a file
    // saved over the copy since can share its size and date.
    landed_node_holds(volume, app, unit)
        .await
        .map_err(ItemResult::Skipped)?;
    match verify_snapshot(unit.size, unit.mtime, live.size, live.modified_at) {
        SnapshotVerdict::Match => Ok(live),
        SnapshotVerdict::Drift => Err(ItemResult::Skipped(SkipReason::Drift)),
        SnapshotVerdict::Unverifiable => Err(ItemResult::Skipped(SkipReason::UnverifiablePrecondition)),
    }
}

/// The verdict on a removal the planner decided: a file verified unchanged, or a
/// directory verified empty.
fn removal_verdict(removed: Result<(), ActRefusal>, volume: &dyn Volume, path: &AppPath) -> ItemResult {
    match removed {
        Ok(()) => ItemResult::Reversed,
        Err(ActRefusal::Volume(VolumeError::NotFound(_))) => missing_item(&[(volume, path)]),
        Err(ActRefusal::Locked) => ItemResult::Skipped(SkipReason::Locked),
        // Only an attributes write, a move back, or an edit's undo answers these; a removal that
        // did would have changed nothing.
        Err(
            ActRefusal::NotTheCheckedItem
            | ActRefusal::NoOriginal
            | ActRefusal::MovedCopyStays(_)
            | ActRefusal::MovedCopyWaits(_)
            | ActRefusal::MovedCopyHoldsMore,
        ) => ItemResult::Skipped(SkipReason::Drift),
        Err(ActRefusal::Volume(e)) => ItemResult::Skipped(SkipReason::of_refusal(&e)),
    }
}

async fn remove_dir_if_empty(
    volumes: &dyn VolumeLookup,
    runner: &dyn RollbackRunner,
    unit: &RollbackUnit,
    links: &mut LinksSinceCopy,
) -> ItemResult {
    let (vol_id, app) = removal_target(unit);
    let Some(volume) = volumes.get(vol_id) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    if !volume.exists(app).await {
        // Already removed ⇒ idempotent no-op, as long as the volume still reaches
        // the path.
        return missing_item(&[(&*volume, app)]);
    }
    if let Err(skip) = landed_node_holds(&*volume, app, unit).await {
        return ItemResult::Skipped(skip);
    }
    if let Err(skip) = links.reach_the_folder_made(runner, (vol_id, &*volume), app).await {
        return ItemResult::Skipped(skip);
    }
    // Only remove a directory the undo created if it's still empty — a file added
    // since must not be swept away. A `seq DESC` stream removes the dir's own
    // (unchanged) contents first, so a genuinely-restored tree is empty here.
    match volume.list_directory(app, None).await {
        Ok(entries) if entries.is_empty() => {
            let removed = runner
                .perform(InverseAct::RemoveDir {
                    volume: &volume,
                    path: app,
                })
                .await;
            removal_verdict(removed, &*volume, app)
        }
        Ok(_) => ItemResult::Skipped(SkipReason::DirNotEmpty),
        Err(e) => ItemResult::Skipped(SkipReason::of_refusal(&e)),
    }
}

/// Whether the entry at `path` is still the node `unit`'s operation landed there,
/// for a row that recorded which. A row with no identity (written before the journal
/// kept one, or landed where no stable identity exists) holds: it keeps the snapshot
/// check alone. Every inverse asks this before it acts on what landed, so an identity
/// on a row is never ignored.
///
/// A different node is [`SkipReason::Drift`]: someone else's item under the recorded
/// name. A volume that can't say, or a stat that fails, proves nothing, so it fails
/// safe too. One `lstat`, never a walk.
async fn landed_node_holds(volume: &dyn Volume, path: &AppPath, unit: &RollbackUnit) -> Result<(), SkipReason> {
    let Some(recorded) = unit.dest_identity else {
        return Ok(());
    };
    match volume.node_identity(path).await {
        Ok(Some(live)) if live == recorded => Ok(()),
        Ok(Some(_)) => Err(SkipReason::Drift),
        Ok(None) => Err(SkipReason::UnverifiablePrecondition),
        Err(e) => Err(SkipReason::of_refusal(&e)),
    }
}

/// The verdict on an item to move back that isn't where the op left it (`sides`: there, then
/// home).
async fn gone_from_where_it_landed(sides: [(&dyn Volume, &AppPath); 2]) -> ItemResult {
    let [_, (home, home_path)] = sides;
    match home.get_metadata(home_path).await {
        Ok(_) => missing_item(&sides),
        Err(VolumeError::NotFound(_)) => vanished_item(&sides),
        Err(e) => ItemResult::Skipped(SkipReason::of_refusal(&e)),
    }
}

/// [`gone_from_where_it_landed`] for an item whose new name the undo already gave back to the
/// batch's item that had it first (`store::name_given_back`), whatever sits there.
pub(super) async fn moved_on(volumes: &dyn VolumeLookup, unit: &RollbackUnit) -> ItemResult {
    let (Some(from_id), Some(from_path)) = (&unit.dest_volume_id, &unit.dest_path) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    let (Some(from), Some(to)) = (volumes.get(from_id), volumes.get(&unit.source_volume_id)) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    gone_from_where_it_landed([(&*from, from_path), (&*to, &unit.source_path)]).await
}

async fn restore_move(
    volumes: &dyn VolumeLookup,
    runner: &dyn RollbackRunner,
    kind: OpKind,
    unit: &RollbackUnit,
    links: &mut LinksSinceCopy,
    last_try: &mut LastTry,
) -> ItemResult {
    if !unit.awaits_reversal() {
        return ItemResult::Skipped(SkipReason::Failed);
    }
    // Restore moves the item back FROM where it landed (dest) TO its original
    // (source). Both must be present in the row (move/trash/rename all record a
    // dest); a row without one is a journal shape bug — skip safe.
    let (Some(from_vol_id), Some(from_path)) = (&unit.dest_volume_id, &unit.dest_path) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    let to_vol_id = &unit.source_volume_id;
    let to_path = &unit.source_path;

    let Some(from_volume) = volumes.get(from_vol_id) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    let Some(to_volume) = volumes.get(to_vol_id) else {
        return ItemResult::Skipped(SkipReason::Failed);
    };
    let (from_app, to_app): (&AppPath, &AppPath) = (from_path, to_path);
    // Either side refusing a path means the same thing `missing_item` guards: a
    // root that no longer reaches it.
    let sides = [(&*from_volume, from_app), (&*to_volume, to_app)];

    // The thing to move back must still be where the op left it.
    let from_entry = match from_volume.get_metadata(from_app).await {
        Ok(e) => e,
        // Gone from there. Whether that's an undo already done depends on the other side:
        // back home (an earlier undo, Finder's Put Back) is the end state we wanted; absent
        // from home too (trash emptied, deleted since) means nothing came back, and the
        // undo must say so rather than credit a restore that never happened.
        Err(VolumeError::NotFound(_)) => return gone_from_where_it_landed(sides).await,
        Err(e) => return ItemResult::Skipped(SkipReason::of_refusal(&e)),
    };
    // An earlier try brought the file home and couldn't remove this copy, or the move stopped before
    // its original went. With nothing at home
    // any more, this copy is the only one left, so the whole move runs again.
    if let Some(record) = last_try.came_home.or(unit.came_home)
        && !matches!(to_volume.get_metadata(to_app).await, Err(VolumeError::NotFound(_)))
    {
        let [moved, home] = [(&from_volume, from_app), (&to_volume, to_app)].map(|(volume, path)| End { volume, path });
        let node = landed_node_holds(&*from_volume, from_app, unit).await;
        match (
            node,
            verify_snapshot(unit.size, unit.mtime, from_entry.size, from_entry.modified_at),
        ) {
            (Ok(()), SnapshotVerdict::Match) => {}
            (Err(SkipReason::Drift), _) | (Ok(()), SnapshotVerdict::Drift) => {
                return ItemResult::Skipped(SkipReason::MovedCopyChanged);
            }
            _ => return ItemResult::Skipped(SkipReason::BothKept),
        }
        // A record of this very try's own round: the retry comes right behind the copy home.
        let on_the_spot = last_try.came_home.is_some();
        return remove_moved_copy(runner, unit, &record, moved, home, links, on_the_spot).await;
    }
    // It must be the very node the op left there, when the op recorded which: the
    // Trash gives a freed name to the next item trashed under it, and a folder's
    // recheck below is existence alone.
    if let Err(skip) = landed_node_holds(&*from_volume, from_app, unit).await {
        return ItemResult::Skipped(skip);
    }
    // For a file, verify it hasn't changed since the op (dirs: existence only —
    // a subtree isn't cheaply verifiable, so existence + a clear target is the
    // contract). Drift / unverifiable ⇒ skip.
    if unit.entry_type == EntryType::File {
        match verify_snapshot(unit.size, unit.mtime, from_entry.size, from_entry.modified_at) {
            SnapshotVerdict::Match => {}
            SnapshotVerdict::Drift => return ItemResult::Skipped(SkipReason::Drift),
            SnapshotVerdict::Unverifiable => return ItemResult::Skipped(SkipReason::UnverifiablePrecondition),
        }
    }

    // Pinned non-destructive policy: never overwrite the restore target. If it's
    // occupied by a DIFFERENT entry, skip. A self-collision (a case-insensitive
    // volume answering for the target spelling with the very entry we're
    // restoring) is not a real collision, so restoring over it is safe: `force`
    // lets the same-entry rename land where the volume reports the target "exists".
    let same_volume = from_vol_id == to_vol_id;
    let mut force = false;
    // Where one rename carries a folder, the one that landed is the item itself. Elsewhere the
    // move made it, empty, and it comes home by being made there again.
    let is_directory = unit.entry_type == EntryType::Dir;
    let remade = is_directory && !(same_volume && runner.one_rename_carries(&from_volume, from_app, to_app).await);
    if let Ok(occupant) = to_volume.get_metadata(to_app).await {
        if is_self_collision(&*to_volume, same_volume, from_app, to_app, &from_entry, &occupant).await {
            force = true;
        } else if kind == OpKind::Move && remade {
            let [moved, home] =
                [(&from_volume, from_app), (&to_volume, to_app)].map(|(volume, path)| End { volume, path });
            return give_way_to_home(runner, unit, moved, home, links).await;
        } else {
            return ItemResult::Skipped(SkipReason::RestoreTargetOccupied);
        }
    }
    // A link in the place of a folder on the way home would take the item to wherever it leads.
    let beside = same_volume.then_some(from_app);
    if let Err(reason) = links.lead_home(runner, (to_vol_id, &*to_volume), to_app, beside).await {
        return ItemResult::Skipped(reason);
    }

    // A folder where a FILE landed is somebody else's. A listing calls a link to a folder one too.
    if !same_volume && from_entry.is_directory && !from_entry.is_symlink && !is_directory {
        return ItemResult::Skipped(SkipReason::Failed);
    }
    // Only an EMPTY folder is remade on a row of its own; one with files comes home with them,
    // each on its own row. So one with something in it now holds something this operation didn't
    // put there, and it stays. Asked before the act, which makes the folders above its home.
    if remade && let Err(reason) = still_the_empty_folder(runner, &*from_volume, from_app, unit, links).await {
        return ItemResult::Skipped(reason);
    }
    match runner
        .perform(InverseAct::Restore {
            from: &from_volume,
            from_path: from_app,
            to: &to_volume,
            to_path: to_app,
            same_volume,
            force,
            is_directory,
            moved_copy_may_wait: last_try.may_wait,
        })
        .await
    {
        Ok(()) => ItemResult::Reversed,
        // The bytes are home; only the copy they came from stayed. Remembered, so that a
        // retry or the next undo removes only that.
        Err(ActRefusal::MovedCopyStays(half)) => home_with_its_copy(last_try, &half),
        // As it stands, the file is at both places. `home_group.rs` takes it from here.
        Err(ActRefusal::MovedCopyWaits(half)) => {
            last_try.waiting = Some(WaitingCopy {
                from: from_volume,
                home: to_volume,
                half,
            });
            ItemResult::Skipped(SkipReason::MovedCopyStays)
        }
        Err(ActRefusal::Volume(VolumeError::AlreadyExists(_))) => {
            ItemResult::Skipped(SkipReason::RestoreTargetOccupied)
        }
        Err(ActRefusal::Volume(VolumeError::NotFound(_))) => missing_item(&sides),
        Err(ActRefusal::Volume(e)) => ItemResult::Skipped(SkipReason::of_refusal(&e)),
        Err(
            ActRefusal::Locked
            | ActRefusal::NotTheCheckedItem
            | ActRefusal::NoOriginal
            | ActRefusal::MovedCopyHoldsMore,
        ) => ItemResult::Skipped(SkipReason::Failed),
    }
}

/// `Ok` while the folder at `path` is the one `unit`'s move landed, with nothing in it.
async fn still_the_empty_folder(
    runner: &dyn RollbackRunner,
    volume: &dyn Volume,
    path: &AppPath,
    unit: &RollbackUnit,
    links: &mut LinksSinceCopy,
) -> Result<(), SkipReason> {
    // A row that names its node was checked against it already.
    if unit.dest_identity.is_none() {
        let volume_id = removal_target(unit).0;
        links.reach_the_folder_made(runner, (volume_id, volume), path).await?;
    }
    match volume.list_directory(path, None).await {
        Ok(entries) if entries.is_empty() => Ok(()),
        Ok(_) => Err(SkipReason::DirNotEmpty),
        Err(e) => Err(SkipReason::of_refusal(&e)),
    }
}

/// A folder a move made, whose home is taken. By a folder, which a file's undo made on its way in, or the
/// person did: then an empty one here has nothing left to bring, and goes. Anything else at home,
/// or a folder here with something in it, leaves both as they are.
async fn give_way_to_home(
    runner: &dyn RollbackRunner,
    unit: &RollbackUnit,
    moved: End<'_>,
    home: End<'_>,
    links: &mut LinksSinceCopy,
) -> ItemResult {
    let occupied = ItemResult::Skipped(SkipReason::RestoreTargetOccupied);
    if !matches!(home.volume.entry_kind(home.path).await, Ok(EntryKind::Directory)) {
        return occupied;
    }
    // A link made since can lead home to this very folder.
    let node = moved.volume.node_identity(moved.path).await.ok().flatten();
    if node.is_some() && node == home.volume.node_identity(home.path).await.ok().flatten() {
        return occupied;
    }
    match still_the_empty_folder(runner, &**moved.volume, moved.path, unit, links).await {
        Ok(()) => {}
        Err(SkipReason::DirNotEmpty) => return occupied,
        Err(reason) => return ItemResult::Skipped(reason),
    }
    let removed = runner
        .perform(InverseAct::RemoveDir {
            volume: moved.volume,
            path: moved.path,
        })
        .await;
    removal_verdict(removed, &**moved.volume, moved.path)
}
