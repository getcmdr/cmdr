//! The wait between two runs of one item, which a Cancel ends and a Pause parks.

use std::sync::Arc;
use std::time::Duration;

use super::{OutageEnd, TaskPhaseGuard};
use crate::state::WriteOperationState;
use crate::transfer::retry::WaitBudget;
use crate::transfer::transfer_probe::{TaskPhase, note_task_retry};

/// Waits `delay` before a run again: [`OutageEnd::Back`] once it's over,
/// [`OutageEnd::Cancelled`] the moment the work stops. A pause parks here, and a
/// Resume ends the wait at once with a fresh budget.
pub(super) async fn back_off(state: &Arc<WriteOperationState>, budget: &WaitBudget, delay: Duration) -> OutageEnd {
    if delay.is_zero() {
        return OutageEnd::Back;
    }
    note_task_retry();
    let _phase = TaskPhaseGuard::enter(TaskPhase::WaitingToRetry);
    let until = crate::rt::time::now() + delay;
    loop {
        if state.work_stopped() {
            return OutageEnd::Cancelled;
        }
        if state.pause_gate.is_paused() {
            if state.stop_or_park_async().await {
                return OutageEnd::Cancelled;
            }
            budget.resumed(state);
            return OutageEnd::Back;
        }
        // A Pause and its Resume can both fall between two looks at the gate.
        if budget.is_resumed_since(state) {
            budget.resumed(state);
            return OutageEnd::Back;
        }
        let now = crate::rt::time::now();
        if now >= until {
            return OutageEnd::Back;
        }
        tokio::select! {
            biased;
            () = state.stop_work.cancelled() => return OutageEnd::Cancelled,
            () = crate::rt::time::sleep_until(until.min(now + state.outage_policy.poll_every)) => {}
        }
    }
}
