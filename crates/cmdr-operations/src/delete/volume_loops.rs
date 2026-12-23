//! Keeps a volume delete out of a link that leads back up its own path, on a share the OS
//! mounted. Its rows call the link the folder it leads to, and nothing the volume answers per
//! row tells them apart, so the walk asks `cmdr_fs::dir_read::hidden_loops`, as the local
//! walker does (`../scan_walker.rs`).

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::dir_read::hidden_loops::{Entering, FolderFacts, LoopGuard, Place, leads_back_to};
use cmdr_fs::file_identity::{NodeStat, device_of};
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::state::WriteOperationState;
use super::super::types::WriteOperationError;
use crate::transfer::volume::{PathRole, failed_path_text, map_volume_error};

/// Where the walk stands in the selected folder at `path`. `None` where listings show their
/// links (a local disk, a backend with no local path): nothing below needs asking.
pub(super) async fn at_the_top(
    volume: &dyn Volume,
    path: &AppPath,
    state: &Arc<WriteOperationState>,
) -> Result<Option<Place>, WriteOperationError> {
    ask(volume, path, None, state).await
}

/// Where the walk stands once it goes into `path`, a folder listed at `above`.
///
/// # Errors
///
/// `SymlinkLoop`, naming `path`, for a link back up and for a folder that can't be told from
/// one: the whole delete refuses before it removes anything. The link leads out of the
/// selection, and can't be removed through the mount, so its folder would stay.
pub(super) async fn below(
    volume: &dyn Volume,
    path: &AppPath,
    above: Option<&Place>,
    state: &Arc<WriteOperationState>,
) -> Result<Option<Place>, WriteOperationError> {
    match above {
        Some(above) => ask(volume, path, Some(above.clone()), state).await,
        None => Ok(None),
    }
}

/// Refuses a selected link back up its own path as a loop, like one inside a selected folder:
/// the mount calls it a folder that isn't empty, so no try could remove it. A link the disk
/// shows as one passes.
///
/// # Errors
///
/// `SymlinkLoop`, naming `path`.
pub(super) async fn refuse_a_selected_link_back_up(
    volume: &dyn Volume,
    path: &AppPath,
    state: &Arc<WriteOperationState>,
) -> Result<(), WriteOperationError> {
    let Some(on_disk) = on_disk(volume, path) else {
        return Ok(());
    };
    let leads_back = on_the_pool(path, state, move || leads_back_to(&on_disk).is_some()).await?;
    if leads_back { Err(loop_at(path)) } else { Ok(()) }
}

async fn ask(
    volume: &dyn Volume,
    path: &AppPath,
    above: Option<Place>,
    state: &Arc<WriteOperationState>,
) -> Result<Option<Place>, WriteOperationError> {
    // A path with no place on the disk holds no loop to find; the volume refuses it at its read.
    let Some(on_disk) = on_disk(volume, path) else {
        return Ok(None);
    };
    let entering = on_the_pool(path, state, move || {
        let stat = NodeStat::lstat(&on_disk).map_err(|e| VolumeError::from_io_at(&e, &on_disk))?;
        let device = device_of(stat.metadata());
        Ok(LoopGuard::default().enter(above.as_ref(), &on_disk, device, &FolderFacts::from(&stat)))
    })
    .await?
    .map_err(|error| map_volume_error(&failed_path_text(path), PathRole::Source, error))?;
    match entering {
        Entering::Into(place) => Ok(place),
        Entering::LoopsBack | Entering::TooDeep => Err(loop_at(path)),
    }
}

fn on_disk(volume: &dyn Volume, path: &AppPath) -> Option<PathBuf> {
    crate::wire_paths::os_key_under(&volume.local_path()?, path)
}

/// Runs `read`, a few stats a dead share can hold for a long time, on the blocking pool.
async fn on_the_pool<T: Send + 'static>(
    path: &AppPath,
    state: &Arc<WriteOperationState>,
    read: impl FnOnce() -> T + Send + 'static,
) -> Result<T, WriteOperationError> {
    state
        .scope()
        .host()
        .runtime()
        .spawn_blocking(read)
        .await
        .map_err(|e| WriteOperationError::IoError {
            path: failed_path_text(path),
            message: format!("the link check didn't finish: {e}").into(),
        })
}

fn loop_at(path: &AppPath) -> WriteOperationError {
    WriteOperationError::SymlinkLoop {
        path: failed_path_text(path),
    }
}
