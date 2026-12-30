//! The refusal for a name that two files share, where a path can't say which one is meant.
//!
//! On a share macOS mounted (and an exFAT or FAT stick), a folder can list two files under one
//! spelling: the server holds `café` composed and decomposed, macOS shows both decomposed, and
//! every lookup reaches the composed one. So a delete, move, rename, or copy of the OTHER row took
//! the wrong file and reported done. No path reaches the right one, so each start refuses before
//! anything is read, moved, or removed, whoever asked: an undo is the exception, since it verifies
//! the very item its operation left, through the same lookup.
//!
//! The mirror at a destination: a folder holding only the decomposed file answers "free" for its
//! name, so a write there added a look-alike without asking. That's a taken name nothing here can
//! overwrite or delete, refused as `NameOutOfReach`, ❌ never as the plain "already exists", whose
//! advice (try again) nobody could follow.
//!
//! Detection: `cmdr-local`'s `twin_names.rs`. Only a volume with a local path can meet this; every other
//! backend finds a name by its own bytes (`look_alike.rs`). `DETAILS.md` § "Two files under one
//! listed name".

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, Namer, PathArithmetic};
use cmdr_fs::volume::{Presence, Volume, VolumeError, VolumeId};

use super::host::EngineHost;
use super::mutation_error::MutationError;
use super::state::WriteOperationState;
use super::transfer::volume::label_of;
use super::types::{TransferLeaves, WriteOperationError};
use super::wire_paths::{app_below, start_native_on};

/// Refuses the first of `sources` (on `volume_id`) whose folder lists two files under its name
/// ([`WriteOperationError::SharesItsName`]). Costs nothing for ASCII names or on APFS, else one
/// name-only listing per folder.
pub(crate) async fn refuse_shared_source_names(
    host: &EngineHost,
    volume_id: &VolumeId,
    sources: &[AppPathBuf],
) -> Result<(), WriteOperationError> {
    // Plain `get`: a route (an archive, a repo's snapshots) finds names by its own index, and a
    // path inside one has no folder on the disk to list.
    let Some(volume) = host.volumes().get(volume_id).filter(|volume| on_disk(volume.as_ref())) else {
        return Ok(());
    };
    // One with no native spelling is the start's own to refuse.
    let natives: Vec<PathBuf> = sources
        .iter()
        .filter(|source| !source.wire().is_ascii())
        .filter_map(|source| start_native_on(volume.as_ref(), source).ok())
        .collect();
    if natives.is_empty() {
        return Ok(());
    }
    on_the_blocking_pool(host, move || crate::local_disk::first_shared_name(&natives)).await
}

/// Those of `paths` (on `volume`) whose folder lists two files under their name, for a run that
/// leaves them out one by one. Costs what [`refuse_shared_source_names`] does.
pub(crate) async fn shared_names(
    host: &EngineHost,
    volume: &dyn Volume,
    paths: impl Iterator<Item = &AppPathBuf>,
) -> Result<HashSet<AppPathBuf>, WriteOperationError> {
    if !on_disk(volume) {
        return Ok(HashSet::new());
    }
    let asked: Vec<(AppPathBuf, PathBuf)> = paths
        .filter(|path| !path.wire().is_ascii())
        .filter_map(|path| Some((path.clone(), start_native_on(volume, path).ok()?)))
        .collect();
    if asked.is_empty() {
        return Ok(HashSet::new());
    }
    on_the_blocking_pool(host, move || {
        let (apps, natives): (Vec<AppPathBuf>, Vec<PathBuf>) = asked.into_iter().unzip();
        let shared: HashSet<&Path> = crate::local_disk::shared_names(&natives)?.into_iter().collect();
        let of_shared = apps
            .into_iter()
            .zip(&natives)
            .filter(|(_, native)| shared.contains(native.as_path()));
        Ok(of_shared.map(|(app, _)| app).collect())
    })
    .await
}

/// [`refuse_shared_source_names`] for a rename of `from`, as its typed refusal.
pub(crate) async fn refuse_shared_rename_source(
    host: &EngineHost,
    volume_id: &VolumeId,
    from: &AppPath,
) -> Result<(), MutationError> {
    match refuse_shared_source_names(host, volume_id, &[from.to_owned()]).await {
        Ok(()) => Ok(()),
        Err(WriteOperationError::SharesItsName { .. }) => Err(MutationError::SharesItsName {
            name: label_of(from).unwrap_or_default(),
        }),
        Err(other) => Err(MutationError::Unexpected {
            detail: cmdr_fs::error_detail::ErrorDetail::after("couldn't tell which item a name means: ", other),
        }),
    }
}

/// Refuses the first of `names` that `dir` on `volume` holds only as a look-alike no lookup
/// reaches ([`WriteOperationError::NameOutOfReach`]). `leaving` is what a rename moves away.
pub(crate) async fn refuse_unreachable_look_alikes(
    host: &EngineHost,
    volume: &dyn Volume,
    dir: &AppPath,
    names: Vec<String>,
    leaving: &[AppPathBuf],
) -> Result<(), WriteOperationError> {
    if !on_disk(volume) || names.iter().all(|name| name.is_ascii()) {
        return Ok(());
    }
    let Ok(dir) = start_native_on(volume, dir) else {
        return Ok(());
    };
    let leaving: Vec<PathBuf> = leaving
        .iter()
        .filter_map(|leaving| start_native_on(volume, leaving).ok())
        .collect();
    on_the_blocking_pool(host, move || {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        crate::local_disk::first_out_of_reach(&dir, &names, &leaving)
    })
    .await
}

/// [`refuse_unreachable_look_alikes`] for the one name an instant op (a create, a rename) gives
/// the entry at `to`, as its typed refusal.
pub(crate) async fn refuse_unreachable_look_alike(
    host: &EngineHost,
    volume: &dyn Volume,
    to: &AppPath,
    leaving: &[AppPathBuf],
) -> Result<(), MutationError> {
    let (Some(dir), Some(name)) = (to.parent(), label_of(to)) else {
        return Ok(());
    };
    match refuse_unreachable_look_alikes(host, volume, dir, vec![name.clone()], leaving).await {
        Ok(()) => Ok(()),
        Err(WriteOperationError::NameOutOfReach { .. }) => Err(MutationError::NameOutOfReach { name }),
        Err(other) => Err(MutationError::Unexpected {
            detail: cmdr_fs::error_detail::ErrorDetail::after("couldn't tell whether a name is free: ", other),
        }),
    }
}

/// Both refusals for a copy or move of `sources` that lands them in `lands_in` (`None`: inside a
/// zip, which finds names by its own index), each under the name `leaves` gives it, else its own.
pub(crate) async fn refuse_twin_transfer(
    host: &EngineHost,
    source_volume_id: &VolumeId,
    sources: &[AppPathBuf],
    lands_in: Option<(&dyn Volume, &AppPath)>,
    leaves: &TransferLeaves,
) -> Result<(), WriteOperationError> {
    refuse_shared_source_names(host, source_volume_id, sources).await?;
    let Some((volume, dir)) = lands_in else {
        return Ok(());
    };
    // A Retry's source goes into a folder below, so each folder is asked about its own names. One that
    // isn't there has none.
    let mut below: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for source in sources {
        if let Some((folder, name)) = leaves
            .headed_below(source)
            .and_then(|(place, _)| place.rsplit_once('/'))
        {
            below.entry(folder).or_default().push(name.to_owned());
        }
    }
    for (folder, names) in below {
        let Ok(folder) = app_below(dir, folder) else { continue };
        if names.iter().any(|name| !name.is_ascii()) && volume.presence(&folder).await != Presence::Absent {
            refuse_unreachable_look_alikes(host, volume, &folder, names, &[]).await?;
        }
    }
    let names = (sources.iter())
        .filter(|source| {
            leaves
                .headed_below(source)
                .is_none_or(|(place, _)| !place.contains('/'))
        })
        .filter_map(|source| {
            leaves
                .chosen_name_at(source)
                .map(str::to_string)
                .or_else(|| landing_label(source, volume.namer()))
        })
        .collect();
    refuse_unreachable_look_alikes(host, volume, dir, names, &[]).await
}

/// [`label_of`] `source` as a volume naming things in `to`'s units lists it: a copy off another
/// kind of volume lands a rare character in the destination's spelling (`landing.rs`, #1244).
fn landing_label(source: &AppPath, to: Namer) -> Option<String> {
    match source.file_name() {
        Some(name) => Some(String::from_utf8_lossy(&name.respelled_for(to).native_bytes()).into_owned()),
        None => label_of(source),
    }
}

/// Whether landing `name` in `dir`, a folder that was on `volume` before, would stand it beside an
/// item that looks the same and that no path reaches (`out_of_reach.rs`). For a name deeper down
/// than the ones a start refuses, and for telling an item that's gone from one that's there and
/// that a lookup doesn't find.
pub(crate) async fn lands_beside_unreached(
    state: &Arc<WriteOperationState>,
    volume: &dyn Volume,
    dir: &AppPath,
    name: &AppName,
) -> Result<bool, VolumeError> {
    if !on_disk(volume) || name.wire().is_ascii() {
        return Ok(false);
    }
    let landing = dir.join(&name.respelled_for(volume.namer())).ok();
    let Some(landing) = landing.and_then(|landing| start_native_on(volume, &landing).ok()) else {
        return Ok(false);
    };
    let asked = Arc::clone(state);
    let holds = move || {
        let (Some(dir), Some(name)) = (landing.parent(), landing.file_name()) else {
            return Ok(false);
        };
        let holds = asked.out_of_reach.holds_name(dir, name);
        holds.map_err(|error| VolumeError::from_io_at(&error, dir))
    };
    let runtime = state.scope().host().runtime();
    runtime.spawn_blocking(holds).await.unwrap_or_else(|error| {
        Err(VolumeError::IoError {
            message: format!("the name check didn't finish: {error}").into(),
            raw_os_error: None,
        })
    })
}

fn on_disk(volume: &dyn Volume) -> bool {
    volume.local_path().is_some()
}

/// Runs a blocking check off the runtime's workers: the folder can be on a share whose server
/// takes its time. A check that didn't finish refuses, since nothing then says it's safe.
async fn on_the_blocking_pool<T: Send + 'static>(
    host: &EngineHost,
    check: impl FnOnce() -> Result<T, WriteOperationError> + Send + 'static,
) -> Result<T, WriteOperationError> {
    host.runtime().spawn_blocking(check).await.unwrap_or_else(|error| {
        Err(WriteOperationError::IoError {
            path: String::new(),
            message: format!("the name check didn't finish: {error}").into(),
        })
    })
}

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "twin_names_tests.rs"]
mod tests;
