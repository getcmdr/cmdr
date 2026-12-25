//! Stopping EVERY volume's index: the memory watchdog's answer, and the master switch going
//! off (`master::stop_every_drive`).

use super::teardown::{start_again, stop_indexing};
use super::{all_registered_volume_ids, started_as};
use crate::indexing::lifecycle::master;

/// Stop indexing for every registered volume. Each `stop_indexing` drains and
/// removes one instance; we snapshot the ids first so we're not iterating the map
/// while `stop_indexing` mutates it.
///
/// Two callers: the memory watchdog (the global memory-budget action) and the
/// master switch going off. Neither writes the sticky `user_disabled` marker, so
/// per-drive intent survives and the master switch can restore it (see
/// `master::drives_to_resume`).
pub(crate) fn stop_all_indexing() {
    stop_all_indexing_while(|| true);
}

/// [`stop_all_indexing`] for as long as `still_off` says so (`master::stop_every_drive`).
pub(crate) fn stop_all_indexing_while(still_off: impl Fn() -> bool) {
    // Tell shared-resident-pool subsystems (media_index enrichment, the importance
    // scheduler) to yield to the SAME 16 GB ceiling, rather than a second independent
    // budget over one pool. FIRST, because the hooks only fire signals and return,
    // while each volume stop below drains for up to seconds: run last, a subsystem
    // working on the fifth volume would keep allocating through four drains.
    crate::indexing::resources::subsystem_stop::run_subsystem_stop_hooks();
    for volume_id in all_registered_volume_ids() {
        if !still_off() {
            log::info!("stop_all_indexing: indexing is on again, so '{volume_id}' and the rest keep running");
            return;
        }
        let was = started_as(&volume_id);
        if let Err(e) = stop_indexing(&volume_id) {
            log::warn!("stop_all_indexing: stop_indexing('{volume_id}') failed: {e}");
        }
        if let Some(request) = was
            && !still_off()
            && master::drives_to_resume().contains(&volume_id)
        {
            start_again(&volume_id, request);
        }
    }
}
