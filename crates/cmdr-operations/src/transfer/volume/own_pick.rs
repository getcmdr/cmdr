//! A merge child bound for a ` (N)` name this same operation handed out: how the walk finds out, and
//! what becomes of the child.
//!
//! Two picked folders can merge into one. The second is listed after the first was given a number,
//! which may be on the destination already, or on its way, or never get there. `DETAILS.md`, "A pick
//! steps past the numbers the other incoming items have".

use std::sync::Arc;

use super::super::super::conflict::{
    ClashKind, IncomingItem, apply_to_all_effective, resolution_for_clash, resolution_onto_own_landing,
};
use super::super::super::types::{ConflictResolution, DestinationEntry, SkipCause};
use super::super::super::unique_name::{ClaimedNames, VolumePick};
use super::conflict::ResolvedConflict;
use super::merge_ctx::MergeCtx;
use super::naming::pick_a_name;
use super::transfer_error::{PathedVolumeError, failed_path_text};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::Volume;

/// What an item about to land in a folder meets at its name.
pub(super) enum Met {
    /// What the destination showed, if anything.
    Theirs(Option<Box<FileEntry>>),
    /// A name this operation handed out, whether or not its bytes are there yet. ❗ No entry goes
    /// with it: nothing about it was read off the destination, so ❌ nothing may be compared,
    /// asked, or cleared there. [`resolve_own_pick`] settles it.
    OwnPick(VolumePick),
}

/// What stands at `path` for an item about to land there: `seen`, what the destination showed, or
/// the pick of this operation that holds the name. A folder meeting a folder's pick is no clash:
/// they merge, as folders do.
pub(super) async fn met_at(
    claimed: &ClaimedNames,
    path: &AppPath,
    seen: Option<FileEntry>,
    lands_as_a_folder: bool,
) -> Met {
    let seen = seen.map(Box::new);
    match claimed.picked_on_volume(path).await {
        Some(pick) if pick.is_directory && lands_as_a_folder => Met::Theirs(seen),
        // An entry in another Unicode form than the pick's stands beside it: the person's own.
        Some(pick) if seen.is_some() && *pick.path != *path => Met::Theirs(seen),
        Some(pick) => Met::OwnPick(pick),
        None => Met::Theirs(seen),
    }
}

/// Settles a merge child that meets a name this operation handed out ([`Met::OwnPick`]), as
/// `conflict.rs::resolve_volume_conflict` settles one that meets an entry of the operation's own:
/// Rename keeps both, everything else skips the child without a question. ❗ Whatever stands at the
/// name is never asked about, replaced, or cleared: the pick may not have landed, and by now it may
/// be somebody else's file, which the pick's own landing refuses.
pub(super) async fn resolve_own_pick(
    ctx: &MergeCtx<'_>,
    source_app: &AppPath,
    source_is_directory: bool,
    dest_volume: &Arc<dyn Volume>,
    pick: &VolumePick,
) -> Result<Option<ResolvedConflict>, PathedVolumeError> {
    let kind = ClashKind::of(
        IncomingItem::of_directory_flag(source_is_directory),
        Some(pick.is_directory),
    );
    let latched = apply_to_all_effective(&ctx.apply_to_all.lock_ignore_poison(), kind);
    let at = LogPrivate::path(&*pick.path);
    let resolution = resolution_for_clash(latched, ctx.config.conflict_resolution, kind, at);
    let mut resolution = resolution_onto_own_landing(resolution, at);
    // A reviewed batch has its say, as in the resolver.
    if let Some(targets) = ctx.state.expected_targets.as_deref() {
        resolution = targets.gate_on(&**dest_volume, &pick.path, resolution).await;
    }
    if resolution == ConflictResolution::Rename {
        let unique = pick_a_name(ctx.state, dest_volume, &pick.path, source_is_directory).await?;
        return Ok(Some(ResolvedConflict::at_a_pick(unique)));
    }
    let destination = if pick.is_directory {
        DestinationEntry::Folder
    } else {
        DestinationEntry::File
    };
    let met = SkipCause::Conflict {
        destination,
        destination_size: None,
    };
    ctx.state.skips.record(failed_path_text(source_app), met);
    Ok(None)
}

#[cfg(test)]
#[path = "own_pick_tests.rs"]
mod tests;
