//! The folder a transfer is about to MAKE and land in, when the destination refuses its name.
//!
//! Every item's own name is held to the destination's rules before its write
//! (`name_rules::DestinationNames`), but the destination folder is no item. It's made first, by
//! `create_directory_all`, and Linux's vfat and exfat drivers drop a trailing period without an
//! error: making `dir.` beside `dir` answers "already there", and every file meant for `dir.`
//! lands in `dir` (#2296, `docs/notes/fat-folder-names-on-linux-2026-12-23.md`). So whoever makes
//! a destination folder asks here first, and nothing is made on the way down to a refused one.
//!
//! ❗ Whether the folder EXISTS is no answer: the driver answers for `dir`. A refused name is
//! still the person's own folder when it opens something its stripped name doesn't
//! ([`is_its_own_folder`]): a folder above the mount point can have any name. And NTFS on Linux
//! holds `dir.` beside `dir`, so its driver's own answer stands (`disk_answers_for_a_refused_name`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::file_identity::{Sameness, same_node};
use cmdr_fs::volume::Volume;

use super::host::EngineHost;
use super::local_disk::HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES;
use super::name_rules::{DestinationNames, disk_answers_for_a_refused_name, in_a_windows_class, local_rules_at};
use super::state::WriteOperationState;
use super::transfer::volume::failed_path_text;
use super::types::WriteOperationError;
use super::wire_paths::{engine_text, start_native};

/// What a transfer says about a name the destination's rules refuse, `path` being the refused
/// item or folder as the engine's text.
pub(crate) fn refused_by_the_rules(path: String) -> WriteOperationError {
    WriteOperationError::InvalidName {
        path,
        message: "The destination's filesystem doesn't take this name".into(),
    }
}

/// Resolves which names `volume` refuses, for every item of the transfer on `state`, and refuses
/// the transfer when `dest` is, or sits under, a folder it can't hold under its name. The volume
/// engines' gate, ahead of the first folder they make.
///
/// # Errors
///
/// [`WriteOperationError::InvalidName`], naming that folder.
pub(crate) async fn hold_to_the_name_rules(
    state: &WriteOperationState,
    volume: &Arc<dyn Volume>,
    dest: &AppPath,
) -> Result<(), WriteOperationError> {
    let (names, host) = (&state.destination_names, state.scope().host());
    names.resolve_on(host, volume, dest).await;
    refuse_folder_on(names, host, volume, dest).await
}

/// [`hold_to_the_name_rules`] for an operation that holds no item to the rules, so `dest` is all
/// there is to ask about: a move within one volume, and a compress into `dest`.
///
/// # Errors
///
/// As [`hold_to_the_name_rules`].
pub(crate) async fn refuse_unholdable_destination_on(
    state: &WriteOperationState,
    volume: &Arc<dyn Volume>,
    dest: &AppPath,
) -> Result<(), WriteOperationError> {
    let host = state.scope().host();
    let names = names_refused_at(host, volume, dest, std::iter::empty()).await;
    refuse_folder_on(&names, host, volume, dest).await
}

async fn refuse_folder_on(
    names: &DestinationNames,
    host: &EngineHost,
    volume: &Arc<dyn Volume>,
    dest: &AppPath,
) -> Result<(), WriteOperationError> {
    match refused_folder_on(names, host, volume, dest).await {
        Some(folder) => Err(refused_by_the_rules(failed_path_text(&folder))),
        None => Ok(()),
    }
}

/// Which names `volume` refuses at `dest`, asked only when some disk would refuse a name on the
/// way there or the last name of one of `landings`; unresolved, so refusing nothing, otherwise.
/// ❗ For ONE folder: a drive can be mounted inside another, so the next folder asks again.
pub(crate) async fn names_refused_at<'p>(
    host: &EngineHost,
    volume: &Arc<dyn Volume>,
    dest: &'p AppPath,
    landings: impl Iterator<Item = &'p AppPath>,
) -> DestinationNames {
    let names = DestinationNames::default();
    let worth_asking = HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES
        && std::iter::successors(Some(dest), |folder| folder.parent())
            .chain(landings)
            .any(|path| last_name(path).is_some_and(|name| in_a_windows_class(&name)));
    if worth_asking {
        names.resolve_on(host, volume, dest).await;
    }
    names
}

/// The last name of `path`, as the native text it spells.
pub(crate) fn last_name(path: &AppPath) -> Option<String> {
    Some(path.file_name()?.native_text()?.into_owned())
}

/// The topmost folder at or above `dest` on `volume` that `names` (resolved for it) refuse and
/// that isn't there under its own name. No I/O unless they refuse one, which is nearly never.
pub(crate) async fn refused_folder_on(
    names: &DestinationNames,
    host: &EngineHost,
    volume: &Arc<dyn Volume>,
    dest: &AppPath,
) -> Option<AppPathBuf> {
    if !HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES {
        return None;
    }
    let folders: Vec<&AppPath> = std::iter::successors(Some(dest), |folder| folder.parent()).collect();
    let mut levels = refused_levels(&folders, names, |folder| last_name(folder));
    // Only the disk itself can say that a refused name is there all the same.
    if !levels.is_empty()
        && volume.local_path().is_some()
        && let Ok(native) = start_native(dest)
    {
        let refused = levels.clone();
        levels = host
            .runtime()
            .spawn_blocking(move || not_on_the_disk(&native, refused))
            .await
            // A probe that never answered: the rules' word stands.
            .unwrap_or(levels);
    }
    levels.first().map(|level| folders[*level].to_owned())
}

/// [`hold_to_the_name_rules`] for the local engines, which resolve `names` themselves later on:
/// here only when some disk would refuse a name in `dest`, so a move that only renames still asks
/// for no rules. ❗ Blocks for one mount probe then.
///
/// # Errors
///
/// As [`hold_to_the_name_rules`].
pub(crate) fn refuse_unholdable_destination(names: &DestinationNames, dest: &Path) -> Result<(), WriteOperationError> {
    let folders: Vec<&Path> = dest.ancestors().collect();
    let name_of = |folder: &&Path| Some(folder.file_name()?.to_str()?.to_owned());
    if !HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES || !folders.iter().filter_map(name_of).any(|name| in_a_windows_class(&name))
    {
        return Ok(());
    }
    names.resolve(|| local_rules_at(dest));
    match not_on_the_disk(dest, refused_levels(&folders, names, name_of)).first() {
        Some(level) => Err(refused_by_the_rules(engine_text(folders[*level]))),
        None => Ok(()),
    }
}

/// How far above the destination each folder `names` refuse is, the topmost first.
fn refused_levels<F>(folders: &[F], names: &DestinationNames, name_of: impl Fn(&F) -> Option<String>) -> Vec<usize> {
    let refused = |folder: &F| name_of(folder).is_some_and(|name| names.refuses(name.as_ref()));
    (0..folders.len())
        .rev()
        .filter(|level| refused(&folders[*level]))
        .collect()
}

/// The `levels` above `dest` that aren't there under their own name, on a disk that would land
/// them under another one.
fn not_on_the_disk(dest: &Path, levels: Vec<usize>) -> Vec<usize> {
    if levels.is_empty() || disk_answers_for_a_refused_name(dest) {
        return Vec::new();
    }
    let folders: Vec<&Path> = dest.ancestors().collect();
    let missing = |level: &usize| !folders.get(*level).is_some_and(|folder| is_its_own_folder(folder));
    levels.into_iter().filter(missing).collect()
}

/// Whether `folder` is there under its OWN name, rather than the driver answering for the name
/// it strips it to: it opens something, and its name without the trailing periods opens nothing
/// or something else.
fn is_its_own_folder(folder: &Path) -> bool {
    let Ok(found) = cmdr_fs::disk::symlink_metadata(folder) else {
        return false;
    };
    let Some(stripped) = without_trailing_periods(folder) else {
        return true;
    };
    cmdr_fs::disk::symlink_metadata(stripped).map_or(true, |other| same_node(&found, &other) != Sameness::Same)
}

/// `folder` under the name Linux's FAT drivers read, or `None` when that's the name it has.
fn without_trailing_periods(folder: &Path) -> Option<PathBuf> {
    let name = folder.file_name()?.to_str()?;
    let stripped = name.trim_end_matches('.');
    (stripped.len() < name.len()).then(|| folder.with_file_name(stripped)) // allowed-std-join: the local disk's own native path
}

#[cfg(all(test, unix))] // Only macOS and Linux hold a new folder to the rules.
#[path = "refused_destination_tests.rs"]
mod tests;
