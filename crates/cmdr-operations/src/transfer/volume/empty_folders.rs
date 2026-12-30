//! What a Cancel does with the folders a copy made and put nothing in: an empty
//! one looks like a copy (#2661), so it goes. `DETAILS.md` § "A Cancel takes back
//! the empty folders".

use std::collections::HashSet;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{ConnectionState, Volume};
use cmdr_operation_log::rollback::ItemResult;

use super::super::super::ledger::WrittenFile;
use super::super::super::state::{WindDown, WriteOperationState};
use super::cleanup::prune_created_dir_if_empty;
use super::held_file::{LinksOnTheWay, Unknown};

/// Removes the folders a canceled copy made for a source it stopped in
/// (`unfinished`, in creation order), deepest first and only the empty ones, and
/// answers which went. `made` is every folder the copy created and `landed` every
/// file it finished: a folder holding one of those isn't asked about.
///
/// ❗ **Never waits on a share that's out**: the pass stops at the cleanup policy's
/// `inline_budget`, and the wait for it ends then too. It runs as a task of its own, so a
/// request under way is ❌ never dropped (a phone's would wedge the phone). A folder it
/// didn't get to stays, and stays in the history.
pub(super) async fn take_back_empty_folders(
    volume: &Arc<dyn Volume>,
    state: &Arc<WriteOperationState>,
    unfinished: Vec<AppPathBuf>,
    made: &[AppPathBuf],
    landed: &[WrittenFile<AppPathBuf>],
) -> HashSet<AppPathBuf> {
    let is_live = |volume: &Arc<dyn Volume>| volume.connection_state().is_none_or(ConnectionState::is_live);
    if unfinished.is_empty() || state.backend_abort.is_cancelled() || !is_live(volume) {
        return HashSet::new();
    }
    let mut holds_a_file: HashSet<&AppPath> = HashSet::new();
    for file in landed {
        let mut folder = file.path.parent();
        while let Some(at) = folder {
            if !holds_a_file.insert(at) {
                break;
            }
            folder = at.parent();
        }
    }
    let empty_perhaps: Vec<AppPathBuf> = unfinished
        .into_iter()
        .filter(|dir| !holds_a_file.contains(&**dir))
        .collect();
    let mut links = LinksOnTheWay::under(made);
    let gone: Arc<std::sync::Mutex<HashSet<AppPathBuf>>> = Arc::default();
    let deadline = crate::rt::time::now() + state.cleanup_policy.inline_budget;
    let runtime = WindDown::of(state).runtime();
    let pass = {
        let (volume, gone, abort) = (Arc::clone(volume), Arc::clone(&gone), state.backend_abort.clone());
        let own = runtime.clone();
        async move {
            for dir in empty_perhaps.iter().rev() {
                if abort.is_cancelled() || crate::rt::time::now() >= deadline || !is_live(&volume) {
                    return;
                }
                if links.unchanged(&*volume, Some(dir), Unknown::SaysNothing).await.is_ok()
                    && matches!(
                        prune_created_dir_if_empty(&own, &volume, dir).await,
                        ItemResult::Reversed
                    )
                {
                    gone.lock_ignore_poison().insert(dir.clone());
                }
            }
        }
    };
    if crate::rt::time::timeout_at(deadline, runtime.spawn(pass))
        .await
        .is_err()
    {
        log::info!(target: "copy", "take_back_empty_folders: the destination is slow, leaving the rest");
    }
    std::mem::take(&mut *gone.lock_ignore_poison())
}
