//! The folders a Retry's items go into ([`TransferLeaves::headed`]), looked at right before the engine
//! touches the destination. ❗ The first run put them there or found them, so one that's missing now, or is
//! a file or a link, is a change nobody asked Cmdr to follow: its items stay, on the new operation's list,
//! ❌ never landed in a folder made up for them or behind a link. Only a folder the first run hadn't made
//! yet is made here. The destination itself may be a link to a folder, as for any transfer.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::disk as fs;
use cmdr_fs::volume::{EntryKind, Presence, Volume, VolumeError};

use super::volume::{PathRole, PathedVolumeError, WriteFailure, failed_path_text};
use super::volume_outage::through_outages;
use crate::error_classification::classify_io_error;
use crate::state::WriteOperationState;
use crate::types::{Headed, TransferLeaves, WriteOperationError};
use crate::validation::is_real_directory;
use crate::wire_paths::{app_below, engine_app, engine_text, start_native};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    Folder,
    Missing,
    /// A file or a link.
    SomethingElse,
}

/// The folders between a Retry's destination and its items, by their paths below it.
struct Folders<'a> {
    destination: &'a AppPath,
    items: Vec<(&'a AppPathBuf, &'a str, usize)>,
    found: HashMap<&'a str, Found>,
}

impl<'a> Folders<'a> {
    fn of(leaves: &'a TransferLeaves, sources: &'a [AppPathBuf], destination: &'a AppPath) -> Self {
        let item = |source: &'a AppPathBuf| {
            let (below, may_make) = leaves.headed_below(source)?;
            Some((source, below, may_make))
        };
        Self {
            destination,
            items: sources.iter().filter_map(item).collect(),
            found: HashMap::new(),
        }
    }

    /// Each folder once, one before those in it.
    fn to_look_at(&self) -> BTreeSet<(usize, &'a str)> {
        let folders = self.items.iter().flat_map(|(_, below, _)| levels(below));
        folders.map(|folder| (folder.matches('/').count(), folder)).collect()
    }

    /// Where `folder` is, while the one it's in is a folder: nothing's below anything else.
    fn worth_a_look(&self, folder: &str) -> Option<AppPathBuf> {
        let stands = match folder.rsplit_once('/') {
            Some((above, _)) => self.found.get(above) == Some(&Found::Folder),
            None => true,
        };
        stands.then(|| app_below(self.destination, folder).ok()).flatten()
    }

    /// Why an item can't go where it was headed, or `None`.
    fn refusal(&self, below: &str, may_make: usize) -> Option<WriteOperationError> {
        let deep = below.matches('/').count();
        let (at, folder) = levels(below)
            .enumerate()
            .find(|(_, folder)| self.found.get(folder) != Some(&Found::Folder))?;
        let path = match app_below(self.destination, folder) {
            Ok(path) => failed_path_text(&path),
            Err(_) => failed_path_text(self.destination),
        };
        match self.found.get(folder) {
            Some(Found::SomethingElse) => Some(WriteOperationError::DestinationNotAFolder { path }),
            Some(Found::Missing) if deep - at <= may_make => None,
            _ => Some(WriteOperationError::DestinationNotFound { path }),
        }
    }

    /// The items that can't go where they were headed.
    fn lost(&self) -> Vec<(Headed, WriteOperationError)> {
        let lost = self.items.iter().filter_map(|(source, below, may_make)| {
            let error = self.refusal(below, *may_make)?;
            let headed = Headed {
                item: (*source).clone(),
                place: app_below(self.destination, below).ok()?,
                may_make: *may_make,
            };
            Some((headed, error))
        });
        lost.collect()
    }

    /// The folders the items that do go still need, one before those in it.
    fn to_make(&self) -> Vec<AppPathBuf> {
        let going = self
            .items
            .iter()
            .filter(|(_, below, may)| self.refusal(below, *may).is_none());
        let missing: BTreeSet<(usize, &str)> = going
            .flat_map(|(_, below, _)| levels(below))
            .filter(|folder| self.found.get(folder) != Some(&Found::Folder))
            .map(|folder| (folder.matches('/').count(), folder))
            .collect();
        let made = missing
            .into_iter()
            .filter_map(|(_, folder)| app_below(self.destination, folder).ok());
        made.collect()
    }
}

/// The folders above the last name of `below`, outermost first.
fn levels(below: &str) -> impl Iterator<Item = &str> {
    below.match_indices('/').map(|(at, _)| &below[..at])
}

/// Lists `lost`, and answers the sources that go. When none does, the operation is over with the first
/// one's reason.
fn without(
    state: &WriteOperationState,
    sources: &[AppPathBuf],
    lost: Vec<(Headed, bool, WriteOperationError)>,
) -> Result<Vec<AppPathBuf>, WriteOperationError> {
    let gone: HashSet<AppPathBuf> = lost.iter().map(|(headed, ..)| headed.item.clone()).collect();
    let first = lost.first().map(|(.., error)| error.clone());
    state.note_lost_their_folder(lost);
    let left: Vec<AppPathBuf> = sources
        .iter()
        .filter(|source| !gone.contains(*source))
        .cloned()
        .collect();
    match first {
        Some(error) if left.is_empty() => Err(error),
        _ => Ok(left),
    }
}

/// Whether the folders an engine needs are its own to make as it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MakesFolders {
    /// A local copy makes each one its first file needs, and journals it.
    Itself,
    /// A move only renames into what's there.
    No,
}

/// For a local engine: which of `sources` go, with the folders they're headed for in place. Every source,
/// at no cost, for a transfer that isn't a Retry of what stayed.
///
/// # Errors
///
/// A cancel, a destination that's gone, a look the disk refused, or the first item's reason when none
/// can go.
pub(crate) fn sources_that_still_go(
    state: &WriteOperationState,
    leaves: &TransferLeaves,
    sources: Vec<PathBuf>,
    destination: &Path,
    makes: MakesFolders,
) -> Result<Vec<PathBuf>, WriteOperationError> {
    // One with no app spelling has no Retry.
    let Ok(destination_app) = engine_app(destination) else {
        return Ok(sources);
    };
    state.carry_on.note_lands_in(&destination_app);
    if !leaves.is_headed() {
        return Ok(sources);
    }
    if fs::metadata(destination).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Err(WriteOperationError::DestinationNotFound {
            path: engine_text(destination),
        });
    }
    let apps: Vec<AppPathBuf> = sources.iter().filter_map(|source| engine_app(source).ok()).collect();
    let mut folders = Folders::of(leaves, &apps, &destination_app);
    for (_, folder) in folders.to_look_at() {
        if state.stop_or_park_sync() {
            return Err(WriteOperationError::cancelled());
        }
        if let Some(at) = folders.worth_a_look(folder) {
            let found = look(&start_native(&at)?)?;
            folders.found.insert(folder, found);
        }
    }
    let lost = folders.lost().into_iter().map(|(headed, error)| {
        let is_folder = start_native(&headed.item).is_ok_and(|item| is_real_directory(&item));
        (headed, is_folder, error)
    });
    let left = without(state, &apps, lost.collect())?;
    if makes == MakesFolders::No {
        let mut made = Vec::new();
        for folder in folders.to_make() {
            let folder = start_native(&folder)?;
            match fs::create_dir(&folder) {
                // Two spellings of one folder, on a disk that takes them for one.
                Err(_) if is_real_directory(&folder) => continue,
                made => made.map_err(|e| classify_io_error(&e, engine_text(&folder)))?,
            }
            state.placed.note(&folder);
            made.push(folder);
        }
        crate::journal::record_created_dirs(state.scope(), &made);
    }
    let left: HashSet<AppPathBuf> = left.into_iter().collect();
    let goes = |source: &PathBuf| engine_app(source).is_ok_and(|source| left.contains(&source));
    Ok(sources.into_iter().filter(goes).collect())
}

fn look(folder: &Path) -> Result<Found, WriteOperationError> {
    match fs::symlink_metadata(folder) {
        // Asked twice, for a share the OS mounted, where the first look calls a link a folder.
        Ok(meta) if meta.is_dir() && is_real_directory(folder) => Ok(Found::Folder),
        Ok(_) => Ok(Found::SomethingElse),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(Found::Missing)
        }
        Err(e) => Err(classify_io_error(&e, engine_text(folder))),
    }
}

/// Looks once more at the folders the local `source` of a Retry is headed for, right before a rename lands
/// it: the ones above it can take hours, and a rename goes wherever a link in its path leads. Nothing to
/// ask for any other transfer.
///
/// # Errors
///
/// The folder that isn't one any more. That ends the move, with every original it hasn't landed in place.
pub(super) fn still_there(
    leaves: &TransferLeaves,
    source: &Path,
    destination: &Path,
) -> Result<(), WriteOperationError> {
    if !leaves.is_headed() {
        return Ok(());
    }
    // allowed-native-text: the leaf's native name, which a local engine joins
    let Some(place) = leaves.chosen_for(source).map(Path::new) else {
        return Ok(());
    };
    let folders = place
        .ancestors()
        .skip(1)
        .filter(|folder| !folder.as_os_str().is_empty());
    for folder in folders.collect::<Vec<_>>().into_iter().rev() {
        let folder = destination.join(folder); // allowed-std-join: the local move's native paths
        let path = engine_text(&folder);
        match look(&folder)? {
            Found::Folder => {}
            Found::Missing => return Err(WriteOperationError::DestinationNotFound { path }),
            Found::SomethingElse => return Err(WriteOperationError::DestinationNotAFolder { path }),
        }
    }
    Ok(())
}

/// How many of the folders right above the local `place` aren't there.
pub(super) fn missing_above(place: &Path) -> usize {
    let is_missing =
        |folder: &&Path| fs::symlink_metadata(folder).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    place.ancestors().skip(1).take_while(is_missing).count()
}

/// Once a local transfer has landed all it could: a folder an item still counted on a Retry to make may
/// have come with another item since.
pub(super) fn look_again(state: &WriteOperationState) {
    state
        .carry_on
        .look_again_at_folders(|place| start_native(place).map_or(0, |place| missing_above(&place)));
}

/// [`sources_that_still_go`] for a volume engine, which makes what's missing here.
///
/// # Errors
///
/// As [`sources_that_still_go`]; a share that dropped is waited for first.
pub(crate) async fn sources_that_still_go_on(
    state: &Arc<WriteOperationState>,
    leaves: &TransferLeaves,
    (source_volume, sources): (&Arc<dyn Volume>, &[AppPathBuf]),
    (volume, destination): (&Arc<dyn Volume>, &AppPath),
) -> Result<Vec<AppPathBuf>, WriteOperationError> {
    state.carry_on.note_lands_in(destination);
    if !leaves.is_headed() {
        return Ok(sources.to_vec());
    }
    if !destination.is_root() && volume.presence(destination).await == Presence::Absent {
        return Err(WriteOperationError::DestinationNotFound {
            path: failed_path_text(destination),
        });
    }
    let mut folders = Folders::of(leaves, sources, destination);
    for (_, folder) in folders.to_look_at() {
        if state.stop_or_park_async().await {
            return Err(WriteOperationError::cancelled());
        }
        let Some(at) = folders.worth_a_look(folder) else {
            continue;
        };
        let found = look_on(state, volume, &at).await?;
        folders.found.insert(folder, found);
    }
    let mut lost = Vec::new();
    for (headed, error) in folders.lost() {
        let kind = source_volume.entry_kind(&headed.item).await;
        lost.push((headed, matches!(kind, Ok(EntryKind::Directory)), error));
    }
    let left = without(state, sources, lost)?;
    let made = folders.to_make();
    for folder in &made {
        through_outages(state, &[volume], || async {
            let made = volume.create_directory_all(folder).await;
            made.map_err(|e| PathedVolumeError::new(PathRole::Destination, folder, e))
        })
        .await
        .map_err(|failure| WriteFailure::from(failure).error)?;
        state.placed.note_app(folder);
    }
    if let Some((_, dest_volume_id)) = &state.journal_volumes {
        crate::journal::record_created_dirs_on(state.scope(), dest_volume_id, &made);
    }
    Ok(left)
}

async fn look_on(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    folder: &AppPath,
) -> Result<Found, WriteOperationError> {
    let volumes = [volume];
    let looked = through_outages(state, &volumes, || async {
        match volume.entry_kind(folder).await {
            Ok(EntryKind::Directory) => Ok(Found::Folder),
            Ok(_) => Ok(Found::SomethingElse),
            Err(VolumeError::NotFound(_)) => Ok(Found::Missing),
            Err(e) => Err(PathedVolumeError::new(PathRole::Destination, folder, e)),
        }
    });
    looked.await.map_err(|failure| WriteFailure::from(failure).error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::app_path_buf;

    /// ❗ Only the folders right above a place may be made, and as many as the first run hadn't made.
    #[test]
    fn a_missing_folder_is_made_only_where_the_first_run_hadnt() {
        let source = [app_path_buf("/from/x")];
        let to = app_path_buf("/to");
        for (standing, may_make, goes) in [
            (&["a", "a/b", "a/b/c"][..], 0, true),
            (&["a", "a/b"][..], 0, false),
            (&["a", "a/b"][..], 1, true),
            (&["a"][..], 1, false),
            (&["a"][..], 2, true),
        ] {
            let leaves = TransferLeaves::headed([(source[0].clone(), "a/b/c/x".to_owned(), may_make)]);
            let mut folders = Folders::of(&leaves, &source, &to);
            for (_, folder) in folders.to_look_at() {
                if folders.worth_a_look(folder).is_some() {
                    let found = if standing.contains(&folder) {
                        Found::Folder
                    } else {
                        Found::Missing
                    };
                    folders.found.insert(folder, found);
                }
            }
            assert_eq!(folders.lost().is_empty(), goes, "{standing:?}, {may_make}");
            assert_eq!(folders.to_make().len(), if goes { 3 - standing.len() } else { 0 });
        }
    }

    #[test]
    fn a_file_or_a_link_in_the_way_is_named() {
        let source = [app_path_buf("/from/x")];
        let to = app_path_buf("/to");
        let leaves = TransferLeaves::headed([(source[0].clone(), "a/b/x".to_owned(), 2)]);
        let mut folders = Folders::of(&leaves, &source, &to);
        folders.found.insert("a", Found::SomethingElse);
        let lost = folders.lost();
        assert!(
            matches!(&lost[..], [(_, WriteOperationError::DestinationNotAFolder { path })] if *path == failed_path_text(&app_path_buf("/to/a"))),
            "{lost:?}"
        );
    }
}
