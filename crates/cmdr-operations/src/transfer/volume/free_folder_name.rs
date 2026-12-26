//! A name nothing at the destination has, for a folder that must be a NEW one (what an
//! extract lands an archive in, `../../extract/plan.rs`).
//!
//! Unlike `naming.rs`'s pick for a clash, the name asked for is a candidate itself, and a
//! destination that can't answer ends the search: a guess of "free" would merge into
//! whatever is there.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::super::state::WriteOperationState;
use super::super::super::types::WriteOperationError;
use super::super::super::unique_name::AppNameCandidates;
use super::super::volume_outage::through_outages;
use super::naming::{holds_a_look_alike, spelled_for};
use super::transfer_error::{AtPath, PathedVolumeError, WriteFailure, failed_path_text};

/// How many names are tried before the search gives up, as `naming.rs`'s is.
const MOST_ATTEMPTS: u32 = 1000;

/// `path`, or the first of `path (1)`, `path (2)`, … that nothing has: no file, no folder,
/// and no link either, whether or not it leads anywhere. Spelled as the destination spells
/// a new name.
///
/// ❗ A look, ❌ not a hold: a folder is made by the walk that journals it, so one that
/// another app makes in between is merged into.
///
/// # Errors
///
/// What the destination answered where it couldn't say whether a name is taken.
pub(crate) async fn free_folder_name(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    path: &AppPath,
) -> Result<AppPathBuf, WriteOperationError> {
    let mut candidates = AppNameCandidates::for_directory(path);
    let mut next = Some(path.to_owned());
    while let Some(candidate) = next.filter(|_| candidates.attempts() <= MOST_ATTEMPTS) {
        let candidate = spelled_for(dest_volume, candidate);
        if !is_taken(state, dest_volume, &candidate).await? {
            return Ok(candidate);
        }
        next = candidates.current();
        candidates.advance();
    }
    Err(WriteOperationError::DestinationExists {
        path: failed_path_text(path),
    })
}

/// Whether anything is at `path`, under that spelling or one that looks the same.
async fn is_taken(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    path: &AppPath,
) -> Result<bool, WriteOperationError> {
    let found: Result<bool, PathedVolumeError> = through_outages(state, &[dest_volume], || async {
        match dest_volume.entry_kind(path).await {
            Ok(_) => Ok(true),
            Err(VolumeError::NotFound(_)) => Ok(false),
            Err(error) => Err(error).at_destination(path),
        }
    })
    .await;
    match found {
        Ok(true) => Ok(true),
        Ok(false) => Ok(holds_a_look_alike(dest_volume, path).await),
        Err(error) => Err(WriteFailure::from(error).error),
    }
}
