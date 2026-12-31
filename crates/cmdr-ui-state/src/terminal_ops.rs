//! Terminal-ops ring buffer: the last few write operations that SETTLED
//! (completed, cancelled, or failed), for the `await operation_complete`
//! condition and `operation_status` (through `crates/cmdr-tools/src/hosted/settled_ops.rs`), plus
//! the one change signal that fires when an operation settles OR parks on a
//! question, so `operation_status` waits without polling.
//!
//! **Why a ring at all.** The operation manager removes an op from its registry
//! the moment it settles (removal-on-terminal, `crates/cmdr-operations/DETAILS.md`),
//! and `operations-changed` fires AFTER that removal — so a completed or
//! cancelled op leaves the snapshot entirely (`LifecycleStatus` never reaches
//! `Done`/`Cancelled` at all, on a record or on a snapshot). Their outcome lives
//! ONLY in the dedicated terminal events (`write-complete` / `write-cancelled`).
//! So an `await operation_complete <id>` that arrives just after the op finished
//! would find the id in neither the live set nor anywhere else and hang. This
//! ring records those terminal events at their emit site (the `TauriEventSink`,
//! the same emit-site pattern as `listing_errors`) so the await can report an
//! honest terminal status instead.
//!
//! A FAILED op is the one that also survives elsewhere: the manager retains it
//! out-of-band, so `Failed` does reach the snapshot (never a live record) until
//! the user dismisses it. This ring still records it, because the ring is the
//! uniform answer for all three outcomes and doesn't depend on the user leaving
//! a failure undismissed. See `crates/cmdr-operations/DETAILS.md` § "Retained
//! failures".
//!
//! Ring-buffered to 20 entries per agent, and 20 for everybody else: enough for a slow agent to catch a recent
//! settle, small enough that a busy batch session pays a bounded memory cost. A
//! settled op can be pushed off by newer settles before a slow agent awaits it;
//! that's acceptable — the await then returns an honest "unknown operationId"
//! rather than a wrong answer.
//!
//! **The change signal** ([`subscribe`]) bumps after each [`settle`] (`write-settled`, which carries the
//! skip list) and each [`note`]: a park (the sink's conflict, sources-gone, and Locked-items emits,
//! `host_wiring/operations/sinks.rs`), a change of state (`operations-changed`), and an operation's
//! progress, which only a waiter that follows that operation hears. It carries no payload: a waiter
//! re-reads the state it cares about.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use cmdr_agent_tools::{SettledOp, SkipList};
use cmdr_grants::AgentId;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::SkippedItems;
use tokio::sync::watch;

/// One settled operation: how it ended, as its terminal event said.
#[derive(Debug, Clone)]
pub struct TerminalOp {
    /// The operation.
    pub operation_id: OperationId,
    /// The kind, the ending (a typed enum mapped one-to-one from the terminal
    /// event, never a message substring), and the counts that event carried.
    pub outcome: SettledOp,
    /// The outside agent that started it, if one did: each has its own room in the ring.
    started_by: Option<AgentId>,
    /// Wall-clock millis since UNIX epoch; matches JS `Date.now()`.
    pub settled_at_unix_ms: u64,
}

/// Per agent, and for everybody else together. An agent under a grant would otherwise see its own ending go as
/// others' operations end, which it isn't told of.
const CAPACITY: usize = 20;

static BUFFER: LazyLock<Mutex<VecDeque<TerminalOp>>> = LazyLock::new(|| Mutex::new(VecDeque::new()));

/// Bumped on every settle and every park; see the module doc.
static CHANGES: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

/// The signal of each operation somebody follows the progress of: every bump of [`CHANGES`], and its own
/// progress. Gone with its last waiter.
static FOLLOWED: LazyLock<Mutex<HashMap<OperationId, watch::Sender<u64>>>> = LazyLock::new(Mutex::default);

/// Record a settled operation and wake waiters, as the entry stands (tests only: the app records
/// through [`record_quietly`] and [`settle`]).
#[cfg(any(test, feature = "testing"))]
pub fn record(operation_id: &OperationId, outcome: SettledOp) {
    record_quietly(operation_id, outcome, None);
    bump();
}

/// Record an ending without waking waiters, called from `TauriEventSink`'s terminal emit sites right
/// where `write-complete` / `write-cancelled` / `write-error` fires. The entry's skip list is
/// [`SkipList::Pending`], which `operation_status` reads as "not at rest yet", until `write-settled`
/// follows (always: the engine's settled guard fires once per operation) and [`settle`] fills it in
/// and wakes waiters, so no read answers "completed" before the skip list is in.
pub fn record_quietly(operation_id: &OperationId, outcome: SettledOp, started_by: Option<AgentId>) {
    let settled_at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let entry = TerminalOp {
        operation_id: operation_id.clone(),
        outcome,
        started_by,
        settled_at_unix_ms,
    };
    {
        let mut buf = match BUFFER.lock() {
            Ok(b) => b,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut same = buf.iter().enumerate().filter(|(_, op)| op.started_by == started_by);
        let (oldest, held) = (same.next().map(|(at, _)| at), 1 + same.count());
        if let Some(oldest) = oldest.filter(|_| held >= CAPACITY) {
            buf.remove(oldest);
        }
        buf.push_back(entry);
    }
}

/// `write-settled` reached the ring: attach what the operation left out to its entry (when the
/// ring still holds it), and wake waiters. Answers the whole ending, for the journal.
pub fn settle(operation_id: &OperationId, skipped: Option<SkippedItems>) -> Option<SettledOp> {
    let whole = {
        let mut buf = match BUFFER.lock() {
            Ok(b) => b,
            Err(poisoned) => poisoned.into_inner(),
        };
        let entry = buf.iter_mut().rev().find(|op| op.operation_id == *operation_id);
        entry.map(|entry| {
            entry.outcome.skipped = skipped.map_or(SkipList::Unrecorded, SkipList::Known);
            entry.outcome.clone()
        })
    };
    bump();
    whole
}

/// Something happened that a wait may be about. `progressed` names an operation that published progress,
/// which wakes only who follows it. `None` is an operation that parked on a question (its slot is armed
/// before the sink hears, so a woken waiter reads the question) or went to another state.
pub fn note(progressed: Option<&OperationId>) {
    let Some(operation_id) = progressed else {
        return bump();
    };
    if let Some(follower) = followed().get(operation_id) {
        step(follower);
    }
}

/// A receiver that changes on every settle, park, and change of state, and on `progress_of`'s progress when
/// one is named. Subscribe BEFORE reading state, so a change between the read and the wait still wakes it.
pub fn subscribe(progress_of: Option<&OperationId>) -> watch::Receiver<u64> {
    let Some(operation_id) = progress_of else {
        return CHANGES.subscribe();
    };
    let mut followed = followed();
    followed.retain(|_, follower| follower.receiver_count() > 0);
    followed
        .entry(operation_id.clone())
        .or_insert_with(|| watch::channel(0).0)
        .subscribe()
}

fn bump() {
    step(&CHANGES);
    followed().values().for_each(step);
}

/// `send_modify` stores even with no receiver, so a later subscriber's baseline is current.
fn step(signal: &watch::Sender<u64>) {
    signal.send_modify(|n| *n = n.wrapping_add(1));
}

fn followed() -> std::sync::MutexGuard<'static, HashMap<OperationId, watch::Sender<u64>>> {
    match FOLLOWED.lock() {
        Ok(followed) => followed,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The most recent terminal record for `operation_id`, if it's still in the
/// ring. Walks newest-first so a re-used id (shouldn't happen — ids are unique)
/// would resolve to its latest settle.
pub fn lookup(operation_id: &OperationId) -> Option<TerminalOp> {
    let buf = match BUFFER.lock() {
        Ok(b) => b,
        Err(poisoned) => poisoned.into_inner(),
    };
    buf.iter().rev().find(|op| op.operation_id == *operation_id).cloned()
}

/// Empties the ring.
#[cfg(any(test, feature = "testing"))]
pub fn clear_for_test() {
    use cmdr_fs::ignore_poison::IgnorePoison;
    BUFFER.lock_ignore_poison().clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_agent_tools::SettledEnding;
    use cmdr_fs::ignore_poison::IgnorePoison;
    use cmdr_operations::WriteOperationType;

    fn record_as(operation_id: &str, operation_type: WriteOperationType, ending: SettledEnding) {
        record(
            &OperationId::from_wire(operation_id),
            SettledOp {
                operation_type,
                ending,
                files_done: None,
                files_skipped: None,
                bytes_done: None,
                originals_kept: 0,
                error: None,
                skipped: SkipList::Unrecorded,
                not_transferred: None,
                not_confirmed: false,
                stayed_in_source: 0,
                archive_files_left_out: 0,
            },
        );
    }

    /// `BUFFER` is process-global, so these tests can't run concurrently: each one clears it
    /// and then asserts on exactly what it recorded. Under a thread-per-test runner they
    /// interleave and clobber each other (they pass under nextest, which is process-per-test,
    /// so `pnpm check` stays green while a bare `cargo test --lib mcp::` fails a few runs in
    /// ten). Every test that touches the ring takes this lock for its whole body; the one
    /// that only maps enum tokens reads no shared state and needs none. Same shape as the
    /// sibling ring's lock in `listing_errors.rs`.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn record_then_lookup_returns_type_and_status() {
        let _guard = TEST_LOCK.lock_ignore_poison();
        clear_for_test();
        record_as("op-1", WriteOperationType::Copy, SettledEnding::Completed);
        let found = lookup(&OperationId::from_wire("op-1")).expect("recorded op is found");
        assert_eq!(found.operation_id.as_str(), "op-1");
        assert_eq!(found.outcome.operation_type, WriteOperationType::Copy);
        assert_eq!(found.outcome.ending, SettledEnding::Completed);
    }

    #[test]
    fn lookup_unknown_id_is_none() {
        let _guard = TEST_LOCK.lock_ignore_poison();
        clear_for_test();
        record_as("op-1", WriteOperationType::Move, SettledEnding::Cancelled);
        assert!(lookup(&OperationId::from_wire("op-nope")).is_none());
    }

    #[test]
    fn each_ending_maps_to_its_token() {
        assert_eq!(SettledEnding::Completed.token(), "completed");
        assert_eq!(SettledEnding::Cancelled.token(), "cancelled");
        assert_eq!(SettledEnding::Failed.token(), "failed");
    }

    #[test]
    fn a_settle_and_a_park_each_wake_a_subscriber() {
        let _guard = TEST_LOCK.lock_ignore_poison();
        let mut changes = subscribe(None);
        assert!(!changes.has_changed().expect("the sender lives"));
        record_as("op-wake", WriteOperationType::Copy, SettledEnding::Completed);
        assert!(changes.has_changed().expect("the sender lives"), "a settle wakes");
        changes.mark_unchanged();
        note(None);
        assert!(changes.has_changed().expect("the sender lives"), "a park wakes");
    }

    #[test]
    fn progress_wakes_only_who_follows_that_operation() {
        let _guard = TEST_LOCK.lock_ignore_poison();
        let (one, other) = (OperationId::from_wire("op-one"), OperationId::from_wire("op-other"));
        let mut everything = subscribe(None);
        let mut follows = subscribe(Some(&one));
        let woke = |receiver: &mut watch::Receiver<u64>| {
            let woke = receiver.has_changed().expect("the sender lives");
            receiver.mark_unchanged();
            woke
        };
        note(Some(&other));
        assert!(!woke(&mut follows) && !woke(&mut everything), "another one's progress");
        note(Some(&one));
        assert!(woke(&mut follows) && !woke(&mut everything), "its own");
        note(None);
        assert!(woke(&mut follows) && woke(&mut everything), "a park");
        drop(follows);
        // A subscription clears out who left.
        let _another = subscribe(Some(&other));
        assert!(!followed().contains_key(&one));
    }

    #[test]
    fn buffer_drops_oldest_past_capacity() {
        let _guard = TEST_LOCK.lock_ignore_poison();
        clear_for_test();
        for i in 0..(CAPACITY + 5) {
            record_as(&format!("op-{i}"), WriteOperationType::Delete, SettledEnding::Completed);
        }
        // The five oldest are gone; the earliest surviving id is `op-5`.
        assert!(
            lookup(&OperationId::from_wire("op-4")).is_none(),
            "op-4 should have been evicted"
        );
        assert!(
            lookup(&OperationId::from_wire("op-5")).is_some(),
            "op-5 should still be present"
        );
        assert!(
            lookup(&OperationId::from_wire(format!("op-{}", CAPACITY + 4))).is_some(),
            "newest present"
        );
    }

    #[test]
    fn lookup_returns_the_latest_settle_for_an_id() {
        // Ids are unique in production, but the newest-first walk means a
        // re-recorded id resolves to its latest status. Pins that contract.
        let _guard = TEST_LOCK.lock_ignore_poison();
        clear_for_test();
        record_as("op-x", WriteOperationType::Copy, SettledEnding::Cancelled);
        record_as("op-x", WriteOperationType::Copy, SettledEnding::Completed);
        assert_eq!(
            lookup(&OperationId::from_wire("op-x")).expect("present").outcome.ending,
            SettledEnding::Completed
        );
    }
}
