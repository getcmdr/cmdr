//! The refusal for an item out of an archive headed onto that archive itself
//! (`DETAILS.md` § "Onto its own archive").

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, Namer, PathArithmetic, respelled_text};
use cmdr_fs::archive_format::has_supported_archive_extension;
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::{EntryKind, RealPath, RoutedKind, Volume, VolumeError};

use super::super::transfer::volume::failed_path_text;
use super::super::types::{TransferLeaves, WriteOperationError};
use super::super::wire_paths::{app_below, app_child};

/// Refuses a copy or move out of an archive when one of `sources` would land
/// on an archive the read goes through: on the archive file itself, or, for a
/// folder the transfer merges, on the item inside it whose path is that
/// archive's. Both ends are compared by where they really are, links followed,
/// and by names folded as a disk folds them: `alias/`, `Docs/`, and `docs/` can
/// be one folder. It asks only of sources an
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
    let mut dests = vec![dest.to_owned()];
    add_new(&mut dests, dest_volume.resolved_path(dest).await.known());
    // The sources mostly share one folder, so its spellings are found once.
    let mut read_through: HashMap<&AppPath, Vec<AppPathBuf>> = HashMap::new();
    for source in sources {
        let Some(leaf) = leaves
            .chosen_name_at(source)
            .map(Cow::Borrowed)
            .or_else(|| source.file_name().map(AppName::wire))
        else {
            continue;
        };
        // Every archive ABOVE the source: its own name may read as one
        // (`box.zip!/box.zip`), but the read doesn't go through it.
        let Some(folder) = source.parent() else { continue };
        if !read_through.contains_key(folder) {
            let spelled = every_spelling(folder, source_volume, dest_volume).await;
            read_through.insert(folder, spelled);
        }
        // Where the extract really puts it: in the drive's own alphabet, as `landing.rs`
        // spells it. An archive's reader may spell the same name its own way (#1244).
        // A Retry's is a path below, name by name (`TransferLeaves::headed`).
        let leaf: Vec<_> = leaf
            .split('/')
            .map(|name| respelled_text(name, dest_volume.namer()))
            .collect();
        let leaf = leaf.join("/");
        let landings = dests.iter().filter_map(|dest| app_below(dest, &leaf).ok());
        for landing in landings {
            for route in &read_through[folder] {
                if let Some(archive) = landed_on(source, source_volume, &landing, route, dest_volume).await {
                    return Err(WriteOperationError::LandsOnItsOwnArchive {
                        source: failed_path_text(source),
                        archive: failed_path_text(archive),
                    });
                }
            }
        }
    }
    Ok(())
}

/// `folder`, somewhere in an archive, as it's spelled and as the drive itself would: behind the
/// links on the way to the archive, and behind the archive's own name when that is a link. Only
/// the first where the drive can't say.
async fn every_spelling(
    folder: &AppPath,
    source_volume: &Arc<dyn Volume>,
    dest_volume: &Arc<dyn Volume>,
) -> Vec<AppPathBuf> {
    let mut spelled = vec![folder.to_owned()];
    // Nothing below the archive's root is on the drive. In an archive inside another one, neither
    // is the root, so it climbs to the outermost.
    let root = source_volume.root();
    let mut on_drive = Some(if folder.starts_with(root) { root } else { folder });
    while let Some(place) = on_drive {
        match dest_volume.resolved_path(place).await {
            RealPath::At(real) => {
                add_new(&mut spelled, folder.rebase(place, &real));
                if let (Some(above), Some(name)) = (place.parent(), place.file_name())
                    && let Some(above) = dest_volume.resolved_path(above).await.known()
                    && let Ok(real) = app_child(&above, &name.wire())
                {
                    add_new(&mut spelled, folder.rebase(place, &real));
                }
                break;
            }
            RealPath::NotThere => on_drive = place.parent(),
            RealPath::CantSay => break,
        }
    }
    spelled
}

fn add_new(paths: &mut Vec<AppPathBuf>, path: Option<AppPathBuf>) {
    if let Some(path) = path.filter(|path| !paths.contains(path)) {
        paths.push(path);
    }
}

/// The archive on `route` (the folder `source` is in, in one of its spellings) that `source`
/// lands on at `landing`, whether as itself or with something in it.
async fn landed_on<'a>(
    source: &AppPath,
    source_volume: &Arc<dyn Volume>,
    landing: &AppPath,
    route: &'a AppPath,
    dest_volume: &Arc<dyn Volume>,
) -> Option<&'a AppPath> {
    let namer = dest_volume.namer();
    let landing = folded_names(landing, namer);
    for archive in std::iter::successors(Some(route), |folder| folder.parent()) {
        let names = folded_names(archive, namer);
        let Some(below) = names.strip_prefix(landing.as_slice()) else {
            continue;
        };
        if is_an_archive(archive, source_volume, dest_volume).await && holds(source_volume, source, below, namer).await
        {
            return Some(archive);
        }
    }
    None
}

/// A path's names as a disk that ignores case and Unicode form tells them apart. ❗ Two folders on
/// a disk that doesn't ignore them share these too, and the transfer is refused over a clash that
/// isn't one: the cheap side of being wrong, since nothing was written.
fn folded_names(path: &AppPath, namer: Namer) -> Vec<String> {
    path.names().map(|name| folded(name, namer)).collect()
}

fn folded(name: &str, namer: Namer) -> String {
    fold_name(&respelled_text(name, namer)).into_owned()
}

/// Whether `folder`, somewhere above an archive's entry, is an archive the read goes through:
/// the one `source_volume` reads, or one around it. By name for most, and one whose name says
/// nothing (a `setup.exe` that unpacks itself) by being a FILE on the drive.
async fn is_an_archive(folder: &AppPath, source_volume: &Arc<dyn Volume>, dest_volume: &Arc<dyn Volume>) -> bool {
    let named_so = folder
        .file_name()
        .and_then(AppName::native_text)
        .is_some_and(|name| has_supported_archive_extension(&name));
    named_so || *folder == *source_volume.root() || matches!(dest_volume.entry_kind(folder).await, Ok(EntryKind::File))
}

/// Whether `source` has something at `below`, the folded names from it down to the archive's
/// place: nothing below means `source` itself. Walked by listing, since the archive may spell a
/// name in another case than the disk does. Only a `NotFound` reads as "nothing" (❌ never another
/// failure): a refusal is the cheap side of being wrong.
async fn holds(source_volume: &Arc<dyn Volume>, source: &AppPath, below: &[String], namer: Namer) -> bool {
    let mut found = vec![source.to_owned()];
    for name in below {
        let mut next = Vec::new();
        for folder in found {
            match source_volume.list_directory(&folder, None).await {
                Ok(entries) => next.extend(
                    entries
                        .into_iter()
                        .filter(|entry| folded(&entry.name.wire(), namer) == *name)
                        .map(|entry| entry.path),
                ),
                Err(VolumeError::NotFound(_) | VolumeError::NotADirectory(_)) => {}
                Err(_) => return true,
            }
        }
        if next.is_empty() {
            return false;
        }
        found = next;
    }
    true
}
