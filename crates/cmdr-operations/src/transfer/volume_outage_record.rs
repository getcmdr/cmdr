//! The lane's outage record: one outage per lane, shared by every operation on
//! one engine waiting on it (`volume_outage.rs`, § "Shared per volume").

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::rt::time::Instant;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::LaneKey;

/// One outage per lane (`Volume::lane_key`, the physical resource: one share,
/// one server, one device), shared by every operation on one engine waiting
/// on it.
pub(crate) struct Outages {
    records: Mutex<HashMap<LaneKey, Outage>>,
    /// The next outage's id.
    next_id: AtomicU64,
}

struct Outage {
    /// Tells a stale membership from this record's, so a waiter leaving an
    /// outage that ended (and was replaced) can't remove the new one.
    id: u64,
    started: Instant,
    gave_up_at: Option<crate::rt::Instant>,
    /// How long the outage had lasted when it was given up on, kept with the
    /// give-up so a job queued behind it can say how long Cmdr waited.
    waited: Duration,
    waiters: usize,
}

pub(super) enum Joined {
    Waiting { deadline: Instant, membership: Membership },
    AlreadyGaveUp { waited: Duration },
}

impl Outages {
    /// No lane is in an outage, which is true until a waiter starts one.
    pub(crate) fn new() -> Self {
        Self {
            records: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        }
    }

    /// Join the lane's current outage, or start one.
    ///
    /// - None running: start one now, with the full budget.
    /// - One running: share its deadline.
    /// - One that gave up, for an operation created BEFORE it gave up and within
    ///   a budget of it: [`Joined::AlreadyGaveUp`]. That's a job queued behind
    ///   the one that waited, and the outage it would wait out has already been
    ///   waited out once.
    /// - One that gave up, for an operation created after it (a Retry, a new
    ///   copy) or long after: a fresh outage, because that's a fresh question.
    ///
    /// The membership holds the record table until it leaves, so it outlives
    /// nothing but its own wait.
    pub(super) fn join(outages: &Arc<Self>, lane: &LaneKey, born: crate::rt::Instant, budget: Duration) -> Joined {
        let mut records = outages.records.lock_ignore_poison();
        let now = crate::rt::time::now();
        if let Some(outage) = records.get_mut(lane) {
            match outage.gave_up_at {
                None => {
                    outage.waiters += 1;
                    return Joined::Waiting {
                        deadline: outage.started + budget,
                        membership: Membership {
                            outages: Arc::clone(outages),
                            lane: lane.clone(),
                            id: outage.id,
                        },
                    };
                }
                Some(gave_up_at) if born <= gave_up_at && crate::rt::since(gave_up_at) < budget => {
                    return Joined::AlreadyGaveUp { waited: outage.waited };
                }
                Some(_) => {}
            }
        }
        let id = outages.next_id.fetch_add(1, Ordering::Relaxed);
        records.insert(
            lane.clone(),
            Outage {
                id,
                started: now,
                gave_up_at: None,
                waited: Duration::ZERO,
                waiters: 1,
            },
        );
        Joined::Waiting {
            deadline: now + budget,
            membership: Membership {
                outages: Arc::clone(outages),
                lane: lane.clone(),
                id,
            },
        }
    }

    /// Whether the lane's outage was already waited out and given up on, as
    /// [`join`](Self::join) judges it for an operation born at `born`: a
    /// stopped operation's cleanup then gets one look and no second wait
    /// (`leftover_cleanup.rs`).
    pub(crate) fn gave_up_on(&self, lane: &LaneKey, born: crate::rt::Instant, budget: Duration) -> bool {
        self.records
            .lock_ignore_poison()
            .get(lane)
            .and_then(|outage| outage.gave_up_at)
            .is_some_and(|gave_up_at| born <= gave_up_at && crate::rt::since(gave_up_at) < budget)
    }

    /// The volume is back: the outage is over for everyone.
    pub(super) fn back(&self, lane: &LaneKey) {
        self.records.lock_ignore_poison().remove(lane);
    }

    /// The outage outlasted its budget. Kept, so the jobs queued behind the one
    /// that waited don't each wait again (see [`join`](Self::join)). Answers how
    /// long it had lasted, or how long the waiter's item had `stood_still` when
    /// that's longer (it failed a moment, or many tries, before the outage was
    /// noticed): the first waiter to give up fixes it, so every waiter on the
    /// lane reports the same wait.
    pub(super) fn gave_up(&self, lane: &LaneKey, stood_still: Duration) -> Duration {
        let mut records = self.records.lock_ignore_poison();
        let Some(outage) = records.get_mut(lane) else {
            return Duration::ZERO;
        };
        if outage.gave_up_at.is_none() {
            outage.gave_up_at = Some(crate::rt::now());
            outage.waited = crate::rt::time::now()
                .saturating_duration_since(outage.started)
                .max(stood_still);
        }
        outage.waited
    }

    fn leave(&self, membership: &Membership) {
        let mut records = self.records.lock_ignore_poison();
        let Some(outage) = records.get_mut(&membership.lane) else {
            return;
        };
        if outage.id != membership.id {
            return;
        }
        outage.waiters = outage.waiters.saturating_sub(1);
        // Everyone who waited stopped (cancelled, or the work ended some other
        // way) without a verdict: there's no outage left to share. A give-up
        // stays, for the queued jobs that come after it.
        if outage.waiters == 0 && outage.gave_up_at.is_none() {
            records.remove(&membership.lane);
        }
    }
}

/// A waiter's place in its lane's outage; leaving drops it, whichever way the
/// wait ended.
pub(super) struct Membership {
    outages: Arc<Outages>,
    lane: LaneKey,
    id: u64,
}

impl Drop for Membership {
    fn drop(&mut self) {
        self.outages.leave(self);
    }
}
