//! The one registry of in-flight turns, keyed by conversation: who can be stopped, and since
//! which row the running turn has been writing.
//!
//! ⚠️ **It lives here, below `commands/`, because a WAKE has to register too.** A wake is a
//! multi-second background turn spending the user's money, which `docs/design-principles.md`
//! requires be cancelable; its runner sits in `agent/wake/` and may not import upward. Both
//! halves registering in one place is also what lets `ask_cmdr_cancel` stop either one without
//! knowing which it is.
//!
//! **Several registrations per thread, on purpose.** A send registers BEFORE it reaches the
//! thread's single-flight lock (so an immediate Stop finds it), which means a send queued behind
//! a running turn is registered at the same time as that turn. So each registration is its own
//! entry: a Stop trips every one of the thread's turns, the running and the queued alike, and a
//! turn that ends removes only its own.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use tokio_util::sync::CancellationToken;

use super::spend_pause::{PauseSlot, SpendQuestion};
use crate::ignore_poison::IgnorePoison;
use crate::settings::AskCmdrSwitch;

const LOG_TARGET: &str = "agent::chat";

/// Which turn an event belongs to: the generation of the turn's registration, distinct for every
/// turn for the life of the process. Every event a turn emits carries it (`stream::AskCmdrTurn`),
/// and the send answers it, so the rail can tell a late terminal of a turn it already ended from
/// the one it is showing now. `i64` because it crosses to TypeScript as a `number`.
pub type TurnRun = i64;

/// One turn's entry: its Stop and its spend pause.
struct Entry {
    generation: TurnRun,
    token: CancellationToken,
    pause: Arc<PauseSlot>,
}

/// One thread's live registrations, each tagged with the generation that owns it.
type Registrations = Vec<Entry>;

/// Every live registration, by conversation.
static CANCELS: LazyLock<Mutex<HashMap<i64, Registrations>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// How many times [`cancel_all`] ran, whether or not a turn was registered. ❗ Read and moved only under
/// [`CANCELS`]' lock.
static STOPS: AtomicU64 = AtomicU64::new(0);

/// Hands out a distinct generation per registration, so dropping one never removes another.
static NEXT_GENERATION: AtomicI64 = AtomicI64::new(0);

/// The turn running in a thread right now, by conversation.
static IN_FLIGHT: LazyLock<Mutex<HashMap<i64, InFlightTurn>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The turn holding a thread's single-flight lock, as a reloaded rail needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InFlightTurn {
    /// The thread's last `seq` when the turn took the lock: rows after it belong to that turn.
    pub since_seq: i64,
    /// The turn's run, which its events carry. A reloaded rail learns it here, so a Stop before
    /// the turn's next event (a long tool call, a model thinking) still knows which terminal is its
    /// own (#802).
    pub run: TurnRun,
}

/// One turn's place in the registry. The token is what the turn watches; dropping the
/// registration removes exactly this entry, so a turn that returns early or panics can't leave
/// a token behind for a later turn on the same thread to be stopped by.
pub struct CancelRegistration {
    conversation_id: i64,
    generation: TurnRun,
    token: CancellationToken,
    pause: Arc<PauseSlot>,
}

impl CancelRegistration {
    /// The token the turn hands to the runtime.
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// The turn this registration belongs to, which every event it emits carries.
    pub fn run(&self) -> TurnRun {
        self.generation
    }

    /// The slot the turn waits on when it pauses on spend, which [`keep_going`] answers.
    pub fn pause_slot(&self) -> Arc<PauseSlot> {
        self.pause.clone()
    }
}

impl Drop for CancelRegistration {
    fn drop(&mut self) {
        let mut cancels = CANCELS.lock_ignore_poison();
        if let Some(entries) = cancels.get_mut(&self.conversation_id) {
            entries.retain(|entry| entry.generation != self.generation);
            if entries.is_empty() {
                cancels.remove(&self.conversation_id);
            }
        }
    }
}

/// The [`cancel_all`] stops a turn's gates resolved after: read BEFORE them, handed to
/// [`register_cancel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopsSeen(u64);

/// The stops so far. ❗ Read it before the first gate a turn passes (Ask Cmdr's switch, cloud consent).
pub fn stops_seen() -> StopsSeen {
    let _cancels = CANCELS.lock_ignore_poison();
    StopsSeen(STOPS.load(Ordering::Relaxed))
}

/// Register a fresh cancel token for one turn of a conversation.
///
/// Called BEFORE the turn's thread is spawned, so a stop arriving immediately still lands on a
/// registered token rather than on an empty map.
///
/// ❗ A [`cancel_all`] since `seen` (cloud AI or Ask Cmdr turned off, a policy narrowing) landed after
/// the turn's gates said yes and before it had an entry to trip: its token is tripped at once, so the
/// turn ends as stopped and never calls the provider. Checked under the lock `cancel_all` takes, so no
/// stop falls between the two.
pub fn register_cancel(conversation_id: i64, seen: StopsSeen) -> CancelRegistration {
    let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    let token = CancellationToken::new();
    let pause = Arc::new(PauseSlot::default());
    let mut cancels = CANCELS.lock_ignore_poison();
    if STOPS.load(Ordering::Relaxed) != seen.0 {
        token.cancel();
    }
    cancels.entry(conversation_id).or_default().push(Entry {
        generation,
        token: token.clone(),
        pause: pause.clone(),
    });
    drop(cancels);
    CancelRegistration {
        conversation_id,
        generation,
        token,
        pause,
    }
}

/// What one Stop found in a thread's registry: how many terminals the rail should wait for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelOutcome {
    /// Registrations this Stop tripped that no earlier Stop had: each owes a terminal nobody
    /// was waiting for before.
    pub tripped: usize,
    /// Every registration still alive, tripped now or earlier: each still owes its terminal.
    /// Zero means no turn runs or waits in the thread, so no terminal is coming at all.
    pub live: usize,
}

/// Trip every registered turn for a thread: the running one and any queued behind it.
/// Idempotent: an unknown id (already finished, or never started) trips nothing. A clean stop at
/// the next tool boundary or stream chunk, ❌ never a hard abort.
pub fn cancel_turn(conversation_id: i64) -> CancelOutcome {
    let cancels = CANCELS.lock_ignore_poison();
    let Some(entries) = cancels.get(&conversation_id) else {
        return CancelOutcome { tripped: 0, live: 0 };
    };
    let mut tripped = 0;
    for Entry { token, .. } in entries {
        if !token.is_cancelled() {
            token.cancel();
            tripped += 1;
        }
    }
    CancelOutcome {
        tripped,
        live: entries.len(),
    }
}

/// Answer a thread's spend pause with Keep going. `true` when a turn was waiting on one; `false`
/// for a stale click (the turn went on, stopped, or never paused). Single-flight means at most one
/// of a thread's registrations runs, so at most one can be paused.
pub fn keep_going(conversation_id: i64) -> bool {
    let slots: Vec<Arc<PauseSlot>> = CANCELS
        .lock_ignore_poison()
        .get(&conversation_id)
        .map(|entries| entries.iter().map(|entry| entry.pause.clone()).collect())
        .unwrap_or_default();
    slots.iter().any(|slot| slot.keep_going())
}

/// The question a thread's running turn is paused on, or `None` when none is paused. A reloaded rail
/// reads it to put the question back on screen.
pub fn spend_question(conversation_id: i64) -> Option<SpendQuestion> {
    CANCELS
        .lock_ignore_poison()
        .get(&conversation_id)?
        .iter()
        .find_map(|entry| entry.pause.question())
}

/// Trip every in-flight turn, rail and wake alike: cloud AI was just turned off. Returns how
/// many were tripped. Entries stay registered; each turn's registration removes itself as it
/// winds down. A turn past its gates but not registered yet is stopped by its [`StopsSeen`].
pub fn cancel_all() -> usize {
    let cancels = CANCELS.lock_ignore_poison();
    STOPS.fetch_add(1, Ordering::Relaxed);
    let mut tripped = 0;
    for Entry { token, .. } in cancels.values().flatten() {
        token.cancel();
        tripped += 1;
    }
    tripped
}

/// Ask Cmdr's switch moved: unless it's on, trip every turn, rail and wake alike. Off, the rail
/// shows its gate where the composer was, so a turn left running would have no Stop to press.
/// Each tripped turn ends with its own `Stopped`, which is what tells the rail.
pub fn stop_all_unless_on(switch: AskCmdrSwitch) {
    if switch == AskCmdrSwitch::On {
        return;
    }
    let tripped = cancel_all();
    if tripped > 0 {
        log::info!(target: LOG_TARGET, "Ask Cmdr turned off: stopped {tripped} turn(s)");
    }
}

/// Marks a conversation's turn as running since `since_seq` until dropped. Taken by the
/// single-flight wrapper once it holds the thread's lock, so at most one mark per thread exists.
pub(crate) struct InFlightMark(i64);

impl Drop for InFlightMark {
    fn drop(&mut self) {
        IN_FLIGHT.lock_ignore_poison().remove(&self.0);
    }
}

/// Record that turn `run` now runs in `conversation_id`, writing rows after `since_seq`.
pub(crate) fn mark_in_flight(conversation_id: i64, since_seq: i64, run: TurnRun) -> InFlightMark {
    IN_FLIGHT
        .lock_ignore_poison()
        .insert(conversation_id, InFlightTurn { since_seq, run });
    InFlightMark(conversation_id)
}

/// The turn running in the thread, or `None` when none runs. A reload reads it to tell the running
/// turn's result-less calls from a crashed turn's, and to know the running turn's run.
pub fn turn_in_flight(conversation_id: i64) -> Option<InFlightTurn> {
    IN_FLIGHT.lock_ignore_poison().get(&conversation_id).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registry is a process-global, so the ids here are deliberately far from anything the
    /// other tests use.
    #[test]
    fn a_registered_turn_can_be_stopped_and_an_unknown_one_is_a_no_op() {
        let registration = register_cancel(-9_001, stops_seen());
        let token = registration.token();
        assert!(!token.is_cancelled());

        cancel_turn(-9_002); // nothing running under that id
        assert!(
            !token.is_cancelled(),
            "a stop for another thread must not touch this one"
        );

        assert_eq!(cancel_turn(-9_001), CancelOutcome { tripped: 1, live: 1 });
        assert!(token.is_cancelled());
    }

    /// ⚠️ The rail waits for one terminal per turn a Stop reaches. A second Stop of a turn still
    /// winding down owes no new terminal, but the turn is live: its first one is still coming. And
    /// a Stop that reaches nothing must say so, or the rail waits for a terminal that never comes
    /// and takes the thread's NEXT turn for it.
    #[test]
    fn a_second_stop_trips_nothing_new_but_still_sees_the_live_turn() {
        let running = register_cancel(-9_011, stops_seen());

        assert_eq!(cancel_turn(-9_011), CancelOutcome { tripped: 1, live: 1 });
        assert_eq!(cancel_turn(-9_011), CancelOutcome { tripped: 0, live: 1 });

        drop(running);
        assert_eq!(cancel_turn(-9_011), CancelOutcome { tripped: 0, live: 0 });
    }

    /// Turning cloud AI off stops every running turn at once, rail and wake alike, whatever
    /// thread they belong to.
    #[test]
    fn cancel_all_trips_every_registered_turn() {
        let first = register_cancel(-9_101, stops_seen());
        let second = register_cancel(-9_102, stops_seen());

        assert!(cancel_all() >= 2, "both turns were registered");
        assert!(first.token().is_cancelled());
        assert!(second.token().is_cancelled());
    }

    /// ❗ "Allow cloud AI" going off while a send or a wake is past its gates and not registered yet
    /// finds nothing to trip. The registration made after it is stopped at once, so no call goes out.
    #[test]
    fn a_stop_between_the_gates_and_the_registration_stops_the_turn() {
        let seen = stops_seen();
        cancel_all();

        assert!(register_cancel(-9_151, seen).token().is_cancelled());
        assert!(
            !register_cancel(-9_151, stops_seen()).token().is_cancelled(),
            "a turn whose gates resolved after the stop runs"
        );
    }

    /// ⚠️ A send registers before it waits for the thread's lock, so a queued send is registered
    /// while the running turn still is. It used to overwrite the running turn's token, which made
    /// that turn unstoppable.
    #[test]
    fn a_queued_send_never_replaces_the_running_turns_token() {
        let running = register_cancel(-9_201, stops_seen());
        let _queued = register_cancel(-9_201, stops_seen());

        cancel_turn(-9_201);

        assert!(running.token().is_cancelled());
    }

    /// A Stop pressed while a send is queued stops the queued send as well as the running turn:
    /// the user asked the thread to stop, not one of its turns.
    #[test]
    fn a_stop_during_queued_trips_both_turns() {
        let running = register_cancel(-9_301, stops_seen());
        let queued = register_cancel(-9_301, stops_seen());

        assert_eq!(cancel_turn(-9_301), CancelOutcome { tripped: 2, live: 2 });

        assert!(running.token().is_cancelled());
        assert!(queued.token().is_cancelled());
    }

    /// The running turn ending must take only its own entry: the queued turn that starts next has
    /// to stay stoppable.
    #[test]
    fn ending_one_turn_leaves_the_other_registered() {
        let running = register_cancel(-9_401, stops_seen());
        let queued = register_cancel(-9_401, stops_seen());

        drop(running);
        cancel_turn(-9_401);

        assert!(queued.token().is_cancelled());
    }

    /// ⚠️ A turn that returned early must not leave its token behind: the next turn on the same
    /// thread would then be cancellable by a stop meant for the previous one.
    #[test]
    fn dropping_the_registration_clears_the_entry() {
        let registration = register_cancel(-9_003, stops_seen());
        let token = registration.token();
        drop(registration);

        cancel_turn(-9_003);
        assert!(
            !token.is_cancelled(),
            "the entry was gone, so there was nothing to trip"
        );
    }

    /// ⚠️ With Ask Cmdr off, the rail shows its gate in place of the composer, so a turn still
    /// running would have no Stop left to press and would keep spending.
    #[test]
    fn turning_ask_cmdr_off_stops_every_running_turn() {
        let running = register_cancel(-9_601, stops_seen());

        stop_all_unless_on(AskCmdrSwitch::On);
        assert!(!running.token().is_cancelled(), "a switch that stayed on stops nothing");

        stop_all_unless_on(AskCmdrSwitch::Off);
        assert!(running.token().is_cancelled());

        let managed = register_cancel(-9_602, stops_seen());
        stop_all_unless_on(AskCmdrSwitch::ManagedOff);
        assert!(
            managed.token().is_cancelled(),
            "a policy pinning it off stops turns too"
        );
    }

    #[test]
    fn the_in_flight_mark_reads_back_until_the_turn_ends() {
        assert_eq!(turn_in_flight(-9_501), None);

        let mark = mark_in_flight(-9_501, 41, 7);
        assert_eq!(turn_in_flight(-9_501), Some(InFlightTurn { since_seq: 41, run: 7 }));

        drop(mark);
        assert_eq!(turn_in_flight(-9_501), None);
    }
}
