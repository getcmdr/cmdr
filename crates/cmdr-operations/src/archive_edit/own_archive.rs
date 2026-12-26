//! The refusal for an item out of an archive headed onto that archive itself
//! (`DETAILS.md` § "Onto its own archive").

use std::borrow::Cow;
use std::sync::Arc;

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic, respelled_text};
use cmdr_fs::archive_format::has_supported_archive_extension;
use cmdr_fs::volume::{EntryKind, RoutedKind, Volume, VolumeError};

use super::super::transfer::volume::{failed_path_text, is_the_same_volume_path};
use super::super::types::{TransferLeaves, WriteOperationError};
use super::super::wire_paths::app_child;

/// Refuses a copy or move out of an archive when one of `sources` would land
/// on an archive the read goes through: on the archive file itself (its leaf
/// folded, as a clash is found), or, for a folder the transfer merges, on the
/// item inside it whose path is that archive's. It asks only of sources an
/// archive serves (`source_route`) headed for the archive's own drive (one
/// lane, the parent's): elsewhere the archive's path names nothing the
/// transfer can reach. A destination inside an archive can't land on one
/// above it, so a copy into a zip passes untouched.
///
/// Why whole and up front: the extract reads the archive until its last entry
/// lands, and a move rewrites it after. An Overwrite there replaced the
/// archive with its own entry, losing every entry left in it; a Skip kept the
/// archive and the move then rewrote it under the clash it kept. Every policy
/// gets the same refusal, as a folder copied into itself does.
///
/// # Errors
///
/// [`WriteOperationError::LandsOnItsOwnArchive`], naming the first such source
/// and the archive.
pub(crate) async fn refuse_landing_on_its_own_archive(
    source_volume: &Arc<dyn Volume>,
    source_route: Option<RoutedKind>,
    sources: &[AppPathBuf],
    dest_volume: &Arc<dyn Volume>,
    dest: &AppPath,
    leaves: &TransferLeaves,
) -> Result<(), WriteOperationError> {
    if !source_route.is_some_and(RoutedKind::is_archive) || source_volume.lane_key() != dest_volume.lane_key() {
        return Ok(());
    }
    for source in sources {
        let Some(leaf) = leaves
            .chosen_name_at(source)
            .map(Cow::Borrowed)
            .or_else(|| source.file_name().map(AppName::wire))
        else {
            continue;
        };
        // Where the extract really puts it: in the drive's own alphabet, as `landing.rs`
        // spells it. An archive's reader may spell the same name its own way (#1244).
        let leaf = respelled_text(&leaf, dest_volume.namer());
        let Ok(landing) = app_child(dest, &leaf) else {
            continue;
        };
        // Every archive ABOVE the source: its own name may read as one
        // (`box.zip!/box.zip`), but the read doesn't go through it.
        for archive in std::iter::successors(source.parent(), |folder| folder.parent()) {
            if is_an_archive(archive, source_volume, dest_volume, &landing).await
                && lands_on(source, source_volume, &landing, archive).await
            {
                return Err(WriteOperationError::LandsOnItsOwnArchive {
                    source: failed_path_text(source),
                    archive: failed_path_text(archive),
                });
            }
        }
    }
    Ok(())
}

/// Whether `folder`, somewhere above an archive's entry, is an archive the read goes through:
/// the one `source_volume` reads, or one around it. By name for most, and one whose name says
/// nothing (a `setup.exe` that unpacks itself) by being a FILE on the drive, asked only where
/// `landing` could reach it.
async fn is_an_archive(
    folder: &AppPath,
    source_volume: &Arc<dyn Volume>,
    dest_volume: &Arc<dyn Volume>,
    landing: &AppPath,
) -> bool {
    let named_so = folder
        .file_name()
        .and_then(AppName::native_text)
        .is_some_and(|name| has_supported_archive_extension(&name));
    if named_so || *folder == *source_volume.root() {
        return true;
    }
    let in_reach = is_the_same_volume_path(landing, folder) || folder.strip_prefix(landing).is_some();
    in_reach && matches!(dest_volume.entry_kind(folder).await, Ok(EntryKind::File))
}

/// Whether `source`, landing at `landing`, puts something on `archive`: the
/// landing is the archive, or a folder holding it that `source` merges over
/// with an entry of its own at the archive's place. Only a `NotFound` there
/// reads as "nothing" (❌ never another failure): a refusal is the cheap side
/// of being wrong.
async fn lands_on(source: &AppPath, source_volume: &Arc<dyn Volume>, landing: &AppPath, archive: &AppPath) -> bool {
    if is_the_same_volume_path(landing, archive) {
        return true;
    }
    let Some(below) = archive.strip_prefix(landing) else {
        return false;
    };
    // Asked of the archive's reader, so in ITS alphabet: `below` is the drive's spelling.
    let Ok(inner) = source.join_relative(&below.respelled_for(source_volume.namer())) else {
        return true;
    };
    !matches!(source_volume.entry_kind(&inner).await, Err(VolumeError::NotFound(_)))
}
