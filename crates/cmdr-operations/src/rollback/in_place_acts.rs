//! The executor's two acts that change an item in place, nothing moved or removed: a tag
//! write's undo (one xattr) and an attributes change's undo (mode, flags, DOS). The planner
//! verified each item still holds what the operation left (`crates/cmdr-operation-log/DETAILS.md`
//! §§ "A tag write restores the exact prior value", "An attributes change restores the exact
//! prior state"). Neither changes a size, so each tells the panes itself.

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::metadata::{AttributeRefusal, AttributeState};
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{MutationEvent, Volume, VolumeId};
use cmdr_operation_log::rollback::ActRefusal;

/// Replace the xattr `name` on `path` with `value`: one attribute, atomic per attribute on
/// every store. A tag lands with no new size (and on a QNAP no new date), so a re-stat can't
/// show it: this asks the panes showing the file to read its tags again.
pub(super) async fn write_xattr(
    listings: &dyn ListingHost,
    volume: &dyn Volume,
    volume_id: &str,
    path: &AppPath,
    name: &str,
    value: &[u8],
) -> Result<(), ActRefusal> {
    volume.write_xattr(path, name, value).await?;
    // The panes showing the file's folder, by its app path, as the listings key them.
    if let Some(parent) = path.parent() {
        listings.row_xattrs_may_have_changed(&VolumeId::from_wire(volume_id), parent, vec![path.to_owned()]);
    }
    Ok(())
}

/// Land `target` on the item at `path`. The planner verified the item still reads what the
/// change left, and `target` carries its identity, so the volume refuses a link or another
/// node that took the name since ([`ActRefusal::NotTheCheckedItem`]). The write doesn't tell
/// the listings (`Volume::write_attributes`), so this does, whether it landed or refused
/// midway having changed something.
pub(super) async fn write_attributes(
    volume: &dyn Volume,
    volume_id: &str,
    path: &AppPath,
    target: &AttributeState,
) -> Result<(), ActRefusal> {
    let written = volume.write_attributes(path, target).await;
    let changed = match &written {
        Ok(_) => true,
        Err(err) => err.resulted.is_some(),
    };
    if changed {
        notify_modified(volume, volume_id, path).await;
    }
    match written {
        Ok(_) => Ok(()),
        Err(err) => Err(match err.refusal {
            AttributeRefusal::Volume(e) => ActRefusal::Volume(e),
            AttributeRefusal::Link | AttributeRefusal::NotTheScannedItem => ActRefusal::NotTheCheckedItem,
        }),
    }
}

/// Tell the panes showing `path`'s folder that it changed in place, so they re-read its row
/// (a mode or flag change moves no size, and often no date). The forward Change attributes
/// walk tells them the same way.
pub(crate) async fn notify_modified(volume: &dyn Volume, volume_id: &str, path: &AppPath) {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        volume
            .notify_mutation(
                &VolumeId::from_wire(volume_id),
                parent,
                MutationEvent::Modified(name.wire().into_owned()),
            )
            .await;
    }
}
