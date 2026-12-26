//! A name nothing at the destination has, for a folder that must be a NEW one (what an
//! extract lands an archive in, `../../extract/plan.rs`).
//!
//! ❗ It takes both the driver's look (`landing.rs`) and the walk's create to keep it new:
//! a person who paused the copy, or another app, can make a folder of that name
//! between the two. The create says so then ([`CreatedPaths::take_root_is_taken`]), and the copy
//! moves on to the next name, ❌ never into what's there. Only while something IS there: a
//! WebDAV server that doesn't make folders answers the 405 of a taken name to every one.
//!
//! Unlike `naming.rs`'s pick for a clash, the name asked for is a candidate itself, and a
//! destination that can't answer ends the search: a guess of "free" would merge into
//! whatever is there.
//!
//! [`CreatedPaths::take_root_is_taken`]: super::merge_ctx::CreatedPaths::take_root_is_taken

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

/// How many names in a row may be taken between the look and the create. Each is somebody
/// making that very folder in that very moment, so a disk that gets here isn't one to wait for.
const MOST_NAMES_TAKEN: u32 = 100;

/// `path`, or the first of `path (1)`, `path (2)`, … that nothing has: no file, no folder,
/// and no link either, whether or not it leads anywhere. Spelled as the destination spells
/// a new name.
///
/// # Errors
///
/// What the destination answered where it couldn't say whether a name is taken.
pub(super) async fn free_folder_name(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    path: &AppPath,
) -> Result<AppPathBuf, WriteOperationError> {
    first_free(state, dest_volume, path, Some(path.to_owned())).await
}

/// The next free name after `taken`, whose create answered "already there", the
/// `names_taken`th to. `None` when the create's own answer ends the copy: nothing is there, so
/// the next name would fare no better, or it was one too many.
///
/// # Errors
///
/// [`free_folder_name`]'s, and `Cancelled` once the operation is told to stop.
pub(super) async fn next_free_folder_name(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    taken: &AppPath,
    names_taken: u32,
) -> Result<Option<AppPathBuf>, WriteOperationError> {
    if state.stop_or_park_async().await {
        return Err(WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        });
    }
    if names_taken >= MOST_NAMES_TAKEN || !is_taken(state, dest_volume, taken).await? {
        return Ok(None);
    }
    first_free(state, dest_volume, taken, None).await.map(Some)
}

/// The first free one of `asked_first` and the numbered names after `path`.
async fn first_free(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    path: &AppPath,
    asked_first: Option<AppPathBuf>,
) -> Result<AppPathBuf, WriteOperationError> {
    let mut candidates = AppNameCandidates::for_directory(path);
    let mut next = match asked_first {
        Some(asked) => Some(asked),
        None => {
            let first = candidates.current();
            candidates.advance();
            first
        }
    };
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
/// Nothing is at a name the destination can't hold: the write is refused it, and asks.
async fn is_taken(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    path: &AppPath,
) -> Result<bool, WriteOperationError> {
    let found: Result<bool, PathedVolumeError> = through_outages(state, &[dest_volume], || async {
        match dest_volume.entry_kind(path).await {
            Ok(_) => Ok(true),
            Err(VolumeError::NotFound(_) | VolumeError::InvalidName(_)) => Ok(false),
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
