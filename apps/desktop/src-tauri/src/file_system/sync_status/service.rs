//! Batching, caching, and cancellation around the per-path sync-status probe.
//!
//! ## The lifetime problem this exists to solve
//!
//! `commands::sync_status` gives the frontend a 2 s answer, but a File Provider XPC
//! call has no deadline of its own and `spawn_blocking` work cannot be cancelled.
//! So the old shape returned an empty map at 2 s while its `std::thread::scope` kept
//! a tokio blocking thread plus ~11 fresh 8 MB-stack OS threads alive until the
//! provider replied, and the frontend's retry started another set. Two rounds were
//! in flight when the 2026-07-31 incident was sampled, 21-23 threads between them.
//!
//! Three things fix it, and all three matter:
//!
//! 1. **The deadline bounds the caller's wait, never the work.** Timing out drops a
//!    waiter, nothing else. The batch keeps running on the [`Pool`], and its answers
//!    land in the [`Cache`], so the frontend's next poll gets them for free instead
//!    of re-asking the provider.
//! 2. **One batch in flight at a time.** A second request either joins the running
//!    batch (same paths: the retry case) or supersedes it (different paths: the user
//!    scrolled or navigated). It never starts a parallel fan-out.
//! 3. **A superseded batch is cancelled**, so its not-yet-started paths cost
//!    nothing. Only the paths already inside a synchronous XPC call have to finish;
//!    that is the one thing no cancellation can take back.

use super::cache::{Cache, Ttls};
use super::{SyncKnowledge, SyncStatus};
use crate::file_system::framework_pool::{Pool, PoolConfig, WedgedWorker};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_rollup::LogRollup;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// The per-path probe. Injected so the batching, caching, and cancellation
/// behaviour can be tested without a File Provider (and without XPC in a unit test).
pub(super) type Probe = Arc<dyn Fn(&Path) -> SyncKnowledge + Send + Sync>;

/// Rate limit for the "nothing to do" line. The pane re-asks about its visible
/// range every 3 s, and once a directory's answers are cached that ask resolves
/// without touching anything — worth one line a minute as proof the pipe is
/// flowing, not twenty. Keyed by nothing: there's one service.
static ALL_CACHED_LOG: LogRollup = LogRollup::new(Duration::from_secs(60));

pub(super) struct Service {
    pool: Pool,
    shared: Arc<Shared>,
    inflight: Mutex<Option<Arc<Batch>>>,
    batches_started: AtomicUsize,
}

/// The half of the service a queued job needs, so jobs own an `Arc` instead of
/// borrowing the service.
struct Shared {
    cache: Cache,
    probe: Probe,
}

struct Batch {
    /// What this batch was created to resolve. A later request joins only when
    /// every path it still needs is in here.
    paths: HashSet<String>,
    cancelled: AtomicBool,
    /// Jobs not yet finished. The one that takes it to zero marks the batch done.
    pending: AtomicUsize,
    /// Set with `send_replace`, ❌ never `send`: the sender holds no receiver of its own,
    /// and `send` drops the value when nobody has subscribed yet, which is the usual case
    /// when the pool answers before the caller reaches `wait`.
    done: watch::Sender<bool>,
    started: Instant,
}

impl Batch {
    fn new(paths: &[String]) -> Self {
        Self {
            paths: paths.iter().cloned().collect(),
            cancelled: AtomicBool::new(false),
            pending: AtomicUsize::new(paths.len()),
            done: watch::channel(false).0,
            started: Instant::now(),
        }
    }

    fn is_done(&self) -> bool {
        *self.done.borrow()
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn covers(&self, paths: &[String]) -> bool {
        paths.iter().all(|path| self.paths.contains(path))
    }

    /// Stops the batch and releases anyone waiting on it. Paths already inside a
    /// synchronous provider call still have to come back on their own.
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.done.send_replace(true);
    }

    fn finish_one(&self) {
        if self.pending.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.done.send_replace(true);
        }
    }

    async fn wait(&self) {
        let mut done = self.done.subscribe();
        while !*done.borrow_and_update() {
            if done.changed().await.is_err() {
                break;
            }
        }
    }
}

impl Service {
    pub(super) fn new(probe: Probe, pool: PoolConfig, cache_capacity: usize, ttls: Ttls) -> Self {
        Self::with_cache(Cache::new(cache_capacity, ttls), probe, pool)
    }

    /// The service with the cache's clock in the test's hand, so "this answer
    /// survived half an hour of polling" is an assertion rather than a wait.
    #[cfg(test)]
    pub(super) fn with_clock(
        probe: Probe,
        pool: PoolConfig,
        cache_capacity: usize,
        ttls: Ttls,
        clock: super::cache::Clock,
    ) -> Self {
        Self::with_cache(Cache::with_clock(cache_capacity, ttls, clock), probe, pool)
    }

    fn with_cache(cache: Cache, probe: Probe, pool: PoolConfig) -> Self {
        Self {
            pool: Pool::new(pool),
            shared: Arc::new(Shared { cache, probe }),
            inflight: Mutex::new(None),
            batches_started: AtomicUsize::new(0),
        }
    }

    /// Every path's status, waiting at most `deadline` for the ones that aren't
    /// cached. The bool is "we ran out of time", so the frontend can tell a slow
    /// provider from a folder with no cloud files in it.
    pub(super) async fn statuses_within(
        &self,
        paths: Vec<String>,
        deadline: Duration,
    ) -> (HashMap<String, SyncStatus>, bool) {
        let requested = paths.len();
        let mut resolved = HashMap::with_capacity(requested);
        let mut misses = Vec::new();
        for path in paths {
            match self.shared.cached(&path) {
                Some(knowledge) => {
                    resolved.insert(path, knowledge.status());
                }
                None => misses.push(path),
            }
        }

        if misses.is_empty() {
            if let Some(rollup) = ALL_CACHED_LOG.record("service") {
                if rollup.is_rolled_up() {
                    log::debug!(
                        target: "sync_status",
                        // allowed-pluralize-noun: diagnostic log line; a one-path ask reading "1 paths" costs a reader nothing.
                        "{requested} paths, all cached ×{} in {}s",
                        rollup.count,
                        rollup.elapsed.as_secs()
                    );
                } else {
                    // allowed-pluralize-noun: diagnostic log line; a one-path ask reading "1 paths" costs a reader nothing.
                    log::debug!(target: "sync_status", "{requested} paths, all cached");
                }
            }
            return (resolved, false);
        }

        let batch = self.join_or_start(&misses);
        let ran_out_of_time = tokio::time::timeout(deadline, batch.wait()).await.is_err();

        for path in misses {
            if let Some(knowledge) = self.shared.cached(&path) {
                resolved.insert(path, knowledge.status());
            }
        }

        let missing = requested - resolved.len();
        if ran_out_of_time {
            // The batch is still running on the pool, and its answers will be
            // cached by the time the pane asks again. This warning is the trace
            // the incident's 45 MB log did not have.
            log::warn!(
                target: "sync_status",
                // allowed-pluralize-noun: diagnostic log line; the counts are what matter, not their grammar.
                "{requested} paths: gave up waiting after {deadline:?} with {missing} unanswered; \
                 the batch keeps running on {} pool threads and its results will be cached",
                self.pool.worker_count()
            );
        } else {
            log::debug!(
                target: "sync_status",
                // allowed-pluralize-noun: diagnostic log line; the counts are what matter, not their grammar.
                "{requested} paths resolved in {:?} ({missing} unknown to the provider)",
                batch.started.elapsed()
            );
        }

        (resolved, ran_out_of_time || batch.is_cancelled())
    }

    /// One path, for callers that have no async context (the native context menu).
    /// Bounded by `deadline` the same way, and the answer still populates the cache
    /// even when the wait expires first.
    pub(super) fn status_within_blocking(&self, path: &str, deadline: Duration) -> SyncStatus {
        if let Some(knowledge) = self.shared.cached(path) {
            return knowledge.status();
        }
        let (answer_tx, answer_rx) = std::sync::mpsc::channel();
        let shared = Arc::clone(&self.shared);
        let path = path.to_string();
        self.pool.submit(Box::new(move || {
            let knowledge = shared.probe_and_cache(&path);
            let _ = answer_tx.send(knowledge);
        }));
        answer_rx
            .recv_timeout(deadline)
            .map_or(SyncStatus::Unknown, SyncKnowledge::status)
    }

    pub(super) fn invalidate_dir(&self, dir: &Path) {
        self.shared.cache.invalidate_dir(dir);
    }

    pub(super) fn invalidate_path(&self, path: &Path) {
        self.shared.cache.invalidate_path(path);
    }

    /// Threads the probe pool holds. The bench reports it; the incident's `sample`
    /// runs are what it is compared against.
    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn pool_worker_count(&self) -> usize {
        self.pool.worker_count()
    }

    /// How many fan-outs this service has ever started. The whole point of
    /// coalescing is that this stays put while the frontend re-asks for the same
    /// paths.
    #[cfg(test)]
    fn batches_started(&self) -> usize {
        self.batches_started.load(Ordering::SeqCst)
    }

    /// Joins the running batch when it already covers `misses`, otherwise cancels
    /// it and starts one. Exactly one batch is ever in flight.
    fn join_or_start(&self, misses: &[String]) -> Arc<Batch> {
        let mut inflight = self.inflight.lock_ignore_poison();

        if let Some(current) = inflight.as_ref()
            && !current.is_done()
            && current.covers(misses)
        {
            log::debug!(
                target: "sync_status",
                "joining the batch already in flight for {} of these paths",
                misses.len()
            );
            return Arc::clone(current);
        }

        // ❗ The batch can finish between the caller's cache read and this lock: its answers
        // are cached now, so waiting on it (instant) and reading again re-asks the provider
        // nothing. Without this, a fresh fan-out probed paths the cache already held.
        if let Some(current) = inflight.as_ref()
            && current.covers(misses)
            && misses.iter().all(|path| self.shared.cached(path).is_some())
        {
            return Arc::clone(current);
        }

        if let Some(previous) = inflight.take() {
            if !previous.is_done() {
                log::debug!(
                    target: "sync_status",
                    "superseding an in-flight batch of {} paths after {:?}",
                    previous.paths.len(),
                    previous.started.elapsed()
                );
            }
            previous.cancel();
        }

        let batch = Arc::new(Batch::new(misses));
        self.batches_started.fetch_add(1, Ordering::SeqCst);
        let wedged = self.pool.wedged_count();
        if wedged > 0 {
            log::warn!(
                target: "sync_status",
                "{wedged} of {} pool threads are still inside a File Provider call that never answered",
                self.pool.worker_count()
            );
        }
        // Once per wedge: which call, on which path, under which provider.
        let home = dirs::home_dir();
        for stuck in self.pool.newly_wedged() {
            log::warn!(target: "sync_status", "{}", wedge_report(&stuck, home.as_deref()));
        }
        log::debug!(
            target: "sync_status",
            "starting a batch of {} paths ({} pool threads, {} queued)",
            misses.len(),
            self.pool.worker_count(),
            self.pool.queue_len()
        );

        for path in misses {
            let shared = Arc::clone(&self.shared);
            let batch = Arc::clone(&batch);
            let path = path.clone();
            self.pool.submit(Box::new(move || {
                // The cancellation check that makes an abandoned batch free: a
                // superseded path never reaches the provider at all.
                if !batch.is_cancelled() {
                    shared.probe_and_cache(&path);
                }
                batch.finish_one();
            }));
        }

        *inflight = Some(Arc::clone(&batch));
        batch
    }
}

/// The log line for one wedged worker: the thread, the call it's stuck in, for how long,
/// the path, and the provider that path belongs to.
///
/// The provider comes from the path's shape (`platform::provider_name`, no syscall). The
/// domain id would be exact, but reading it is an xattr walk that can block on a dead
/// mount, and the tokio thread logging this must not. A path reached through a symlink
/// or a mirror-mode Drive folder logs "provider unknown"; the path itself still says
/// where it is.
fn wedge_report(stuck: &WedgedWorker, home: Option<&Path>) -> String {
    let Some(activity) = &stuck.activity else {
        return format!(
            "{} has been inside a probe for {:?} before it named its call",
            stuck.thread, stuck.busy_for
        );
    };
    let provider = home
        .and_then(|home| super::platform::provider_name(home, Path::new(&activity.subject)))
        .unwrap_or_else(|| "unknown".to_string());
    format!(
        "{} has been inside {} for {:?}, on {} (provider {provider})",
        stuck.thread, activity.call, stuck.busy_for, activity.subject
    )
}

impl Shared {
    /// Probes one path and caches the answer.
    fn probe_and_cache(&self, path: &str) -> SyncKnowledge {
        // A row with no native file (a phone, a server) is no provider's: nothing to ask.
        let Some(native) = cmdr_fs::app_path::app_text::native(path) else {
            return SyncKnowledge::NotCloudManaged;
        };
        let knowledge = (self.probe)(&native);
        self.cache.put(&native, knowledge);
        knowledge
    }

    /// The cached answer for the row `path`, read off its native file.
    fn cached(&self, path: &str) -> Option<SyncKnowledge> {
        self.cache.get(&cmdr_fs::app_path::app_text::native(path)?)
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
