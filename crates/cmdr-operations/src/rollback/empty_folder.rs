//! Bringing an empty folder home where no rename can carry it: to another volume, or on one whose
//! renames copy.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::rollback::ActRefusal;
use tokio::runtime::Handle;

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
