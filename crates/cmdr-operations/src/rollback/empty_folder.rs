//! Bringing an empty folder home where no rename can carry it: to another volume, or on one whose
//! renames copy.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::file_identity::{Sameness, device_at, same_device_at};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::rt::Runtime as Handle;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::rollback::ActRefusal;

use super::delete_clearing_blockers;
use crate::unblocked_removal::NodeKind;

/// Makes the folder at `home`, whose parent stands, then removes the one at `moved`. ❗ Only ever
/// an empty one: a folder with something in it stays, and nothing is made for it.
///
/// Refused in between, the folder is in both places. The next try finds it home, and only the
/// moved one goes then.
pub(super) async fn remake_at_home(
    runtime: &Handle,
    (moved_volume, moved): (&Arc<dyn Volume>, &AppPath),
    (home_volume, home): (&Arc<dyn Volume>, &AppPath),
) -> Result<(), ActRefusal> {
    if !moved_volume.list_directory(moved, None).await?.is_empty() {
        return Err(VolumeError::IoError {
            message: "the folder isn't empty".into(),
            raw_os_error: OsErrorClass::NotEmpty.host_code(),
        }
        .into());
    }
    home_volume.create_directory(home).await?;
    delete_clearing_blockers(runtime, moved_volume, moved, NodeKind::Directory).await
}

/// `RollbackRunner::one_rename_carries`. A folder missing at either end is asked of the nearest one
/// above it that's there. Disks that can't be told apart count as one, so nothing the person moved
/// is taken for a folder a move made.
pub(super) async fn one_rename_carries(runtime: Handle, volume: &Arc<dyn Volume>, a: &AppPath, b: &AppPath) -> bool {
    let Some(root) = volume.local_path() else {
        return !volume.renames_can_copy();
    };
    let native = |path| crate::wire_paths::os_key_under(&root, path);
    let (Some(a), Some(b)) = (native(a), native(b)) else {
        return true;
    };
    let on_two_disks = move || {
        let standing = |path: &std::path::Path| {
            let mut above = path.ancestors();
            above.find(|folder| device_at(folder).is_some()).map(ToOwned::to_owned)
        };
        match (standing(&a), standing(&b)) {
            (Some(a), Some(b)) => same_device_at(&a, &b) == Sameness::Different,
            _ => false,
        }
    };
    !runtime.spawn_blocking(on_two_disks).await.unwrap_or(false)
}
