//! One item's wait after a call of its failed: which volume let it down, whether
//! that's worth waiting for, and for how much longer (`retry.rs::WaitBudget`).
//!
//! The parent runs the wait for a volume whose session is gone; here is what
//! every caller asks after a failure, and the wait for a server that still reads
//! connected and didn't answer.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use super::super::super::state::WriteOperationState;
use super::super::retry::WaitBudget;
use super::super::transfer_probe::{TaskPhase, note_task_retry};
use super::{OutageAnnounce, OutageEnd, StartedOn, TaskPhaseGuard, announce_wait, wait_out};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{BackendKind, ConnectionState, TransportFault, Volume, VolumeError};

/// After `error` from a call that started on `started_on`, waits for the server
/// behind it, when that's what `error` was: a [`VolumeError::transport_fault`],
/// within this item's `budget`. A volume whose session is gone is reconnected;
/// one that still reads live is given time and asked again. Once the work has
/// stopped (`state.stop_work`: a cancel, or the failure drain) nothing waits,
/// and the fault reads as the stop ([`OutageEnd::Cancelled`]).
/// [`OutageEnd::NotWaitable`] for every other failure, which the caller reports
/// as it always did.
///
/// Any of `volumes` may be the one that failed. A caller that knows which asks
/// [`wait_after_failure_of`].
pub(crate) async fn wait_after_failure(
    state: &Arc<WriteOperationState>,
    error: &VolumeError,
    volumes: &[&Arc<dyn Volume>],
    started_on: &StartedOn,
    budget: &WaitBudget,
) -> OutageEnd {
    wait_after_failure_of(state, volumes, error, volumes, started_on, budget).await
}

/// [`wait_after_failure`], for a failure that's one of `failed`'s, out of all
/// the call's `volumes`.
pub(crate) async fn wait_after_failure_of(
    state: &Arc<WriteOperationState>,
    failed: &[&Arc<dyn Volume>],
    error: &VolumeError,
    volumes: &[&Arc<dyn Volume>],
    started_on: &StartedOn,
    budget: &WaitBudget,
) -> OutageEnd {
    if error.transport_fault().is_none() {
        return OutageEnd::NotWaitable;
    }
    wait_after(state, volumes, Some((error, failed)), started_on, budget, None).await
}

/// [`wait_after_failure_of`] for a file's write and for any landing step, which
/// also get two quick tries on a volume with no server behind it (a phone, a
/// local disk, an OS-mounted share: `retry.rs`).
///
/// ❗ A landing step's caller RESUMES on [`OutageEnd::Back`]
/// (`CutOffLanding::resume`), ❌ never gives up on a blip: the step may have been
/// performed, and only the resume's stat says so. Giving up parked the new bytes
/// under ` (recovered)` with the original already gone, or named a temp a
/// performed rename had moved.
pub(crate) async fn wait_to_run_again(
    state: &Arc<WriteOperationState>,
    failed: &[&Arc<dyn Volume>],
    error: &VolumeError,
    volumes: &[&Arc<dyn Volume>],
    started_on: &StartedOn,
    budget: &WaitBudget,
) -> OutageEnd {
    let ended = wait_after_failure_of(state, failed, error, volumes, started_on, budget).await;
    // A pause the server outlasted is the file runner's to resend, for free.
    let quick = ended == OutageEnd::NotWaitable
        && error.is_a_fault_that_may_pass()
        && error.transport_fault() != Some(TransportFault::PauseOutlasted)
        && volumes.iter().all(|volume| reads_live(volume));
    if !quick {
        return ended;
    }
    let Some(delay) = budget.run_again_quickly() else {
        return ended;
    };
    log::warn!(target: "copy", "running it again in {delay:?} after {error}", error = LogError(error));
    back_off(state, budget, delay).await
}

/// Whether nothing is known to be wrong with `volume`'s connection: its session
/// is up, or it has none.
pub(in crate::transfer) fn reads_live(volume: &Arc<dyn Volume>) -> bool {
    volume.connection_state().is_none_or(ConnectionState::is_live)
}

/// [`wait_after_failure`] for work no transfer probe speaks for yet (a copy's
/// pre-flight scan, a compress's planning walk), where nothing else would carry
/// the wait to the UI: `announce` hears it as it starts, so the progress reads
/// `Reconnecting` while it lasts, and again once the volume is back, so the
/// progress stops saying so the moment it's over rather than at the walk's next
/// tick.
pub(crate) async fn wait_after_failure_announced(
    state: &Arc<WriteOperationState>,
    error: &VolumeError,
    volumes: &[&Arc<dyn Volume>],
    started_on: &StartedOn,
    budget: &WaitBudget,
    announce: &OutageAnnounce<'_>,
) -> OutageEnd {
    if error.transport_fault().is_none() {
        return OutageEnd::NotWaitable;
    }
    let ended = wait_after(
        state,
        volumes,
        Some((error, volumes)),
        started_on,
        budget,
        Some(announce),
    )
    .await;
    if ended == OutageEnd::Back {
        announce_wait(state, announce);
    }
    ended
}

/// [`wait_after_failure`] for a call that came up short with no error to
/// classify: a best-effort apply (`Volume::apply_metadata`) reports a drop as a
/// refused class, the same as a server's refusal. So the volumes answer
/// instead: one that reads `Disconnected`, or live on a newer session than the
/// call started on, is waited for; [`OutageEnd::NotWaitable`] when none is, and
/// the shortfall stands. ❗ Only for a call that's safe to run again.
pub(crate) async fn wait_after_shortfall(
    state: &Arc<WriteOperationState>,
    volumes: &[&Arc<dyn Volume>],
    started_on: &StartedOn,
    budget: &WaitBudget,
) -> OutageEnd {
    wait_after(state, volumes, None, started_on, budget, None).await
}

/// The server that didn't answer a call which failed with `error` while every
/// session still read live, if one of `failed` may be it.
///
/// `None`, so nothing waits, when a volume of the call needs a person (a
/// sign-in), and for a phone: its faults have their own kinds, and beside a phone
/// a plain one can't be told apart from its unplugged cable, which no waiting
/// plugs back in.
fn unanswering_server<'a>(
    error: &VolumeError,
    failed: &[&'a Arc<dyn Volume>],
    volumes: &[&Arc<dyn Volume>],
) -> Option<&'a Arc<dyn Volume>> {
    let may_be_a_server = match error.transport_fault()? {
        TransportFault::Timeout | TransportFault::ConnectionLost | TransportFault::OsTransport(_) => true,
        TransportFault::SessionReset
        | TransportFault::StaleHandle
        | TransportFault::PauseOutlasted
        | TransportFault::SwitchedOff => false,
    };
    let is_phone = |volume: &&Arc<dyn Volume>| matches!(volume.backend_kind(), BackendKind::Mtp | BackendKind::Adb);
    if !may_be_a_server || failed.iter().any(is_phone) || !volumes.iter().all(|volume| reads_live(volume)) {
        return None;
    }
    failed.iter().find(|volume| volume.backend_kind().is_server()).copied()
}

/// The wait [`wait_after_failure_of`], [`wait_after_shortfall`], and
/// [`wait_after_failure_announced`] take once the failure reads as a possible
/// outage. `fault`: the error, and the volumes it may be from, which name the
/// server to give time to when no session is gone.
async fn wait_after(
    state: &Arc<WriteOperationState>,
    volumes: &[&Arc<dyn Volume>],
    fault: Option<(&VolumeError, &[&Arc<dyn Volume>])>,
    started_on: &StartedOn,
    budget: &WaitBudget,
    announce: Option<&OutageAnnounce<'_>>,
) -> OutageEnd {
    // A call the share cut off while the work was stopping is the stop's: read
    // as `NotWaitable`, a Cancel reached the person as "Lost the connection".
    if state.work_stopped() {
        return OutageEnd::Cancelled;
    }
    budget.failed(state);
    // Read before the wait: a volume that's back at the last moment still gets
    // its run.
    let spent = budget.is_spent(&state.outage_policy);
    let ended = wait_out(state, volumes, started_on, Some(budget), announce).await;
    let came_back = ended == OutageEnd::Back;
    let server = match ended {
        OutageEnd::Back => volumes.iter().find(|volume| volume.backend_kind().is_server()).copied(),
        // ❗ Asked after the wait: one that couldn't reconnect a session ends
        // `NotWaitable` too, and there's no server to give time to then.
        OutageEnd::NotWaitable => {
            let Some(silent) = fault.and_then(|(error, failed)| unanswering_server(error, failed, volumes)) else {
                return ended;
            };
            Some(silent)
        }
        OutageEnd::GaveUp { .. } | OutageEnd::Cancelled => return ended,
    };
    if spent {
        return gave_up(budget);
    }
    let delay = budget.run_again(&state.outage_policy, came_back);
    if let Some(server) = server {
        budget.say_waiting(state, server.name());
        if !delay.is_zero() {
            log::warn!(
                target: "copy",
                "volume outage: volumeName={:?} didn't answer; asking it again in {delay:?} (run {})",
                LogPrivate::volume(server.name()),
                budget.runs_again(),
            );
        }
    }
    if let Some(announce) = announce.filter(|_| !delay.is_zero()) {
        announce_wait(state, announce);
    }
    let ended = back_off(state, budget, delay).await;
    budget.stop_waiting_if_it_moves(came_back);
    ended
}

/// Runs a call AGAIN, after a wait: `None` when the work stopped and the call
/// didn't answer within the inline budget of that (`CleanupPolicy::inline_budget`,
/// five seconds). The server just let one call hang until the backend gave up on it, which
/// takes up to three minutes, and a Cancel mustn't wait for the next one to do the
/// same. The few seconds are for a server that does answer: its answer says what
/// happened.
///
/// ❗ Only for a run again. A first call on a healthy connection stops through its
/// backend. A dropped call may still reach the server, so the caller reports or
/// records what it can't tell, as it does for a Cancel between two runs.
pub(crate) async fn run_again<T>(state: &WriteOperationState, call: impl Future<Output = T>) -> Option<T> {
    let stopped = async {
        state.stop_work.cancelled().await;
        crate::rt::time::sleep(state.cleanup_policy.inline_budget).await;
    };
    tokio::select! {
        biased;
        answered = call => Some(answered),
        () = stopped => None,
    }
}

/// One last look at a server once the wait for it `ended`, which it mustn't turn
/// into another wait: `None` when it doesn't answer within the inline budget. A
/// wait that ended because there's no server to wait for (a phone, a local disk)
/// lets the look run to its end.
pub(crate) async fn last_look<T>(
    state: &WriteOperationState,
    ended: OutageEnd,
    look: impl Future<Output = T>,
) -> Option<T> {
    match ended {
        OutageEnd::Cancelled | OutageEnd::GaveUp { .. } => {
            crate::rt::time::timeout(state.cleanup_policy.inline_budget, look)
                .await
                .ok()
        }
        OutageEnd::Back | OutageEnd::NotWaitable => Some(look.await),
    }
}

/// The item's budget is spent: the server is lost.
pub(super) fn gave_up(budget: &WaitBudget) -> OutageEnd {
    let waited = budget.stood_still_for();
    log::warn!(target: "copy", "volume outage: nothing moved for {waited:?} in spite of every try; giving up");
    OutageEnd::GaveUp { waited }
}

/// Waits `delay` before a run again: [`OutageEnd::Back`] once it's over,
/// [`OutageEnd::Cancelled`] the moment the work stops. A pause parks here, and a
/// Resume ends the wait at once with a fresh budget.
async fn back_off(state: &Arc<WriteOperationState>, budget: &WaitBudget, delay: Duration) -> OutageEnd {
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
