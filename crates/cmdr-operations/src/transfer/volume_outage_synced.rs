//! The wait for a sync app that's too busy for a transfer's writes.
//!
//! A folder that OneDrive, Dropbox, or iCloud Drive keeps in step is on this Mac's own disk, and
//! the app's process answers for every create, write, and rename in it. While it's busy (a first
//! sync, thousands of files just landed) it may not answer for minutes, and the OS gives the call up
//! with `ETIMEDOUT`. Two quick tries (`retry.rs`) are over long before that, so such a fault gets a
//! server's patience: the same growing waits, within the same [`WaitBudget`], with the app's name
//! shown the way a server's is.
//!
//! ❗ That fault, at the transfer's destination, and only where the volume names the app
//! ([`Volume::sync_app_at`]). Anywhere else on this computer, and for any other fault, waiting mends
//! nothing.

use std::sync::Arc;

use super::back_off::back_off;
use super::{OutageAnnounce, OutageEnd, announce_wait};
use crate::state::WriteOperationState;
use crate::transfer::retry::WaitBudget;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{TransportFault, Volume, VolumeError};

/// After `error` from a call to one of `failed`, waits for the sync app behind the transfer's
/// destination. `None` when that isn't who didn't answer, and the fault is the caller's to judge.
///
/// ❗ Asked before any server's wait: beside a server as the other end, this fault reads as the
/// server's silence. And a spent budget is [`OutageEnd::NotWaitable`], ❌ not a `GaveUp`, which names
/// a lost server: the caller reports the disk's own error.
pub(super) async fn wait_for_sync_app(
    state: &Arc<WriteOperationState>,
    failed: &[&Arc<dyn Volume>],
    error: &VolumeError,
    budget: &WaitBudget,
    announce: Option<&OutageAnnounce<'_>>,
) -> Option<OutageEnd> {
    if error.transport_fault() != Some(TransportFault::OsTransport(OsErrorClass::TimedOut)) {
        return None;
    }
    // Every volume the fault may be from is the destination.
    let (volume, rest) = failed.split_first()?;
    let folder = state.destination.folder_on(volume)?;
    if !rest.iter().all(|other| Arc::ptr_eq(other, volume)) {
        return None;
    }
    // The look reads the disk that just didn't answer.
    let app = tokio::select! {
        biased;
        () = state.stop_work.cancelled() => return Some(OutageEnd::Cancelled),
        app = volume.sync_app_at(folder) => app?,
    };
    budget.failed(state);
    if budget.is_spent(&state.outage_policy) {
        log::warn!(
            target: "copy",
            "sync app: {:?} didn't get to a write for {:?}; giving up",
            LogPrivate::volume(&app),
            budget.stood_still_for(),
        );
        return Some(OutageEnd::NotWaitable);
    }
    let delay = budget.run_again(&state.outage_policy, false);
    budget.say_waiting(state, &app);
    log::warn!(
        target: "copy",
        "sync app: {:?} didn't get to a write in time; running it again in {delay:?} (run {})",
        LogPrivate::volume(&app),
        budget.runs_again(),
    );
    if let Some(announce) = announce {
        announce_wait(state, announce);
    }
    let ended = back_off(state, budget, delay).await;
    budget.stop_waiting_if_it_moves(false);
    // Or the progress would say so until its next tick.
    if let (OutageEnd::Back, Some(announce)) = (ended, announce) {
        announce_wait(state, announce);
    }
    Some(ended)
}
