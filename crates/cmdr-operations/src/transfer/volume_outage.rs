//! Waiting out a volume that went away mid-transfer, instead of failing.
//!
//! A router restart or a NAS hiccup drops the share for longer than a few quick
//! tries can bridge, and once a backend marks its session
//! `Disconnected` every call fails at once. So a transfer that meets a transport
//! failure waits, for up to `OutagePolicy::budget` (fifteen minutes), and then runs
//! the work again:
//!
//! - **The session reads [`ConnectionState::Disconnected`]**: it reconnects the
//!   volume itself, on a growing cadence.
//! - **The session reads live**, but the server didn't answer (a NAS whose disks
//!   can't keep up, or one that reconnects at once and drops the next call too):
//!   it runs the work again on the same cadence.
//!
//! A server that isn't back by then is lost, and that ends the operation.
//!
//! **Why this layer, and why no new `Volume` method.** The capability already
//! exists on the trait and every session-owning backend implements it: SMB,
//! SFTP, WebDAV, S3, and ADB each answer [`Volume::connection_state`] and each
//! rebuild their session in place, single-flight, on
//! [`Volume::attempt_reconnect`]. What's missing is PATIENCE that respects an
//! operation (a budget, its Cancel, its Pause, its progress UI), and only the
//! transfer layer has an operation. An `await_reconnect` on the trait would put
//! five copies of one backoff loop in five crates, none of which can see a
//! Cancel. So a backend owns ONE attempt and the transfer owns the waiting. A
//! volume with no session to lose (a local disk, an OS-mounted share, MTP)
//! answers `None` and is never waited for: a write or a landing there gets two
//! quick tries (`retry.rs`), any other call none. The exception is a folder whose
//! sync app is too busy to answer (`volume_outage_synced.rs`).
//!
//! **The guarantees, each load-bearing:**
//!
//! - **Bounded.** Every wait ends: the volume comes back, the item's own budget
//!   runs out (`retry.rs::WaitBudget`: time stood still, started over only by a
//!   byte the file never had, and a cap on runs that gain nothing), the person
//!   cancels, or the backend says it can't come back on its own (a
//!   changed password: [`ConnectionState::NeedsSignIn`] or an auth refusal).
//! - **Cancelable at once.** Every await races `stop_work`; a Cancel (or a
//!   sibling's failure draining the window) never waits out a reconnect attempt
//!   or a sleep, and drops the attempt in flight. A call that runs again gets a
//!   few seconds more to answer ([`run_again`]), then it's dropped too.
//! - **No attempt holds the wait.** Each reconnect gets
//!   [`OutagePolicy::attempt_timeout`](super::super::outage_slot::OutagePolicy::attempt_timeout)
//!   (15 s); one that hasn't returned by then is dropped and counts as still
//!   down. A single hung handshake once held a copy for the whole budget after
//!   the NAS was back (`#406`).
//! - **Pausable.** A Pause parks the wait on the pause gate and stops dialing.
//!   A Resume is a person's action, so the wait gets a fresh budget from there.
//! - **Shared per volume.** An outage record per lane ([`Outages`], one per
//!   engine, reached through the operation's scope) gives every waiter on that
//!   share the same deadline, so a concurrent window's eight
//!   tasks give up together, and a job queued behind one that gave up doesn't
//!   start a second fifteen-minute wait for the same outage. A job CREATED after
//!   the give-up (a Retry, a new copy) is a fresh question and gets a fresh wait.
//! - **Retries nothing it shouldn't.** Only a failure that is a
//!   [`VolumeError::transport_fault`] ever triggers a wait, so a refusal or a
//!   cancel is reported as it always was.
//! - **A late error is the old session's.** In a concurrent window one task's
//!   reconnect brings the share back while a sibling's call is still in flight
//!   on the session it replaced; that call's error then arrives with the volume
//!   already live. Each call snapshots [`Volume::connection_generation`] BEFORE
//!   it runs ([`StartedOn`]), and a volume that reads live on a NEWER
//!   generation answers [`OutageEnd::Back`] at once, with nothing to dial. Live
//!   on the same generation means the server itself didn't answer, which waits
//!   before it asks again. Either spends one of the item's fruitless runs, so a
//!   flapping link stays bounded, and neither joins the lane's outage record
//!   (another waiter may be in a newer outage there). The snapshot over-approximates on
//!   purpose: a call that snapshotted while the volume was down, then ran on a
//!   sibling's fresh session and failed for real, gets one re-run it didn't
//!   need, which is safe (only re-runnable work reaches these waits) and
//!   bounded.
//! - **A volume the registry let go comes back under its successor.** An
//!   outage can outlast the share's mount: the registry retires the instance
//!   the operation holds, its own reconnect stops for good, and a new one takes
//!   the id once the share is mounted again. Each attempt tick a retired volume
//!   looks for that successor ([`rejoin_if_served_again`]) and, once
//!   [`Volume::rejoin_as_superseded`] agrees, dials again: the operation carries
//!   on with the instance it holds, ❌ never a swapped-in successor.
//! - **A share whose mount went away is opened again.** While nothing serves it, each attempt
//!   tick asks the host to ([`reopen`]). The host opens only a share that went by itself, with
//!   the sign-in the session had; where it doesn't, the wait goes on and says that the person
//!   can open it (`OutageSlotGuard::set_by_hand`).
//! - **A person's switch ends it at once.** A volume whose direct connection was
//!   switched off ([`ConnectionState::SwitchedOff`]) is never dialed or waited for,
//!   whether the switch flipped before the wait or during it, and the work stops with
//!   that as its reason.
//! - **Says it was the connection.** A wait that ends the work on a server it
//!   gave up on, or one whose session is gone, hands back what it saw ([`lost_connection`]), so the
//!   person reads "Lost the connection to {server}" rather than a device error.

use cmdr_operation_log::types::OperationId;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use crate::rt::time::Instant;

use super::super::event_sinks::OperationEventSink;
use super::super::held_volumes::is_switched_off;
use super::super::state::WriteOperationState;
use super::super::types::{WriteOperationPhase, WriteOperationType, WriteProgressEvent};
use super::retry::WaitBudget;
use super::transfer_probe::{TaskPhase, current_task_phase, set_task_phase};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{ConnectionState, LaneKey, Retirement, Volume, VolumeError};

#[path = "volume_outage_item.rs"]
mod item;
pub(in crate::transfer) use item::reads_live;
pub(crate) use item::{
    last_look, run_again, wait_after_failure, wait_after_failure_announced, wait_after_failure_of,
    wait_after_shortfall, wait_to_run_again,
};

#[path = "volume_outage_back_off.rs"]
mod back_off;

#[path = "volume_outage_synced.rs"]
mod synced;

#[path = "volume_outage_record.rs"]
mod record;
use record::Joined;
pub(crate) use record::Outages;

/// How a wait for a volume ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutageEnd {
    /// Every volume that was out is back: run the work again.
    Back,
    /// The budget ran out: the server is lost, whatever its session reads. The
    /// caller ends the operation and tells the person how long it waited
    /// ([`lost_connection`]).
    GaveUp {
        /// How long the work waited: the lane's outage when that's longer (every
        /// waiter on it shares one record), else how long this item stood still.
        waited: Duration,
    },
    /// The person cancelled while the operation waited.
    Cancelled,
    /// Nothing to wait for: no listed volume is out in a way it can come back
    /// from on its own (no session at all, a session that needs a person to
    /// sign in, or a backend with no reconnect). The caller fails as before.
    NotWaitable,
}

/// Who to tell that the operation started waiting, for the waits that happen
/// before the transfer probe is registered (the start gate), where nothing else
/// would speak for the operation, and for an instant op (`instant_outage.rs`),
/// which never has a probe. Waits inside the transfer don't need one: the
/// probe's heartbeat carries the wait to the UI within a second.
pub(crate) struct OutageAnnounce<'a> {
    pub sink: &'a dyn OperationEventSink,
    pub operation_id: &'a OperationId,
    pub operation_type: WriteOperationType,
}

/// Which session each of a call's volumes was on when the call STARTED
/// ([`Volume::connection_generation`]), in the order of the call's volume list.
///
/// ❗ Taken right before the call, never after its error: by then a sibling's
/// reconnect may have moved the generation, and the snapshot would hide exactly
/// the race it exists to see.
#[derive(Debug, Clone)]
pub(crate) struct StartedOn(Vec<Option<u64>>);

impl StartedOn {
    /// The generations `volumes` are on right now.
    pub(crate) fn now(volumes: &[&Arc<dyn Volume>]) -> Self {
        Self(volumes.iter().map(|volume| volume.connection_generation()).collect())
    }

    /// Whether `volume`, at `index` in the call's list, was reconnected while
    /// the call ran: it reads live on a NEWER session than the call started on.
    /// Live on the same session means the error was that session's own, and a
    /// volume (or a snapshot) without a generation proves nothing.
    fn replaced(&self, index: usize, volume: &Arc<dyn Volume>) -> bool {
        let Some(Some(started)) = self.0.get(index) else {
            return false;
        };
        volume.connection_state().is_some_and(ConnectionState::is_live)
            && volume.connection_generation().is_some_and(|now| now > *started)
    }
}

/// Waits for every volume in `volumes` that's out, one after the other.
///
/// [`OutageEnd::NotWaitable`] when none of them is out in a way it can come back
/// from: the caller's failure is about something else, and stays its failure.
pub(crate) async fn wait_while_out(
    state: &Arc<WriteOperationState>,
    volumes: &[&Arc<dyn Volume>],
    announce: Option<&OutageAnnounce<'_>>,
) -> OutageEnd {
    // No failing call to judge (the start gate), so no snapshot: nothing here
    // can prove an error stale.
    wait_out(state, volumes, &StartedOn(Vec::new()), None, announce).await
}

/// [`wait_while_out`], for a failure from a call that started on `started_on`,
/// within that item's `budget`.
async fn wait_out(
    state: &Arc<WriteOperationState>,
    volumes: &[&Arc<dyn Volume>],
    started_on: &StartedOn,
    budget: Option<&WaitBudget>,
    announce: Option<&OutageAnnounce<'_>>,
) -> OutageEnd {
    // ❗ First of all: with one volume switched off the work is over, however the others
    // stand, so there's nothing to wait for one of them for.
    if volumes.iter().any(|volume| is_switched_off(volume.as_ref())) {
        return OutageEnd::NotWaitable;
    }
    let mut back = false;
    for (index, volume) in volumes.iter().enumerate() {
        if started_on.replaced(index, volume) {
            // Someone else's reconnect (a sibling's wait, a pane's backoff)
            // already brought it back: the error was the old session's. ❌ Not
            // `Outages::back`: this waiter never joined the lane's record, and
            // another may be in a NEWER outage on it.
            log::info!(
                target: "copy",
                "volume outage: volumeName={:?} was reconnected while the call ran; running it again",
                LogPrivate::volume(volume.name()),
            );
            back = true;
            continue;
        }
        if volume.connection_state() != Some(ConnectionState::Disconnected) {
            continue;
        }
        if let Some(budget) = budget.filter(|budget| budget.is_spent(&state.outage_policy)) {
            return item::gave_up(budget);
        }
        match wait_for_volume(state, volume, budget, announce).await {
            OutageEnd::Back => back = true,
            // A volume that's out but can't be waited for is the same answer as
            // one that isn't out: look at the next.
            OutageEnd::NotWaitable => {}
            ended => return ended,
        }
    }
    if back { OutageEnd::Back } else { OutageEnd::NotWaitable }
}

/// Runs `call`, and when it fails on a transport error, waits for the server and
/// runs it again, within one [`WaitBudget`].
///
/// ❗ Only for a call that's safe to run twice: a read (a listing, a `stat`), or
/// a create whose second run answers `AlreadyExists` and is read as "there".
/// A write that may have half-landed goes through the per-file runner
/// (`volume/stream_pipe.rs`), which clears the attempt's partial first.
pub(crate) async fn through_outages<T, E, F, Fut>(
    state: &Arc<WriteOperationState>,
    volumes: &[&Arc<dyn Volume>],
    call: F,
) -> Result<T, E>
where
    E: OutageFailure,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    through_outages_announced(state, volumes, None, call).await
}

/// [`through_outages`] for work with no other progress to speak for it: `announce` hears of each wait,
/// as [`wait_after_failure_announced`] has it.
pub(crate) async fn through_outages_announced<T, E, F, Fut>(
    state: &Arc<WriteOperationState>,
    volumes: &[&Arc<dyn Volume>],
    announce: Option<&OutageAnnounce<'_>>,
    mut call: F,
) -> Result<T, E>
where
    E: OutageFailure,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let budget = WaitBudget::new();
    let mut started_on = StartedOn::now(volumes);
    let mut error = match call().await {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    loop {
        let failed = error.volume_error();
        // Of several volumes, the error may know it was the destination.
        let dest: Vec<_> = match error.is_the_destinations() {
            true => volumes
                .iter()
                .copied()
                .filter(|volume| state.destination.folder_on(volume).is_some())
                .collect(),
            false => Vec::new(),
        };
        let ended = match (
            synced::wait_for_sync_app(state, &dest, failed, &budget, announce).await,
            announce,
        ) {
            (Some(ended), _) => ended,
            (None, Some(announce)) => {
                wait_after_failure_announced(state, failed, volumes, &started_on, &budget, announce).await
            }
            (None, None) => wait_after_failure(state, failed, volumes, &started_on, &budget).await,
        };
        match ended {
            OutageEnd::Back => {}
            OutageEnd::Cancelled => return Err(error.into_cancelled()),
            ended @ (OutageEnd::GaveUp { .. } | OutageEnd::NotWaitable) => {
                let lost = lost_connection(ended, error.volume_error(), volumes);
                return Err(error.with_lost_connection(lost));
            }
        }
        started_on = StartedOn::now(volumes);
        error = match run_again(state, call()).await {
            Some(Ok(value)) => return Ok(value),
            Some(Err(error)) => error,
            None => return Err(error.into_cancelled()),
        };
    }
}

/// What [`through_outages`] needs of a call's error: the `VolumeError` to judge
/// the outage by, the same failure recast as the cancel that ended a wait, and
/// a place for what the wait learned. A bare `VolumeError`, or one that also
/// carries where it happened (`volume::transfer_error::PathedVolumeError`),
/// which keeps that through the wait and words a lost server connection as one.
pub(crate) trait OutageFailure {
    fn volume_error(&self) -> &VolumeError;
    fn into_cancelled(self) -> Self;
    /// Whether the error says itself that the destination failed. `false` for one that can't say.
    fn is_the_destinations(&self) -> bool {
        false
    }
    /// The same failure, carrying the connection that ended the work. A failure
    /// with nowhere to keep it (a bare `VolumeError`) stays what it was.
    fn with_lost_connection(self, _lost: Option<LostConnection>) -> Self
    where
        Self: Sized,
    {
        self
    }
}

/// The server connection an item's work ended on, as the outage wait saw it:
/// the fact behind "Lost the connection to {server}"
/// (`WriteOperationError::ServerConnectionLost`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LostConnection {
    /// The server's volume, named as the volume names itself.
    pub(crate) volume_name: String,
    /// How long the work waited for it before it stopped. `None` when waiting
    /// couldn't help: a sign-in only a person can give.
    pub(crate) gave_up_after: Option<Duration>,
    /// A person switched Cmdr's direct connection to it off, which is why it's gone
    /// (`WriteOperationError::DirectConnectionOff`).
    pub(crate) switched_off: bool,
}

/// What a wait that ENDED an item's work learned about its connection, for the
/// error the person reads: `Some` only for a transport fault while a server
/// volume's session reads not live (`Disconnected`, or a sign-in it needs), or
/// once a wait gave up on a server, which counts as lost whatever its session
/// reads: the first server in `volumes`, so name the failing side first.
///
/// ❗ Typed facts only, ❌ never a path or a message: the backend says it's a
/// server ([`BackendKind::is_server`](cmdr_fs::volume::BackendKind::is_server)),
/// so a phone over ADB keeps its device wording and a local disk or MTP (no
/// session) keeps whatever its error says. A server that reads LIVE and wasn't
/// waited for proves no lost connection either: the error was about something
/// else, and keeps its own words.
pub(crate) fn lost_connection(
    ended: OutageEnd,
    error: &VolumeError,
    volumes: &[&Arc<dyn Volume>],
) -> Option<LostConnection> {
    let gave_up_after = match ended {
        OutageEnd::GaveUp { waited } => Some(waited),
        OutageEnd::NotWaitable => None,
        OutageEnd::Back | OutageEnd::Cancelled => return None,
    };
    error.transport_fault()?;
    let gone = |volume: &&&Arc<dyn Volume>| {
        volume.backend_kind().is_server() && volume.connection_state().is_some_and(|state| !state.is_live())
    };
    // One a person switched off is the reason, even beside another that dropped.
    let switched_off = volumes.iter().find(|volume| is_switched_off(volume.as_ref()));
    let given_up_on = |volume: &&&Arc<dyn Volume>| gave_up_after.is_some() && volume.backend_kind().is_server();
    let server = switched_off
        .or_else(|| volumes.iter().find(gone))
        .or_else(|| volumes.iter().find(given_up_on))?;
    Some(LostConnection {
        volume_name: server.name().to_owned(),
        gave_up_after,
        switched_off: switched_off.is_some(),
    })
}

impl OutageFailure for VolumeError {
    fn volume_error(&self) -> &VolumeError {
        self
    }

    fn into_cancelled(self) -> Self {
        cancelled()
    }
}

/// The error a cancel during a wait reports: the cancel is why the work stopped,
/// so the post-loop must see it as one and emit `write-cancelled`, never log the
/// person's own click as a failed transfer.
pub(crate) fn cancelled() -> VolumeError {
    VolumeError::Cancelled("Operation cancelled by user".into())
}

/// Waits for ONE volume that reads `Disconnected`. See the module docs.
async fn wait_for_volume(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    budget: Option<&WaitBudget>,
    announce: Option<&OutageAnnounce<'_>>,
) -> OutageEnd {
    let policy = state.outage_policy;
    let lane = volume.lane_key();
    let name = volume.name().to_owned();
    let outages = state.scope().stores().outages();
    let (mut deadline, _membership) = match Outages::join(outages, &lane, state.born, policy.budget) {
        Joined::Waiting { deadline, membership } => (deadline, membership),
        Joined::AlreadyGaveUp { waited } => {
            // This outage was waited out already, by work queued before it gave
            // up. One look before agreeing: the volume may be back by now, and
            // with no pane on it, nothing else would have noticed.
            log::info!(
                target: "copy",
                "volume outage: volumeName={name:?} already timed out for work queued before; trying it once",
                name = LogPrivate::volume(&name)
            );
            rejoin_if_served_again(state, volume);
            return match attempt_once(state, volume, None).await {
                Attempt::Reconnected => {
                    outages.back(&lane);
                    OutageEnd::Back
                }
                Attempt::Cancelled => OutageEnd::Cancelled,
                Attempt::Failed | Attempt::Hopeless => OutageEnd::GaveUp { waited },
            };
        }
    };

    // The item may have stood still before this outage: whichever runs out first.
    if let Some(budget) = budget {
        deadline = deadline.min(budget.deadline(&policy));
    }

    let slot = state.outage.begin(&name);
    let _phase = TaskPhaseGuard::enter(TaskPhase::WaitingForVolume);
    log::warn!(
        target: "copy",
        "volume outage: volumeName={name:?} went away; waiting up to {:?} for it to come back",
        deadline.saturating_duration_since(crate::rt::time::now()),
        name = LogPrivate::volume(&name),
    );
    if let Some(announce) = announce {
        announce_wait(state, announce);
    }

    let started = crate::rt::time::now();
    let mut failed_attempts = 0;
    let mut next_attempt = crate::rt::time::now();
    let mut rejoined = false;
    loop {
        if state.work_stopped() {
            return OutageEnd::Cancelled;
        }
        if state.pause_gate.is_paused() {
            // A paused operation dials nothing and its budget stops with it:
            // whoever paused it is deciding, and a Resume is a fresh question.
            if state.stop_or_park_async().await {
                return OutageEnd::Cancelled;
            }
            deadline = deadline.max(crate::rt::time::now() + policy.budget);
            if let Some(budget) = budget {
                budget.resumed(state);
            }
            next_attempt = crate::rt::time::now();
            continue;
        }
        match volume.connection_state() {
            Some(live) if live.is_live() => return came_back(outages, &lane, &name, started),
            Some(ConnectionState::Disconnected) => {}
            // A sign-in, a host key, a connection a person switched off, or no session
            // at all: not something time fixes. The pane offers the sign-in; the
            // transfer fails as before.
            _ => return OutageEnd::NotWaitable,
        }
        let now = crate::rt::time::now();
        if now >= deadline {
            let stood_still = budget.map(WaitBudget::stood_still_for).unwrap_or_default();
            let waited = outages.gave_up(&lane, stood_still);
            log::warn!(
                target: "copy",
                "volume outage: volumeName={name:?} didn't come back within {:?}; giving up",
                now.saturating_duration_since(started),
                name = LogPrivate::volume(&name),
            );
            return OutageEnd::GaveUp { waited };
        }
        if now >= next_attempt {
            if !rejoined && rejoin_if_served_again(state, volume) {
                rejoined = true;
                log::info!(
                    target: "copy",
                    "volume outage: volumeName={name:?} left the registry and is served again; rejoining it to carry on",
                    name = LogPrivate::volume(&name),
                );
            }
            if !rejoined && is_let_go(volume) {
                // `None`: a cancel or the deadline ended the attempt, and the loop reads which.
                let Some(up_to_person) = reopen(state, volume, deadline).await else {
                    continue;
                };
                rejoined = rejoin_if_served_again(state, volume);
                // An instant op has no heartbeat to carry the news to the windows.
                if slot.set_by_hand(up_to_person && !rejoined)
                    && let Some(announce) = announce
                {
                    announce_wait(state, announce);
                }
            }
            match attempt_once(state, volume, Some(deadline)).await {
                Attempt::Reconnected => return came_back(outages, &lane, &name, started),
                Attempt::Cancelled => return OutageEnd::Cancelled,
                Attempt::Hopeless => return OutageEnd::NotWaitable,
                Attempt::Failed => {
                    failed_attempts += 1;
                    next_attempt = crate::rt::time::now() + policy.delay_after(failed_attempts);
                }
            }
            continue;
        }
        // Sleep to the next attempt, the deadline, or the next look (a pause, or
        // a reconnect someone else made), whichever comes first. A cancel ends
        // it at once.
        let wake = next_attempt.min(deadline).min(now + policy.poll_every);
        tokio::select! {
            biased;
            () = state.stop_work.cancelled() => return OutageEnd::Cancelled,
            () = crate::rt::time::sleep_until(wake) => {}
        }
    }
}

/// Whether `volume`, which the registry let go mid-outage (its share's last
/// mount went away, so its own reconnect stopped for good), may dial again
/// because a successor now serves its share: the registered volume at its root,
/// on its lane, that isn't itself. The backend decides
/// ([`Volume::rejoin_as_superseded`]); `false` leaves the wait as it was, which
/// gives up at the budget if nothing changes.
///
/// ❗ The operation carries on with the instance it HOLDS, never the successor:
/// every task of a running operation holds its `Arc`s for the whole run, and
/// that instance's own credentials keep the rights the work started with.
fn rejoin_if_served_again(state: &Arc<WriteOperationState>, volume: &Arc<dyn Volume>) -> bool {
    if !is_let_go(volume) {
        return false;
    }
    let Some((_, successor)) = state.scope().host().volumes().find_by_root(volume.root()) else {
        return false;
    };
    !std::ptr::addr_eq(Arc::as_ptr(&successor), Arc::as_ptr(volume))
        && successor.lane_key() == volume.lane_key()
        && volume.rejoin_as_superseded(successor.as_ref())
}

/// Whether the registry let `volume` go: its share's last mount went away.
fn is_let_go(volume: &Arc<dyn Volume>) -> bool {
    volume.retirement().is_some_and(Retirement::is_retired)
}

/// Asks the host to open the share again ([`OperationVolumes::reopen_share`](crate::host::OperationVolumes::reopen_share)),
/// and answers whether that's up to the person. `None` when the work stopped or the deadline
/// passed first.
///
/// ❗ No attempt timeout, unlike [`attempt_once`]: the host bounds its own steps, and a mount
/// dropped halfway only has to be taken away again.
async fn reopen(state: &Arc<WriteOperationState>, volume: &Arc<dyn Volume>, deadline: Instant) -> Option<bool> {
    tokio::select! {
        biased;
        () = state.stop_work.cancelled() => None,
        () = crate::rt::time::sleep_until(deadline) => None,
        answer = state.scope().host().volumes().reopen_share(volume) => Some(answer),
    }
}

/// Holds the current copy task (if any) in a phase, and puts back the one it
/// was in when it drops: a walker that waited goes back to `walking`, not to a
/// wait that's over. A no-op outside a copy task.
struct TaskPhaseGuard(Option<TaskPhase>);

impl TaskPhaseGuard {
    fn enter(phase: TaskPhase) -> Self {
        let previous = current_task_phase();
        set_task_phase(phase);
        Self(previous)
    }
}

impl Drop for TaskPhaseGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.0 {
            set_task_phase(previous);
        }
    }
}

fn came_back(outages: &Outages, lane: &LaneKey, name: &str, started: Instant) -> OutageEnd {
    outages.back(lane);
    log::info!(
        target: "copy",
        "volume outage: volumeName={name:?} is back after {:?}; carrying on",
        crate::rt::time::now().saturating_duration_since(started),
        name = LogPrivate::volume(name),
    );
    OutageEnd::Back
}

enum Attempt {
    Reconnected,
    Failed,
    /// The backend can't come back on its own: no reconnect at all, or a
    /// credential only a person can fix.
    Hopeless,
    Cancelled,
}

/// One reconnect, raced against a cancel and (when given) the deadline, and
/// bounded by the policy's attempt timeout: an attempt that never returns (an
/// SMB handshake a server accepted and never answered, `#406`) is dropped and
/// counts as still down, so the next tick dials afresh instead of the whole
/// wait sitting on it until the budget runs out.
async fn attempt_once(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    deadline: Option<Instant>,
) -> Attempt {
    let until_deadline = async {
        match deadline {
            Some(at) => crate::rt::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    };
    let attempt_timeout = state.outage_policy.attempt_timeout;
    let result = tokio::select! {
        biased;
        () = state.stop_work.cancelled() => return Attempt::Cancelled,
        // The loop reads the deadline next and gives up; an attempt still
        // dialing then is dropped, which the backends' single-flight tolerates.
        () = until_deadline => return Attempt::Failed,
        result = crate::rt::time::timeout(attempt_timeout, volume.attempt_reconnect()) => match result {
            Ok(result) => result,
            Err(_elapsed) => {
                log::warn!(
                    target: "copy",
                    "volume outage: a reconnect attempt to volumeName={:?} didn't return within {attempt_timeout:?}; \
                     dropping it and trying again on the next tick",
                    LogPrivate::volume(volume.name()),
                );
                return Attempt::Failed;
            }
        },
    };
    match result {
        Ok(()) => Attempt::Reconnected,
        // No reconnect story at all, or the server refused the saved
        // credentials (the backend already asked the pane to offer Sign in, and
        // dialing again risks locking the account), or the server can't encrypt
        // while "Always require SMB encryption" is on (the same answer until the
        // server or the setting changes). Likewise a server that didn't confirm the
        // negotiation, or can't agree on the encryption its share requires (#931). And a
        // connection a person switched off is theirs to switch on again.
        Err(
            VolumeError::NotSupported
            | VolumeError::PermissionDenied { .. }
            | VolumeError::NeedsPassword { .. }
            | VolumeError::EncryptionRequired(_)
            | VolumeError::NegotiationInvalid(_)
            | VolumeError::EncryptionUnavailable(_)
            | VolumeError::DirectConnectionOff(_),
        ) => Attempt::Hopeless,
        Err(error) => {
            log::debug!(target: "copy", "volume outage: reconnect attempt failed: {error}", error = LogError(&error));
            Attempt::Failed
        }
    }
}

/// Tells the windows the operation started waiting: the newest tick it emitted,
/// re-sent so `enrich_progress` classifies it (`Reconnecting`, with the volume's
/// name), or an opening scan tick when it hasn't emitted one yet.
fn announce_wait(state: &Arc<WriteOperationState>, announce: &OutageAnnounce<'_>) {
    // An instant op has no scan: its first event names the one call it's on.
    let phase = match announce.operation_type {
        WriteOperationType::Rename | WriteOperationType::CreateFolder | WriteOperationType::CreateFile => {
            WriteOperationPhase::InstantChange
        }
        _ => WriteOperationPhase::Scanning,
    };
    let event = state.last_progress().unwrap_or_else(|| {
        WriteProgressEvent::new(announce.operation_id, announce.operation_type, phase, None, 0, 0, 0, 0)
    });
    state.emit_progress_via_sink(announce.sink, event);
}

#[cfg(test)]
#[path = "volume_outage_tests.rs"]
mod tests;
