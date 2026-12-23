//! The folders a move leaves where they are because a folder already has their name, found
//! BEFORE the scan, so nothing inside them is ever listed (#2249).
//!
//! An agent's move and a batch rename inside one volume skip a folder that meets a same-named
//! folder ([`WriteOperationState::skips_folder_merges`]). Finding that out only in the loop cost
//! a full listing of a folder that never moves: on an object store, many billed requests.
//!
//! ❗ This only SAVES the scan, ❌ it's never what keeps two folders apart: the loop's own check
//! (`move_cross.rs`) still asks right before each copy, for a folder that appeared since. So
//! whatever this can't settle, it leaves to that check, which fails the item on any answer but
//! "not there".

use std::collections::HashSet;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{EntryKind, Volume};

use super::landing::destination_refuses;
use super::listed_name::{TopLevel, top_level};
use super::preflight::entry_kind_through_outages;
use super::transfer_error::PathRole;
use crate::state::WriteOperationState;
use crate::types::VolumeCopyConfig;

/// How many sources are asked about at once.
const CONCURRENT_CHECKS: usize = 8;

/// The `sources` that are folders and would land on a folder that's there now, on `volume`, both
/// ends of the move. Empty for a move that merges folders, with nothing asked.
///
/// Each source costs a stat of itself, and a folder one of its landing: a file, the common case
/// on an object store, is one cheap request.
pub(super) async fn folders_that_stay(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    sources: &[AppPathBuf],
    dest_path: &AppPath,
    config: &VolumeCopyConfig,
) -> HashSet<AppPathBuf> {
    let mut staying = HashSet::new();
    if !state.skips_folder_merges() {
        return staying;
    }
    let leaving: HashSet<&AppPath> = sources.iter().map(AppPathBuf::as_app_path).collect();
    for chunk in sources.chunks(CONCURRENT_CHECKS) {
        // The scan right after ends a cancelled move, with the one `write-cancelled` it owes.
        if state.work_stopped() {
            break;
        }
        let answers = futures_util::future::join_all(
            chunk
                .iter()
                .map(|source| stays(state, volume, source, dest_path, config, &leaving)),
        )
        .await;
        staying.extend(
            chunk
                .iter()
                .zip(answers)
                .filter(|(_, stays)| *stays)
                .map(|(source, _)| source.clone()),
        );
    }
    staying
}

async fn stays(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest_path: &AppPath,
    config: &VolumeCopyConfig,
    leaving: &HashSet<&AppPath>,
) -> bool {
    let chosen = config
        .leaves
        .chosen_name_at(source)
        .or_else(|| state.target_names.chosen_for(source));
    let TopLevel::At(landing) = top_level(dest_path, source, chosen) else {
        return false;
    };
    // ❗ What has the name may be leaving it in this very move (a chain of renames), so it says
    // nothing yet. A name the destination refuses never reaches the clash at all.
    if leaving.contains(&*landing) || destination_refuses(state, &landing) {
        return false;
    }
    // An error here is no answer: the loop asks again, and fails the item on it.
    let is_folder = |answer| matches!(answer, Ok(EntryKind::Directory));
    is_folder(entry_kind_through_outages(state, volume, source, PathRole::Source).await)
        && is_folder(entry_kind_through_outages(state, volume, &landing, PathRole::Destination).await)
}
