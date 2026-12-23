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
//! advice (delete the existing file) nobody could follow.
//!
//! Detection: `cmdr-local`'s `twin_names.rs`. Only a volume with a local path can meet this; every other
//! backend finds a name by its own bytes (`look_alike.rs`). `DETAILS.md` § "Two files under one
//! listed name".

use std::path::PathBuf;

use cmdr_fs::app_path::{AppPath, AppPathBuf, Namer, PathArithmetic};
use cmdr_fs::volume::Volume;

use super::host::EngineHost;
use super::mutation_error::MutationError;
use super::transfer::volume::label_of;
use super::types::{TransferLeaves, WriteOperationError};
use super::wire_paths::start_native_on;

/// Refuses the first of `sources` (on `volume_id`) whose folder lists two files under its name
/// ([`WriteOperationError::SharesItsName`]). Costs nothing for ASCII names or on APFS, else one
/// name-only listing per folder.
pub(crate) async fn refuse_shared_source_names(
    host: &EngineHost,
    volume_id: &str,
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

/// [`refuse_shared_source_names`] for a rename of `from`, as its typed refusal.
pub(crate) async fn refuse_shared_rename_source(
    host: &EngineHost,
    volume_id: &str,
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
    source_volume_id: &str,
    sources: &[AppPathBuf],
    lands_in: Option<(&dyn Volume, &AppPath)>,
    leaves: &TransferLeaves,
) -> Result<(), WriteOperationError> {
    refuse_shared_source_names(host, source_volume_id, sources).await?;
    let Some((volume, dir)) = lands_in else {
        return Ok(());
    };
    let names = (sources.iter())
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

fn on_disk(volume: &dyn Volume) -> bool {
    volume.local_path().is_some()
}

/// Runs a blocking check off the runtime's workers: the folder can be on a share whose server
/// takes its time. A check that didn't finish refuses, since nothing then says it's safe.
async fn on_the_blocking_pool(
    host: &EngineHost,
    check: impl FnOnce() -> Result<(), WriteOperationError> + Send + 'static,
) -> Result<(), WriteOperationError> {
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
