//! The question every Overwrite on a volume asks before anything goes: is the incoming item a link
//! that leads to what it would replace? `../../removal/replace.rs` holds the rule and why.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{EntryKind, Volume};

use super::super::super::conflict_compare::native_path;
use super::super::super::removal::{
    Replacing, landing_locally, landing_on_volume, replacing_locally, replacing_on_one_volume,
};
use super::super::super::state::WriteOperationState;
use super::super::super::types::SkipCause;
use super::super::volume_outage::through_outages;
use super::link_carry::share_one_namespace;
use super::transfer_error::{AtPath, PathedVolumeError};

/// Why an Overwrite of `place` by `source` leaves both sides, or `None` when it goes ahead. Counts
/// the skip's reason for the completion; the caller names the item.
///
/// A link that leads somewhere on another server can't lead to `place` from there, so only one that
/// lands as the link, with `lands_with_target`, is asked about: where it leads once it stands here.
pub(super) async fn overwrite_keeps_both(
    state: &Arc<WriteOperationState>,
    (source_volume, source, lands_with_target): (&Arc<dyn Volume>, &AppPath, Option<&Path>),
    dest: (&Arc<dyn Volume>, &AppPath),
) -> Result<Option<SkipCause>, PathedVolumeError> {
    let (dest_volume, place) = dest;
    let replacing = if share_one_namespace(source_volume, dest_volume) {
        where_it_is(state, (source_volume, source), dest).await?
    } else {
        match lands_with_target {
            Some(target) => where_it_lands(state, target, dest).await?,
            None => Replacing::Unrelated,
        }
    };
    let Some((cause, reason)) = replacing.kept_both() else {
        return Ok(None);
    };
    log::info!(
        target: "conflict_resolution",
        "Overwrite: keeping {}, since the incoming link leads to it or can't be followed ({reason:?})",
        LogPrivate::path(place)
    );
    state.skip_counts.note_kept_both(source, reason);
    Ok(Some(cause))
}

/// Where the item leads from where it is now: `place`'s volume, or this machine, holds both.
async fn where_it_is(
    state: &Arc<WriteOperationState>,
    (source_volume, source): (&Arc<dyn Volume>, &AppPath),
    (dest_volume, place): (&Arc<dyn Volume>, &AppPath),
) -> Result<Replacing, PathedVolumeError> {
    let kind = through_outages(state, &[source_volume], || async {
        source_volume.entry_kind(source).await.at_source(source)
    })
    .await?;
    if kind != EntryKind::Symlink {
        return Ok(Replacing::Unrelated);
    }
    if Arc::ptr_eq(source_volume, dest_volume) && source_volume.local_path().is_none() {
        through_outages(state, &[source_volume], || async {
            replacing_on_one_volume(&**source_volume, source, place)
                .await
                .at_source(source)
        })
        .await
    } else {
        match (
            on_this_machine(source_volume, source),
            on_this_machine(dest_volume, place),
        ) {
            (Some(link), Some(place)) => Ok(look(state, move || replacing_locally(&link, &place)).await),
            _ => Ok(Replacing::CantTell),
        }
    }
}

/// Where a link to `target` leads once it stands at `place`: one out of an archive, a backup, or
/// another server says nothing about this side until then.
async fn where_it_lands(
    state: &Arc<WriteOperationState>,
    target: &Path,
    (dest_volume, place): (&Arc<dyn Volume>, &AppPath),
) -> Result<Replacing, PathedVolumeError> {
    if let Some(place) = on_this_machine(dest_volume, place) {
        let target = target.to_owned();
        return Ok(look(state, move || landing_locally(&target, &place)).await);
    }
    through_outages(state, &[dest_volume], || async {
        landing_on_volume(&**dest_volume, target, place)
            .await
            .at_destination(place)
    })
    .await
}

/// Runs a look at this machine's disk off the async threads.
async fn look(state: &WriteOperationState, look: impl FnOnce() -> Replacing + Send + 'static) -> Replacing {
    let looked = state.scope().host().runtime().spawn_blocking(look).await;
    looked.unwrap_or(Replacing::CantTell)
}

/// `path` as this machine opens it: a folder on it, or a share it mounted while Cmdr talks to the
/// server itself, whose root is the mount's. `None` for a server this machine doesn't mount.
fn on_this_machine(volume: &Arc<dyn Volume>, path: &AppPath) -> Option<PathBuf> {
    match volume.local_path() {
        Some(_) => native_path(volume, path),
        None if volume.paths_are_os_visible() => crate::wire_paths::os_key_under(volume.root(), path),
        None => None,
    }
}

/// A link landing on what it leads to, through every volume engine.
#[cfg(test)]
#[path = "replaced_by_link_tests.rs"]
mod tests;
