//! Is a move about to land an item on itself, by another route?
//!
//! One folder can sit behind two volumes: a share Finder mounted beside Cmdr's own connection to
//! it, or two connections to one server. `item_identity.rs::is_the_same_item` can't see that, so a
//! cut pasted where it already was met "itself" as a clash, and an Overwrite landed the copy over
//! the original and then removed "the original": the only one.
//!
//! No path, id, or date settles it across two protocols, so the server does: an empty scratch file
//! goes into the destination's folder, and the source's folder is asked for it.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::super::state::WriteOperationState;
use super::super::staged_write::{StagedWrite, WriteStaging};
use super::super::volume_outage::through_outages;
use super::transfer_error::{AtPath, PathedVolumeError};

/// Whether the folder holding `source` is the one holding `dest`, on two volumes. Asked only by a
/// move that met an entry at `dest`, and once per pair of folders ([`crate::same_places`]).
///
/// ❗ An unanswerable look fails the item, ❌ never counts as "another place". A destination folder
/// that takes no new file is the exception: nothing can land in it either, and a folder further
/// down that does take them asks for itself.
pub(super) async fn is_one_place(
    state: &Arc<WriteOperationState>,
    (source_volume, source): (&Arc<dyn Volume>, &AppPath),
    (dest_volume, dest): (&Arc<dyn Volume>, &AppPath),
) -> Result<bool, PathedVolumeError> {
    if !state.same_places.asks() || Arc::ptr_eq(source_volume, dest_volume) {
        return Ok(false);
    }
    let (Some(source_folder), Some(dest_folder)) = (source.parent(), dest.parent()) else {
        return Ok(false);
    };
    if let Some(answer) = state.same_places.known(source_folder, dest_folder) {
        return Ok(answer);
    }

    let Some(same) = ask_the_server(state, (source_volume, source_folder), (dest_volume, dest)).await? else {
        return Ok(false);
    };
    if same {
        log::info!(
            target: "conflict_resolution",
            "Move: {} already is where it's going, by another route, so it stays",
            LogPrivate::path(source)
        );
    }
    state.same_places.note(source_folder, dest_folder, same);
    Ok(same)
}

/// [`is_one_place`] asked again right now, for an original that's about to go because of the copy at
/// `dest`: a folder may have become a link since the first answer, and one volume can hold one folder at
/// two places. `None` when nothing can tell.
pub(super) async fn is_one_place_right_now(
    state: &Arc<WriteOperationState>,
    (source_volume, source): (&Arc<dyn Volume>, &AppPath),
    dest: (&Arc<dyn Volume>, &AppPath),
) -> Option<bool> {
    let asked = ask_the_server(state, (source_volume, source.parent()?), dest).await;
    asked.ok().flatten()
}

/// Whether `source_folder` shows a scratch file put beside `dest`. `None` where that folder takes none.
async fn ask_the_server(
    state: &Arc<WriteOperationState>,
    (source_volume, source_folder): (&Arc<dyn Volume>, &AppPath),
    (dest_volume, dest): (&Arc<dyn Volume>, &AppPath),
) -> Result<Option<bool>, PathedVolumeError> {
    let announced = state.scope().host().announce_app_on(&**dest_volume, dest);
    let probe = StagedWrite::begin(state, &**dest_volume, announced, WriteStaging::Stage);
    let answer = match through_outages(state, &[dest_volume], || put_down(dest_volume, probe.target_app())).await {
        Ok(true) => look_for(state, source_volume, source_folder, probe.target_app())
            .await
            .map(Some),
        Ok(false) => Ok(None),
        Err(e) => Err(e),
    };
    probe.abandon(dest_volume).await;
    answer
}

/// Puts the scratch file at `probe`. `false` where the folder takes no new file.
async fn put_down(volume: &Arc<dyn Volume>, probe: &AppPath) -> Result<bool, PathedVolumeError> {
    match volume.create_file(probe, b"").await {
        // Nobody else mints this name, so one that's taken is ours, from before a drop.
        Ok(()) | Err(VolumeError::AlreadyExists(_)) => Ok(true),
        Err(VolumeError::PermissionDenied { .. } | VolumeError::ReadOnly(_) | VolumeError::NotSupported) => Ok(false),
        Err(e) => Err(e).at_destination(probe),
    }
}

/// Whether `folder` on the source's volume shows the scratch file.
async fn look_for(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    folder: &AppPath,
    probe: &AppPath,
) -> Result<bool, PathedVolumeError> {
    let Some(seen_there) = beside(folder, probe) else {
        return Ok(false);
    };
    through_outages(state, &[volume], || async {
        match volume.entry_kind(&seen_there).await {
            Ok(_) => Ok(true),
            Err(VolumeError::NotFound(_)) => Ok(false),
            Err(e) => Err(e).at_source(folder),
        }
    })
    .await
}

/// `probe`'s name in `folder`.
fn beside(folder: &AppPath, probe: &AppPath) -> Option<AppPathBuf> {
    folder.to_canonical().ok()?.join(probe.file_name()?).ok()
}
