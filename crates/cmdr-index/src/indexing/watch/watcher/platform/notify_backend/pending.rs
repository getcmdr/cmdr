//! The branches [`super::NotifyBackend::watch_branch`] was asked for and hasn't registered yet.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::ignore_poison::IgnorePoison;

/// Branches waiting for their watch, and whether a task is already draining them, so a
/// burst of `watch_branch` calls holds ONE blocking-pool thread, however long it is.
// DEFAULT-OK: an empty queue with no drain running is how every watcher starts.
#[derive(Default)]
pub(super) struct PendingWatches {
    state: std::sync::Mutex<Pending>,
}

// DEFAULT-OK: as above.
#[derive(Default)]
struct Pending {
    queue: std::collections::VecDeque<PathBuf>,
    draining: bool,
}

impl PendingWatches {
    /// Queue `branch`. True when no drain is running, so the caller must start one
    /// ([`Self::drain`]).
    pub(super) fn push(&self, branch: PathBuf) -> bool {
        let mut state = self.state.lock_ignore_poison();
        state.queue.push_back(branch);
        !std::mem::replace(&mut state.draining, true)
    }

    /// The one drain a `push` that returned true asked for.
    pub(super) fn drain(&self) -> Drain<'_> {
        Drain {
            pending: self,
            ended: false,
        }
    }
}

/// The running drain. However it ends (the queue ran dry, the watcher stopped, or a
/// registration panicked), the mark goes with it, so the next `push` starts a new one:
/// a mark left up would make every later branch wait for a drain that's gone.
pub(super) struct Drain<'a> {
    pending: &'a PendingWatches,
    /// `next` already took the mark down, under the lock that found the queue empty. A
    /// second take-down on drop could clear the mark of a NEWER drain a `push` started
    /// since, and let a third run beside it.
    ended: bool,
}

impl Drain<'_> {
    /// The next branch to register, or `None`, which ends the drain under the same lock
    /// that found the queue empty: a `push` that lands after it starts a new drain, one
    /// that lands before it is drained here. A stopped watcher (`running` false) drops
    /// what's left, since nobody reads its events.
    pub(super) fn next(&mut self, running: &AtomicBool) -> Option<PathBuf> {
        let mut state = self.pending.state.lock_ignore_poison();
        if !running.load(Ordering::Relaxed) {
            state.queue.clear();
        }
        let next = state.queue.pop_front();
        if next.is_none() {
            state.draining = false;
            self.ended = true;
        }
        next
    }
}

impl Drop for Drain<'_> {
    fn drop(&mut self) {
        if !self.ended {
            self.pending.state.lock_ignore_poison().draining = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// #1353: a task per `watch_branch` parked a blocking-pool thread per branch.
    #[test]
    fn a_burst_of_branches_starts_one_drain() {
        let pending = PendingWatches::default();

        assert!(pending.push(PathBuf::from("/a")), "the first branch starts the drain");
        assert!(!pending.push(PathBuf::from("/b")), "the running drain takes the second");
        assert!(!pending.push(PathBuf::from("/c")));

        let running = AtomicBool::new(true);
        let mut drain = pending.drain();
        let drained: Vec<String> = std::iter::from_fn(|| drain.next(&running))
            .map(|branch| branch.to_string_lossy().into_owned())
            .collect();
        assert_eq!(drained, ["/a", "/b", "/c"]);
        assert!(
            pending.push(PathBuf::from("/d")),
            "once the drain found the queue empty, the next branch starts a new one"
        );
    }

    /// The handoff between a drain finding the queue empty and a `push` racing it: every
    /// branch pushed from many threads is registered exactly once, and no drain is left
    /// marked running with work queued behind it (a lost wakeup would strand a branch
    /// unwatched for the session).
    #[test]
    fn branches_pushed_from_many_threads_are_each_drained_exactly_once() {
        use std::collections::HashMap;
        use std::sync::Mutex;

        const THREADS: usize = 8;
        const PER_THREAD: usize = 500;
        let pending = Arc::new(PendingWatches::default());
        let running = Arc::new(AtomicBool::new(true));
        let seen = Arc::new(Mutex::new(HashMap::<PathBuf, usize>::new()));
        let drains = Arc::new(Mutex::new(Vec::new()));

        let pushers: Vec<_> = (0..THREADS)
            .map(|t| {
                let (pending, running, seen, drains) = (
                    Arc::clone(&pending),
                    Arc::clone(&running),
                    Arc::clone(&seen),
                    Arc::clone(&drains),
                );
                std::thread::spawn(move || {
                    for i in 0..PER_THREAD {
                        if !pending.push(PathBuf::from(format!("/t{t}/b{i}"))) {
                            continue;
                        }
                        let (pending, running, seen) = (Arc::clone(&pending), Arc::clone(&running), Arc::clone(&seen));
                        drains.lock_ignore_poison().push(std::thread::spawn(move || {
                            let mut drain = pending.drain();
                            while let Some(branch) = drain.next(&running) {
                                *seen.lock_ignore_poison().entry(branch).or_default() += 1;
                            }
                        }));
                    }
                })
            })
            .collect();
        for pusher in pushers {
            pusher.join().unwrap();
        }
        for drain in std::mem::take(&mut *drains.lock_ignore_poison()) {
            drain.join().unwrap();
        }

        let seen = seen.lock_ignore_poison();
        assert_eq!(seen.len(), THREADS * PER_THREAD, "every branch registered");
        assert!(seen.values().all(|&count| count == 1), "and none twice");
        assert!(pending.push(PathBuf::from("/after")), "no drain is left marked running");
    }

    /// A registration that panics ends its drain, ❌ never the next branch's watch: the
    /// mark has to come down with it.
    #[test]
    fn a_drain_that_panics_lets_the_next_branch_start_a_new_one() {
        let pending = PendingWatches::default();
        assert!(pending.push(PathBuf::from("/a")));
        assert!(!pending.push(PathBuf::from("/b")));

        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut drain = pending.drain();
            let _ = drain.next(&AtomicBool::new(true));
            panic!("notify panicked registering /a");
        }));

        assert!(unwound.is_err());
        assert!(pending.push(PathBuf::from("/c")), "the panicked drain's mark came down");
    }

    /// A watcher that stopped drops what its drain still holds: nobody reads its events.
    #[test]
    fn a_stopped_watcher_drains_nothing_more() {
        let pending = PendingWatches::default();
        assert!(pending.push(PathBuf::from("/a")));
        assert!(!pending.push(PathBuf::from("/b")));

        let mut drain = pending.drain();
        assert_eq!(drain.next(&AtomicBool::new(false)), None);
        drop(drain);
        assert!(pending.push(PathBuf::from("/c")), "and the next push starts afresh");
    }
}
