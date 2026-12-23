//! `dir_read::hidden_loops` for a walk that lists through a [`Volume`]: a pane on a share the
//! OS mounted is a volume over a local path, whose rows call a link the folder it leads to.
//!
//! A local volume's `listings_mark_links` is `true`, so a walk that asks `entry_kind` only
//! where listings hide links asks nothing there, and goes through a link back up its own path
//! into folders nobody selected (#2224). Every walk that changes what it finds carries the
//! [`Place`] these answer. `None` is a volume whose links show (a known local disk, or a
//! backend with no local path): from there down nothing is asked, so it costs one `statfs` a
//! walk. The stats run on the blocking pool, since a share that left can hold one for long.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::dir_read::hidden_loops::{self, Entering, FolderFacts, LoopGuard, Place};
use cmdr_fs::dir_read::lstat_listed;
use cmdr_fs::file_identity::device_of;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{Volume, VolumeError};

use crate::wire_paths::os_key_under;

/// Where a walk stands in its own root, a folder the person picked by going there, whatever
/// it is.
pub(crate) async fn at_the_root(
    volume: &dyn Volume,
    root: &AppPath,
    runtime: &Runtime,
) -> Result<Option<Place>, VolumeError> {
    ask(volume, root, runtime, None, |on_disk| {
        let stat = lstat_listed(&on_disk).map_err(|e| VolumeError::from_io_at(&e, &on_disk))?;
        Ok(LoopGuard::default().start(&on_disk, device_of(stat.metadata())))
    })
    .await
}

/// Whether to go into `folder`, an item the person selected, with nothing walked above it.
pub(crate) async fn enter_selected(
    volume: &dyn Volume,
    folder: &AppPath,
    runtime: &Runtime,
) -> Result<Entering, VolumeError> {
    ask(volume, folder, runtime, Entering::Into(None), |on_disk| {
        step(None, &on_disk)
    })
    .await
}

/// Whether to go into `folder`, listed at `above`. Asks nothing where `above` is `None`.
pub(crate) async fn enter(
    volume: &dyn Volume,
    folder: &AppPath,
    above: Option<&Place>,
    runtime: &Runtime,
) -> Result<Entering, VolumeError> {
    let Some(above) = above.cloned() else {
        return Ok(Entering::Into(None));
    };
    ask(volume, folder, runtime, Entering::Into(None), move |on_disk| {
        step(Some(&above), &on_disk)
    })
    .await
}

fn step(above: Option<&Place>, on_disk: &Path) -> Result<Entering, VolumeError> {
    let stat = lstat_listed(on_disk).map_err(|e| VolumeError::from_io_at(&e, on_disk))?;
    let device = device_of(stat.metadata());
    Ok(LoopGuard::default().enter(above, on_disk, device, &FolderFacts::from(&stat)))
}

/// Whether `path` is a link back up its own path that the mount calls a folder
/// ([`hidden_loops::is_hidden_link_back_up`]).
pub(crate) async fn is_hidden_link_back_up(
    volume: &dyn Volume,
    path: &AppPath,
    runtime: &Runtime,
) -> Result<bool, VolumeError> {
    ask(volume, path, runtime, false, |on_disk| {
        Ok(hidden_loops::is_hidden_link_back_up(&on_disk))
    })
    .await
}

/// What `read` makes of the file the volume opens for `path`, on the blocking pool; `None` where
/// there's none.
pub(crate) async fn at_the_disk<T: Send + 'static>(
    volume: &dyn Volume,
    path: &AppPath,
    runtime: &Runtime,
    read: impl FnOnce(PathBuf) -> T + Send + 'static,
) -> Result<Option<T>, VolumeError> {
    ask(volume, path, runtime, None, |on_disk| Ok(Some(read(on_disk)))).await
}

/// Runs `read` on the blocking pool at the file the volume opens for `path`, or answers
/// `elsewhere` where there's none: no loop can hide from a volume with no local path, and a
/// path with no native spelling is refused at the volume's own read.
async fn ask<T: Send + 'static>(
    volume: &dyn Volume,
    path: &AppPath,
    runtime: &Runtime,
    elsewhere: T,
    read: impl FnOnce(PathBuf) -> Result<T, VolumeError> + Send + 'static,
) -> Result<T, VolumeError> {
    let Some(on_disk) = volume.local_path().and_then(|root| os_key_under(&root, path)) else {
        return Ok(elsewhere);
    };
    runtime.spawn_blocking(move || read(on_disk)).await.unwrap_or_else(|e| {
        Err(VolumeError::IoError {
            message: format!("the link check didn't finish: {e}").into(),
            raw_os_error: None,
        })
    })
}
