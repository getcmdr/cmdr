//! When a link on this computer's disk was put where it is, for an undo that would go through it.

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::Volume;

use crate::state::WriteOperationState;

/// The change time of the link at `path`: making it, renaming it, and moving it in all set it, and
/// ❌ its own date keeps none of the last two. `None` where the disk doesn't say.
pub(super) async fn link_placed_at(state: &WriteOperationState, volume: &dyn Volume, path: &AppPath) -> Option<i64> {
    let link = crate::wire_paths::os_key_under(&volume.local_path()?, path)?;
    let changed = state.scope().host().runtime().spawn_blocking(move || {
        let link = cmdr_fs::disk::symlink_metadata(&link).ok()?;
        crate::local_disk::change_time(&link).map(|(secs, _nanos)| secs)
    });
    changed.await.ok().flatten()
}
