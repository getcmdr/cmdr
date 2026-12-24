//! The replay's two judgment calls that hand the volume over to a rescan in
//! place: the cost budget ran out, or the pace says the walk would finish first.
//! Each reports why through `emit_rescan_notification` (the INFO line with the
//! numbers) and asks for the walk through `fallback_tx`. The decisions
//! themselves are pure and live in `replay_cost.rs` and `replay_pace.rs`.

use super::replay_cost::ReplayBudget;
use super::replay_pace::{PACE_CHECK_EVERY, PACE_STRIKES_TO_SWITCH, PACE_SWITCH_RATIO, PaceCheck, PaceVerdict};
use crate::indexing::events::{EventSink, RescanReason, emit_rescan_notification};
use cmdr_fs::pluralize::pluralize;
use cmdr_fs::volume::VolumeId;

type FallbackTx = Option<tokio::sync::oneshot::Sender<RescanReason>>;

/// Give up on a replay whose next event or window would go past its cost budget: a full
/// reconcile brings the index current for less. Nothing is lost by stopping
/// here, because the walk that follows reads the disk whole.
pub(super) fn fall_back_over_budget(
    events: &dyn EventSink,
    volume_id: &VolumeId,
    budget: &ReplayBudget,
    event_count: u64,
    fallback_tx: &mut FallbackTx,
) {
    emit_rescan_notification(
        events,
        volume_id,
        RescanReason::ReplayOverflow,
        format!(
            "Replay would cost more than walking the index's {} after {} (spent {} walked entries' worth); \
             a full reconcile is cheaper.",
            pluralize(budget.limit(), "entry"),
            pluralize(event_count, "event"),
            budget.spent(),
        ),
    );
    if let Some(tx) = fallback_tx.take() {
        let _ = tx.send(RescanReason::ReplayOverflow);
    }
}

/// Log a pace check (DEBUG to keep going), and on a switch ask for the walk.
/// Returns whether the replay should stop. `queued` is the ingestion backlog,
/// logged for context only: it already counts as remaining work, since it sits
/// past the processed id.
pub(super) fn judge_pace(
    check: &PaceCheck,
    queued: usize,
    events: &dyn EventSink,
    volume_id: &VolumeId,
    event_count: u64,
    fallback_tx: &mut FallbackTx,
) -> bool {
    let remaining = check.remaining.map_or_else(
        || "no progress in the last window".to_string(),
        |r| format!("~{}s left", r.as_secs()),
    );
    let numbers = format!(
        "{:.1}% through the journal's ids after {}, {remaining} at the last {}s's pace, against a typical {}s walk \
         (switching past {PACE_SWITCH_RATIO}x once a losing run reaches {PACE_STRIKES_TO_SWITCH}; this run: {}), \
         {} queued",
        check.fraction * 100.0,
        pluralize(event_count, "event"),
        PACE_CHECK_EVERY.as_secs(),
        check.walk_estimate.as_secs(),
        check.strikes,
        pluralize(queued as u64, "event"),
    );
    match check.verdict {
        PaceVerdict::KeepGoing => {
            log::debug!("Replay: keeps going: {numbers}");
            false
        }
        PaceVerdict::SwitchToWalk => {
            emit_rescan_notification(
                events,
                volume_id,
                RescanReason::ReplaySlowerThanWalk,
                format!("Replay would finish later than a rescan in place: {numbers}."),
            );
            if let Some(tx) = fallback_tx.take() {
                let _ = tx.send(RescanReason::ReplaySlowerThanWalk);
            }
            true
        }
    }
}
