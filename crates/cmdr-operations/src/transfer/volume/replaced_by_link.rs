//! The question every Overwrite on a volume asks before anything goes: is the incoming item a link
//! that leads to what it would replace? `../../removal/replace.rs` holds the rule and why.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{EntryKind, Volume};

use super::super::super::conflict_compare::native_path;
use super::super::super::removal::{Replacing, replacing_locally, replacing_on_one_volume};
use super::super::super::state::WriteOperationState;
use super::super::super::types::SkipCause;
use super::super::volume_outage::through_outages;
use super::link_carry::share_one_namespace;
use super::transfer_error::{AtPath, PathedVolumeError};

/// Why an Overwrite of `place` by `source` leaves both sides, or `None` when it goes ahead. Counts
/// the skip's reason for the completion; the caller names the item.
///
/// A link that leads somewhere on another server can't lead to `place`, so that asks nothing.
pub(super) async fn overwrite_keeps_both(
    state: &Arc<WriteOperationState>,
    (source_volume, source): (&Arc<dyn Volume>, &AppPath),
    (dest_volume, place): (&Arc<dyn Volume>, &AppPath),
) -> Result<Option<SkipCause>, PathedVolumeError> {
    if !share_one_namespace(source_volume, dest_volume) {
        return Ok(None);
    }
    let kind = through_outages(state, &[source_volume], || async {
        source_volume.entry_kind(source).await.at_source(source)
    })
    .await?;
    if kind != EntryKind::Symlink {
        return Ok(None);
    }
    let replacing = if Arc::ptr_eq(source_volume, dest_volume) && source_volume.local_path().is_none() {
        through_outages(state, &[source_volume], || async {
            replacing_on_one_volume(&**source_volume, source, place)
                .await
                .at_source(source)
        })
        .await?
    } else {
        match (
            on_this_machine(source_volume, source),
            on_this_machine(dest_volume, place),
        ) {
            (Some(link), Some(place)) => {
                let looked = state.scope().host().runtime();
                let looked = looked.spawn_blocking(move || replacing_locally(&link, &place)).await;
                looked.unwrap_or(Replacing::CantTell)
            }
            _ => Replacing::CantTell,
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
    state.skip_counts.note(Some(reason), 1);
    Ok(Some(cause))
}

/// `path` as this machine opens it: a folder on it, or a share it mounted while Cmdr talks to the
/// server itself, whose root is the mount's.
fn on_this_machine(volume: &Arc<dyn Volume>, path: &AppPath) -> Option<std::path::PathBuf> {
    match volume.local_path() {
        Some(_) => native_path(volume, path),
        None => crate::wire_paths::os_key_under(volume.root(), path),
    }
}

/// A link landing on what it leads to, through every volume engine.
#[cfg(test)]
#[path = "replaced_by_link_tests.rs"]
mod tests;
