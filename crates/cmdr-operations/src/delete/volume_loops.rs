//! Keeps a volume delete out of a link that leads back up its own path, on a share the OS
//! mounted: `crate::mounted_walk`, with what a loop costs a delete. The local walker
//! asks the same in `../scan_walker.rs`.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::dir_read::hidden_loops::{Entering, Place};
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::state::WriteOperationState;
use super::super::types::WriteOperationError;
use super::walker::link_leads_back;
use crate::mounted_walk;
use crate::transfer::volume::{PathRole, failed_path_text, map_volume_error};

/// Where the walk stands in the selected folder at `path`. `None` where listings show their
/// links (a local disk, a backend with no local path): nothing below needs asking.
///
/// # Errors
///
/// As [`below`], for a selected folder that is itself such a link: a pane's row calls it a
/// folder, so nothing asked before.
pub(super) async fn at_the_top(
    volume: &dyn Volume,
    path: &AppPath,
    state: &Arc<WriteOperationState>,
) -> Result<Option<Place>, WriteOperationError> {
    let runtime = state.scope().host().runtime();
    into(volume, path, mounted_walk::enter_selected(volume, path, &runtime).await)
}

/// Where the walk stands once it goes into `path`, a folder listed at `above`.
///
/// # Errors
///
/// `LinkLeadsBack`, naming `path`, for a link back up, and `SymlinkLoop` for a folder too deep to
/// be told from one: the whole delete refuses before it removes anything. The link leads out of
/// the selection, and can't be removed through the mount, so its folder would stay.
pub(super) async fn below(
    volume: &dyn Volume,
    path: &AppPath,
    above: Option<&Place>,
    state: &Arc<WriteOperationState>,
) -> Result<Option<Place>, WriteOperationError> {
    let runtime = state.scope().host().runtime();
    into(volume, path, mounted_walk::enter(volume, path, above, &runtime).await)
}

/// Refuses a selected link back up its own path as a loop, like one inside a selected folder:
/// the mount calls it a folder that isn't empty, so no try could remove it. A link the mount
/// shows as one passes: it goes like any other (NFS, `sshfs`).
///
/// # Errors
///
/// `LinkLeadsBack`, naming `path`.
pub(super) async fn refuse_a_selected_link_back_up(
    volume: &dyn Volume,
    path: &AppPath,
    state: &Arc<WriteOperationState>,
) -> Result<(), WriteOperationError> {
    let runtime = state.scope().host().runtime();
    match mounted_walk::is_hidden_link_back_up(volume, path, &runtime).await {
        Ok(false) => Ok(()),
        Ok(true) => Err(leads_back_at(volume, path)),
        Err(error) => Err(unanswered(path, error)),
    }
}

fn into(
    volume: &dyn Volume,
    path: &AppPath,
    entering: Result<Entering, VolumeError>,
) -> Result<Option<Place>, WriteOperationError> {
    match entering {
        Ok(Entering::Into(place)) => Ok(place),
        Ok(Entering::LoopsBack) => Err(leads_back_at(volume, path)),
        Ok(Entering::TooDeep) => Err(WriteOperationError::SymlinkLoop {
            path: failed_path_text(path),
        }),
        Err(error) => Err(unanswered(path, error)),
    }
}

fn unanswered(path: &AppPath, error: VolumeError) -> WriteOperationError {
    map_volume_error(&failed_path_text(path), PathRole::Source, error)
}

fn leads_back_at(volume: &dyn Volume, path: &AppPath) -> WriteOperationError {
    let on_disk = volume
        .local_path()
        .and_then(|root| crate::wire_paths::os_key_under(&root, path));
    match on_disk {
        Some(link) => link_leads_back(&link),
        None => WriteOperationError::SymlinkLoop {
            path: failed_path_text(path),
        },
    }
}
