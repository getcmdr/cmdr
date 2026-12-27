//! A slow lookup the caller can't wait on for long: answered from a cache while its key and age
//! say it's still true, else run on its own thread and waited for at most a budget. At most one
//! runs at a time, so a lookup stuck on a stalled mount holds one thread, not one per right-click.
//!
//! Stale while it revalidates: once any answer is cached, a caller never goes without. Past the
//! budget, or when it finds another lookup running (an app launched mid-right-click changed the
//! key, or a lookup sits on a dead mount), it gets the older answer as [`Answer::Stale`], and the
//! fresh one lands in the cache for the next call. Only a lookup with nothing cached before it can
//! leave a caller with [`Answer::Pending`].
//!
//! A caller served stale or nothing can ask to hear when the running lookup lands
//! ([`Lookup::get_or_call_back`]), so a window showing "not checked yet" can read again then
//! (subscribe, don't poll).
//!
//! "Send to" finds its apps through it: each one is a LaunchServices lookup, or a `stat` of a
//! saved path that can hang on a dead mount (`crates/cmdr-file-tools/DETAILS.md` § "Send to").

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cmdr_fs::ignore_poison::IgnorePoison;

/// How long an answer stays good for its key. Nothing tells Cmdr an app was dragged into or out
/// of a folder, so this bounds how stale "isn't installed" can get (the "Open with" candidates'
/// cache has the same fallback).
const ANSWER_TTL: Duration = Duration::from_secs(30 * 60);

/// Stack for the lookup thread: LaunchServices can descend into FileProvider XPC, which a
/// small stack can't hold (`crates/cmdr-file-tools/CLAUDE.md` § threading).
const THREAD_STACK_SIZE: usize = 8 * 1024 * 1024;

/// What a caller that went without asks to run once the running lookup lands.
type Landed = Box<dyn FnOnce() + Send>;

/// Answers kept per key, looked up off the calling thread.
pub(crate) struct Lookup<K, T> {
    state: Arc<Mutex<State<K, T>>>,
}

struct State<K, T> {
    /// The last answer, the key it answers, and when it landed.
    answer: Option<(K, Instant, T)>,
    /// Whether a lookup is running now.
    running: bool,
    /// The callers that went without while the running lookup was out, to run when it lands.
    waiting: Vec<Landed>,
}

impl<K, T> Default for Lookup<K, T> {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                answer: None,
                running: false,
                waiting: Vec::new(),
            })),
        }
    }
}

/// Clears `running` when the lookup thread ends without landing (a panic), so one bad lookup
/// can't stop every later one. The waiting callers are dropped then: re-reading would only start
/// the same lookup again.
struct RunningGuard<K, T> {
    state: Arc<Mutex<State<K, T>>>,
    landed: bool,
}

impl<K, T> Drop for RunningGuard<K, T> {
    fn drop(&mut self) {
        if !self.landed {
            let mut state = self.state.lock_ignore_poison();
            state.running = false;
            state.waiting.clear();
        }
    }
}

/// What [`Lookup::get`] answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer<T> {
    /// The answer for the key asked about, younger than its time to live.
    Fresh(T),
    /// An older answer (another key, or past its time to live), while a lookup for the key asked
    /// about is out.
    Stale(T),
    /// Nothing cached yet, and the first lookup is out.
    Pending,
}

impl<T> Answer<T> {
    /// The answer, fresh or stale: what a caller that can live with an older one uses.
    #[allow(dead_code, reason = "only macOS's right-click menu asks")]
    pub(crate) fn latest(self) -> Option<T> {
        match self {
            Self::Fresh(value) | Self::Stale(value) => Some(value),
            Self::Pending => None,
        }
    }

    fn stale_or_pending(older: Option<T>) -> Self {
        older.map_or(Self::Pending, Self::Stale)
    }
}

impl<K, T> Lookup<K, T>
where
    K: PartialEq + Clone + Send + 'static,
    T: Clone + Send + 'static,
{
    /// The answer for `key`: the cached one while it's fresh, else `work`'s, waited for at most
    /// `budget`. Past the budget, or when another lookup is already running (the caller doesn't
    /// wait then), the older answer if there is one, else [`Answer::Pending`]; a later call finds
    /// the fresh answer cached.
    #[allow(dead_code, reason = "only macOS's right-click menu asks")]
    pub(crate) fn get<W>(&self, key: K, budget: Duration, work: W) -> Answer<T>
    where
        W: FnOnce() -> T + Send + 'static,
    {
        self.get_inner(key, budget, work, None)
    }

    /// [`Self::get`], and when the answer isn't fresh, `landed` runs (on the lookup's thread)
    /// once the lookup that was running lands, so the caller can read again then. Not run when
    /// the lookup panicked.
    pub(crate) fn get_or_call_back(
        &self,
        key: K,
        budget: Duration,
        work: impl FnOnce() -> T + Send + 'static,
        landed: impl FnOnce() + Send + 'static,
    ) -> Answer<T> {
        self.get_inner(key, budget, work, Some(Box::new(landed)))
    }

    fn get_inner(
        &self,
        key: K,
        budget: Duration,
        work: impl FnOnce() -> T + Send + 'static,
        landed: Option<Landed>,
    ) -> Answer<T> {
        let older = {
            let mut state = self.state.lock_ignore_poison();
            if let Some(value) = state.fresh_answer(&key) {
                return Answer::Fresh(value);
            }
            let older = state.answer.as_ref().map(|(_, _, value)| value.clone());
            if state.running {
                state.waiting.extend(landed);
                return Answer::stale_or_pending(older);
            }
            state.running = true;
            older
        };
        let (tx, rx) = mpsc::channel();
        let state = Arc::clone(&self.state);
        let thread_key = key.clone();
        let spawned = std::thread::Builder::new()
            .name("send_to_lookup".into())
            .stack_size(THREAD_STACK_SIZE)
            .spawn(move || {
                let mut guard = RunningGuard {
                    state: Arc::clone(&state),
                    landed: false,
                };
                let value = work();
                let waiting = {
                    let mut state = state.lock_ignore_poison();
                    state.answer = Some((thread_key, Instant::now(), value.clone()));
                    state.running = false;
                    guard.landed = true;
                    std::mem::take(&mut state.waiting)
                };
                // The caller may have stopped waiting; the cache has it either way.
                let _ = tx.send(value);
                for landed in waiting {
                    landed();
                }
            });
        if let Err(e) = spawned {
            log::warn!(target: "send_to", "Couldn't start a Send to lookup: {e}");
            self.state.lock_ignore_poison().running = false;
            return Answer::stale_or_pending(older);
        }
        if let Ok(value) = rx.recv_timeout(budget) {
            return Answer::Fresh(value);
        }
        // Past the budget. Under the lock, the lookup has either landed (and its answer is the
        // caller's) or not (and the caller waits for it), never in between.
        let mut state = self.state.lock_ignore_poison();
        if let Some(value) = state.fresh_answer(&key) {
            return Answer::Fresh(value);
        }
        if state.running {
            state.waiting.extend(landed);
        }
        Answer::stale_or_pending(older)
    }
}

impl<K: PartialEq, T: Clone> State<K, T> {
    /// The cached answer for `key`, while it's younger than [`ANSWER_TTL`].
    fn fresh_answer(&self, key: &K) -> Option<T> {
        match &self.answer {
            Some((answered, at, value)) if answered == key && at.elapsed() < ANSWER_TTL => Some(value.clone()),
            _ => None,
        }
    }
}
